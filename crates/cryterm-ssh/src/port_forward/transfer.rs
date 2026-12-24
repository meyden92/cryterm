//! Carries data between a program and a channel.

use std::{collections::VecDeque, io, pin::pin, time::Duration};

use russh::{Channel, ChannelMsg, ChannelWriteHalf, client::Msg};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpStream, tcp::ReadHalf},
    select,
    time::{Instant, timeout},
};

use super::{
    Endpoint,
    monitor::{FailureReason, Monitor, Open},
};

/// How many bytes to keep for a program that does not read. When there is no more room,
/// russh stands still, and with it every other connection of the port forward.
const BUFFER: usize = 4 * 1024 * 1024;

/// How many bytes of a program go into one message.
const CHUNK: usize = 32 * 1024;

/// How long the Host may take to close a channel on which both sides have finished.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);

/// What to expect from the Host.
#[derive(PartialEq, Eq)]
enum Host {
    Sends,
    /// It only listens.
    HasFinished,
    IsGone,
}

/// Runs until both sides have finished, or one of them is gone. If only one side has
/// finished, the other goes on.
pub(super) async fn transfer(
    mut program: TcpStream,
    channel: Channel<Msg>,
    destination: Endpoint,
    mut open: Open,
) {
    let monitor = open.monitor();
    monitor.succeed();
    // What programs send is often small, and they wait for the answer.
    if let Err(error) = program.set_nodelay(true) {
        tracing::warn!(%error, "cannot turn off the delay of small packets");
    }
    let (from_program, mut to_program) = program.split();
    let (mut from_host, to_host) = channel.split();
    let mut sending = pin!(send(from_program, &to_host, &monitor));
    let mut has_sent = false;
    let mut host = Host::Sends;
    let mut has_told_the_end = false;
    // From the Host for the program.
    let mut waiting = VecDeque::new();
    let mut last_read = Instant::now();
    loop {
        if waiting.is_empty() && host != Host::Sends {
            if host == Host::IsGone {
                break;
            }
            if !has_told_the_end {
                has_told_the_end = true;
                if to_program.shutdown().await.is_err() {
                    break;
                }
            }
            if has_sent {
                break;
            }
        }
        select! {
            result = &mut sending, if !has_sent => match result {
                Ok(()) => has_sent = true,
                Err(_) => break,
            },
            written = to_program.write(waiting.as_slices().0), if !waiting.is_empty() => {
                let Ok(count) = written else { break };
                waiting.drain(..count);
                last_read = Instant::now();
            }
            message = from_host.wait(), if host != Host::IsGone && waiting.len() < BUFFER => {
                match message {
                    Some(ChannelMsg::Data { data }) => {
                        monitor.received(data.len());
                        if waiting.is_empty() {
                            last_read = Instant::now();
                        }
                        waiting.extend(&data);
                    }
                    Some(ChannelMsg::Eof) => host = Host::HasFinished,
                    Some(ChannelMsg::Close) | None => host = Host::IsGone,
                    Some(_) => {}
                }
            }
            () = open.makes_way(last_read), if waiting.len() >= BUFFER => {
                monitor.fail(destination, FailureReason::StoppedReading);
                break;
            }
        }
    }
    drop(open);
    if has_sent && host == Host::HasFinished {
        // The first to close is the Host, because russh keeps what it knows of a channel
        // that closes here first for as long as the connection lasts.
        let closed =
            async { while !matches!(from_host.wait().await, Some(ChannelMsg::Close) | None) {} };
        let _ = timeout(CLOSE_TIMEOUT, closed).await;
    }
    // russh waits for room in the channel. Without a reader it goes on.
    drop(from_host);
    // Fails when the Host is gone.
    let _ = to_host.close().await;
}

/// Sends everything that the program says. Fails when the program is gone.
async fn send(
    mut program: ReadHalf<'_>,
    host: &ChannelWriteHalf<Msg>,
    monitor: &Monitor,
) -> io::Result<()> {
    let mut chunk = vec![0; CHUNK];
    loop {
        let count = program.read(&mut chunk).await?;
        // That the Host is gone shows in what it sends, of which some may still be waiting.
        if count == 0 {
            let _ = host.eof().await;
            return Ok(());
        }
        monitor.sent(count);
        if host.data_bytes(chunk[..count].to_vec()).await.is_err() {
            return Ok(());
        }
    }
}

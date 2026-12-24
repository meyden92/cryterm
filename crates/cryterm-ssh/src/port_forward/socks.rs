//! The part of a SOCKS5 proxy (RFC 1928) that is needed to connect: no login, and the
//! command `CONNECT`.

use std::{
    io::{ErrorKind, Result},
    net::{Ipv4Addr, Ipv6Addr},
};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, copy, sink},
    net::TcpStream,
};

use super::{Endpoint, monitor::FailureReason};

const VERSION: u8 = 5;
const NO_LOGIN: u8 = 0;
const NO_ACCEPTABLE_LOGIN: u8 = 0xFF;
const CONNECT: u8 = 1;

/// What the proxy tells a program about its request.
#[derive(Clone, Copy)]
#[repr(u8)]
enum Reply {
    Connected = 0,
    Failed = 1,
    Forbidden = 2,
    Unreachable = 4,
    UnknownCommand = 7,
    UnknownAddressType = 8,
}

/// Reads where the program wants to connect to, and nothing behind that. Fails if it says
/// anything else, which it has been told then, as far as it speaks SOCKS5.
pub(super) async fn read_request(program: &mut TcpStream) -> Result<Endpoint> {
    read_version(program).await?;
    let mut logins = vec![0; program.read_u8().await?.into()];
    program.read_exact(&mut logins).await?;
    if !logins.contains(&NO_LOGIN) {
        return refuse(program, &[VERSION, NO_ACCEPTABLE_LOGIN]).await;
    }
    program.write_all(&[VERSION, NO_LOGIN]).await?;

    read_version(program).await?;
    let command = program.read_u8().await?;
    let _reserved = program.read_u8().await?;
    let address = match program.read_u8().await? {
        1 => Some(Ipv4Addr::from(program.read_u32().await?).to_string()),
        3 => {
            let mut name = vec![0; program.read_u8().await?.into()];
            program.read_exact(&mut name).await?;
            String::from_utf8(name).ok()
        }
        4 => Some(Ipv6Addr::from(program.read_u128().await?).to_string()),
        _ => return refuse(program, &message(Reply::UnknownAddressType)).await,
    };
    let port = program.read_u16().await?;
    if command != CONNECT {
        return refuse(program, &message(Reply::UnknownCommand)).await;
    }
    match address {
        // The name goes to the Host as it is, so that this device looks up nothing.
        Some(address) => Ok(Endpoint { address, port }),
        None => refuse(program, &message(Reply::Failed)).await,
    }
}

/// Tells the program that it is connected.
pub(super) async fn accept(program: &mut TcpStream) -> Result<()> {
    program.write_all(&message(Reply::Connected)).await
}

/// Tells the program why it does not get there.
pub(super) async fn reject(program: &mut TcpStream, reason: FailureReason) -> Result<()> {
    let reply = match reason {
        FailureReason::UnreachableFromHost => Reply::Unreachable,
        FailureReason::ForbiddenByHost => Reply::Forbidden,
        _ => Reply::Failed,
    };
    hang_up(program, &message(reply)).await
}

/// The address behind the reply is the one that the Host connects from, which it does not
/// tell.
fn message(reply: Reply) -> [u8; 10] {
    [VERSION, reply as u8, 0, 1, 0, 0, 0, 0, 0, 0]
}

async fn read_version(program: &mut TcpStream) -> Result<()> {
    match program.read_u8().await? {
        VERSION => Ok(()),
        _ => Err(ErrorKind::InvalidData.into()),
    }
}

async fn refuse<T>(program: &mut TcpStream, message: &[u8]) -> Result<T> {
    hang_up(program, message).await?;
    Err(ErrorKind::Unsupported.into())
}

/// Says why first.
async fn hang_up(program: &mut TcpStream, message: &[u8]) -> Result<()> {
    program.write_all(message).await?;
    program.shutdown().await?;
    // The system would throw away the message if something was still unread.
    copy(program, &mut sink()).await?;
    Ok(())
}

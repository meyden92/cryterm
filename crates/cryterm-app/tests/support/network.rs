use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use tokio::{net::TcpSocket, runtime};

/// Passes one connection on to a port on this machine until it is cut, after
/// which the connection stays open and nothing moves any more.
pub struct Network {
    pub port: u16,
    cut: Arc<AtomicBool>,
}

impl Network {
    pub fn to(port: u16) -> Self {
        let listener = listener_with_small_buffer();
        let network = Self {
            port: listener.local_addr().unwrap().port(),
            cut: Arc::default(),
        };
        let cut = network.cut.clone();
        thread::spawn(move || {
            let (near, _) = listener.accept().unwrap();
            let far = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let back = (far.try_clone().unwrap(), near.try_clone().unwrap());
            let cut_back = cut.clone();
            thread::spawn(move || pass_on(back.0, back.1, &cut_back));
            pass_on(near, far, &cut);
        });
        network
    }

    pub fn cut(&self) {
        self.cut.store(true, Ordering::Relaxed);
    }
}

/// A port that accepts connections, but never says anything.
pub fn silent_host() -> (TcpListener, u16) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    (listener, port)
}

/// The next connection, which has to come soon.
#[track_caller]
pub fn accept(listener: &TcpListener) -> TcpStream {
    let started = Instant::now();
    listener.set_nonblocking(true).unwrap();
    loop {
        if let Ok((connection, _)) = listener.accept() {
            // Windows and macOS hand the mode down.
            connection.set_nonblocking(false).unwrap();
            return connection;
        }
        assert!(started.elapsed() < Duration::from_secs(5), "no connection");
        thread::sleep(Duration::from_millis(5));
    }
}

fn pass_on(mut from: TcpStream, mut to: TcpStream, cut: &AtomicBool) {
    let mut buffer = [0; 1024];
    while let Ok(length) = from.read(&mut buffer) {
        while cut.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(10));
        }
        if length == 0 || to.write_all(&buffer[..length]).is_err() {
            break;
        }
    }
}

/// A connection that is accepted gets the size of the buffer from here. The
/// default takes in megabytes that nobody reads.
fn listener_with_small_buffer() -> TcpListener {
    let runtime = runtime::Builder::new_current_thread()
        .enable_io()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let socket = TcpSocket::new_v4().unwrap();
    socket.set_recv_buffer_size(4096).unwrap();
    socket.bind(([127, 0, 0, 1], 0).into()).unwrap();
    let listener = socket.listen(1).unwrap().into_std().unwrap();
    listener.set_nonblocking(false).unwrap();
    listener
}

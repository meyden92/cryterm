//! Reads what a session offers to a Host from the first bytes it sends.

mod support;

use std::time::Duration;

use cryterm_ssh::{SessionOptions, SessionTimings, WindowSize, load_private_key, open};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    runtime::Handle,
    time::timeout,
};

use support::generate_key;

/// The name lists of the SSH_MSG_KEXINIT that the next client sends.
async fn offered_algorithms(listener: TcpListener) -> Vec<Vec<String>> {
    let (stream, _) = listener.accept().await.unwrap();
    let mut stream = BufReader::new(stream);
    stream.write_all(b"SSH-2.0-test\r\n").await.unwrap();
    let mut version = String::new();
    stream.read_line(&mut version).await.unwrap();
    assert!(version.starts_with("SSH-2.0-"), "{version}");

    let length = stream.read_u32().await.unwrap() as usize;
    let mut packet = vec![0; length];
    stream.read_exact(&mut packet).await.unwrap();
    assert_eq!(packet[1], 20, "SSH_MSG_KEXINIT");
    // The length of the padding, the message number and a random cookie.
    let mut rest = &packet[1 + 1 + 16..];
    (0..10)
        .map(|_| {
            let (length, after) = rest.split_at(4);
            let length = u32::from_be_bytes(length.try_into().unwrap()) as usize;
            let (names, after) = after.split_at(length);
            rest = after;
            let names = std::str::from_utf8(names).unwrap();
            names
                .split(',')
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .collect()
}

#[tokio::test]
async fn offers_only_current_algorithms() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let key = generate_key("algorithms", &["-t", "ed25519", "-N", ""]);
    let options = SessionOptions {
        host: "127.0.0.1".to_owned(),
        port: listener.local_addr().unwrap().port(),
        user: "test".to_owned(),
        key: load_private_key(&key).unwrap(),
        expected_host_key: None,
        size: WindowSize {
            columns: 80,
            rows: 24,
            pixel_width: 0,
            pixel_height: 0,
        },
        timings: SessionTimings::default(),
    };
    let _session = open(options, &Handle::current());
    let offered = timeout(Duration::from_secs(10), offered_algorithms(listener))
        .await
        .expect("the session introduces itself");

    let ciphers = ["chacha20-poly1305@openssh.com", "aes256-gcm@openssh.com"];
    let macs = [
        "hmac-sha2-512-etm@openssh.com",
        "hmac-sha2-256-etm@openssh.com",
        "hmac-sha2-512",
        "hmac-sha2-256",
    ];
    let compression = ["none"];
    let expected: [&[&str]; 10] = [
        &[
            "mlkem768x25519-sha256",
            "curve25519-sha256",
            "curve25519-sha256@libssh.org",
            // Not algorithms, but markers for protocol extensions.
            "ext-info-c",
            "kex-strict-c-v00@openssh.com",
        ],
        &[
            "ssh-ed25519",
            "ecdsa-sha2-nistp256",
            "ecdsa-sha2-nistp384",
            "ecdsa-sha2-nistp521",
            "rsa-sha2-512",
            "rsa-sha2-256",
        ],
        &ciphers,
        &ciphers,
        &macs,
        &macs,
        &compression,
        &compression,
        // Languages.
        &[],
        &[],
    ];
    assert_eq!(offered, expected);
}

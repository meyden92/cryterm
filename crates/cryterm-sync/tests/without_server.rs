//! What the app does when something else than a working Sync Server answers, or
//! nothing at all. These tests need no Docker.

use std::{env, process::Command, sync::Arc, time::Duration};

use base64::{Engine, engine::general_purpose::STANDARD};
use cryterm_sync::{Connection, Method, SignIn, SignInFor, SyncError, Unreachable, probe};
use cryterm_sync_protocol::{
    DeviceId, DeviceToken, ErrorCode, Event, MAX_VAULT_BODY, PROTOCOL, SERVICE, ServerAddress,
};
use ring::{rand::SystemRandom, signature::Ed25519KeyPair};
use rustls::{
    ServerConfig, ServerConnection,
    crypto::ring::sign::any_supported_type,
    pki_types::{CertificateDer, PrivateKeyDer},
    server::ResolvesServerCertUsingSni,
    sign::CertifiedKey,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
    time::{Instant, pause, resume, sleep, timeout},
};

/// Self-signed, for `localhost`. Their keys were thrown away. Windows does not
/// know the algorithm of the first, which it reports as another error.
const ED25519_CERTIFICATE: &str = "MIIBVTCCAQegAwIBAgIUQHFqoiby55psvGur1yaAoJUml0IwBQYDK2VwMBQxEjAQBgNVBAMMCWxvY2Fs\
    aG9zdDAgFw0yNjEyMjMyMjM2NTFaGA8yMTI2MTEyOTIyMzY1MVowFDESMBAGA1UEAwwJbG9jYWxob3N0\
    MCowBQYDK2VwAyEATmT8FEPbf3QC/7Zse/AitmUnGIq5IdI0AEHNuKQ29+SjaTBnMB0GA1UdDgQWBBTX\
    UL4XHmiOHKbgFA1yr6D0rY/3SzAfBgNVHSMEGDAWgBTXUL4XHmiOHKbgFA1yr6D0rY/3SzAPBgNVHRMB\
    Af8EBTADAQH/MBQGA1UdEQQNMAuCCWxvY2FsaG9zdDAFBgMrZXADQQDX61yql3ubyK5A+wNPh8c6JQal\
    fA8iXc7n3aNF6lIHHXZa5rrF6N+hNGLKXMnCvGQ762G0f94aKr+1357XTFgK";
const P256_CERTIFICATE: &str = "MIIBlTCCATugAwIBAgIUKt6f1tTtTN/QO4g+oF0Ve0lSp+4wCgYIKoZIzj0EAwIwFDESMBAGA1UEAwwJbG9j\
    YWxob3N0MCAXDTI2MTIyMzIzMTgwNFoYDzIxMjYxMTI5MjMxODA0WjAUMRIwEAYDVQQDDAlsb2NhbGhvc3Qw\
    WTATBgcqhkjOPQIBBggqhkjOPQMBBwNCAARW+DddbwK0uJ46bVCDhq9nzKm2iC48e3ja0CtxdRlnetnXlYtS\
    MIrUSGUncHH5Ce7ETUBKcb5BSl+0DYjk8NXFo2kwZzAdBgNVHQ4EFgQUUdCZvjW/QuG5aQL7SeIv+HCoXgIw\
    HwYDVR0jBBgwFoAUUdCZvjW/QuG5aQL7SeIv+HCoXgIwDwYDVR0TAQH/BAUwAwEB/zAUBgNVHREEDTALggls\
    b2NhbGhvc3QwCgYIKoZIzj0EAwIDSAAwRQIhAJnjmjom7u6Eu21QfYWsc/5O0FS8fzIaf6vh6H8eynY+AiAL\
    KfELI+eO8gLN1ENXpQOMSncLG7oE0QS2WKO7Qp6bHw==";

/// Accepts one request on a free port and reads its head.
async fn one_request() -> (ServerAddress, JoinHandle<(TcpStream, String)>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let request = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        while !request.windows(4).any(|end| end == b"\r\n\r\n") {
            assert_ne!(stream.read_buf(&mut request).await.unwrap(), 0);
        }
        (stream, String::from_utf8(request).unwrap())
    });
    (ServerAddress::parse(&address).unwrap(), request)
}

/// A server that gives one request this answer.
async fn answering(status: &str, body: &str) -> ServerAddress {
    let (address, request) = one_request().await;
    let answer = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    tokio::spawn(async move {
        let (mut stream, _) = request.await.unwrap();
        stream.write_all(answer.as_bytes()).await.unwrap();
    });
    address
}

/// An address where nothing listens.
const NOBODY: &str = "http://127.0.0.1:1";

fn nobody() -> ServerAddress {
    ServerAddress::parse(NOBODY).unwrap()
}

fn connection(server: ServerAddress) -> Connection {
    Connection::new(server, DeviceToken::new([7; 32])).unwrap()
}

#[tokio::test]
async fn tells_a_wrong_address_from_an_outage_and_from_other_versions() {
    let info = |service: &str, protocol: u32| {
        format!(r#"{{"service":"{service}","protocol":{protocol},"version":"1.0.0"}}"#)
    };
    let mismatch =
        |protocol: u32| format!(r#"{{"error":"protocol_mismatch","protocol":{protocol}}}"#);
    let outage = Err(SyncError::Unreachable(Unreachable::ServerProblem));
    for (status, body, expected) in [
        ("200 OK", info(SERVICE, PROTOCOL), Ok(())),
        (
            "200 OK",
            info(SERVICE, PROTOCOL + 1),
            Err(SyncError::UpdateApp),
        ),
        (
            "200 OK",
            info(SERVICE, PROTOCOL - 1),
            Err(SyncError::UpdateServer),
        ),
        (
            "426 Upgrade Required",
            mismatch(PROTOCOL + 1),
            Err(SyncError::UpdateApp),
        ),
        (
            "426 Upgrade Required",
            mismatch(PROTOCOL - 1),
            Err(SyncError::UpdateServer),
        ),
        (
            "200 OK",
            info("other", PROTOCOL),
            Err(SyncError::NoSyncServer),
        ),
        ("200 OK", "<html>".to_owned(), Err(SyncError::NoSyncServer)),
        (
            "404 Not Found",
            "<html>".to_owned(),
            Err(SyncError::NoSyncServer),
        ),
        ("502 Bad Gateway", "<html>".to_owned(), outage),
        (
            "503 Service Unavailable",
            r#"{"error":"database_unavailable"}"#.to_owned(),
            outage,
        ),
    ] {
        let server = answering(status, &body).await;
        assert_eq!(probe(&server).await, expected, "{status} {body}");
    }
    assert_eq!(
        probe(&nobody()).await,
        Err(SyncError::Unreachable(Unreachable::NoConnection))
    );
}

#[tokio::test]
async fn an_invalid_certificate_is_an_error_of_its_own() {
    // Shows what the operating system says if this fails.
    tracing_subscriber::fmt().with_test_writer().init();
    for certificate in [ED25519_CERTIFICATE, P256_CERTIFICATE] {
        assert_eq!(
            probe(&encrypted(certificate)).await,
            Err(SyncError::Unreachable(Unreachable::InvalidCertificate))
        );
    }
}

/// A server that shows this certificate for `localhost`.
#[expect(deprecated, reason = "the app uses ring as well")]
fn encrypted(certificate: &str) -> ServerAddress {
    // The certificate is checked before what the key signs.
    let key = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
    let key = PrivateKeyDer::try_from(key.as_ref().to_vec()).unwrap();
    let certificate = CertificateDer::from(STANDARD.decode(certificate).unwrap());
    let mut certificates = ResolvesServerCertUsingSni::new();
    certificates
        .add(
            "localhost",
            CertifiedKey::new(vec![certificate], any_supported_type(&key).unwrap()),
        )
        .unwrap();
    let config = Arc::new(
        ServerConfig::builder()
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(certificates)),
    );
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut tls = ServerConnection::new(config).unwrap();
        // Ends with the client's alert.
        while tls.complete_io(&mut stream).is_ok() {}
    });
    ServerAddress::parse(&format!("https://localhost:{port}")).unwrap()
}

#[tokio::test]
async fn sends_the_token_and_the_protocol_with_every_request() {
    let (server, request) = one_request().await;
    let sent = tokio::spawn(async move {
        connection(server)
            .send::<_, ()>(Method::DELETE, "/device", None::<&()>)
            .await
    });
    let (mut stream, request) = request.await.unwrap();
    let request = request.to_lowercase();
    assert!(request.starts_with("delete /device http/1.1\r\n"));
    assert!(request.contains(&format!("\r\ncryterm-protocol: {PROTOCOL}\r\n")));
    let token = DeviceToken::new([7; 32]);
    let bearer = format!("\r\nauthorization: bearer {}\r\n", token.encode().as_str());
    assert!(request.contains(&bearer.to_lowercase()));
    stream
        .write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
        .await
        .unwrap();
    assert_eq!(sent.await.unwrap(), Ok(()));
}

#[tokio::test]
async fn a_redirect_does_not_take_the_token_along() {
    let (elsewhere, request) = one_request().await;
    let redirect = format!(
        "307 Temporary Redirect\r\nLocation: {}/devices",
        elsewhere.as_str()
    );
    let server = answering(&redirect, "").await;
    let answer: Result<(), _> = connection(server)
        .send(Method::GET, "/devices", None::<&()>)
        .await;
    assert_eq!(answer, Err(SyncError::NoSyncServer));
    assert!(!request.is_finished());
}

#[tokio::test]
async fn an_endless_answer_is_not_read_to_the_end() {
    let (server, request) = one_request().await;
    let endless = tokio::spawn(async move {
        let (mut stream, _) = request.await.unwrap();
        stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
        let mut sent = 0;
        while let Ok(length) = stream.write(&[b' '; 64 * 1024]).await {
            sent += length;
        }
        sent
    });
    assert_eq!(probe(&server).await, Err(SyncError::NoSyncServer));
    // Beside what waits in the buffers of the connection.
    assert!(endless.await.unwrap() < 2 * MAX_VAULT_BODY);
}

/// Sends the head of an event connection and then each text after its pause.
fn send_events(
    request: JoinHandle<(TcpStream, String)>,
    texts: Vec<(Duration, &'static str)>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let (mut stream, _) = request.await.unwrap();
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
            .await
            .unwrap();
        for (wait, text) in texts {
            sleep(wait).await;
            stream.write_all(text.as_bytes()).await.unwrap();
        }
        // Silent, but still connected.
        std::future::pending::<()>().await;
    })
}

#[tokio::test]
async fn an_event_connection_ends_after_45_silent_seconds() {
    let (server, request) = one_request().await;
    send_events(
        request,
        vec![
            (Duration::from_secs(40), ":\n\n"),
            // In two parts, and with another line of the format.
            (Duration::from_secs(40), "event: message\ndata: \"dev"),
            (Duration::from_secs(1), "ices\"\n\n"),
        ],
    );
    let mut events = connection(server).events().await.unwrap();
    pause();
    // Whoever looks after something else in between loses nothing, and does not
    // begin the time anew.
    let mut next = async || {
        for _ in 0..20 {
            if let Ok(event) = timeout(Duration::from_secs(7), events.next()).await {
                return event;
            }
        }
        panic!("nothing ends the wait");
    };
    assert_eq!(next().await, Ok(Event::Devices));

    let start = Instant::now();
    assert_eq!(
        next().await,
        Err(SyncError::Unreachable(Unreachable::TimedOut))
    );
    assert_eq!(start.elapsed().as_secs(), 45);
}

#[tokio::test]
async fn a_silent_server_is_given_up() {
    let timed_out = SyncError::Unreachable(Unreachable::TimedOut);
    for (path, seconds) in [("/devices", 30.0), ("/vault", 120.0), ("/events", 30.0)] {
        let (server, request) = one_request().await;
        let connection = connection(server);
        let answer = tokio::spawn(async move {
            match path {
                "/events" => connection.events().await.err(),
                path => connection
                    .send::<_, ()>(Method::GET, path, None::<&()>)
                    .await
                    .err(),
            }
        });
        // Keeps the connection open.
        let _request = request.await.unwrap();
        pause();
        let start = Instant::now();
        assert_eq!(answer.await.unwrap(), Some(timed_out), "{path}");
        assert_eq!(start.elapsed().as_secs_f64().round(), seconds, "{path}");
        resume();
    }
}

/// Runs a test again in another process with these variables, because they
/// count for a whole process. Only there, this is `true`.
fn again_with(test: &str, variables: &[(&str, &str)]) -> bool {
    if variables
        .iter()
        .all(|(name, value)| env::var(name).as_deref() == Ok(value))
    {
        return true;
    }
    let status = Command::new(env::current_exe().unwrap())
        .args(["--exact", test])
        .envs(variables.iter().copied())
        .status()
        .unwrap();
    assert!(status.success());
    false
}

#[tokio::test]
async fn a_server_on_this_device_is_reached_without_a_proxy() {
    if again_with(
        "a_server_on_this_device_is_reached_without_a_proxy",
        // The last two may except this device on the machine that runs the test.
        &[
            ("http_proxy", NOBODY),
            ("HTTP_PROXY", NOBODY),
            ("no_proxy", ""),
            ("NO_PROXY", ""),
        ],
    ) {
        let info = format!(r#"{{"service":"{SERVICE}","protocol":{PROTOCOL},"version":"1.0.0"}}"#);
        assert_eq!(probe(&answering("200 OK", &info).await).await, Ok(()));
    }
}

/// Elsewhere, the system has its root certificates in no file.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_system_without_root_certificates_is_an_error() {
    if again_with(
        "a_system_without_root_certificates_is_an_error",
        &[("SSL_CERT_FILE", "/missing"), ("SSL_CERT_DIR", "/missing")],
    ) {
        assert_eq!(
            probe(&nobody()).await,
            Err(SyncError::Unreachable(Unreachable::NoRootCertificates))
        );
    }
}

fn unlocking() -> SignInFor {
    SignInFor::Unlocking {
        id: DeviceId([1; 16]),
    }
}

/// The part of the browser's address with this name.
fn parameter(browser_url: &str, name: &str) -> String {
    let url = url::Url::parse(browser_url).unwrap();
    let (_, value) = url.query_pairs().find(|(key, _)| key == name).unwrap();
    value.into_owned()
}

/// What a program on this machine gets for a request to the local port.
async fn local(port: &str, request: &str) -> String {
    let mut stream = TcpStream::connect(format!("127.0.0.1:{port}"))
        .await
        .unwrap();
    // In two parts, as it can arrive.
    let (start, rest) = request.split_at(request.len() / 2);
    stream.write_all(start.as_bytes()).await.unwrap();
    sleep(Duration::from_millis(20)).await;
    stream.write_all(rest.as_bytes()).await.unwrap();
    let mut answer = String::new();
    timeout(Duration::from_secs(20), stream.read_to_string(&mut answer))
        .await
        .expect("an answer")
        .unwrap();
    answer
}

#[tokio::test]
async fn only_the_return_from_the_browser_ends_the_wait() {
    let sign_in = SignIn::start(nobody(), unlocking()).await.unwrap();
    let port = parameter(sign_in.browser_url(), "port");
    let state = parameter(sign_in.browser_url(), "state");
    let finished = tokio::spawn(sign_in.finish());

    // More than may be connected at once, and none of them ever says anything.
    let mut silent = Vec::new();
    for _ in 0..20 {
        silent.push(
            TcpStream::connect(format!("127.0.0.1:{port}"))
                .await
                .unwrap(),
        );
    }
    for request in [
        "GET /signed-in?state=wrong&error=wrong_clock HTTP/1.1\r\n\r\n".to_owned(),
        "GET /signed-in?error=wrong_clock HTTP/1.1\r\n\r\n".to_owned(),
        format!("GET /other?state={state}&error=wrong_clock HTTP/1.1\r\n\r\n"),
        format!("POST /signed-in?state={state}&error=wrong_clock HTTP/1.1\r\n\r\n"),
        "nonsense\r\n\r\n".to_owned(),
    ] {
        let answer = local(&port, &request).await;
        assert!(answer.starts_with("HTTP/1.1 404"), "{answer}");
    }
    assert!(!finished.is_finished());

    let returned = format!("GET /signed-in?state={state}&error=wrong_clock HTTP/1.1\r\n\r\n");
    let answer = local(&port, &returned).await;
    assert!(answer.contains("did not work"), "{answer}");
    let refused = finished.await.unwrap().unwrap_err();
    assert_eq!(refused, SyncError::Refused(ErrorCode::WrongClock));
}

/// The same as for every other request.
#[tokio::test]
async fn an_outage_that_the_browser_reports_is_no_refusal() {
    let sign_in = SignIn::start(nobody(), unlocking()).await.unwrap();
    let port = parameter(sign_in.browser_url(), "port");
    let state = parameter(sign_in.browser_url(), "state");
    let returned =
        format!("GET /signed-in?state={state}&error=database_unavailable HTTP/1.1\r\n\r\n");
    let (finished, _) = tokio::join!(sign_in.finish(), local(&port, &returned));
    assert_eq!(
        finished.unwrap_err(),
        SyncError::Unreachable(Unreachable::ServerProblem)
    );
}

#[tokio::test]
async fn signing_in_can_be_cancelled_at_the_sign_in_service() {
    let sign_in = SignIn::start(nobody(), unlocking()).await.unwrap();
    let port = parameter(sign_in.browser_url(), "port");
    let state = parameter(sign_in.browser_url(), "state");
    let returned = format!("GET /signed-in?state={state}&error=sign_in_failed HTTP/1.1\r\n\r\n");
    let (finished, _) = tokio::join!(sign_in.finish(), local(&port, &returned));
    assert_eq!(finished.unwrap_err(), SyncError::Cancelled);
}

#[tokio::test]
async fn the_local_port_closes_once_the_browser_is_back() {
    let (server, request) = one_request().await;
    let sign_in = SignIn::start(server, unlocking()).await.unwrap();
    let port = parameter(sign_in.browser_url(), "port");
    let state = parameter(sign_in.browser_url(), "state");
    let finished = tokio::spawn(sign_in.finish());
    let returned = format!("GET /signed-in?state={state}&code=example HTTP/1.1\r\n\r\n");
    local(&port, &returned).await;

    // The Sync Server has not answered yet.
    let _request = request.await.unwrap();
    assert!(!finished.is_finished());
    let connected = TcpStream::connect(format!("127.0.0.1:{port}")).await;
    assert!(connected.is_err());
}

#[tokio::test]
async fn dropping_a_sign_in_closes_the_local_port() {
    let sign_in = SignIn::start(nobody(), unlocking()).await.unwrap();
    let address = format!("127.0.0.1:{}", parameter(sign_in.browser_url(), "port"));
    let finished = tokio::spawn(sign_in.finish());
    let mut connected = TcpStream::connect(&address).await.unwrap();
    finished.abort();
    let _ = finished.await;
    assert!(TcpStream::connect(&address).await.is_err());
    assert!(!matches!(connected.read(&mut [0]).await, Ok(1..)));
}

#[tokio::test(start_paused = true)]
async fn a_sign_in_expires_after_ten_minutes() {
    let start = Instant::now();
    let sign_in = SignIn::start(nobody(), unlocking()).await.unwrap();
    assert_eq!(sign_in.finish().await.unwrap_err(), SyncError::Expired);
    assert_eq!(start.elapsed().as_secs(), 600);
}

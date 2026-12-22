use std::{net::SocketAddr, time::Duration};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};

/// Status code, content type and body of an HTTP response.
#[derive(Debug, PartialEq)]
pub struct Response {
    pub status: u16,
    pub content_type: String,
    pub body: String,
}

impl Response {
    pub fn json(status: u16, body: &str) -> Self {
        Self {
            status,
            content_type: "application/json".to_owned(),
            body: body.to_owned(),
        }
    }
}

pub fn database_unavailable() -> Response {
    Response::json(503, r#"{"status":"database_unavailable"}"#)
}

/// The URL of the development Postgres.
pub fn postgres_url() -> String {
    std::env::var("CRYTERM_TEST_DATABASE_URL")
        .expect("CRYTERM_TEST_DATABASE_URL is set by `just test-e2e`")
}

/// A port nothing listens on.
pub async fn closed_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    listener.local_addr().unwrap().port()
}

/// Sends `GET /health` over a connection of its own.
pub async fn get_health(address: SocketAddr) -> Response {
    let request = async {
        let mut stream = TcpStream::connect(address).await?;
        stream
            .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await?;
        let mut response = String::new();
        stream.read_to_string(&mut response).await?;
        std::io::Result::Ok(response)
    };
    let response = timeout(Duration::from_secs(10), request)
        .await
        .expect("a response within 10 s")
        .expect("an HTTP response");

    let (head, body) = response.split_once("\r\n\r\n").expect("a complete head");
    let mut lines = head.lines();
    let status = lines.next().expect("a status line");
    Response {
        status: status[9..12].parse().expect("a status code"),
        content_type: lines
            .filter_map(|line| line.split_once(": "))
            .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
            .map(|(_, value)| value.to_owned())
            .unwrap_or_default(),
        body: body.to_owned(),
    }
}

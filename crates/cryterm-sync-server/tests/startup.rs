//! Runs the real binary. The tests that need the Postgres from `compose.yaml`
//! are ignored; `just test-e2e` runs them.

mod support;

use std::{
    net::SocketAddr,
    path::Path,
    process::{Output, Stdio},
};

use cryterm_sync_testing::{config, postgres_url};
use support::{closed_port, database_unavailable, get_health};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    process::{Child, ChildStderr, Command},
};
#[cfg(unix)]
use {
    cryterm_sync_protocol::DeviceState,
    cryterm_sync_testing::TestServer,
    std::time::{Duration, Instant},
    tokio::{
        io::AsyncWriteExt,
        net::{TcpListener, TcpStream},
        time::timeout,
    },
};

/// Appears in no other value.
const CLIENT_SECRET: &str = "hunter2-client-secret";

/// The binary with none of the variables sqlx reads. Those for signing in are
/// valid; the others are left to the test.
fn sync_server() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_cryterm-sync-server"));
    for (name, _) in std::env::vars_os() {
        // sqlx reads a dozen of them.
        if name.to_string_lossy().starts_with("PG") {
            command.env_remove(name);
        }
    }
    command
        .env_remove("DATABASE_URL")
        .env_remove("CRYTERM_LISTEN_ADDR")
        .env_remove("RUST_LOG")
        .env("CRYTERM_PUBLIC_URL", "https://sync.example.org")
        .env("CRYTERM_OIDC_ISSUER", "https://login.example.org")
        .env("CRYTERM_OIDC_CLIENT_ID", "cryterm")
        .env("CRYTERM_OIDC_CLIENT_SECRET", CLIENT_SECRET)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    command
}

/// The running binary on a free port, with everything it logged so far.
struct Running {
    process: Child,
    address: SocketAddr,
    stderr: BufReader<ChildStderr>,
    log: String,
}

impl Running {
    async fn start(database_url: &str) -> Self {
        Self::start_command(sync_server().env("DATABASE_URL", database_url)).await
    }

    /// Asks for as much logging as `RUST_LOG` can give.
    async fn start_command(command: &mut Command) -> Self {
        let mut process = command
            .env("CRYTERM_LISTEN_ADDR", "127.0.0.1:0")
            .env(
                "RUST_LOG",
                "trace,sqlx_postgres::options::parse=trace,sqlx_postgres::options::pgpass=trace",
            )
            .stderr(Stdio::piped())
            .spawn()
            .expect("the binary runs");
        let mut stderr = BufReader::new(process.stderr.take().unwrap());
        let mut log = String::new();
        let address = loop {
            let start = log.len();
            let read = stderr.read_line(&mut log).await.unwrap();
            assert_ne!(read, 0, "ended before it was listening: {log}");
            if let Some((_, address)) = log[start..].split_once("listening on ") {
                break address.trim().parse().expect("an address");
            }
        };
        Self {
            process,
            address,
            stderr,
            log,
        }
    }

    #[cfg(unix)]
    async fn signal(&self, signal: &str) {
        let pid = self.process.id().unwrap().to_string();
        let kill = Command::new("kill").args([signal, &pid]).status().await;
        assert!(kill.unwrap().success());
    }

    /// Everything the binary logged, after killing it.
    async fn into_log(mut self) -> String {
        self.process.kill().await.unwrap();
        self.stderr.read_to_string(&mut self.log).await.unwrap();
        self.log
    }
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The reason of the first failed health check. The tables can fail to be
/// created for the same reason, which is logged as well.
fn failed_health_check(log: &str) -> &str {
    let (_, rest) = log
        .split_once("health check failed: ")
        .unwrap_or_else(|| panic!("no failed health check: {log}"));
    rest.lines().next().unwrap_or_default()
}

#[tokio::test]
async fn refuses_to_start_without_a_database_url() {
    let output = sync_server().output().await.expect("the binary runs");
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("DATABASE_URL"), "{output:?}");
}

#[tokio::test]
async fn names_an_invalid_variable_without_its_value() {
    let valid = "postgres://cryterm@127.0.0.1/cryterm";
    for (variable, database_url, listen_addr) in [
        ("DATABASE_URL", "", "127.0.0.1:0"),
        ("DATABASE_URL", "hunter2:5432/cryterm", "127.0.0.1:0"),
        (
            "DATABASE_URL",
            "mysql://cryterm:hunter2@127.0.0.1/",
            "127.0.0.1:0",
        ),
        (
            "DATABASE_URL",
            "postgres://cryterm:hunter2@[/",
            "127.0.0.1:0",
        ),
        (
            "DATABASE_URL",
            "postgres://127.0.0.1/cryterm?sslmode=hunter2",
            "127.0.0.1:0",
        ),
        ("CRYTERM_LISTEN_ADDR", valid, "hunter2"),
    ] {
        let output = sync_server()
            .env("DATABASE_URL", database_url)
            .env("CRYTERM_LISTEN_ADDR", listen_addr)
            .output()
            .await
            .expect("the binary runs");
        assert_eq!(
            output.status.code(),
            Some(1),
            "{database_url} {listen_addr}"
        );
        assert!(stderr(&output).contains(variable), "{output:?}");
        assert!(!stderr(&output).contains("hunter2"), "{output:?}");
    }
}

/// Starts the binary with a valid `DATABASE_URL`, but expects it to end.
async fn log_of_failed_start(command: &mut Command) -> String {
    let output = command
        .env("DATABASE_URL", "postgres://cryterm@127.0.0.1/cryterm")
        .env("CRYTERM_LISTEN_ADDR", "127.0.0.1:0")
        .output()
        .await
        .expect("the binary runs");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    stderr(&output)
}

#[tokio::test]
async fn names_a_missing_or_invalid_variable_for_signing_in() {
    let invalid_addresses = [
        "",
        "http://hunter2.example.org",
        "https://hunter2@sync.example.org",
        "hunter2 example org",
    ];
    for (variable, invalid_values) in [
        ("CRYTERM_PUBLIC_URL", invalid_addresses.as_slice()),
        ("CRYTERM_OIDC_ISSUER", &invalid_addresses),
        ("CRYTERM_OIDC_CLIENT_ID", &[""]),
        ("CRYTERM_OIDC_CLIENT_SECRET", &[""]),
    ] {
        let missing = log_of_failed_start(sync_server().env_remove(variable)).await;
        assert!(
            missing.contains(&format!("{variable} is not set")),
            "{missing}"
        );
        for value in invalid_values {
            let invalid = log_of_failed_start(sync_server().env(variable, value)).await;
            assert!(
                invalid.contains(&format!("{variable} is invalid")),
                "{invalid}"
            );
            assert!(!invalid.contains("hunter2"), "{invalid}");
        }
    }
}

#[test]
fn debug_output_hides_the_database_url_and_the_client_secret() {
    let database_url = "postgres://cryterm:hunter2@127.0.0.1/cryterm".to_owned();
    let mut config = config("127.0.0.1:8080".parse().unwrap(), database_url);
    config.oidc_client_secret = CLIENT_SECRET.to_owned();
    let debug = format!("{config:?}");
    assert!(debug.contains("127.0.0.1:8080"), "{debug}");
    assert!(!debug.contains("postgres://"), "{debug}");
    assert!(!debug.contains(CLIENT_SECRET), "{debug}");
}

#[tokio::test]
async fn starts_without_postgres_and_logs_no_credentials() {
    let port = closed_port().await;
    // The misspelled parameter would be logged by sqlx.
    let server = Running::start(&format!(
        "postgres://cryterm:hunter2@127.0.0.1:{port}/cryterm?pasword=hunter2"
    ))
    .await;
    assert_eq!(get_health(server.address).await, database_unavailable());

    let log = server.into_log().await;
    assert!(log.contains("health check failed"), "{log}");
    assert!(!log.contains("hunter2"), "{log}");
}

#[tokio::test]
async fn logs_nothing_from_a_malformed_password_file() {
    let file = Path::new(env!("CARGO_TARGET_TMPDIR")).join("malformed.pgpass");
    std::fs::write(&file, "hunter2\n*:*:*:hunter2\n").unwrap();
    // sqlx ignores a file that others can read.
    #[cfg(unix)]
    std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();

    let port = closed_port().await;
    let server = Running::start_command(
        sync_server()
            .env(
                "DATABASE_URL",
                format!("postgres://127.0.0.1:{port}/cryterm"),
            )
            .env("PGPASSFILE", &file),
    )
    .await;

    let log = server.into_log().await;
    assert!(!log.contains("hunter2"), "{log}");
}

// Windows takes about 2 s to report a refused connection.
#[cfg(unix)]
#[tokio::test]
async fn logs_whether_postgres_refuses_or_hangs() {
    let port = closed_port().await;
    let server = Running::start(&format!("postgres://127.0.0.1:{port}/cryterm")).await;
    assert_eq!(get_health(server.address).await, database_unavailable());
    let log = server.into_log().await;
    let reason = failed_health_check(&log);
    assert!(reason.contains("Connection refused"), "{log}");

    // Accepts connections and never answers.
    let hanging = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = hanging.local_addr().unwrap().port();
    let server = Running::start(&format!("postgres://127.0.0.1:{port}/cryterm")).await;
    assert_eq!(get_health(server.address).await, database_unavailable());
    let log = server.into_log().await;
    let reason = failed_health_check(&log);
    assert!(reason.contains("no answer from Postgres"), "{log}");
    assert!(!log.contains("Connection refused"), "{log}");
}

/// The URL of the development Postgres with other credentials.
fn postgres_url_with(credentials: &str) -> String {
    let url = postgres_url();
    let (_, address) = url.rsplit_once('@').expect("a URL with credentials");
    format!("postgres://{credentials}@{address}")
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn logs_no_character_of_a_password_that_cannot_be_used() {
    let server = Running::start(&postgres_url_with("cryterm:hunter%07")).await;
    assert_eq!(get_health(server.address).await, database_unavailable());

    let log = server.into_log().await;
    let reason = failed_health_check(&log);
    assert!(reason.contains("characters that cannot be used"), "{log}");
    assert!(!log.contains(r"\u{7}"), "{log}");
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn logs_a_rejected_login_without_the_credentials() {
    let database_url = postgres_url_with("wrong-user:wrong-password");
    let server = Running::start(&database_url).await;
    assert_eq!(get_health(server.address).await, database_unavailable());

    let log = server.into_log().await;
    // The code Postgres gives for a wrong user name or password.
    assert!(failed_health_check(&log).contains("28P01"), "{log}");
    assert!(!log.contains("wrong-user"), "{log}");
    assert!(!log.contains("wrong-password"), "{log}");
}

#[cfg(unix)]
#[tokio::test]
async fn completes_open_requests_when_told_to_stop() {
    for signal in ["-TERM", "-INT"] {
        // Accepts the connection and never answers, so the request stays open.
        let database = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = database.local_addr().unwrap().port();
        let mut server = Running::start(&format!("postgres://127.0.0.1:{port}/cryterm")).await;
        let request = tokio::spawn(get_health(server.address));
        // One connection is for the tables, the other for the request.
        let _connections = [
            database.accept().await.unwrap(),
            database.accept().await.unwrap(),
        ];

        server.signal(signal).await;

        assert_eq!(request.await.unwrap(), database_unavailable(), "{signal}");
        let exit = timeout(Duration::from_secs(10), server.process.wait())
            .await
            .expect("the process ends");
        assert_eq!(exit.unwrap().code(), Some(0), "{signal}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn stops_although_a_client_never_finishes_its_request() {
    let port = closed_port().await;
    let mut server = Running::start(&format!("postgres://127.0.0.1:{port}/cryterm")).await;
    let mut client = TcpStream::connect(server.address).await.unwrap();
    client.write_all(b"GET /health HTTP/1.1\r\n").await.unwrap();
    // Answered after the server has accepted the connection above.
    get_health(server.address).await;

    server.signal("-TERM").await;
    let exit = timeout(Duration::from_secs(10), server.process.wait())
        .await
        .expect("the process ends");
    assert_eq!(exit.unwrap().code(), Some(0));
}

#[cfg(unix)]
#[tokio::test]
#[ignore = "needs Docker"]
async fn stops_at_once_with_open_event_connections_and_logs_no_secret() {
    let database = TestServer::start().await;
    let device = database.user().await.device(DeviceState::Approved).await;
    let mut server = Running::start(&database.database_url()).await;
    let url = format!("http://{}/events", server.address);
    let mut connections = Vec::new();
    while connections.len() < 3 {
        let response = device.client().get(&url).send().await.unwrap();
        // Answers with 503 until it has looked at the tables.
        if response.status() == 200 {
            connections.push(response);
        }
    }

    let stopping = Instant::now();
    server.signal("-TERM").await;
    let exit = timeout(Duration::from_secs(10), server.process.wait())
        .await
        .expect("the process ends");
    let elapsed = stopping.elapsed();
    assert_eq!(exit.unwrap().code(), Some(0));
    assert!(elapsed < Duration::from_secs(1), "took {elapsed:?}");
    for mut connection in connections {
        assert_eq!(connection.chunk().await.unwrap(), None);
    }

    let log = server.into_log().await;
    assert!(log.contains("stopped"), "{log}");
    assert!(!log.contains("unfinished request"), "{log}");
    assert!(!log.contains(device.token.encode().as_str()), "{log}");
    assert!(!log.contains(CLIENT_SECRET), "{log}");
}

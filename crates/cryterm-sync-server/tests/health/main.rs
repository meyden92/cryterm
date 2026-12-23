//! Runs the router on a free port. The tests that need the Postgres from
//! `compose.yaml` are ignored; `just test-e2e` runs them.

#[path = "../support/mod.rs"]
mod support;

use std::{
    net::SocketAddr,
    time::{Duration, Instant},
};

use cryterm_sync_server::SyncServer;
use cryterm_sync_testing::{Relay, config, postgres_url};
use sqlx::{PgPool, postgres::PgConnectOptions};
use support::{Response, closed_port, database_unavailable, get_health};
use tokio::net::TcpListener;

fn ok() -> Response {
    Response::json(200, r#"{"status":"ok"}"#)
}

/// Sends `GET /health` and checks that the answer does not take much longer
/// than the 2 s the Sync Server gives Postgres.
async fn get_health_in_time(server: SocketAddr) -> Response {
    let started = Instant::now();
    let response = get_health(server).await;
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_millis(2500), "took {elapsed:?}");
    response
}

/// The development Postgres.
fn postgres() -> PgConnectOptions {
    postgres_url()
        .parse()
        .expect("CRYTERM_TEST_DATABASE_URL is a Postgres URL")
}

async fn serve(database: PgConnectOptions) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    // The pool gets its own options, so the URL is not used.
    let config = config(address, String::new());
    let server = SyncServer::new(PgPool::connect_lazy_with(database), config);
    let router = cryterm_sync_server::router(server);
    tokio::spawn(async move { axum::serve(listener, router).await });
    address
}

/// The development Postgres behind a relay on a free port.
async fn postgres_behind_relay() -> (PgConnectOptions, SocketAddr, Relay) {
    let postgres = postgres();
    let upstream = format!("{}:{}", postgres.get_host(), postgres.get_port())
        .parse()
        .expect("the development Postgres has an IP address");
    let relay = Relay::start("127.0.0.1:0".parse().unwrap(), upstream).await;
    (postgres.port(relay.address.port()), upstream, relay)
}

#[tokio::test]
async fn reports_an_unreachable_postgres() {
    let database = PgConnectOptions::new()
        .host("127.0.0.1")
        .port(closed_port().await);
    let server = serve(database).await;
    assert_eq!(get_health_in_time(server).await, database_unavailable());
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn recovers_when_postgres_returns() {
    let (database, upstream, relay) = postgres_behind_relay().await;
    let address = relay.address;
    let server = serve(database).await;
    assert_eq!(get_health(server).await, ok());

    relay.stop().await;
    assert_eq!(get_health_in_time(server).await, database_unavailable());

    let _relay = Relay::start(address, upstream).await;
    assert_eq!(get_health(server).await, ok());
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn recovers_from_a_postgres_that_stops_answering() {
    let (database, upstream, relay) = postgres_behind_relay().await;
    let address = relay.address;
    let server = serve(database).await;
    assert_eq!(get_health(server).await, ok());

    relay.freeze();
    // More requests than the pool has connections, so none may be used up.
    for _ in 0..2 {
        let requests: Vec<_> = (0..20)
            .map(|_| tokio::spawn(get_health_in_time(server)))
            .collect();
        for request in requests {
            assert_eq!(request.await.unwrap(), database_unavailable());
        }
    }

    relay.stop().await;
    let _relay = Relay::start(address, upstream).await;
    assert_eq!(get_health(server).await, ok());
}

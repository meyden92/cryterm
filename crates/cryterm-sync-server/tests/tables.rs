//! Needs the Postgres from `compose.yaml`; `just test-e2e` runs it.

use std::time::Duration;

use cryterm_sync_protocol::DeviceState;
use cryterm_sync_testing::TestServer;
use reqwest::StatusCode;
use sqlx::{Connection, PgConnection};
use tokio::time::timeout;

/// Status code and body of the answer to a request without a device.
async fn get(server: &TestServer, path: &str) -> (StatusCode, String) {
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let response = client
        .get(format!("{}{path}", server.url()))
        .send()
        .await
        .unwrap();
    (response.status(), response.text().await.unwrap())
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn creates_the_tables_once_postgres_answers_and_keeps_them() {
    let mut server = TestServer::start_without_postgres().await;
    let unavailable = (
        StatusCode::SERVICE_UNAVAILABLE,
        r#"{"error":"database_unavailable"}"#.to_owned(),
    );
    assert_eq!(get(&server, "/events").await, unavailable);
    assert_eq!(get(&server, "/info").await.0, StatusCode::OK);

    server.set_reachable(true).await;
    server.sync_server().ready().await;
    let device = server.user().await.device(DeviceState::Approved).await;
    let connect = async |server: &TestServer| {
        let url = format!("{}/events", server.url());
        device.client().get(url).send().await.unwrap().status()
    };
    assert_eq!(connect(&server).await, StatusCode::OK);

    server.restart().await;
    assert_eq!(connect(&server).await, StatusCode::OK);
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn creates_the_tables_after_an_attempt_that_failed() {
    let mut server = TestServer::start_without_postgres().await;
    let mut database = PgConnection::connect(&server.database_url()).await.unwrap();
    let in_the_way = "CREATE TABLE sign_ins ()";
    sqlx::query(in_the_way)
        .execute(&mut database)
        .await
        .unwrap();

    server.set_reachable(true).await;
    // Many at once, so that the server has several connections to Postgres.
    for _ in 0..3 {
        let checks = (0..20).map(|_| get(&server, "/health"));
        for (status, _) in futures_util::future::join_all(checks).await {
            assert_eq!(status, StatusCode::OK);
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    assert_eq!(
        get(&server, "/events").await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );

    let remove = "DROP TABLE sign_ins";
    sqlx::query(remove).execute(&mut database).await.unwrap();
    timeout(Duration::from_secs(10), server.sync_server().ready())
        .await
        .expect("the tables are created");
}

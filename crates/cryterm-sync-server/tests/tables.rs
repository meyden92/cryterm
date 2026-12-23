//! Needs the Postgres from `compose.yaml`; `just test-e2e` runs it.

use cryterm_sync_protocol::DeviceState;
use cryterm_sync_testing::TestServer;
use reqwest::StatusCode;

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

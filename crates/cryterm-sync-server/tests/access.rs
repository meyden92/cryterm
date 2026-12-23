//! Which requests get past the checks in front of the routes. The tests that
//! need the Postgres from `compose.yaml` are ignored; `just test-e2e` runs them.

use std::time::{Duration, Instant};

use axum::{Router, routing::get};
use cryterm_sync_protocol::{
    DeviceState, DeviceToken, ErrorBody, ErrorCode, Info, PROTOCOL, PROTOCOL_HEADER,
};
use cryterm_sync_server::{AnyDevice, Approved, NotRemoved, UserId, Waiting};
use cryterm_sync_testing::{TestCredentials, TestServer};
use reqwest::{StatusCode, header::AUTHORIZATION};
use sqlx::{Connection, PgConnection};
use tokio::net::TcpListener;

const ROUTES: [&str; 4] = ["waiting", "approved", "not-removed", "any"];

/// Serves a route for each kind of access that answers with who sent the
/// request, and returns its URL.
async fn serve_routes(server: &TestServer) -> String {
    fn who(user: UserId, device: impl ToString) -> String {
        format!("{} {}", user.0, device.to_string())
    }
    let router = Router::new()
        .route(
            "/waiting",
            get(async |access: Waiting| who(access.user, access.device)),
        )
        .route(
            "/approved",
            get(async |access: Approved| who(access.user, access.device)),
        )
        .route(
            "/not-removed",
            get(async |access: NotRemoved| {
                format!("{} {:?}", who(access.user, access.device), access.state)
            }),
        )
        .route(
            "/any",
            get(async |access: AnyDevice| {
                format!("{} {:?}", who(access.user, access.device), access.state)
            }),
        )
        .with_state(server.sync_server().clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await });
    url
}

async fn error(response: reqwest::Response) -> (StatusCode, ErrorCode) {
    let status = response.status();
    let ErrorBody { error, protocol } = response.json().await.unwrap();
    assert_eq!(protocol, None);
    (status, error)
}

/// The answer of a route: who it takes the sender for, or the error.
async fn ask(url: &str, device: &TestCredentials) -> Result<String, (StatusCode, ErrorCode)> {
    let response = device.client().get(url).send().await.unwrap();
    if response.status() == StatusCode::OK {
        Ok(response.text().await.unwrap())
    } else {
        Err(error(response).await)
    }
}

async fn seen_seconds_ago(server: &TestServer, device: &TestCredentials) -> f64 {
    let mut database = PgConnection::connect(&server.database_url()).await.unwrap();
    sqlx::query_scalar(
        "SELECT extract(epoch FROM now() - last_seen)::float8 FROM devices WHERE id = $1",
    )
    .bind(device.id.0)
    .fetch_one(&mut database)
    .await
    .unwrap()
}

async fn set_seen_seconds_ago(server: &TestServer, device: &TestCredentials, seconds: f64) {
    let mut database = PgConnection::connect(&server.database_url()).await.unwrap();
    sqlx::query("UPDATE devices SET last_seen = now() - $1 * interval '1 second' WHERE id = $2")
        .bind(seconds)
        .bind(device.id.0)
        .execute(&mut database)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn only_the_same_protocol_gets_past_the_check() {
    let server = TestServer::start().await;
    let device = server.user().await.device(DeviceState::Approved).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let bearer = format!("Bearer {}", device.token.encode().as_str());

    for protocol in [None, Some("0"), Some("2"), Some("one"), Some("")] {
        let get = |path| {
            let request = client
                .get(format!("{}/{path}", server.url()))
                .header(AUTHORIZATION, &bearer);
            match protocol {
                Some(protocol) => request.header(PROTOCOL_HEADER, protocol),
                None => request,
            }
        };
        let response = get("events").send().await.unwrap();
        assert_eq!(response.status(), StatusCode::CONFLICT, "{protocol:?}");
        assert_eq!(
            response.text().await.unwrap(),
            format!(r#"{{"error":"protocol_mismatch","protocol":{PROTOCOL}}}"#),
        );

        let info: Info = get("info").send().await.unwrap().json().await.unwrap();
        assert_eq!(info.service, "cryterm-sync-server");
        assert_eq!(info.protocol, PROTOCOL);
        assert_eq!(info.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(get("health").send().await.unwrap().status(), StatusCode::OK);
    }

    let response = device
        .client()
        .get(format!("{}/events", server.url()))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn only_the_allowed_states_get_past_each_kind_of_access() {
    use DeviceState::{Approved, Removed, Waiting};

    let server = TestServer::start().await;
    let url = serve_routes(&server).await;
    let user = server.user().await;
    // Of another user, so that a mix-up would show.
    server.user().await.device(Approved).await;

    let forbidden = |error| Err((StatusCode::FORBIDDEN, error));
    for (state, waiting, approved) in [
        (Waiting, Ok(()), forbidden(ErrorCode::NotApproved)),
        (Approved, forbidden(ErrorCode::AlreadyApproved), Ok(())),
        (
            Removed,
            forbidden(ErrorCode::Removed),
            forbidden(ErrorCode::Removed),
        ),
    ] {
        let device = user.device(state).await;
        let who = format!("{} {}", user.id.0, device.id);
        for (route, expected) in [("waiting", waiting), ("approved", approved)] {
            let answer = ask(&format!("{url}/{route}"), &device).await;
            assert_eq!(answer, expected.map(|()| who.clone()), "{state:?} {route}");
        }
        let with_state = format!("{who} {state:?}");
        let answer = ask(&format!("{url}/not-removed"), &device).await;
        let expected = match state {
            Waiting | Approved => Ok(with_state.clone()),
            Removed => Err((StatusCode::FORBIDDEN, ErrorCode::Removed)),
        };
        assert_eq!(answer, expected);
        let answer = ask(&format!("{url}/any"), &device).await;
        assert_eq!(answer, Ok(with_state));
    }
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn unknown_devices_and_blocked_users_get_nowhere() {
    let server = TestServer::start().await;
    let url = serve_routes(&server).await;
    let user = server.user().await;
    let devices = [
        user.device(DeviceState::Waiting).await,
        user.device(DeviceState::Approved).await,
        user.device(DeviceState::Removed).await,
    ];
    let unknown = TestCredentials {
        id: devices[1].id,
        token: DeviceToken::new([7; 32]),
    };
    let known_token = devices[1].token.encode();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    for route in ROUTES {
        let url = format!("{url}/{route}");
        let refused = (StatusCode::UNAUTHORIZED, ErrorCode::UnknownDevice);
        assert_eq!(ask(&url, &unknown).await, Err(refused), "{route}");
        let response = client.get(&url).send().await.unwrap();
        assert_eq!(error(response).await, refused, "{route}");
        for header in [
            "Bearer",
            "Bearer hunter2",
            &format!("Basic {}", known_token.as_str()),
            known_token.as_str(),
        ] {
            let request = client.get(&url).header(AUTHORIZATION, header);
            assert_eq!(error(request.send().await.unwrap()).await, refused);
        }
    }

    user.set_blocked(true).await;
    for (route, device) in ROUTES
        .iter()
        .flat_map(|route| devices.iter().map(move |device| (route, device)))
    {
        assert_eq!(
            ask(&format!("{url}/{route}"), device).await,
            Err((StatusCode::UNAUTHORIZED, ErrorCode::SignedOut)),
            "{route}"
        );
    }

    user.set_blocked(false).await;
    assert!(ask(&format!("{url}/approved"), &devices[1]).await.is_ok());
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn notes_at_most_once_a_minute_that_a_device_was_seen() {
    let server = TestServer::start().await;
    let url = serve_routes(&server).await;
    let user = server.user().await;
    let device = user.device(DeviceState::Approved).await;

    set_seen_seconds_ago(&server, &device, 50.0).await;
    ask(&format!("{url}/approved"), &device).await.unwrap();
    assert!(seen_seconds_ago(&server, &device).await >= 50.0);

    set_seen_seconds_ago(&server, &device, 70.0).await;
    ask(&format!("{url}/waiting"), &device).await.unwrap_err();
    assert!(seen_seconds_ago(&server, &device).await >= 70.0);
    ask(&format!("{url}/approved"), &device).await.unwrap();
    assert!(seen_seconds_ago(&server, &device).await < 50.0);
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn answers_in_time_when_postgres_is_gone() {
    let mut server = TestServer::start().await;
    let device = server.user().await.device(DeviceState::Approved).await;
    let url = format!("{}/events", server.url());

    server.set_reachable(false).await;
    let started = Instant::now();
    let answer = ask(&url, &device).await;
    let elapsed = started.elapsed();
    assert_eq!(
        answer,
        Err((
            StatusCode::SERVICE_UNAVAILABLE,
            ErrorCode::DatabaseUnavailable
        ))
    );
    assert!(elapsed < Duration::from_millis(2500), "took {elapsed:?}");

    server.set_reachable(true).await;
    let response = device.client().get(&url).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

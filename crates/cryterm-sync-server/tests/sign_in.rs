//! Signing in through the browser, and losing access again. All tests need the
//! Postgres from `compose.yaml`; `just test-e2e` runs them.

use std::{collections::HashMap, time::Duration};

use cryterm_sync_protocol::{
    DeviceId, ErrorBody, ErrorCode, MAX_BODY, MAX_STATE, PROTOCOL, PROTOCOL_HEADER, PublicKey,
    SignInComplete, SignInReturn, SignInStart, SignedIn, SigningIn, UnlockSecret, VaultId,
};
use cryterm_sync_testing::{
    Misbehavior, TestCredentials, TestProvider, TestServer, browse, wait_for_blocked_query,
};
use reqwest::{Client, Response, StatusCode, Url, header::LOCATION, redirect::Policy};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection};
use tokio::time::timeout;

type Answer = Result<SignedIn, (StatusCode, ErrorCode)>;

/// Where the app waits for the browser. Nothing answers there.
const PORT: u16 = 1;
const VERIFIER: &str = "the verifier of the app";
const APP_STATE: &str = "the state / of the app & more";

/// The address the app opens in the browser.
fn start_url(server: &TestServer, device: Option<DeviceId>) -> String {
    let start = SignInStart {
        challenge: Sha256::digest(VERIFIER).into(),
        port: PORT.try_into().unwrap(),
        state: APP_STATE.to_owned(),
        device,
    };
    format!("{}/sign-in?{}", server.url(), start.to_query())
}

/// What the browser brings the app from the address where it ended up.
fn returned(url: &str) -> Result<String, ErrorCode> {
    let url = Url::parse(url).unwrap();
    assert_eq!(
        &url[..url::Position::AfterPath],
        format!("http://127.0.0.1:{PORT}/signed-in")
    );
    let query: HashMap<_, _> = url.query_pairs().into_owned().collect();
    let SignInReturn { state, code, error } =
        serde_json::from_value(serde_json::to_value(query).unwrap()).unwrap();
    assert_eq!(state, APP_STATE);
    match (code, error) {
        (Some(code), None) => Ok(code),
        (None, Some(error)) => Err(error),
        other => panic!("neither a code nor an error, or both: {other:?}"),
    }
}

/// Signs in in the browser and returns the one-time code.
async fn sign_in(server: &TestServer, device: Option<DeviceId>) -> Result<String, ErrorCode> {
    returned(&browse(&start_url(server, device)).await)
}

fn client() -> Client {
    Client::builder().no_proxy().build().unwrap()
}

/// `POST /sign-in/complete`
async fn complete(server: &TestServer, code: &str, verifier: &str, device: SigningIn) -> Answer {
    let response = client()
        .post(format!("{}/sign-in/complete", server.url()))
        .header(PROTOCOL_HEADER, PROTOCOL)
        .json(&SignInComplete {
            code: code.to_owned(),
            verifier: verifier.to_owned(),
            device,
        })
        .send()
        .await
        .unwrap();
    let status = response.status();
    if status == StatusCode::OK {
        Ok(response.json().await.unwrap())
    } else {
        let ErrorBody { error, .. } = response.json().await.unwrap();
        Err((status, error))
    }
}

/// The unlock secret of the device with this ID.
fn unlock_secret(id: DeviceId) -> [u8; 32] {
    Sha256::digest(id.0).into()
}

fn new_device(id: DeviceId) -> SigningIn {
    SigningIn::New {
        id,
        public_key: PublicKey([1; 32]),
        unlock_secret: UnlockSecret::new(unlock_secret(id)),
    }
}

async fn register(server: &TestServer, id: DeviceId) -> Answer {
    let code = sign_in(server, None).await.unwrap();
    complete(server, &code, VERIFIER, new_device(id)).await
}

async fn unlock(server: &TestServer, id: DeviceId) -> Answer {
    let code = sign_in(server, Some(id)).await.unwrap();
    complete(server, &code, VERIFIER, SigningIn::Known { id }).await
}

#[track_caller]
fn assert_unlocks(answer: Answer, id: DeviceId) {
    let Ok(SignedIn::Unlock {
        unlock_secret: secret,
    }) = answer
    else {
        panic!("no unlock secret: {answer:?}");
    };
    assert_eq!(*secret.expose(), unlock_secret(id));
}

/// Signs in with a new device, which another one then approves.
async fn approved_device(server: &TestServer, id: DeviceId) -> TestCredentials {
    let Ok(SignedIn::Waiting { token, .. }) = register(server, id).await else {
        panic!("not registered");
    };
    execute(
        server,
        &format!(
            "UPDATE devices SET state = 'approved', vault_id = '\\x{}' WHERE id = '\\x{id}'",
            DeviceId([2; 16])
        ),
    )
    .await;
    TestCredentials { id, token }
}

/// Runs SQL in the database of the server.
async fn execute(server: &TestServer, sql: &str) {
    let mut database = PgConnection::connect(&server.database_url()).await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
        .execute(&mut database)
        .await
        .unwrap();
}

async fn count(server: &TestServer, table: &str) -> i64 {
    let mut database = PgConnection::connect(&server.database_url()).await.unwrap();
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
        .fetch_one(&mut database)
        .await
        .unwrap()
}

/// The answer to a request that only approved devices may send.
async fn access(
    server: &TestServer,
    device: &TestCredentials,
) -> Result<(), (StatusCode, ErrorCode)> {
    let url = format!("{}/events", server.url());
    let response = device.client().get(url).send().await.unwrap();
    let status = response.status();
    if status == StatusCode::OK {
        return Ok(());
    }
    let ErrorBody { error, .. } = response.json().await.unwrap();
    Err((status, error))
}

/// The answer to the browser, without following a redirect.
async fn open(url: &str) -> Response {
    let client = Client::builder()
        .redirect(Policy::none())
        .no_proxy()
        .build()
        .unwrap();
    client.get(url).send().await.unwrap()
}

/// Where the first redirect leads.
async fn first_redirect(url: &str) -> Url {
    let response = open(url).await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    Url::parse(response.headers()[LOCATION].to_str().unwrap()).unwrap()
}

async fn alice() -> (TestProvider, TestServer) {
    let provider = TestProvider::start().await;
    provider.sign_in_as("alice");
    let server = TestServer::start_with(&provider).await;
    (provider, server)
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn a_new_device_gets_its_token_and_waits() {
    let (_provider, server) = alice().await;
    let id = DeviceId([1; 16]);

    let Ok(SignedIn::Waiting { token, vault }) = register(&server, id).await else {
        panic!("not registered");
    };
    assert_eq!(vault, None);
    let device = TestCredentials { id, token };
    let not_approved = Err((StatusCode::FORBIDDEN, ErrorCode::NotApproved));
    assert_eq!(access(&server, &device).await, not_approved);

    let taken = register(&server, id).await.unwrap_err();
    assert_eq!(taken, (StatusCode::CONFLICT, ErrorCode::DeviceExists));
    assert_eq!(access(&server, &device).await, not_approved);

    // The next one learns that there is a Vault.
    let vault = VaultId([3; 16]);
    execute(
        &server,
        &format!(
            "INSERT INTO vaults (user_id, vault_id, created_by, created_state, state_id,
                 key_number, key_id, sealed, recovery_envelope, recovery_proof_hash)
             SELECT id, '\\x{0}', '\\x{0}', '\\x{0}', '\\x{0}', 1, '\\x{0}', '', '', '\\x{0}{0}'
             FROM users",
            DeviceId(vault.0)
        ),
    )
    .await;
    let second = register(&server, DeviceId([2; 16])).await;
    assert!(matches!(second, Ok(SignedIn::Waiting { vault: Some(found), .. }) if found == vault));
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn a_known_device_gets_only_its_unlock_secret() {
    let (provider, server) = alice().await;
    let id = DeviceId([1; 16]);
    let removed = DeviceId([2; 16]);
    let device = approved_device(&server, id).await;
    approved_device(&server, removed).await;
    execute(
        &server,
        &format!(
            "UPDATE devices SET state = 'removed', unlock_secret = NULL WHERE id = '\\x{removed}'"
        ),
    )
    .await;

    assert_unlocks(unlock(&server, id).await, id);
    assert_eq!(access(&server, &device).await, Ok(()));
    assert!(matches!(
        unlock(&server, removed).await,
        Ok(SignedIn::Removed)
    ));
    assert_eq!(
        unlock(&server, DeviceId([9; 16])).await.unwrap_err(),
        (StatusCode::UNAUTHORIZED, ErrorCode::UnknownDevice)
    );

    provider.sign_in_as("bob");
    assert_eq!(
        unlock(&server, id).await.unwrap_err(),
        (StatusCode::FORBIDDEN, ErrorCode::WrongUser)
    );
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn asks_for_consent_only_as_long_as_there_is_no_refresh_token() {
    let (_provider, server) = alice().await;
    let id = DeviceId([1; 16]);
    register(&server, id).await.unwrap();
    let prompt = async |device| {
        let url = first_redirect(&start_url(&server, device)).await;
        let query: HashMap<_, _> = url.query_pairs().into_owned().collect();
        (query["scope"].clone(), query["prompt"].clone())
    };
    let with_consent = (
        "openid offline_access".to_owned(),
        "login consent".to_owned(),
    );
    let without = ("openid".to_owned(), "login".to_owned());

    assert_eq!(prompt(None).await, with_consent);
    assert_eq!(prompt(Some(id)).await, without);
    execute(&server, "UPDATE users SET refresh_token = NULL").await;
    assert_eq!(prompt(Some(id)).await, with_consent);
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn turns_down_every_wrong_answer_of_the_sign_in_service() {
    use Misbehavior::*;

    let (provider, server) = alice().await;
    for (misbehavior, error) in [
        (OldSignIn, ErrorCode::SignInFailed),
        (NoAuthTime, ErrorCode::SignInFailed),
        (WrongSignature, ErrorCode::SignInFailed),
        (SymmetricSignature, ErrorCode::SignInFailed),
        (WrongNonce, ErrorCode::SignInFailed),
        (WrongIssuer, ErrorCode::SignInFailed),
        (WrongAudience, ErrorCode::SignInFailed),
        (WrongAuthorizedParty, ErrorCode::SignInFailed),
        (ClockAhead, ErrorCode::WrongClock),
        (ClockBehind, ErrorCode::WrongClock),
        (Expired, ErrorCode::WrongClock),
        (NoRefreshToken, ErrorCode::NoOfflineAccess),
        (NoOfflineScope, ErrorCode::NoOfflineAccess),
    ] {
        provider.misbehave(misbehavior);
        assert_eq!(sign_in(&server, None).await, Err(error), "{misbehavior:?}");
        assert_eq!(count(&server, "users").await, 0, "{misbehavior:?}");
        assert_eq!(count(&server, "sign_ins").await, 0, "{misbehavior:?}");
    }

    provider.misbehave(None);
    let id = DeviceId([1; 16]);
    register(&server, id).await.unwrap();
    // It was not asked for one, so none is missing.
    provider.misbehave(NoRefreshToken);
    assert_unlocks(unlock(&server, id).await, id);
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn a_one_time_code_is_worth_nothing_to_others_or_later() {
    let (_provider, server) = alice().await;
    let invalid = (StatusCode::BAD_REQUEST, ErrorCode::InvalidCode);
    let device = |number| new_device(DeviceId([number; 16]));

    let code = sign_in(&server, None).await.unwrap();
    let intercepted = complete(&server, &code, "another verifier", device(1)).await;
    assert_eq!(intercepted.unwrap_err(), invalid);
    complete(&server, &code, VERIFIER, device(2)).await.unwrap();
    let again = complete(&server, &code, VERIFIER, device(3)).await;
    assert_eq!(again.unwrap_err(), invalid);

    let code = sign_in(&server, None).await.unwrap();
    execute(
        &server,
        "UPDATE sign_ins SET code_issued_at = now() - interval '61 seconds'",
    )
    .await;
    let late = complete(&server, &code, VERIFIER, device(4)).await;
    assert_eq!(late.unwrap_err(), invalid);
    assert_eq!(count(&server, "devices").await, 1);
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn the_browser_cannot_return_twice_or_late() {
    let (_provider, server) = alice().await;
    let callback = async || {
        let provider = first_redirect(&start_url(&server, None)).await;
        first_redirect(provider.as_str()).await
    };
    // Without a redirect the browser stays where it is.
    let stays = async |url: Url| browse(url.as_str()).await == url.as_str();

    let url = callback().await;
    let answer = open(url.as_str()).await;
    // The code is in the address.
    assert_eq!(answer.headers()["cache-control"], "no-store");
    assert_eq!(answer.headers()["referrer-policy"], "no-referrer");
    returned(answer.headers()[LOCATION].to_str().unwrap()).unwrap();
    assert!(stays(url).await);

    let url = callback().await;
    execute(
        &server,
        "UPDATE sign_ins SET started_at = now() - interval '601 seconds'",
    )
    .await;
    assert!(stays(url).await);

    let unknown = format!(
        "{}/sign-in/callback?state=unknown&code=unknown",
        server.url()
    );
    assert!(stays(Url::parse(&unknown).unwrap()).await);
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn the_browser_returns_only_to_this_machine() {
    let (_provider, server) = alice().await;
    let url = start_url(&server, None);
    let port = format!("port={PORT}");
    assert!(url.contains(&port), "{url}");
    let state = "s".repeat(MAX_STATE + 1);
    for bad_url in [
        url.replace(&port, "port=0"),
        url.replace(&port, "port=65536"),
        url.replace(&port, "port=80%40example.org"),
        url.replace(&port, "port=example.org"),
        url.replace(&port, ""),
        url.replace("challenge=", "challenge=0"),
        url.replace("state=", &format!("state={state}")),
        url.replace("state=", "state=%00"),
    ] {
        let response = open(&bad_url).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{bad_url}");
        assert_eq!(response.headers().get(LOCATION), None, "{bad_url}");
    }
    assert_eq!(count(&server, "sign_ins").await, 0);
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn a_user_blocked_at_the_sign_in_service_loses_access_until_a_new_sign_in() {
    let (provider, server) = alice().await;
    let id = DeviceId([1; 16]);
    let laptop = approved_device(&server, id).await;
    let desktop = approved_device(&server, DeviceId([2; 16])).await;
    provider.sign_in_as("bob");
    let foreign = approved_device(&server, DeviceId([3; 16])).await;
    let url = format!("{}/events", server.url());
    let mut events = laptop.client().get(&url).send().await.unwrap();
    assert_eq!(events.status(), StatusCode::OK);

    // The refresh token works only once, so the second check needs the new one.
    server.sync_server().check_access().await;
    server.sync_server().check_access().await;
    assert_eq!(access(&server, &laptop).await, Ok(()));

    provider.block("alice");
    server.sync_server().check_access().await;
    let signed_out = Err((StatusCode::UNAUTHORIZED, ErrorCode::SignedOut));
    assert_eq!(access(&server, &laptop).await, signed_out);
    assert_eq!(access(&server, &desktop).await, signed_out);
    assert_eq!(access(&server, &foreign).await, Ok(()));
    let end = timeout(Duration::from_secs(5), events.chunk()).await;
    assert_eq!(end.expect("the connection ends").unwrap(), None);

    provider.sign_in_as("alice");
    assert_eq!(
        sign_in(&server, Some(id)).await,
        Err(ErrorCode::SignInFailed)
    );
    provider.unblock("alice");
    server.sync_server().check_access().await;
    assert_eq!(access(&server, &laptop).await, signed_out);

    assert_unlocks(unlock(&server, id).await, id);
    assert_eq!(access(&server, &laptop).await, Ok(()));
    server.sync_server().check_access().await;
    assert_eq!(access(&server, &desktop).await, Ok(()));
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn nobody_loses_access_while_the_sign_in_service_has_problems() {
    let (mut provider, mut server) = alice().await;
    let id = DeviceId([1; 16]);
    let device = approved_device(&server, id).await;

    provider.set_reachable(false).await;
    for _ in 0..3 {
        server.sync_server().check_access().await;
    }
    assert_eq!(access(&server, &device).await, Ok(()));
    let unavailable = Err(ErrorCode::SignInServiceUnavailable);
    // Even without the description of the Sign-in Service.
    server.restart().await;
    assert_eq!(sign_in(&server, Some(id)).await, unavailable);
    assert_eq!(access(&server, &device).await, Ok(()));

    provider.set_reachable(true).await;
    assert_unlocks(unlock(&server, id).await, id);
    // As with a wrong client secret, the Sign-in Service now turns down all
    // requests for tokens.
    provider.take_only_post_credentials();
    server.sync_server().check_access().await;
    assert_eq!(access(&server, &device).await, Ok(()));
    assert_eq!(sign_in(&server, Some(id)).await, unavailable);

    // The Sync Server learns of the other way to send them.
    server.restart().await;
    assert_unlocks(unlock(&server, id).await, id);
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn follows_the_sign_in_service_to_a_new_key() {
    let (provider, server) = alice().await;
    sign_in(&server, None).await.unwrap();
    provider.change_key();
    sign_in(&server, None).await.unwrap();

    provider.misbehave(Misbehavior::NoKeyId);
    sign_in(&server, None).await.unwrap();
    provider.change_key();
    sign_in(&server, None).await.unwrap();
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn a_new_refresh_token_survives_an_outage_of_postgres() {
    let (_provider, mut server) = alice().await;
    let device = approved_device(&server, DeviceId([1; 16])).await;
    let mut database = PgConnection::connect(&server.database_url()).await.unwrap();

    // Stops the check after the Sign-in Service has given out the token.
    let mut lock = database.begin().await.unwrap();
    sqlx::query("SELECT FROM users FOR UPDATE")
        .execute(&mut *lock)
        .await
        .unwrap();
    let sync_server = server.sync_server().clone();
    let check = tokio::spawn(async move { sync_server.check_access().await });
    let end_waiting = "SELECT pg_terminate_backend(pid) FROM pg_stat_activity
                       WHERE wait_event_type = 'Lock' AND datname = current_database()";
    while sqlx::query(end_waiting)
        .fetch_all(&mut *lock)
        .await
        .unwrap()
        .is_empty()
    {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    server.set_reachable(false).await;
    lock.rollback().await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    server.set_reachable(true).await;
    timeout(Duration::from_secs(10), check)
        .await
        .expect("the token is stored")
        .unwrap();

    // The old one is used up.
    server.sync_server().check_access().await;
    assert_eq!(access(&server, &device).await, Ok(()));
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn tells_the_app_that_the_tables_are_not_ready() {
    let server = TestServer::start_without_postgres().await;
    let error = sign_in(&server, None).await;
    assert_eq!(error, Err(ErrorCode::DatabaseUnavailable));
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn nobody_signs_in_before_an_update_of_the_tables_is_done() {
    let (_provider, mut server) = alice().await;
    let mut database = PgConnection::connect(&server.database_url()).await.unwrap();
    server.set_reachable(false).await;
    server.restart().await;
    // The update waits for this.
    let mut transaction = database.begin().await.unwrap();
    sqlx::raw_sql("LOCK TABLE _sqlx_migrations")
        .execute(&mut *transaction)
        .await
        .unwrap();
    server.set_reachable(true).await;
    wait_for_blocked_query(&mut transaction).await;
    let error = sign_in(&server, None).await;
    assert_eq!(error, Err(ErrorCode::DatabaseUnavailable));

    transaction.rollback().await.unwrap();
    server.sync_server().ready().await;
    sign_in(&server, None).await.unwrap();
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn a_slow_sign_in_service_can_be_used() {
    let (provider, server) = alice().await;
    provider.misbehave(Misbehavior::Slow);
    sign_in(&server, None).await.unwrap();
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn a_sign_in_counts_only_for_the_device_it_began_for() {
    let (_provider, server) = alice().await;
    let (id, other) = (DeviceId([1; 16]), DeviceId([2; 16]));
    register(&server, id).await.unwrap();
    register(&server, other).await.unwrap();

    for (began_for, device) in [
        (Some(id), new_device(DeviceId([3; 16]))),
        (Some(id), SigningIn::Known { id: other }),
        (None, SigningIn::Known { id }),
    ] {
        let code = sign_in(&server, began_for).await.unwrap();
        assert_eq!(
            complete(&server, &code, VERIFIER, device)
                .await
                .unwrap_err(),
            (StatusCode::BAD_REQUEST, ErrorCode::InvalidRequest)
        );
    }
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn limits_open_sign_ins_and_waiting_devices() {
    let (provider, server) = alice().await;
    for number in 0..20 {
        register(&server, DeviceId([number; 16])).await.unwrap();
    }
    let too_many = (StatusCode::FORBIDDEN, ErrorCode::TooManyDevices);
    let id = DeviceId([20; 16]);
    assert_eq!(register(&server, id).await.unwrap_err(), too_many);
    // Unlocking adds none, and others have their own limit.
    let known = DeviceId([0; 16]);
    assert_unlocks(unlock(&server, known).await, known);
    provider.sign_in_as("bob");
    register(&server, id).await.unwrap();

    execute(
        &server,
        "INSERT INTO sign_ins (id, port, app_state, challenge, nonce, pkce_verifier, offline_access)
         SELECT int4send(number), 1, '', '', '', '', false FROM generate_series(1, 1000) AS number",
    )
    .await;
    assert_eq!(sign_in(&server, None).await, Err(ErrorCode::TooManySignIns));
    execute(
        &server,
        "UPDATE sign_ins SET started_at = now() - interval '601 seconds'",
    )
    .await;
    sign_in(&server, None).await.unwrap();
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn deletes_expired_sign_ins_and_devices_nobody_approved() {
    let (_provider, mut server) = alice().await;
    let (old, new) = (DeviceId([1; 16]), DeviceId([2; 16]));
    let approved = approved_device(&server, DeviceId([3; 16])).await;
    // It was approved once, so it is not forgotten.
    let waiting_again = approved_device(&server, DeviceId([4; 16])).await;
    register(&server, old).await.unwrap();
    execute(
        &server,
        &format!(
            "UPDATE devices SET signed_in_at = now() - interval '31 days';
             UPDATE devices SET state = 'waiting' WHERE id = '\\x{}'",
            waiting_again.id
        ),
    )
    .await;
    register(&server, new).await.unwrap();
    sign_in(&server, None).await.unwrap();
    execute(
        &server,
        "UPDATE sign_ins SET started_at = now() - interval '12 minutes'",
    )
    .await;
    let code = sign_in(&server, None).await.unwrap();

    server.restart().await;
    timeout(Duration::from_secs(10), async {
        while count(&server, "devices").await == 4 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the old device is deleted");

    let gone = (StatusCode::UNAUTHORIZED, ErrorCode::UnknownDevice);
    assert_eq!(unlock(&server, old).await.unwrap_err(), gone);
    for id in [new, approved.id, waiting_again.id] {
        assert_unlocks(unlock(&server, id).await, id);
    }
    assert_eq!(count(&server, "sign_ins").await, 1);
    complete(&server, &code, VERIFIER, new_device(DeviceId([5; 16])))
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "needs Docker"]
async fn names_what_is_wrong_with_a_body() {
    let server = TestServer::start().await;
    let post = async |body: String| {
        let request = client()
            .post(format!("{}/sign-in/complete", server.url()))
            .header(PROTOCOL_HEADER, PROTOCOL)
            .header("content-type", "application/json")
            .body(body);
        let response = request.send().await.unwrap();
        let status = response.status();
        (status, response.json::<ErrorBody>().await.unwrap().error)
    };
    let invalid = (StatusCode::BAD_REQUEST, ErrorCode::InvalidRequest);
    assert_eq!(post("{".to_owned()).await, invalid);
    assert_eq!(post("{}".to_owned()).await, invalid);
    let too_large = format!("\"{}\"", "a".repeat(MAX_BODY));
    assert_eq!(
        post(too_large).await,
        (StatusCode::PAYLOAD_TOO_LARGE, ErrorCode::TooLarge)
    );
}

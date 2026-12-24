//! The Sync Server: the self-hosted service that carries the Vault between
//! devices and only ever sees it encrypted. Users sign in with their
//! devices, which exchange the Vault and approve each other.

mod access;
mod approvals;
mod body;
mod config;
mod devices;
mod events;
mod health;
mod info;
mod refusal;
mod sign_in;
mod sign_in_service;
mod tables;
mod upkeep;
mod vault;

use std::{io, sync::Arc, time::Duration};

use axum::{
    Router,
    extract::{DefaultBodyLimit, Request, State},
    middleware::{self, Next},
    response::Response,
    routing::{delete, get, post},
};
use cryterm_sync_protocol::{ErrorCode, MAX_BODY, MAX_VAULT_BODY, PROTOCOL, PROTOCOL_HEADER};
use sqlx::PgPool;
use tokio::{
    net::TcpListener,
    sync::{oneshot, watch},
    task::JoinSet,
    time::sleep,
};

use sign_in_service::SignInService;

pub use access::{AnyDevice, Approved, NotRemoved, UserId, Waiting};
pub use config::{Config, ConfigError};
pub use events::Events;
pub use refusal::Refusal;

/// How long open requests and the upkeep may take once the Sync Server has to
/// stop. Docker kills the process after 10 s.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// What all requests share. A clone is the same Sync Server.
#[derive(Clone)]
pub struct SyncServer(Arc<Inner>);

struct Inner {
    pool: PgPool,
    sign_in_service: SignInService,
    events: Events,
    /// Whether the tables exist.
    ready: watch::Sender<bool>,
}

impl SyncServer {
    #[expect(
        deprecated,
        reason = "ring lacks post-quantum algorithms, but the alternative is not allowed in the tree"
    )]
    pub fn new(pool: PgPool, config: Config) -> Self {
        // For the connection to the Sign-in Service. Fails if it is installed
        // already.
        let _ = rustls::crypto::ring::default_provider().install_default();
        Self(Arc::new(Inner {
            pool,
            sign_in_service: SignInService::new(&config),
            events: Events::new(),
            ready: watch::Sender::new(false),
        }))
    }

    pub fn events(&self) -> &Events {
        &self.0.events
    }

    /// Waits until the tables exist, which [`serve`] sees to.
    pub async fn ready(&self) {
        // Cannot fail, because `self` holds the sender.
        let _ = self.0.ready.subscribe().wait_for(|ready| *ready).await;
    }

    fn is_ready(&self) -> bool {
        *self.0.ready.borrow()
    }

    fn set_ready(&self) {
        self.0.ready.send_replace(true);
    }

    fn pool(&self) -> &PgPool {
        &self.0.pool
    }

    fn sign_in_service(&self) -> &SignInService {
        &self.0.sign_in_service
    }
}

/// The HTTP interface of the Sync Server. Until the tables exist, only
/// `/health` and `/info` answer with more than an error.
pub fn router(server: SyncServer) -> Router {
    let with_a_vault = Router::new()
        .route(
            "/vault",
            get(vault::fetch)
                .post(vault::create)
                .put(vault::push)
                .delete(vault::delete),
        )
        .route("/vault/key", post(vault::change_key))
        .layer(DefaultBodyLimit::max(MAX_VAULT_BODY));
    let for_the_app = Router::new()
        .route("/approvals", post(approvals::begin))
        .route(
            "/approvals/{device}",
            get(approvals::receive).delete(approvals::end),
        )
        .route("/approvals/{device}/approve", post(approvals::approve))
        .route("/approvals/{device}/messages", post(approvals::send))
        .route("/device", get(devices::own).delete(devices::sign_off))
        .route("/devices", get(devices::list))
        .route("/devices/{device}", delete(devices::remove_other))
        .route("/events", get(events::events))
        .route("/recovery", post(vault::recover))
        .route("/sign-in/complete", post(sign_in::complete))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .merge(with_a_vault)
        .layer(middleware::from_fn(finish_changes))
        .layer(middleware::from_fn(require_protocol))
        .layer(middleware::from_fn_with_state(
            server.clone(),
            require_tables,
        ));
    Router::new()
        .route("/health", get(health::health))
        .route("/info", get(info::info))
        // For the browser. They look for the tables themselves, because they
        // send it to the app with the error.
        .route("/sign-in", get(sign_in::begin))
        .route("/sign-in/callback", get(sign_in::callback))
        .merge(for_the_app)
        .with_state(server)
}

/// Answers requests and does the upkeep until `stop` resolves.
pub async fn serve(
    listener: TcpListener,
    server: SyncServer,
    stop: impl Future<Output = ()> + Send + 'static,
) -> io::Result<()> {
    // Ends with this function, even if that is dropped.
    let mut tasks = JoinSet::new();
    tasks.spawn(upkeep::run(server.clone()));

    let (stopping, stopped) = oneshot::channel();
    let stopping_server = server.clone();
    let http = axum::serve(listener, router(server.clone())).with_graceful_shutdown(async move {
        stop.await;
        // They would stay open for as long as the devices like.
        stopping_server.events().close();
        // Fails when nobody waits any more.
        let _ = stopping.send(());
    });
    let finished = async {
        http.await?;
        tasks.join_next().await;
        io::Result::Ok(())
    };
    let time_is_up = async {
        // An error means that the server has ended on its own.
        let _ = stopped.await;
        sleep(STOP_TIMEOUT).await;
    };
    tokio::select! {
        result = finished => result?,
        () = time_is_up => tracing::warn!("closed connections with an unfinished request"),
    }
    Ok(())
}

/// Goes on with a change whose device has closed the connection. Otherwise it
/// could be committed without its event, and the other devices would not fetch
/// it.
async fn finish_changes(request: Request, next: Next) -> Response {
    if request.method().is_safe() {
        return next.run(request).await;
    }
    tokio::spawn(next.run(request))
        .await
        .expect("no request panics")
}

async fn require_tables(
    State(server): State<SyncServer>,
    request: Request,
    next: Next,
) -> Result<Response, Refusal> {
    if !server.is_ready() {
        return Err(Refusal(ErrorCode::DatabaseUnavailable));
    }
    Ok(next.run(request).await)
}

async fn require_protocol(request: Request, next: Next) -> Result<Response, Refusal> {
    let protocol = request.headers().get(PROTOCOL_HEADER);
    if protocol.is_none_or(|protocol| protocol.as_bytes() != PROTOCOL.to_string().as_bytes()) {
        return Err(Refusal(ErrorCode::ProtocolMismatch));
    }
    Ok(next.run(request).await)
}

fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("the operating system has randomness");
    bytes
}

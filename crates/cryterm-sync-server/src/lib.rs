//! The Sync Server: the self-hosted service that carries the Vault between
//! devices and only ever sees it encrypted. So far it knows users and devices
//! and passes events on.

mod access;
mod config;
mod events;
mod health;
mod info;
mod refusal;
mod tables;

use std::{future::pending, io, sync::Arc, time::Duration};

use axum::{
    Router,
    extract::{DefaultBodyLimit, Request, State},
    middleware::{self, Next},
    response::Response,
    routing::get,
};
use cryterm_sync_protocol::{ErrorCode, MAX_BODY, PROTOCOL, PROTOCOL_HEADER};
use sqlx::PgPool;
use tokio::{
    net::TcpListener,
    sync::{oneshot, watch},
    time::sleep,
};

pub use access::{AnyDevice, Approved, UserId, Waiting};
pub use config::{Config, ConfigError};
pub use events::Events;
pub use refusal::Refusal;

/// How long open requests may take once the Sync Server has to stop. Its own
/// answers take 4 s at most, and Docker kills the process after 10 s.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// What all requests share. A clone is the same Sync Server.
#[derive(Clone)]
pub struct SyncServer(Arc<Inner>);

struct Inner {
    pool: PgPool,
    #[expect(dead_code, reason = "signing in needs it")]
    config: Config,
    events: Events,
    /// Whether the tables exist.
    ready: watch::Sender<bool>,
}

impl SyncServer {
    pub fn new(pool: PgPool, config: Config) -> Self {
        Self(Arc::new(Inner {
            pool,
            config,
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

    fn pool(&self) -> &PgPool {
        &self.0.pool
    }
}

/// The HTTP interface of the Sync Server. Until the tables exist, only
/// `/health` and `/info` answer with more than an error.
pub fn router(server: SyncServer) -> Router {
    let for_the_app = Router::new()
        .route("/events", get(events::events))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(middleware::from_fn(require_protocol));
    let with_tables = for_the_app.layer(middleware::from_fn_with_state(
        server.clone(),
        require_tables,
    ));
    Router::new()
        .route("/health", get(health::health))
        .route("/info", get(info::info))
        .merge(with_tables)
        .with_state(server)
}

/// Answers requests until `stop` resolves, and creates the tables as soon as
/// Postgres answers.
pub async fn serve(
    listener: TcpListener,
    server: SyncServer,
    stop: impl Future<Output = ()> + Send + 'static,
) -> io::Result<()> {
    let tables = async {
        tables::prepare(server.pool()).await;
        server.0.ready.send_replace(true);
        pending::<()>().await;
    };

    let (stopping, stopped) = oneshot::channel();
    let stopping_server = server.clone();
    let http = axum::serve(listener, router(server.clone())).with_graceful_shutdown(async move {
        stop.await;
        // They would stay open for as long as the devices like.
        stopping_server.events().close();
        // Fails when nobody waits any more.
        let _ = stopping.send(());
    });
    let time_is_up = async {
        // An error means that the server has ended on its own.
        let _ = stopped.await;
        sleep(STOP_TIMEOUT).await;
    };
    tokio::select! {
        result = http.into_future() => result?,
        () = time_is_up => tracing::warn!("closed connections with an unfinished request"),
        () = tables => {}
    }
    Ok(())
}

async fn require_tables(
    State(server): State<SyncServer>,
    request: Request,
    next: Next,
) -> Result<Response, Refusal> {
    if !*server.0.ready.borrow() {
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

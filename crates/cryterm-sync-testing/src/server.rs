use std::net::SocketAddr;

use cryterm_sync_protocol::ServerAddress;
use cryterm_sync_server::{Config, SyncServer, serve};
use sqlx::PgPool;
use tokio::{net::TcpListener, sync::oneshot, task::JoinHandle};

use crate::{CLIENT_ID, CLIENT_SECRET, ISSUER, Relay, TestProvider, TestUser, database::Database};

const ANY_FREE_PORT: &str = "127.0.0.1:0";

/// A complete configuration with development values.
pub fn config(listen_addr: SocketAddr, database_url: String) -> Config {
    Config {
        database_url,
        listen_addr,
        public_url: ServerAddress::parse(&format!("http://{listen_addr}")).unwrap(),
        oidc_issuer: ServerAddress::parse(ISSUER).unwrap(),
        oidc_client_id: CLIENT_ID.to_owned(),
        oidc_client_secret: CLIENT_SECRET.to_owned(),
    }
}

/// A Sync Server on a free port, with a database of its own that is deleted
/// afterwards.
pub struct TestServer {
    running: Option<Running>,
    /// In front of the server, for all its clients.
    entrance: Relay,
    issuer: ServerAddress,
    /// In front of Postgres.
    relay: Relay,
    postgres_address: SocketAddr,
    // Dropped last, after everything that uses it.
    database: Database,
}

/// What was in the database of a [`TestServer`], as in a backup.
pub struct Snapshot {
    schema: String,
}

struct Running {
    server: SyncServer,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl TestServer {
    /// Nobody can sign in, but users and devices can be created.
    pub async fn start() -> Self {
        Self::start_ready(ISSUER).await
    }

    /// Users sign in at the provider.
    pub async fn start_with(provider: &TestProvider) -> Self {
        Self::start_ready(&provider.url()).await
    }

    async fn start_ready(issuer: &str) -> Self {
        let server = Self::start_unready(issuer).await;
        server.set_reachable(true);
        server.sync_server().ready().await;
        server
    }

    /// Postgres stays unreachable until [`set_reachable`](Self::set_reachable).
    pub async fn start_without_postgres() -> Self {
        Self::start_unready(ISSUER).await
    }

    async fn start_unready(issuer: &str) -> Self {
        let issuer = ServerAddress::parse(issuer).unwrap();
        let database = Database::create().await;
        let options = database.options();
        let postgres_address = format!("{}:{}", options.get_host(), options.get_port())
            .parse()
            .expect("the development Postgres has an IP address");
        let relay = Relay::start(ANY_FREE_PORT.parse().unwrap(), postgres_address).await;
        relay.set_upstream(None);

        let listener = TcpListener::bind(ANY_FREE_PORT).await.unwrap();
        let address = listener.local_addr().unwrap();
        let entrance = Relay::start(ANY_FREE_PORT.parse().unwrap(), address).await;
        let config = Config {
            oidc_issuer: issuer.clone(),
            ..config(entrance.address, database.url())
        };
        Self {
            running: Some(Running::start(listener, &database, relay.address, config)),
            issuer,
            entrance,
            relay,
            postgres_address,
            database,
        }
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.address())
    }

    /// The database, past the relay.
    pub fn database_url(&self) -> String {
        self.database.url()
    }

    pub(crate) fn address(&self) -> SocketAddr {
        self.entrance.address
    }

    /// Closes all connections of its clients, but accepts new ones.
    pub fn cut_connections(&self) {
        self.entrance.cut_connections();
    }

    /// Does what the next `POST` or `PUT` asks for, but closes the connection instead
    /// of answering.
    pub fn swallow_next_answer(&self) {
        self.entrance.swallow_next_answer();
    }

    /// The database, past the relay as well.
    pub(crate) fn database(&self) -> PgPool {
        self.database.pool.clone()
    }

    pub fn sync_server(&self) -> &SyncServer {
        &self.running.as_ref().expect("the server is running").server
    }

    /// Creates a user without devices.
    pub async fn user(&self) -> TestUser {
        TestUser::create(self.database.pool.clone()).await
    }

    /// Whether the Sync Server reaches Postgres. Otherwise its connections are
    /// closed, new ones at once.
    pub fn set_reachable(&self, reachable: bool) {
        self.relay
            .set_upstream(reachable.then_some(self.postgres_address));
        self.relay.thaw();
        self.relay.cut_connections();
    }

    /// The Sync Server reaches Postgres, but gets no answers until
    /// [`set_reachable`](Self::set_reachable).
    pub fn stop_answers_of_postgres(&self) {
        self.relay.freeze();
    }

    /// Stops the Sync Server like a signal does and starts it again. For its
    /// clients the address stays the same. Waits until it is ready if Postgres is reachable.
    pub async fn restart(&mut self) {
        self.stop().await;
        self.start_again().await;
    }

    /// Every Vault is another state that differs in this byte. Doing it twice gives the
    /// former contents back.
    pub async fn flip_byte_of_vaults(&self, position: i32) {
        sqlx::query(
            "UPDATE vaults SET sealed = set_byte(sealed, $1, get_byte(sealed, $1) # 255),
                               state_id = decode(md5(random()::text), 'hex')",
        )
        .bind(position)
        .execute(&self.database.pool)
        .await
        .expect("the tables exist");
    }

    /// Every user has deleted their Vault, and all their devices wait.
    pub async fn delete_vaults(&self) {
        for statement in [
            "UPDATE devices SET state = 'waiting', vault_id = NULL",
            "DELETE FROM vaults",
        ] {
            let done = sqlx::query(statement).execute(&self.database.pool).await;
            done.expect("the tables exist");
        }
        self.cut_connections();
    }

    /// Device Approvals only last 10 minutes.
    pub async fn let_approvals_expire(&self) {
        sqlx::query("UPDATE approvals SET started_at = now() - interval '601 seconds'")
            .execute(&self.database.pool)
            .await
            .expect("the tables exist");
    }

    /// Only for 10 minutes after signing in, a device without access can delete the Vault.
    pub async fn let_sign_ins_age(&self) {
        sqlx::query("UPDATE devices SET signed_in_at = now() - interval '601 seconds'")
            .execute(&self.database.pool)
            .await
            .expect("the tables exist");
    }

    pub async fn snapshot(&self) -> Snapshot {
        Snapshot {
            schema: self.database.copy_tables().await,
        }
    }

    /// Restores a backup, for which the Sync Server stops.
    pub async fn roll_back_to(&mut self, snapshot: &Snapshot) {
        self.stop().await;
        self.database.restore_tables(&snapshot.schema).await;
        self.start_again().await;
    }

    async fn stop(&mut self) {
        // Before the server gives up its port. Open requests still get their answers.
        self.entrance.set_upstream(None);
        let running = self.running.take().expect("the server is running");
        let _ = running.stop.send(());
        running.task.await.expect("the server stops");
    }

    async fn start_again(&mut self) {
        let listener = TcpListener::bind(ANY_FREE_PORT).await.unwrap();
        let address = listener.local_addr().unwrap();
        self.entrance.set_upstream(Some(address));
        let config = Config {
            oidc_issuer: self.issuer.clone(),
            ..config(self.address(), self.database.url())
        };
        self.running = Some(Running::start(
            listener,
            &self.database,
            self.relay.address,
            config,
        ));
        if self.relay.has_upstream() {
            self.sync_server().ready().await;
        }
    }
}

impl Running {
    fn start(
        listener: TcpListener,
        database: &Database,
        relay: SocketAddr,
        config: Config,
    ) -> Self {
        let pool = PgPool::connect_lazy_with(database.options().port(relay.port()));
        let server = SyncServer::new(pool, config);
        let (stop, stopping) = oneshot::channel();
        let serving = serve(listener, server.clone(), async {
            // Dropping the server without a restart stops it as well.
            let _ = stopping.await;
        });
        let task = tokio::spawn(async { serving.await.expect("the server runs") });
        Self { server, stop, task }
    }
}

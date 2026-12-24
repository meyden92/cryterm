use std::{
    net::SocketAddr,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use cryterm_sync::{
    ApprovalRequest, Connection, Method, SignIn, SignInFor, Stopped, SyncError, SyncStatus,
    SyncedVault, synchronize,
};
use cryterm_sync_protocol::{
    DeviceId, DeviceInfo, ErrorCode, RemovalNotice, ServerAddress, SignedIn, StoredVault,
    UnlockSecret, VaultId,
};
use cryterm_vault::{
    Contents, DeviceKeys, Host, HostId, HostLogin, JoinSync, JoinedKey, Login, RecoveryCode, Vault,
    VaultError, VaultKey,
};
use sqlx::PgPool;
use tempfile::TempDir;
use tokio::{
    sync::{mpsc, watch},
    task::{JoinSet, spawn_blocking},
    time::{sleep, timeout},
};

use crate::{Relay, TestServer, browse};

const PATIENCE: Duration = Duration::from_secs(20);

pub fn host(name: &str) -> Host {
    Host {
        id: HostId::random(),
        name: name.to_owned(),
        address: format!("{name}.example"),
        port: 22,
        login: HostLogin::Own(Login {
            user: "bosun".to_owned(),
            key: None,
            password: None,
        }),
        forwarded_keys: Vec::new(),
        group: None,
        tags: Vec::new(),
        notes: String::new(),
        jump_host: None,
        last_used: None,
        deleted_at: None,
    }
}

/// A device of the user who signs in at the
/// [`TestProvider`](crate::TestProvider) of the server, with an open Vault in
/// a folder of its own.
pub struct TestDevice {
    vault: SharedVault,
    dir: TempDir,
    id: DeviceId,
    unlock_secret: UnlockSecret,
    changed: watch::Sender<()>,
    pub status: watch::Receiver<SyncStatus>,
    /// New devices that wait for their Device Approval.
    pub(crate) requests: mpsc::Receiver<ApprovalRequest>,
    devices: watch::Receiver<Vec<DeviceInfo>>,
    /// Empty while it is stopped.
    synchronizing: JoinSet<Stopped>,
    network: Network,
}

/// A device of the user that has signed in for the first time.
pub struct NewTestDevice {
    pub join: JoinSync,
    network: Network,
}

/// How a device reaches the Sync Server.
struct Network {
    server: SocketAddr,
    database: PgPool,
    /// In front of the server, unless the device is offline.
    relay: Option<Relay>,
    relay_address: SocketAddr,
}

/// `None` while the Vault is locked.
#[derive(Clone)]
struct SharedVault(Arc<Mutex<Option<Vault>>>);

impl SyncedVault for SharedVault {
    async fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Vault) -> Result<T, VaultError> + Send + 'static,
    ) -> Result<T, VaultError> {
        let vault = self.0.clone();
        let job = move || job(vault.lock().unwrap().as_mut().ok_or(VaultError::Missing)?);
        spawn_blocking(job).await.expect("the job does not panic")
    }
}

impl TestDevice {
    /// Has turned the sync on, and the Vault is on the server.
    pub async fn first(server: &TestServer) -> Self {
        let mut device = Self::before_first_contact(server).await;
        device.start();
        device.wait_until_up_to_date().await;
        device
    }

    /// Has turned the sync on, but the server knows nothing of its Vault yet.
    pub async fn before_first_contact(server: &TestServer) -> Self {
        let new = NewTestDevice::sign_in(server).await;
        new.has_own_vault(&RecoveryCode::random())
    }

    /// Has the Vault of the other one, as if it had been approved.
    pub async fn another(first: &Self) -> Self {
        let network = Network::new(first.network.server, first.network.database.clone()).await;
        let new = NewTestDevice {
            join: network.sign_in().await,
            network,
        };
        let joined = first.with_vault(|vault| JoinedKey {
            vault_id: vault.id(),
            generation: vault.generation().expect("the vault is synced"),
            key: VaultKey::from_bytes(vault.key().as_bytes()),
        });
        new.is_approved(joined.vault_id).await;
        new.has_joined(joined).await
    }

    fn open(
        network: Network,
        join: JoinSync,
        create: impl FnOnce(&Path, JoinSync) -> Result<Vault, VaultError>,
    ) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let id = join.keys.id;
        let unlock_secret = join.keys.unlock_secret.clone();
        let vault = create(dir.path(), join).unwrap();
        Self {
            vault: SharedVault(Arc::new(Mutex::new(Some(vault)))),
            dir,
            id,
            unlock_secret,
            changed: watch::Sender::new(()),
            status: watch::channel(SyncStatus::Syncing).1,
            requests: mpsc::channel(1).1,
            devices: watch::channel(Vec::new()).1,
            synchronizing: JoinSet::new(),
            network,
        }
    }

    /// Starts to synchronize.
    pub fn start(&mut self) {
        let (status, watched) = watch::channel(SyncStatus::Syncing);
        self.status = watched;
        // More than any test has.
        let (approvals, requests) = mpsc::channel(100);
        self.requests = requests;
        let (devices, watched) = watch::channel(Vec::new());
        self.devices = watched;
        self.synchronizing.spawn(synchronize(
            self.vault.clone(),
            self.changed.subscribe(),
            status,
            approvals,
            devices,
        ));
    }

    /// Stops wherever it is, as when the app crashes, and opens the Vault anew.
    pub async fn crash(&mut self) {
        self.synchronizing.shutdown().await;
        let mut vault = self.vault.0.lock().unwrap();
        // Unlocks the folder.
        *vault = None;
        *vault = Some(Vault::unlock_with_secret(self.dir.path(), &self.unlock_secret).unwrap());
    }

    /// Quits like the app does, so that something else can open the Vault in
    /// [`Self::dir`]. Returns its key.
    pub async fn quit(&mut self) -> VaultKey {
        self.synchronizing.shutdown().await;
        let vault = self.vault.0.lock().unwrap().take();
        VaultKey::from_bytes(vault.expect("the vault is open").key().as_bytes())
    }

    pub fn dir(&self) -> &Path {
        self.dir.path()
    }

    /// The server says that the device was removed, with this as the proof.
    pub async fn is_removed(&self, notice: Option<RemovalNotice>) {
        let (sender, sealed) = notice.map(|it| (it.sender.0, it.sealed.0)).unzip();
        sqlx::query(
            "UPDATE devices SET state = 'removed', unlock_secret = NULL, removal_sender = $1,
                                removal_sealed = $2
             WHERE id = $3",
        )
        .bind(sender)
        .bind(sealed)
        .bind(self.id.0)
        .execute(&self.network.database)
        .await
        .expect("the tables exist");
    }

    /// The server has lost the device, such as with an old backup.
    pub async fn is_forgotten(&self) {
        sqlx::query("DELETE FROM devices WHERE id = $1")
            .bind(self.id.0)
            .execute(&self.network.database)
            .await
            .expect("the tables exist");
    }

    /// Signs in as a new device with the same Vault.
    pub async fn register_again(&mut self) {
        let JoinSync { keys, token, .. } = self.network.sign_in().await;
        self.id = keys.id;
        self.unlock_secret = keys.unlock_secret.clone();
        self.with_vault(|vault| vault.register_again(keys, token))
            .unwrap();
    }

    /// The Sign-in Service no longer lets the user in, which the server tells every
    /// device that connects.
    pub async fn is_signed_out(&self) {
        sqlx::query(
            "UPDATE users SET blocked = true, refresh_token = NULL
             WHERE id = (SELECT user_id FROM devices WHERE id = $1)",
        )
        .bind(self.id.0)
        .execute(&self.network.database)
        .await
        .expect("the tables exist");
    }

    /// The server gives out something else than what this device has left there.
    pub async fn gets_another_unlock_secret(&self) {
        sqlx::query("UPDATE devices SET unlock_secret = $2 WHERE id = $1")
            .bind(self.id.0)
            .bind([1_u8; 32].as_slice())
            .execute(&self.network.database)
            .await
            .expect("the tables exist");
    }

    /// The server takes it for a new device again.
    pub async fn needs_approval_again(&self) {
        sqlx::query("UPDATE devices SET state = 'waiting', vault_id = NULL WHERE id = $1")
            .bind(self.id.0)
            .execute(&self.network.database)
            .await
            .expect("the tables exist");
    }

    /// Waits until the sync cannot go on.
    pub async fn stopped(&mut self) -> Stopped {
        let stopped = timeout(PATIENCE, self.synchronizing.join_next()).await;
        let stopped = stopped.expect("the sync stops");
        stopped.expect("the sync has started").unwrap()
    }

    /// Waits until the server has told this about the devices.
    pub async fn wait_for_devices(&mut self, condition: impl FnMut(&Vec<DeviceInfo>) -> bool) {
        let waiting = timeout(PATIENCE, self.devices.wait_for(condition)).await;
        waiting
            .expect("the server tells it")
            .expect("the sync runs");
    }

    pub fn id(&self) -> DeviceId {
        self.id
    }

    /// What carries a Device Approval out with the Vault.
    pub fn access(&self) -> impl SyncedVault + use<> {
        self.vault.clone()
    }

    pub fn with_vault<R>(&self, action: impl FnOnce(&mut Vault) -> R) -> R {
        action(self.vault.0.lock().unwrap().as_mut().unwrap())
    }

    /// Changes the Vault like the user does.
    pub fn change(&self, change: impl FnOnce(&mut Contents)) {
        self.with_vault(|vault| vault.change(change)).unwrap();
        self.changed.send_replace(());
    }

    /// Asks for a new key like the user does.
    pub fn request_new_key(&self) {
        self.with_vault(Vault::request_new_key).unwrap();
        self.changed.send_replace(());
    }

    /// Waits until this device has got the Vault a new key, and returns the Recovery Code
    /// that the user gets to see.
    pub async fn new_recovery_code(&self) -> RecoveryCode {
        let shown = async {
            loop {
                if let Some(code) = self.contents().unconfirmed_recovery_code {
                    break code;
                }
                sleep(Duration::from_millis(20)).await;
            }
        };
        let waiting = timeout(PATIENCE, shown).await;
        waiting.expect("the vault gets a new key")
    }

    pub fn contents(&self) -> Contents {
        self.with_vault(|vault| vault.contents().clone())
    }

    pub async fn wait_until_up_to_date(&mut self) {
        let is_up_to_date = |status: &SyncStatus| matches!(status, SyncStatus::UpToDate { .. });
        let waiting = timeout(PATIENCE, self.status.wait_for(is_up_to_date)).await;
        waiting.expect("the sync finishes").expect("the sync runs");
    }

    /// Waits until both have the same and have nothing to send any more.
    pub async fn wait_until_equal(&self, other: &Self) {
        let equal = async {
            let is_sent = |contents: &Contents| {
                let base = contents.sync.as_ref().and_then(|sync| sync.base.as_ref());
                base.is_some_and(|base| base.shared == contents.shared())
            };
            loop {
                let (own, others) = (self.contents(), other.contents());
                if own.shared() == others.shared() && is_sent(&own) && is_sent(&others) {
                    break;
                }
                sleep(Duration::from_millis(20)).await;
            }
        };
        let waiting = timeout(PATIENCE, equal).await;
        waiting.expect("both devices get the same");
    }

    pub async fn go_offline(&mut self) {
        let relay = self.network.relay.take().expect("the device is online");
        relay.stop().await;
    }

    /// Reaches the server, but gets no answers any more.
    pub fn stop_answers(&self) {
        let relay = self.network.relay.as_ref();
        relay.expect("the device is online").freeze();
    }

    /// Only over new connections. Those from before stay dead.
    pub fn answer_again(&self) {
        let relay = self.network.relay.as_ref();
        relay.expect("the device is online").thaw();
    }

    pub async fn go_online(&mut self) {
        let relay = Relay::start(self.network.relay_address, self.network.server).await;
        self.network.relay = Some(relay);
    }
}

impl NewTestDevice {
    /// Has turned the sync on, but the server knows nothing of its Vault yet.
    pub fn has_own_vault(self, code: &RecoveryCode) -> TestDevice {
        TestDevice::open(self.network, self.join, |dir, join| {
            Vault::create_synced(dir, join, code)
        })
    }

    pub fn connection(&self) -> Connection {
        let (server, token) = (self.join.server.clone(), self.join.token.clone());
        Connection::new(server, token).unwrap()
    }

    pub async fn sign_in(server: &TestServer) -> Self {
        let network = Network::new(server.address(), server.database()).await;
        Self {
            join: network.sign_in().await,
            network,
        }
    }

    /// Whether the server gives it the Vault, sealed as it is.
    pub async fn has_access(&self) -> bool {
        let connection = self.connection();
        let answer = connection.send(Method::GET, "/vault", None::<&()>).await;
        match answer {
            Ok::<StoredVault, _>(_) => true,
            Err(SyncError::Refused(ErrorCode::NotApproved)) => false,
            Err(error) => panic!("{error}"),
        }
    }

    /// Nobody has given it the key.
    pub async fn is_approved(&self, vault: VaultId) {
        sqlx::query("UPDATE devices SET state = 'approved', vault_id = $1 WHERE id = $2")
            .bind(vault.0)
            .bind(self.join.keys.id.0)
            .execute(&self.network.database)
            .await
            .expect("the tables exist");
    }

    /// Closes all connections to the server. It can connect again.
    pub fn cut_connections(&self) {
        let relay = self.network.relay.as_ref();
        relay.expect("the device is online").cut_connections();
    }

    /// See [`TestServer::swallow_next_answer`].
    pub fn swallow_next_answer(&self) {
        let relay = self.network.relay.as_ref();
        relay.expect("the device is online").swallow_next_answer();
    }

    /// Has got the key of the Vault, and synchronizes.
    pub async fn has_joined(self, key: JoinedKey) -> TestDevice {
        let mut device = TestDevice::open(self.network, self.join, |dir, join| {
            Vault::create_joined(dir, join, key)
        });
        device.start();
        device.wait_until_up_to_date().await;
        device
    }
}

impl Network {
    async fn new(server: SocketAddr, database: PgPool) -> Self {
        let relay = Relay::start("127.0.0.1:0".parse().unwrap(), server).await;
        Self {
            server,
            database,
            relay_address: relay.address,
            relay: Some(relay),
        }
    }

    /// Signs a new device in through the browser.
    async fn sign_in(&self) -> JoinSync {
        let keys = DeviceKeys::random();
        let new_device = SignInFor::new_device(&keys);
        let server = ServerAddress::parse(&format!("http://{}", self.relay_address)).unwrap();
        let sign_in = SignIn::start(server.clone(), new_device).await.unwrap();
        let browser_url = sign_in.browser_url().to_owned();
        let (signed_in, _) = tokio::join!(sign_in.finish(), browse(&browser_url));
        let SignedIn::Waiting { token, .. } = signed_in.expect("the provider lets the user in")
        else {
            panic!("the device is new");
        };
        JoinSync {
            server,
            device_name: "test device".to_owned(),
            keys,
            token,
        }
    }
}

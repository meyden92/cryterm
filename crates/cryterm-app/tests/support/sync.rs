use cryterm_sync_protocol::{DeviceToken, ServerAddress};
use cryterm_sync_testing::{
    Misbehavior, NewTestDevice, Snapshot, TestDevice, TestProvider, TestServer, browse, host,
};
use cryterm_vault::{AutoLock, Contents, DeviceId, DeviceKeys, JoinSync, RecoveryCode, Vault};
use gpui_kit::{SharedString, TestAppContext, test::TestWindowExt};
use tempfile::TempDir;
use tokio::runtime::Runtime;

use super::{key_store::TestKeyStore, session::Window};

/// A folder with a synced Vault, for a server that knows nothing of it.
pub fn data_dir_with_synced_vault(server: &str) -> (TempDir, RecoveryCode) {
    let dir = tempfile::tempdir().unwrap();
    let code = RecoveryCode::random();
    let join = JoinSync {
        server: ServerAddress::parse(server).unwrap(),
        device_name: "test device".to_owned(),
        keys: DeviceKeys::random(),
        token: DeviceToken::new([7; 32]),
    };
    drop(Vault::create_synced(dir.path(), join, &code).unwrap());
    (dir, code)
}

/// A Sync Server with a user who signs in without being asked anything. Needs the
/// Postgres from `compose.yaml`.
pub struct TestSync {
    // Dropped before the runtime it runs on.
    server: TestServer,
    provider: TestProvider,
    runtime: Runtime,
}

impl TestSync {
    pub fn start() -> Self {
        let runtime = Runtime::new().unwrap();
        let (server, provider) = runtime.block_on(async {
            let provider = TestProvider::start().await;
            provider.sign_in_as("alice");
            (TestServer::start_with(&provider).await, provider)
        });
        Self {
            server,
            provider,
            runtime,
        }
    }

    pub fn url(&self) -> String {
        self.server.url()
    }

    /// Everyone who signs in from now on is this user. At first it is `alice`.
    pub fn sign_in_as(&self, user: &str) {
        self.provider.sign_in_as(user);
    }

    /// The Sign-in Service takes whoever is signed in there already.
    pub fn take_old_sign_ins(&self, takes_them: bool) {
        let misbehavior = takes_them.then_some(Misbehavior::OldSignIn);
        self.provider.misbehave(misbehavior);
    }

    /// The user has begun anew with another Vault on this device.
    pub fn begin_anew(&self) -> TestDevice {
        self.lose_vaults();
        self.first_device()
    }

    /// The server says that another device has removed this one, but cannot prove it.
    /// Everyone connects anew.
    pub fn remove(&self, device: &TestDevice) {
        self.runtime.block_on(device.is_removed(None));
        self.server.cut_connections();
    }

    /// The device needs another approval, and everyone connects anew.
    pub fn take_access(&self, device: &TestDevice) {
        self.run(device.needs_approval_again());
        self.server.cut_connections();
    }

    /// Somebody has put a Vault there that no device can read, because it seems to be of a
    /// newer app.
    pub fn block_with_newer_vault(&self) {
        self.run(self.server.flip_byte_of_vaults(0));
        self.server.cut_connections();
    }

    pub fn snapshot(&self) -> Snapshot {
        self.run(self.server.snapshot())
    }

    /// The user has restored an old backup of the server.
    pub fn roll_back_to(&mut self, snapshot: &Snapshot) {
        self.runtime.block_on(self.server.roll_back_to(snapshot));
    }

    pub fn lose_vaults(&self) {
        self.run(self.server.delete_vaults());
    }

    /// The server has lost the device, and everyone connects anew.
    pub fn forget(&self, device: &TestDevice) {
        self.run(device.is_forgotten());
        self.server.cut_connections();
    }

    /// Whoever signs in only now can still delete the Vault.
    pub fn let_sign_ins_age(&self) {
        self.run(self.server.let_sign_ins_age());
    }

    /// The Sign-in Service no longer lets the user in, and everyone connects anew.
    pub fn sign_out(&self, device: &TestDevice) {
        self.runtime.block_on(device.is_signed_out());
        self.server.cut_connections();
    }

    /// Also cuts off an app that has the folder of this device.
    pub fn go_offline(&self, device: &mut TestDevice) {
        self.runtime.block_on(device.go_offline());
    }

    pub fn go_online(&self, device: &mut TestDevice) {
        self.runtime.block_on(device.go_online());
    }

    /// The server gives this device something else than what opens its Vault.
    pub fn give_another_unlock_secret(&self, device: &TestDevice) {
        self.runtime.block_on(device.gets_another_unlock_secret());
    }

    /// A device that has turned the sync on.
    pub fn first_device(&self) -> TestDevice {
        self.runtime.block_on(TestDevice::first(&self.server))
    }

    /// The same with this Recovery Code.
    pub fn first_device_with(&self, code: &RecoveryCode) -> TestDevice {
        let new = self.new_device();
        self.runtime.block_on(async {
            let mut device = new.has_own_vault(code);
            device.start();
            device.wait_until_up_to_date().await;
            device
        })
    }

    /// Another device of the same user, on which the app does not run, and the
    /// credential store that opens the Vault there.
    pub fn another_device(&self, first: &TestDevice) -> (TestDevice, TestKeyStore) {
        let mut device = self.runtime.block_on(TestDevice::another(first));
        device.change(|contents| contents.settings.auto_lock = AutoLock::Never);
        // Otherwise what is still on its way changes what the test looks at.
        self.runtime.block_on(first.wait_until_equal(&device));
        let id = device.with_vault(|vault| vault.id());
        let key = self.runtime.block_on(device.quit());
        let store = TestKeyStore::default();
        store.put(id, &key);
        (device, store)
    }

    pub fn run<T>(&self, action: impl Future<Output = T>) -> T {
        self.runtime.block_on(action)
    }

    /// Another device of the user, which has no access yet.
    pub fn new_device(&self) -> NewTestDevice {
        self.run(NewTestDevice::sign_in(&self.server))
    }

    /// Does in the browser what the window waits for.
    pub fn sign_in(&self, window: &mut Window) {
        window.wait_until("the browser is open", |window| {
            window.label("vault-progress").as_deref() == Some("Continue in your browser…")
        });
        self.runtime
            .block_on(browse(&window.opened_url().expect("it is open")));
    }
}

pub fn add_host(device: &TestDevice, name: &str) {
    device.change(|contents| contents.hosts.push(host(name)));
}

pub fn host_names(contents: &Contents) -> Vec<String> {
    let mut names: Vec<_> = contents.hosts.iter().map(|it| it.name.clone()).collect();
    names.sort();
    names
}

pub fn shown_names(window: &mut Window) -> Vec<String> {
    window.vault(|vault, _| host_names(vault.contents().unwrap()))
}

/// Opens the settings, where everything is in reach without scrolling.
pub fn open_settings(window: &mut Window) {
    window.click_area("Settings");
    window.resize(1280., 2000.);
}

/// Signs in at the server until it is clear that the Vault is there already.
pub fn sign_in(window: &mut Window, sync: &TestSync) {
    window.input(&sync.url());
    window.press("enter");
    sync.sign_in(window);
    window.wait_until("it asks for another device", |window| {
        window.is_there("join-sync")
    });
}

pub fn wait_until_up_to_date(window: &mut Window) {
    window.wait_until("the vault is up to date", |window| {
        window.label("sync-status").as_deref() == Some("Up to date")
    });
}

/// The app on a device that has the Vault of the other one.
pub async fn approver<'a>(
    device: &TestDevice,
    store: &TestKeyStore,
    cx: &'a mut TestAppContext,
) -> Window<'a> {
    let mut window = Window::start_with_key_store(device.dir(), store, cx).await;
    window.wait_until("the vault is open", |window| !window.is_locked());
    window
}

/// Opens the menu of the device in the settings and chooses the entry at this position.
pub fn choose(window: &mut Window, id: DeviceId, position: usize) {
    window.draw();
    window.update(|window, cx| {
        let row = SharedString::from(format!("device-{id}"));
        window.within(row).click("device-menu", cx);
    });
    for _ in 0..=position {
        window.press("down");
    }
    window.press("enter");
}

#[track_caller]
pub fn wait_for_rows<const N: usize>(window: &mut Window, rows: [&str; N]) {
    window.wait_until(&format!("the devices are {rows:?}"), |window| {
        window.tile_labels("devices") == rows
    });
}

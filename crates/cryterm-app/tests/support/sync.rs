use cryterm_sync_testing::{TestDevice, TestProvider, TestServer, browse};
use cryterm_vault::AutoLock;
use tokio::runtime::Runtime;

use super::{key_store::TestKeyStore, session::Window};

/// A Sync Server with a user who signs in without being asked anything. Needs the
/// Postgres from `compose.yaml`.
pub struct TestSync {
    // Dropped before the runtime it runs on.
    server: TestServer,
    _provider: TestProvider,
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
            _provider: provider,
            runtime,
        }
    }

    pub fn url(&self) -> String {
        self.server.url()
    }

    /// A device that has turned the sync on.
    pub fn first_device(&self) -> TestDevice {
        self.runtime.block_on(TestDevice::first(&self.server))
    }

    /// Another device of the same user, on which the app does not run, and the
    /// credential store that opens the Vault there.
    pub fn another_device(&self, first: &TestDevice) -> (TestDevice, TestKeyStore) {
        let mut device = self.runtime.block_on(TestDevice::another(first));
        device.change(|contents| contents.settings.auto_lock = AutoLock::Never);
        let id = device.with_vault(|vault| vault.id());
        let key = self.runtime.block_on(device.quit());
        let store = TestKeyStore::default();
        store.put(id, &key);
        (device, store)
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

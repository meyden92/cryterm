//! Sync Servers for tests: each with a database of its own in the Postgres from
//! `compose.yaml`, and with users and devices in any state. Devices that keep a
//! Vault in sync. And a Sign-in Service that lets anyone in or misbehaves.

mod approval;
mod browser;
mod database;
mod device;
mod provider;
mod relay;
mod server;
mod users;

pub use approval::TestApproval;
pub use browser::browse;
pub use database::wait_for_blocked_query;
pub use device::{NewTestDevice, TestDevice, host};
pub use provider::{Misbehavior, TestProvider};
pub use relay::Relay;
pub use server::{Snapshot, TestServer, config};
pub use users::{Answer, TestCredentials, TestEvents, TestUser};

/// A Sign-in Service that never answers.
const ISSUER: &str = "http://127.0.0.1:1";

/// The Sync Server as a client of the [`TestProvider`]. `just dev` sets the same.
const CLIENT_ID: &str = "cryterm";
const CLIENT_SECRET: &str = "development-only";

/// The URL of the development Postgres.
pub fn postgres_url() -> String {
    std::env::var("CRYTERM_TEST_DATABASE_URL")
        .expect("CRYTERM_TEST_DATABASE_URL is set by `just test-e2e`")
}

fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("the operating system has randomness");
    bytes
}

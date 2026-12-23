//! Sync Servers for tests: each with a database of its own in the Postgres from
//! `compose.yaml`, and with users and devices in any state.

mod database;
mod relay;
mod server;
mod users;

pub use relay::Relay;
pub use server::{TestServer, config};
pub use users::{TestCredentials, TestUser};

/// The Sign-in Service of all test users. Nothing answers there.
const ISSUER: &str = "http://127.0.0.1:58081";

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

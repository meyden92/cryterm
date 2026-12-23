//! The Sign-in Service for `just dev`, which lets the browser choose one of two
//! users.

use cryterm_sync_testing::TestProvider;

#[tokio::main]
async fn main() {
    let provider = TestProvider::start_at("127.0.0.1:58081".parse().unwrap()).await;
    println!("the test sign-in service listens on {}", provider.url());
    std::future::pending().await
}

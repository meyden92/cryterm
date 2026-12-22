# Start the app
run:
    cargo run --package cryterm-app

# Try the terminal view without a connection
echo:
    cargo run --package cryterm-terminal --example echo

# Install the packages the app needs to build on Debian and Ubuntu
linux-packages:
    sudo apt-get update
    sudo apt-get install --yes build-essential pkg-config libfontconfig-dev libxkbcommon-dev libxkbcommon-x11-dev

# Check formatting, lints and dependencies
check:
    cargo fmt --all --check
    cargo clippy --workspace --all-targets -- -D warnings
    cargo deny check

# Run all tests
test:
    cargo nextest run --workspace

# The development values from compose.yaml
database_url := "postgres://cryterm:development-only@127.0.0.1:55432/cryterm"

# Start the app
run:
    cargo run --package cryterm-app

# Start the local services and the Sync Server on 127.0.0.1:58080
dev: services
    DATABASE_URL={{ database_url }} CRYTERM_LISTEN_ADDR=127.0.0.1:58080 cargo run --package cryterm-sync-server

# Start the local services and wait until they are ready
services:
    #!/usr/bin/env bash
    set -euo pipefail

    fail() {
        echo "error: $*" >&2
        exit 1
    }

    command -v docker >/dev/null || fail "Docker is not installed"
    if ! reason=$(docker info 2>&1 >/dev/null); then
        fail "Docker is not running or not reachable: $reason"
    fi

    running=$(docker compose ps --services --status running)
    # Every service in compose.yaml with its port on this machine
    for service in postgres:55432; do
        name=${service%:*}
        port=${service#*:}
        if grep -qx "$name" <<<"$running"; then
            continue
        fi
        if (: <"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then
            fail "port $port, needed for $name, is already in use by another program"
        fi
    done

    docker compose up --detach --wait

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

# Run the tests that need no Docker
test:
    cargo nextest run --workspace

# Start the local services and run the tests that need them
test-e2e: services
    CRYTERM_TEST_DATABASE_URL={{ database_url }} cargo nextest run --package cryterm-sync-server --run-ignored only

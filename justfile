# The development values from compose.yaml
database_url := "postgres://cryterm:development-only@127.0.0.1:55432/cryterm"

# Start the app with your own vault
run:
    cargo run --package cryterm-app

# Start the local services, the Sync Server on 127.0.0.1:58080 and the app, whose new vault has example hosts
dev: services
    #!/usr/bin/env bash
    set -euo pipefail

    if (: <"/dev/tcp/127.0.0.1/58080") 2>/dev/null; then
        echo "error: port 58080, needed for the Sync Server, is already in use by another program" >&2
        exit 1
    fi
    cargo build --package cryterm-sync-server
    cargo build --package cryterm-app

    # Nothing answers at the address of the sign-in service yet.
    DATABASE_URL={{ database_url }} CRYTERM_LISTEN_ADDR=127.0.0.1:58080 \
        CRYTERM_PUBLIC_URL=http://127.0.0.1:58080 CRYTERM_OIDC_ISSUER=http://127.0.0.1:58081 \
        CRYTERM_OIDC_CLIENT_ID=cryterm CRYTERM_OIDC_CLIENT_SECRET=development-only \
        cargo run --quiet --package cryterm-sync-server &
    sync_server=$!
    # Closing the app stops the Sync Server as well.
    trap 'kill "$sync_server" 2>/dev/null; wait "$sync_server"' EXIT
    until (: <"/dev/tcp/127.0.0.1/58080") 2>/dev/null; do
        kill -0 "$sync_server" 2>/dev/null || exit 1
        sleep 0.1
    done

    CRYTERM_DATA_DIR=.dev/data CRYTERM_EXAMPLE_HOSTS=.dev/test-host cargo run --quiet --package cryterm-app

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

    # The key pair for the test host, which reads the public key when it starts
    if [ ! -f .dev/test-host ]; then
        mkdir -p .dev
        chmod 700 .dev
        rm -f .dev/test-host.pub
        ssh-keygen -q -t ed25519 -N "" -C cryterm-test-host -f .dev/test-host
        docker compose rm --stop --force test-host
    fi

    # A test that was killed may have left the test host paused
    if [ -n "$(docker compose ps --services --status paused)" ]; then
        docker compose unpause test-host
    fi

    running=$(docker compose ps --services --status running)
    # Every service in compose.yaml with its port on this machine
    for service in postgres:55432 test-host:52222; do
        name=${service%:*}
        port=${service#*:}
        if grep -qx "$name" <<<"$running"; then
            continue
        fi
        if (: <"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then
            fail "port $port, needed for $name, is already in use by another program"
        fi
    done

    docker compose up --detach --wait --build

# Try the terminal view without a connection
echo:
    cargo run --package cryterm-terminal --example echo

# Show the colors, fonts, icons and components of the user interface
gallery:
    cargo run --package cryterm-ui --example gallery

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
    CRYTERM_TEST_DATABASE_URL={{ database_url }} cargo nextest run --package cryterm-sync-server --package cryterm-app --run-ignored only

# The development values from compose.yaml
database_url := "postgres://cryterm:development-only@127.0.0.1:55432/cryterm"

# Start the app with your own vault
run:
    cargo run --package cryterm-app

# Start the local services, the Sync Server on 127.0.0.1:58080 with a sign-in service, and the app, whose new vault has example hosts
dev: services
    #!/usr/bin/env bash
    set -euo pipefail

    for port in 58080 58081; do
        if (: <"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then
            echo "error: port $port, needed for the Sync Server or its sign-in service, is already in use by another program" >&2
            exit 1
        fi
    done
    cargo build --package cryterm-sync-server
    cargo build --package cryterm-sync-testing
    cargo build --package cryterm-app

    # Closing the app stops both as well.
    pids=()
    trap 'kill "${pids[@]}" 2>/dev/null; wait' EXIT
    cargo run --quiet --package cryterm-sync-testing &
    pids+=($!)
    DATABASE_URL={{ database_url }} CRYTERM_LISTEN_ADDR=127.0.0.1:58080 \
        CRYTERM_PUBLIC_URL=http://127.0.0.1:58080 CRYTERM_OIDC_ISSUER=http://127.0.0.1:58081 \
        CRYTERM_OIDC_CLIENT_ID=cryterm CRYTERM_OIDC_CLIENT_SECRET=development-only \
        cargo run --quiet --package cryterm-sync-server &
    pids+=($!)
    for port in 58080 58081; do
        until (: <"/dev/tcp/127.0.0.1/$port") 2>/dev/null; do
            for pid in "${pids[@]}"; do
                kill -0 "$pid" 2>/dev/null || exit 1
            done
            sleep 0.1
        done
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
        docker compose rm --stop --force test-host hidden-host
    fi

    # A test that was killed may have left the test host paused
    if [ -n "$(docker compose ps --services --status paused)" ]; then
        docker compose unpause test-host
    fi

    running=$(docker compose ps --services --status running)
    # Every service in compose.yaml that has a port on this machine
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
test *options:
    cargo nextest run --workspace {{ options }}

# Start the local services and run the tests that need them
test-e2e: services
    CRYTERM_TEST_DATABASE_URL={{ database_url }} cargo nextest run --package cryterm-sync --package cryterm-sync-server --package cryterm-ssh --package cryterm-app --run-ignored only

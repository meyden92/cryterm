# CryTerm

A desktop SSH client whose hosts and keys belong to one user and follow them across devices through a server they run themselves.

## Status

Early development. The app connects to one host, which it gets as start arguments, and shows its shell in a tab. The vault, in the first tab, shows its hosts by group and connects to them, but none can be added yet: only [development builds](#example-hosts) have examples to show. The other areas say what they will be for. Nothing is stored or synced: the app forgets which host keys were trusted when it closes. Users can sign in to the sync server with their devices and store an encrypted vault there, but the app does not use it yet.

## Download a test build

There are no releases yet. The [Package workflow](https://github.com/meyden92/cryterm/actions/workflows/package.yml) builds the app for every tag that starts with `v`, and when a maintainer starts it with "Run workflow". It keeps each build for 14 days. To download one, sign in to GitHub, open a run and scroll down to "Artifacts":

| Artifact | System |
| :-- | :-- |
| `cryterm-macos-arm64` | macOS on Apple silicon |
| `cryterm-windows-x64` | Windows |
| `cryterm-linux-x64` | Linux, built on Ubuntu 24.04 |

GitHub delivers every artifact as a zip. For macOS and Linux it contains a `tar.gz`, which keeps the app executable; unpack that as well.

The builds are not signed, so macOS and Windows warn before the first start:

- **macOS** blocks the app. Allow it under System Settings > Privacy & Security with "Open Anyway", or remove the download mark with `xattr -d com.apple.quarantine cryterm`.
- **Windows** shows "Windows protected your PC". Choose "More info", then "Run anyway".

## Crates

| Crate | Contents |
| :-- | :-- |
| `crates/cryterm-app` | The desktop app: a library with the main window, and the `cryterm` binary |
| `crates/cryterm-ssh` | The SSH session: connects, checks the host key, logs in with a key and carries the bytes of a shell |
| `crates/cryterm-terminal` | The terminal: its state, the view that draws it and turns keys into input, and the monitor that shows it small |
| `crates/cryterm-ui` | The look of the app: colors, sizes, fonts, icons, theme and shared components |
| `crates/cryterm-sync` | The app's side of the sync server: checks its address, signs in through the browser and keeps the connection |
| `crates/cryterm-sync-server` | The sync server: a library with its HTTP interface, and the `cryterm-sync-server` binary |
| `crates/cryterm-sync-protocol` | What the app and the sync server say to each other: types and limits |
| `crates/cryterm-sync-testing` | Sync servers for tests, each with a database of its own, and a sign-in service that asks for no password |

## Connect to a host

```sh
cryterm --host 192.0.2.10 --user alice --identity ~/.ssh/id_ed25519
```

| Argument | Meaning |
| :-- | :-- |
| `--host` | Host name or IP address |
| `--port` | Port of the SSH server, `22` by default |
| `--user` | User name on the host |
| `--identity` | Private key in OpenSSH format: Ed25519, ECDSA or RSA, without a passphrase |

Without arguments the app opens the empty vault. If something is missing or the key cannot be used, it prints the reason and ends with exit code 2.

Before the first login the app shows the fingerprint of the host key and logs in only after "Trust and connect". Until it closes, it insists on that key.

## Keyboard shortcuts

They work everywhere in the app, also in the terminal.

| Command | macOS | Windows, Linux |
| :-- | :-- | :-- |
| Open or close the command palette | `⌘K` | `Ctrl+Shift+K` |
| Close the shown tab | `⌘W` | `Ctrl+Shift+W` |
| Show or hide the side panel | `⌘B` | `Ctrl+Shift+B` |
| Quit | `⌘Q` | `Ctrl+Shift+Q` |

The command palette finds hosts, open sessions, areas and commands. `Ctrl` without `Shift` belongs to the program in the terminal. On macOS the menu bar shows the commands as well.

Quitting and closing the window ask first if sessions are connected. "Quit" in the Dock and logging out of the system do not ask. On macOS and Windows they still close the sessions properly.

## Prerequisites

On every system:

- [rustup](https://rustup.rs); it installs the toolchain pinned in `rust-toolchain.toml`
- [just](https://just.systems)
- [cargo-nextest](https://nexte.st)
- [cargo-deny](https://embarkstudios.github.io/cargo-deny/)
- `ssh-keygen` from OpenSSH, which creates the keys for the tests. macOS and Windows ship it; on Debian and Ubuntu it is in `openssh-client`.

`just services`, `just dev` and `just test-e2e` also need [Docker](https://docs.docker.com/get-started/get-docker/) with Compose. They run on macOS and Linux.

In addition:

- **macOS** (arm64): the Xcode Command Line Tools (`xcode-select --install`). The full Xcode is not needed.
- **Windows** (x64): the Visual Studio Build Tools with the "Desktop development with C++" workload, and [Git for Windows](https://gitforwindows.org), which brings the `sh` that `just` runs its commands with.
- **Linux** (x64, Wayland or X11): on Debian and Ubuntu, `just linux-packages` installs the packages needed to build.

  Running the app also needs a Vulkan or OpenGL driver and, on Wayland, `libwayland-client0`, which Wayland desktops already ship.

## Commands

| Command | Effect |
| :-- | :-- |
| `just run` | Starts the app without hosts |
| `just echo` | Opens the terminal view beside its monitor, without a connection, and shows the bytes each key sends |
| `just gallery` | Shows the colors, sizes, icons and components of the user interface |
| `just services` | Starts Postgres on `127.0.0.1:55432` and an SSH server to test with on `127.0.0.1:52222` in Docker, and waits until they are ready |
| `just dev` | Starts the services, the sync server on `127.0.0.1:58080`, a sign-in service on `127.0.0.1:58081` that lets you choose one of two users, and the app with [example hosts](#example-hosts). Closing the app stops both servers. |
| `just check` | Checks formatting, lints, and the licenses, sources and known vulnerabilities of all dependencies |
| `just test` | Runs the tests that need no Docker |
| `just test-e2e` | Starts the services and runs the tests that need them |

`docker compose stop` stops the services. The first start creates the key pair for the test host in `.dev/`, which Git ignores.

The CI runs `just check` and `just test-e2e` on Linux, and `just test` on Windows and Linux. On macOS, `just test` runs only at night, in a workflow of its own that can also be started by hand. No pull request is tested there, so do that yourself before you open one. Start the Package workflow by hand before you push a release tag: only it builds the app in release mode and the image for arm64.

The app and the sync server log to stderr. `RUST_LOG` sets the level, `info` by default. The app leaves out what its dependencies log below `info`, because that contains what the host sends.

### Example hosts

As long as the vault is empty, development builds can show invented hosts. The environment variable `CRYTERM_EXAMPLE_HOSTS` turns them on and names the key file they log in with; `just dev` sets it to the key of the test host. `atlas`, `harbor` and `quarry` are the test host and really connect, the others do not exist. If the key cannot be used, the app prints the reason and ends with exit code 2.

Release builds do not contain the hosts and ignore the variable.

## Run the sync server

The sync server is configured through environment variables:

| Variable | Meaning |
| :-- | :-- |
| `DATABASE_URL` | Required. The Postgres database, as `postgres://user:password@host:port/database`. Characters with a meaning in URLs have to be percent-encoded in the password. |
| `CRYTERM_PUBLIC_URL` | Required. The address where devices and browsers reach the sync server. |
| `CRYTERM_OIDC_ISSUER` | Required. The address of the sign-in service, any OpenID Connect provider such as Pocket ID. |
| `CRYTERM_OIDC_CLIENT_ID` | Required. The client created for the sync server at the sign-in service. |
| `CRYTERM_OIDC_CLIENT_SECRET` | Required. The secret of that client. |
| `CRYTERM_LISTEN_ADDR` | IP address and port to listen on. `127.0.0.1:8080` by default, `0.0.0.0:8080` in the image. |

Both addresses need `https://`, except for `localhost` and `127.0.0.1`. The sync server does not start if a variable is missing or invalid. The sign-in service, such as Pocket ID, has to speak OpenID Connect. Its client for the sync server needs the redirect address `<CRYTERM_PUBLIC_URL>/sign-in/callback` and has to allow the scope `offline_access`: with the refresh token it gets, the sync server asks once an hour whether the user may still sign in.

Every release publishes an image for x64 and arm64:

```sh
docker run --env DATABASE_URL --env CRYTERM_PUBLIC_URL --env CRYTERM_OIDC_ISSUER \
    --env CRYTERM_OIDC_CLIENT_ID --env CRYTERM_OIDC_CLIENT_SECRET \
    --publish 127.0.0.1:8080:8080 ghcr.io/meyden92/cryterm-sync-server:latest
```

This passes the variables on from the shell. The process in the image does not run as root.

The tag `X.Y.Z` stays on one version, `X.Y` and `latest` move with every release. A pre-release gets only its full version, such as `1.2.0-rc.1`. Until the first release, build the image from the root of the repository:

```sh
docker build --file crates/cryterm-sync-server/Dockerfile \
    --tag ghcr.io/meyden92/cryterm-sync-server:latest .
```

The sync server speaks neither HTTPS nor TLS to Postgres. Put a proxy in front of it that handles HTTPS, and keep the connection to Postgres on a private network.

`GET /health` tells whether it is ready:

| Status | Body | Meaning |
| :-- | :-- | :-- |
| `200` | `{"status":"ok"}` | Postgres answers |
| `503` | `{"status":"database_unavailable"}` | Postgres did not answer within 2 seconds, or refused the login. The reason is in the log. |

It starts without Postgres as well and recovers on its own once Postgres is back. It creates its tables as soon as Postgres answers; until then everything but `/health` and `/info` answers with `503`.

## Documentation

- [`CONTEXT.md`](CONTEXT.md) defines the project's terms.
- [`docs/adr/`](docs/adr/) records the architecture decisions.

## License

[GPL-3.0-only](LICENSE)

The app embeds two fonts under the SIL Open Font License 1.1: [Hanken Grotesk](crates/cryterm-ui/fonts/hanken-grotesk/OFL.txt) and [JetBrains Mono](crates/cryterm-ui/fonts/jetbrains-mono/OFL.txt). Every package contains both license texts.

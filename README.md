# CryTerm

A desktop SSH client whose hosts and keys belong to one user and follow them across devices through a server they run themselves.

## Status

Early development. The app opens a window with an empty view. It does not connect to a host yet, and nothing is stored or synced.

## Download a test build

There are no releases yet. The [CI](https://github.com/meyden92/cryterm/actions/workflows/ci.yml) builds the app for every pull request and every push to `main` and keeps each build for 14 days. To download one, sign in to GitHub, open a run and scroll down to "Artifacts":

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
| `crates/cryterm-terminal` | The terminal: its state, and the view that draws it and turns keys into input |

## Prerequisites

On every system:

- [rustup](https://rustup.rs); it installs the toolchain pinned in `rust-toolchain.toml`
- [just](https://just.systems)
- [cargo-nextest](https://nexte.st)
- [cargo-deny](https://embarkstudios.github.io/cargo-deny/)

In addition:

- **macOS** (arm64): the Xcode Command Line Tools (`xcode-select --install`). The full Xcode is not needed.
- **Windows** (x64): the Visual Studio Build Tools with the "Desktop development with C++" workload.
- **Linux** (x64, Wayland or X11): on Debian and Ubuntu, `just linux-packages` installs the packages needed to build.

  Running the app also needs a Vulkan or OpenGL driver and, on Wayland, `libwayland-client0`, which Wayland desktops already ship.

## Commands

| Command | Effect |
| :-- | :-- |
| `just run` | Starts the app |
| `just echo` | Opens the terminal view without a connection and shows the bytes each key sends |
| `just check` | Checks formatting, lints, and the licenses, sources and known vulnerabilities of all dependencies |
| `just test` | Runs all tests |

The CI runs `just check` on Linux and `just test` on macOS, Windows and Linux.

The app logs to stderr. `RUST_LOG` sets the level, `info` by default.

## Documentation

- [`CONTEXT.md`](CONTEXT.md) defines the project's terms.
- [`docs/adr/`](docs/adr/) records the architecture decisions.

## License

[GPL-3.0-only](LICENSE)

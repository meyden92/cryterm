# CryTerm

A desktop SSH client whose hosts and keys belong to one user and follow them across devices through a server they run themselves.

## Status

Early development. The app opens a window with an empty view. It does not connect to a host yet, and nothing is stored or synced.

## Crates

| Crate | Contents |
| :-- | :-- |
| `crates/cryterm-app` | The desktop app: a library with the main window, and the `cryterm` binary |

## Prerequisites

On every system:

- [rustup](https://rustup.rs); it installs the toolchain pinned in `rust-toolchain.toml`
- [just](https://just.systems)
- [cargo-nextest](https://nexte.st)

In addition:

- **macOS** (arm64): the Xcode Command Line Tools (`xcode-select --install`). The full Xcode is not needed.
- **Windows** (x64): the Visual Studio Build Tools with the "Desktop development with C++" workload.
- **Linux** (x64, Wayland or X11): on Debian and Ubuntu

  ```sh
  sudo apt install build-essential pkg-config libfontconfig-dev libxkbcommon-dev libxkbcommon-x11-dev
  ```

  Running the app also needs a Vulkan or OpenGL driver and, on Wayland, `libwayland-client0`, which Wayland desktops already ship.

## Commands

| Command | Effect |
| :-- | :-- |
| `just run` | Starts the app |
| `just check` | Checks formatting and lints |
| `just test` | Runs all tests |

The app logs to stderr. `RUST_LOG` sets the level, `info` by default.

## Documentation

- [`CONTEXT.md`](CONTEXT.md) defines the project's terms.
- [`docs/adr/`](docs/adr/) records the architecture decisions.

## License

[GPL-3.0-only](LICENSE)

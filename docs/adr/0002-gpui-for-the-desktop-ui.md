# GPUI for the desktop UI

CryTerm runs on macOS, Windows and Linux, and its UI is written in Rust with GPUI rather than as a web frontend in Tauri. This keeps the whole app in one language and draws the terminal natively on the GPU, with no webview between the terminal and the keys. In return we own the terminal view ourselves and follow a framework that is still pre-1.0 and changes often.

## Considered Options

- **Tauri 2 with React and xterm.js**: more mature and less work, because the terminal comes ready-made, but the UI is not Rust and each OS brings its own web engine.

_Decided 2026-12-22 · meyden92_

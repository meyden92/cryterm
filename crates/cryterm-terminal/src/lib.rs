//! A terminal that turns bytes into a screen and keys into bytes.
//!
//! The crate knows neither SSH nor processes: its owner carries the bytes.

mod blink;
mod colors;
mod element;
mod glyphs;
mod held_key;
mod history;
mod keys;
mod limits;
mod monitor;
mod settings;
mod terminal;
mod view;

pub use element::MonitorElement;
pub use held_key::HeldKey;
pub use keys::{Copy, Paste, bind_shortcuts, is_input, usual_shortcuts};
pub use monitor::Monitor;
pub use settings::{Backspace, CursorShape, CursorStyle, TerminalSettings};
pub use terminal::{Terminal, TerminalEvent, TerminalSize};
pub use view::{TerminalView, TerminalViewEvent, UserInput};

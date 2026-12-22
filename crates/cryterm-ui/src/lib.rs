//! What all views of CryTerm are made of: colors, sizes, fonts, icons and
//! components.
//!
//! The crate knows neither SSH nor Hosts.

mod assets;
mod detail_list;
mod empty_state;
mod fonts;
mod live_dot;
mod theme;
pub mod tokens;

pub use assets::Assets;
pub use detail_list::DetailList;
pub use empty_state::EmptyState;
pub use live_dot::LiveDot;

use gpui_kit::App;

/// Registers the GPUI Kit components and makes them look like CryTerm. Call it
/// once, before opening a window.
pub fn init(cx: &mut App) {
    gpui_kit::init(cx);
    fonts::load(cx);
    theme::apply(cx);
}

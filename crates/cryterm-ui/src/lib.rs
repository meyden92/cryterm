//! What all views of CryTerm are made of: colors, sizes, fonts, icons and
//! components.
//!
//! The crate knows neither SSH nor Hosts.

mod assets;
mod card;
mod choice;
mod conflict_mark;
mod detail_list;
mod empty_state;
mod filter_field;
mod fonts;
mod installed_fonts;
mod list;
mod live_dot;
mod monitor_tile;
mod path_bar;
mod production_mark;
mod section_heading;
mod tag_chip;
mod tag_row;
mod terminal_list;
pub mod terminal_themes;
mod theme;
pub mod tokens;
mod transfer_row;
mod truncated_text;

pub use assets::Assets;
pub use card::Card;
pub use conflict_mark::ConflictMark;
pub use detail_list::DetailList;
pub use empty_state::EmptyState;
pub use filter_field::{FilterField, FilterFieldEvent};
pub use fonts::TERMINAL_FONT;
pub use installed_fonts::InstalledFonts;
pub use list::{ListColumn, ListHeader, ListRow};
pub use live_dot::LiveDot;
pub use monitor_tile::MonitorTile;
pub use path_bar::{PathBar, PathBarEvent};
pub use production_mark::ProductionMark;
pub use section_heading::SectionHeading;
pub use tag_chip::TagChip;
pub use tag_row::TagRow;
pub use terminal_list::{TerminalList, TerminalRow};
pub use transfer_row::TransferRow;
pub use truncated_text::TruncatedText;

use gpui_kit::App;

/// Registers the GPUI Kit components and makes them look like CryTerm. Call it
/// once, before opening a window.
pub fn init(cx: &mut App) {
    gpui_kit::init(cx);
    fonts::load(cx);
    let installed = InstalledFonts::of_system(cx);
    cx.set_global(installed);
    theme::apply(cx);
}

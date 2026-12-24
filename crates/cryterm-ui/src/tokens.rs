//! The values every view is drawn with. No color stands anywhere else but those of
//! the terminal, in [`terminal_themes`](crate::terminal_themes).

use gpui_kit::{Hsla, Pixels, px, rgb};

/// An opaque color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color(u32);

impl Color {
    /// The color written as `0xRRGGBB`.
    pub const fn hex(rgb: u32) -> Self {
        Self(rgb)
    }

    /// The color as `0xRRGGBB`.
    pub const fn to_hex(self) -> u32 {
        self.0
    }
}

impl From<Color> for Hsla {
    fn from(color: Color) -> Self {
        rgb(color.0).into()
    }
}

pub const BACKGROUND: Color = Color::hex(0x131211);
pub const SURFACE: Color = Color::hex(0x1a1917);
pub const RAISED: Color = Color::hex(0x24221f);
pub const HOVER: Color = Color::hex(0x312e2a);
pub const BORDER: Color = Color::hex(0x3a3631);
/// The outline of controls, which has to stand out more than a divider.
pub const BORDER_STRONG: Color = Color::hex(0x7d766b);

pub const TEXT: Color = Color::hex(0xede8df);
pub const TEXT_MUTED: Color = Color::hex(0xa39c90);
pub const DANGER: Color = Color::hex(0xf0796b);
/// Only for connected Sessions.
pub const LIVE: Color = Color::hex(0xffb454);
/// Only for entries on which two devices disagree.
pub const CONFLICT: Color = Color::hex(0xc9a6f5);

/// The background of selected text in the terminal.
pub const TERMINAL_SELECTION: Color = Color::hex(0x4a443b);

/// The first 16 colors of the terminal.
pub const ANSI: [Color; 16] = [
    Color::hex(0x2e2b27), // black
    Color::hex(0xe5616c), // red
    Color::hex(0x8cc570), // green
    Color::hex(0xe3b765), // yellow
    Color::hex(0x61a8ef), // blue
    Color::hex(0xc57bdb), // magenta
    Color::hex(0x55b8c4), // cyan
    Color::hex(0xbdb6aa), // white
    Color::hex(0x7a7368), // bright black
    Color::hex(0xff7f89), // bright red
    Color::hex(0xa9e08c), // bright green
    Color::hex(0xffd484), // bright yellow
    Color::hex(0x84c1ff), // bright blue
    Color::hex(0xdf9bf2), // bright magenta
    Color::hex(0x77d8e3), // bright cyan
    Color::hex(0xffffff), // bright white
];

pub const SPACE_XS: Pixels = px(4.);
pub const SPACE_S: Pixels = px(8.);
pub const SPACE_M: Pixels = px(12.);
pub const SPACE_L: Pixels = px(16.);
pub const SPACE_XL: Pixels = px(24.);

/// For controls.
pub const RADIUS_S: Pixels = px(6.);
/// For cards and dialogs.
pub const RADIUS_L: Pixels = px(10.);

pub const FONT_SIZE_S: Pixels = px(12.);
pub const FONT_SIZE_M: Pixels = px(13.);
pub const FONT_SIZE_L: Pixels = px(15.);
pub const FONT_SIZE_XL: Pixels = px(20.);
pub const FONT_SIZE_TERMINAL: Pixels = px(14.);

pub const NAVIGATION_WIDTH: Pixels = px(184.);
pub const TAB_MAX_WIDTH: Pixels = px(200.);
pub const TOOLTIP_MAX_WIDTH: Pixels = px(400.);
pub const SIDE_PANEL_WIDTH: Pixels = px(272.);
pub const LIST_ROW_HEIGHT: Pixels = px(36.);

use cryterm_ui::{
    TERMINAL_FONT,
    terminal_themes::{self, TerminalColors},
    tokens,
};
use gpui_kit::{Pixels, SharedString};

/// How a terminal looks, and what Backspace sends.
#[derive(Clone, Debug, PartialEq)]
pub struct TerminalSettings {
    pub colors: &'static TerminalColors,
    /// The font family. It has to be installed and to have a fixed width.
    pub font: SharedString,
    pub font_size: Pixels,
    /// Applies until the program wants another one.
    pub cursor: CursorStyle,
    pub backspace: Backspace,
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self {
            colors: &terminal_themes::CRYTERM,
            font: TERMINAL_FONT.into(),
            font_size: tokens::FONT_SIZE_TERMINAL,
            cursor: CursorStyle {
                shape: CursorShape::Block,
                blinks: false,
            },
            backspace: Backspace::Delete,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorStyle {
    pub shape: CursorShape,
    pub blinks: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorShape {
    Block,
    Bar,
    Underline,
}

/// The character that Backspace sends. With Ctrl it sends the other one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backspace {
    /// `DEL`, also written as `^?`.
    Delete,
    /// `BS`, also written as `^H`.
    ControlH,
}

impl Backspace {
    pub fn byte(self) -> u8 {
        match self {
            Self::Delete => 0x7f,
            Self::ControlH => 0x08,
        }
    }
}

//! How the terminal looks and behaves, and the shortcuts of the app.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    contents::{Contents, Host},
    hide_in_debug,
};

/// What applies for every terminal, unless its Host has something else.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalSettings {
    pub theme: Theme,
    pub font: TerminalFont,
    pub font_size: FontSize,
    pub cursor: CursorStyle,
    pub backspace: Backspace,
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self {
            theme: Theme::CryTerm,
            font: TerminalFont::JetBrainsMono,
            font_size: FontSize::DEFAULT,
            cursor: CursorStyle {
                shape: CursorShape::Block,
                blinks: false,
            },
            backspace: Backspace::Delete,
        }
    }
}

/// What a Host has of its own. `None` means the same as for all others.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnTerminalSettings {
    pub theme: Option<Theme>,
    pub font: Option<TerminalFont>,
    pub font_size: Option<FontSize>,
    pub cursor: Option<CursorStyle>,
    pub backspace: Option<Backspace>,
}

impl OwnTerminalSettings {
    /// What applies, with `global` where there is nothing of its own.
    pub fn over(&self, global: &TerminalSettings) -> TerminalSettings {
        TerminalSettings {
            theme: self.theme.unwrap_or(global.theme),
            font: self.font.as_ref().unwrap_or(&global.font).clone(),
            font_size: self.font_size.unwrap_or(global.font_size),
            cursor: self.cursor.unwrap_or(global.cursor),
            backspace: self.backspace.unwrap_or(global.backspace),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Theme {
    CryTerm,
    Dracula,
    Nord,
    TokyoNight,
    OneDark,
    GruvboxDark,
    GruvboxLight,
    SolarizedDark,
    SolarizedLight,
    CatppuccinMocha,
    CatppuccinLatte,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TerminalFont {
    /// The one that comes with the app.
    JetBrainsMono,
    /// The name of a font family, which not every device has to have.
    Installed(String),
}

/// In pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub struct FontSize(u8);

impl FontSize {
    pub const MIN: u8 = 8;
    pub const MAX: u8 = 32;
    const DEFAULT: Self = Self(14);

    /// `None` if it is not from [`Self::MIN`] to [`Self::MAX`].
    pub fn new(size: u8) -> Option<Self> {
        (Self::MIN..=Self::MAX)
            .contains(&size)
            .then_some(Self(size))
    }

    pub fn get(self) -> u8 {
        self.0
    }
}

impl TryFrom<u8> for FontSize {
    type Error = &'static str;

    fn try_from(size: u8) -> Result<Self, Self::Error> {
        Self::new(size).ok_or("the font size is out of range")
    }
}

impl From<FontSize> for u8 {
    fn from(size: FontSize) -> Self {
        size.get()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CursorStyle {
    pub shape: CursorShape,
    pub blinks: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CursorShape {
    Block,
    Bar,
    Underline,
}

/// What the Backspace key sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Backspace {
    Delete,
    ControlH,
}

/// The shortcuts that the user has changed, by the ID of the command. `None` means that
/// they have removed it. A command that is missing has its default.
///
/// An ID that this app does not know is kept, because a newer one may.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shortcuts {
    pub mac: BTreeMap<String, Option<String>>,
    /// On Windows and Linux.
    pub other: BTreeMap<String, Option<String>>,
}

impl Contents {
    /// What applies for the terminals of the Host.
    pub fn terminal_settings(&self, host: &Host) -> TerminalSettings {
        host.terminal.over(&self.terminal)
    }
}

hide_in_debug!(TerminalFont, Shortcuts);

//! What the Terminal Settings in the Vault mean for a terminal, and what they are called.

use cryterm_terminal as terminal;
use cryterm_ui::{
    InstalledFonts, TERMINAL_FONT,
    terminal_themes::{self, TerminalColors},
};
use cryterm_vault::{
    Backspace, CursorShape, CursorStyle, FontSize, OwnTerminalSettings, TerminalFont,
    TerminalSettings, Theme,
};
use gpui_kit::{App, px};

/// In the order in which the user chooses among them.
pub(crate) const THEMES: [Theme; 11] = [
    Theme::CryTerm,
    Theme::Dracula,
    Theme::Nord,
    Theme::TokyoNight,
    Theme::OneDark,
    Theme::GruvboxDark,
    Theme::GruvboxLight,
    Theme::SolarizedDark,
    Theme::SolarizedLight,
    Theme::CatppuccinMocha,
    Theme::CatppuccinLatte,
];

fn name_and_colors(theme: Theme) -> (&'static str, &'static TerminalColors) {
    match theme {
        Theme::CryTerm => ("CryTerm", &terminal_themes::CRYTERM),
        Theme::Dracula => ("Dracula", &terminal_themes::DRACULA),
        Theme::Nord => ("Nord", &terminal_themes::NORD),
        Theme::TokyoNight => ("Tokyo Night", &terminal_themes::TOKYO_NIGHT),
        Theme::OneDark => ("One Dark", &terminal_themes::ONE_DARK),
        Theme::GruvboxDark => ("Gruvbox Dark", &terminal_themes::GRUVBOX_DARK),
        Theme::GruvboxLight => ("Gruvbox Light", &terminal_themes::GRUVBOX_LIGHT),
        Theme::SolarizedDark => ("Solarized Dark", &terminal_themes::SOLARIZED_DARK),
        Theme::SolarizedLight => ("Solarized Light", &terminal_themes::SOLARIZED_LIGHT),
        Theme::CatppuccinMocha => ("Catppuccin Mocha", &terminal_themes::CATPPUCCIN_MOCHA),
        Theme::CatppuccinLatte => ("Catppuccin Latte", &terminal_themes::CATPPUCCIN_LATTE),
    }
}

/// A font that is not installed on this device is replaced by CryTerm's own.
pub(crate) fn for_terminal(settings: &TerminalSettings, cx: &App) -> terminal::TerminalSettings {
    let (_, colors) = name_and_colors(settings.theme);
    let font = font_name(&settings.font);
    let is_installed = cx.global::<InstalledFonts>().has(font);
    let font = if is_installed { font } else { TERMINAL_FONT };
    terminal::TerminalSettings {
        colors,
        font: font.to_owned().into(),
        font_size: px(settings.font_size.get().into()),
        cursor: terminal::CursorStyle {
            shape: match settings.cursor.shape {
                CursorShape::Block => terminal::CursorShape::Block,
                CursorShape::Bar => terminal::CursorShape::Bar,
                CursorShape::Underline => terminal::CursorShape::Underline,
            },
            blinks: settings.cursor.blinks,
        },
        backspace: match settings.backspace {
            Backspace::Delete => terminal::Backspace::Delete,
            Backspace::ControlH => terminal::Backspace::ControlH,
        },
    }
}

pub(crate) fn theme_name(theme: Theme) -> &'static str {
    name_and_colors(theme).0
}

pub(crate) fn font_name(font: &TerminalFont) -> &str {
    match font {
        TerminalFont::JetBrainsMono => TERMINAL_FONT,
        TerminalFont::Installed(family) => family,
    }
}

pub(crate) fn font_size_name(size: FontSize) -> String {
    format!("{} px", size.get())
}

pub(crate) fn cursor_shape_name(shape: CursorShape) -> &'static str {
    match shape {
        CursorShape::Block => "Block",
        CursorShape::Bar => "Bar",
        CursorShape::Underline => "Underline",
    }
}

pub(crate) fn cursor_name(cursor: CursorStyle) -> String {
    let shape = cursor_shape_name(cursor.shape);
    match cursor.blinks {
        true => format!("{shape}, blinking"),
        false => shape.to_owned(),
    }
}

pub(crate) fn backspace_name(backspace: Backspace) -> &'static str {
    match backspace {
        Backspace::Delete => "Delete (^?)",
        Backspace::ControlH => "Control-H (^H)",
    }
}

/// Stands where a Host has no value of its own.
pub(crate) const SAME_AS_IN_SETTINGS: &str = "Same as in settings";

/// The values of its own that a Host has, such as "Dracula, 16 px". Empty without any.
pub(crate) fn summary(own: &OwnTerminalSettings) -> String {
    let OwnTerminalSettings {
        theme,
        font,
        font_size,
        cursor,
        backspace,
    } = own;
    let names = [
        theme.map(|theme| theme_name(theme).to_owned()),
        font.as_ref().map(|font| font_name(font).to_owned()),
        font_size.map(font_size_name),
        cursor.map(|cursor| format!("cursor: {}", cursor_name(cursor))),
        backspace.map(|backspace| format!("Backspace: {}", backspace_name(backspace))),
    ];
    names.into_iter().flatten().collect::<Vec<_>>().join(", ")
}

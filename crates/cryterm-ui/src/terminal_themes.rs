//! The colors of the terminal, one constant per theme. They are the original ones.
//!
//! [`Color`] is opaque, so a translucent selection is mixed with the background.
//! Where a source names no color for the cursor, it has that of the text. Where it
//! names none for the selection, it has that of the theme's editor. The license of
//! each source is in `themes`.

use crate::tokens::{self, Color};

/// The colors a terminal starts with. The program in it can change them.
#[derive(Debug, PartialEq, Eq)]
pub struct TerminalColors {
    /// What the theme is called.
    pub name: &'static str,
    pub foreground: Color,
    pub background: Color,
    pub cursor: Color,
    /// The background of selected text.
    pub selection: Color,
    /// Black, red, green, yellow, blue, magenta, cyan and white, then the bright
    /// ones.
    pub ansi: [Color; 16],
}

/// All themes.
pub const ALL: [&TerminalColors; 11] = [
    &CRYTERM,
    &DRACULA,
    &NORD,
    &TOKYO_NIGHT,
    &ONE_DARK,
    &GRUVBOX_DARK,
    &GRUVBOX_LIGHT,
    &SOLARIZED_DARK,
    &SOLARIZED_LIGHT,
    &CATPPUCCIN_MOCHA,
    &CATPPUCCIN_LATTE,
];

/// The only theme that matches the app.
pub const CRYTERM: TerminalColors = TerminalColors {
    name: "CryTerm",
    foreground: tokens::TEXT,
    background: tokens::SURFACE,
    cursor: tokens::TEXT,
    selection: tokens::TERMINAL_SELECTION,
    ansi: tokens::ANSI,
};

/// From `dracula/alacritty`.
pub const DRACULA: TerminalColors = TerminalColors {
    name: "Dracula",
    foreground: Color::hex(0xf8f8f2),
    background: Color::hex(0x282a36),
    cursor: Color::hex(0xf8f8f2),
    selection: Color::hex(0x44475a),
    ansi: [
        Color::hex(0x21222c), // black
        Color::hex(0xff5555), // red
        Color::hex(0x50fa7b), // green
        Color::hex(0xf1fa8c), // yellow
        Color::hex(0xbd93f9), // blue
        Color::hex(0xff79c6), // magenta
        Color::hex(0x8be9fd), // cyan
        Color::hex(0xf8f8f2), // white
        Color::hex(0x6272a4), // bright black
        Color::hex(0xff6e6e), // bright red
        Color::hex(0x69ff94), // bright green
        Color::hex(0xffffa5), // bright yellow
        Color::hex(0xd6acff), // bright blue
        Color::hex(0xff92df), // bright magenta
        Color::hex(0xa4ffff), // bright cyan
        Color::hex(0xffffff), // bright white
    ],
};

/// From `nordtheme/alacritty`.
pub const NORD: TerminalColors = TerminalColors {
    name: "Nord",
    foreground: Color::hex(0xd8dee9),
    background: Color::hex(0x2e3440),
    cursor: Color::hex(0xd8dee9),
    selection: Color::hex(0x4c566a),
    ansi: [
        Color::hex(0x3b4252), // black
        Color::hex(0xbf616a), // red
        Color::hex(0xa3be8c), // green
        Color::hex(0xebcb8b), // yellow
        Color::hex(0x81a1c1), // blue
        Color::hex(0xb48ead), // magenta
        Color::hex(0x88c0d0), // cyan
        Color::hex(0xe5e9f0), // white
        Color::hex(0x4c566a), // bright black
        Color::hex(0xbf616a), // bright red
        Color::hex(0xa3be8c), // bright green
        Color::hex(0xebcb8b), // bright yellow
        Color::hex(0x81a1c1), // bright blue
        Color::hex(0xb48ead), // bright magenta
        Color::hex(0x8fbcbb), // bright cyan
        Color::hex(0xeceff4), // bright white
    ],
};

/// From `enkia/tokyo-night-vscode-theme`, its `terminal.*` colors.
pub const TOKYO_NIGHT: TerminalColors = TerminalColors {
    name: "Tokyo Night",
    foreground: Color::hex(0x787c99),
    background: Color::hex(0x16161e),
    cursor: Color::hex(0x787c99),
    selection: Color::hex(0x282b3b),
    ansi: [
        Color::hex(0x363b54), // black
        Color::hex(0xf7768e), // red
        Color::hex(0x73daca), // green
        Color::hex(0xe0af68), // yellow
        Color::hex(0x7aa2f7), // blue
        Color::hex(0xbb9af7), // magenta
        Color::hex(0x7dcfff), // cyan
        Color::hex(0x787c99), // white
        Color::hex(0x363b54), // bright black
        Color::hex(0xf7768e), // bright red
        Color::hex(0x73daca), // bright green
        Color::hex(0xe0af68), // bright yellow
        Color::hex(0x7aa2f7), // bright blue
        Color::hex(0xbb9af7), // bright magenta
        Color::hex(0x7dcfff), // bright cyan
        Color::hex(0xacb0d0), // bright white
    ],
};

/// From `atom/one-dark-syntax`, whose colors are written as HSL.
pub const ONE_DARK: TerminalColors = TerminalColors {
    name: "One Dark",
    foreground: Color::hex(0xabb2bf),
    background: Color::hex(0x282c34),
    cursor: Color::hex(0x528bff),
    selection: Color::hex(0x3e4451),
    ansi: [
        Color::hex(0x282c34), // black
        Color::hex(0xe06c75), // red
        Color::hex(0x98c379), // green
        Color::hex(0xe5c07b), // yellow
        Color::hex(0x61afef), // blue
        Color::hex(0xc678dd), // magenta
        Color::hex(0x56b6c2), // cyan
        Color::hex(0xabb2bf), // white
        Color::hex(0x5c6370), // bright black
        Color::hex(0xe06c75), // bright red
        Color::hex(0x98c379), // bright green
        Color::hex(0xe5c07b), // bright yellow
        Color::hex(0x61afef), // bright blue
        Color::hex(0xc678dd), // bright magenta
        Color::hex(0x56b6c2), // bright cyan
        Color::hex(0xffffff), // bright white
    ],
};

/// From `morhetz/gruvbox`, `terminal_color_*` on the dark background.
pub const GRUVBOX_DARK: TerminalColors = TerminalColors {
    name: "Gruvbox Dark",
    foreground: Color::hex(0xebdbb2),
    background: Color::hex(0x282828),
    cursor: Color::hex(0xebdbb2),
    selection: Color::hex(0x665c54),
    ansi: [
        Color::hex(0x282828), // black
        Color::hex(0xcc241d), // red
        Color::hex(0x98971a), // green
        Color::hex(0xd79921), // yellow
        Color::hex(0x458588), // blue
        Color::hex(0xb16286), // magenta
        Color::hex(0x689d6a), // cyan
        Color::hex(0xa89984), // white
        Color::hex(0x928374), // bright black
        Color::hex(0xfb4934), // bright red
        Color::hex(0xb8bb26), // bright green
        Color::hex(0xfabd2f), // bright yellow
        Color::hex(0x83a598), // bright blue
        Color::hex(0xd3869b), // bright magenta
        Color::hex(0x8ec07c), // bright cyan
        Color::hex(0xebdbb2), // bright white
    ],
};

/// From `morhetz/gruvbox`, `terminal_color_*` on the light background.
pub const GRUVBOX_LIGHT: TerminalColors = TerminalColors {
    name: "Gruvbox Light",
    foreground: Color::hex(0x3c3836),
    background: Color::hex(0xfbf1c7),
    cursor: Color::hex(0x3c3836),
    selection: Color::hex(0xbdae93),
    ansi: [
        Color::hex(0xfbf1c7), // black
        Color::hex(0xcc241d), // red
        Color::hex(0x98971a), // green
        Color::hex(0xd79921), // yellow
        Color::hex(0x458588), // blue
        Color::hex(0xb16286), // magenta
        Color::hex(0x689d6a), // cyan
        Color::hex(0x7c6f64), // white
        Color::hex(0x928374), // bright black
        Color::hex(0x9d0006), // bright red
        Color::hex(0x79740e), // bright green
        Color::hex(0xb57614), // bright yellow
        Color::hex(0x076678), // bright blue
        Color::hex(0x8f3f71), // bright magenta
        Color::hex(0x427b58), // bright cyan
        Color::hex(0x3c3836), // bright white
    ],
};

/// From `altercation/solarized`, the table in its README.
pub const SOLARIZED_DARK: TerminalColors = TerminalColors {
    name: "Solarized Dark",
    foreground: Color::hex(0x839496),
    background: Color::hex(0x002b36),
    cursor: Color::hex(0x839496),
    selection: Color::hex(0x073642),
    ansi: [
        Color::hex(0x073642), // black
        Color::hex(0xdc322f), // red
        Color::hex(0x859900), // green
        Color::hex(0xb58900), // yellow
        Color::hex(0x268bd2), // blue
        Color::hex(0xd33682), // magenta
        Color::hex(0x2aa198), // cyan
        Color::hex(0xeee8d5), // white
        Color::hex(0x002b36), // bright black
        Color::hex(0xcb4b16), // bright red
        Color::hex(0x586e75), // bright green
        Color::hex(0x657b83), // bright yellow
        Color::hex(0x839496), // bright blue
        Color::hex(0x6c71c4), // bright magenta
        Color::hex(0x93a1a1), // bright cyan
        Color::hex(0xfdf6e3), // bright white
    ],
};

/// From `altercation/solarized`, which swaps only the colors that are not in `ansi`.
pub const SOLARIZED_LIGHT: TerminalColors = TerminalColors {
    name: "Solarized Light",
    foreground: Color::hex(0x657b83),
    background: Color::hex(0xfdf6e3),
    cursor: Color::hex(0x657b83),
    selection: Color::hex(0xeee8d5),
    ansi: [
        Color::hex(0x073642), // black
        Color::hex(0xdc322f), // red
        Color::hex(0x859900), // green
        Color::hex(0xb58900), // yellow
        Color::hex(0x268bd2), // blue
        Color::hex(0xd33682), // magenta
        Color::hex(0x2aa198), // cyan
        Color::hex(0xeee8d5), // white
        Color::hex(0x002b36), // bright black
        Color::hex(0xcb4b16), // bright red
        Color::hex(0x586e75), // bright green
        Color::hex(0x657b83), // bright yellow
        Color::hex(0x839496), // bright blue
        Color::hex(0x6c71c4), // bright magenta
        Color::hex(0x93a1a1), // bright cyan
        Color::hex(0xfdf6e3), // bright white
    ],
};

/// From `catppuccin/palette`, `ansiColors`.
pub const CATPPUCCIN_MOCHA: TerminalColors = TerminalColors {
    name: "Catppuccin Mocha",
    foreground: Color::hex(0xcdd6f4),
    background: Color::hex(0x1e1e2e),
    cursor: Color::hex(0xcdd6f4),
    selection: Color::hex(0x3b3d4f),
    ansi: [
        Color::hex(0x45475a), // black
        Color::hex(0xf38ba8), // red
        Color::hex(0xa6e3a1), // green
        Color::hex(0xf9e2af), // yellow
        Color::hex(0x89b4fa), // blue
        Color::hex(0xf5c2e7), // magenta
        Color::hex(0x94e2d5), // cyan
        Color::hex(0xa6adc8), // white
        Color::hex(0x585b70), // bright black
        Color::hex(0xf37799), // bright red
        Color::hex(0x89d88b), // bright green
        Color::hex(0xebd391), // bright yellow
        Color::hex(0x74a8fc), // bright blue
        Color::hex(0xf2aede), // bright magenta
        Color::hex(0x6bd7ca), // bright cyan
        Color::hex(0xbac2de), // bright white
    ],
};

/// From `catppuccin/palette`, `ansiColors`.
pub const CATPPUCCIN_LATTE: TerminalColors = TerminalColors {
    name: "Catppuccin Latte",
    foreground: Color::hex(0x4c4f69),
    background: Color::hex(0xeff1f5),
    cursor: Color::hex(0x4c4f69),
    selection: Color::hex(0xcccfd8),
    ansi: [
        Color::hex(0x5c5f77), // black
        Color::hex(0xd20f39), // red
        Color::hex(0x40a02b), // green
        Color::hex(0xdf8e1d), // yellow
        Color::hex(0x1e66f5), // blue
        Color::hex(0xea76cb), // magenta
        Color::hex(0x179299), // cyan
        Color::hex(0xacb0be), // white
        Color::hex(0x6c6f85), // bright black
        Color::hex(0xde293e), // bright red
        Color::hex(0x49af3d), // bright green
        Color::hex(0xeea02d), // bright yellow
        Color::hex(0x456eff), // bright blue
        Color::hex(0xfe85d8), // bright magenta
        Color::hex(0x2d9fa8), // bright cyan
        Color::hex(0xbcc0cc), // bright white
    ],
};

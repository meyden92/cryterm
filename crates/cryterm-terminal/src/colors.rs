//! CryTerm's fixed dark color scheme.

use alacritty_terminal::{
    term::color::Colors,
    vte::ansi::{Color, NamedColor, Rgb},
};
use cryterm_ui::tokens;

const FOREGROUND: Rgb = rgb(tokens::TEXT);
const BACKGROUND: Rgb = rgb(tokens::SURFACE);
/// The background of selected text.
pub(crate) const SELECTION: Rgb = rgb(tokens::TERMINAL_SELECTION);

const fn rgb(color: tokens::Color) -> Rgb {
    let [_, r, g, b] = color.to_hex().to_be_bytes();
    Rgb { r, g, b }
}

/// The color to draw for `color`, where `changed` holds what the running
/// program has redefined.
pub(crate) fn resolve(color: Color, changed: &Colors) -> Rgb {
    match color {
        Color::Spec(rgb) => rgb,
        Color::Indexed(index) => resolve_index(index.into(), changed),
        Color::Named(name) => resolve_index(name as usize, changed),
    }
}

/// Like [`resolve`], for an index into the table of [`Colors`].
pub(crate) fn resolve_index(index: usize, changed: &Colors) -> Rgb {
    changed[index].unwrap_or_else(|| default_color(index))
}

pub(crate) fn dim(color: Rgb) -> Rgb {
    color * 0.66
}

fn default_color(index: usize) -> Rgb {
    const DIM_BLACK: usize = NamedColor::DimBlack as usize;
    const DIM_WHITE: usize = NamedColor::DimWhite as usize;
    match index {
        0..=15 => rgb(tokens::ANSI[index]),
        // The 6 x 6 x 6 color cube, then 24 grays, both as defined by xterm.
        16..=231 => {
            let level = |step: usize| if step == 0 { 0 } else { 55 + 40 * step as u8 };
            let index = index - 16;
            Rgb {
                r: level(index / 36),
                g: level(index / 6 % 6),
                b: level(index % 6),
            }
        }
        232..=255 => {
            let gray = 8 + 10 * (index - 232) as u8;
            Rgb {
                r: gray,
                g: gray,
                b: gray,
            }
        }
        DIM_BLACK..=DIM_WHITE => dim(rgb(tokens::ANSI[index - DIM_BLACK])),
        _ if index == NamedColor::Background as usize => BACKGROUND,
        _ if index == NamedColor::DimForeground as usize => dim(FOREGROUND),
        _ => FOREGROUND,
    }
}

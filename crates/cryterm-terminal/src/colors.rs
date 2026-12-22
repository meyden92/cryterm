//! CryTerm's fixed dark color scheme.

use alacritty_terminal::{
    term::color::Colors,
    vte::ansi::{Color, NamedColor, Rgb},
};

const FOREGROUND: Rgb = hex(0xd4d7dd);
const BACKGROUND: Rgb = hex(0x16181d);
/// The background of selected text.
pub(crate) const SELECTION: Rgb = hex(0x3b4a66);

const ANSI: [Rgb; 16] = [
    hex(0x2b2f38), // black
    hex(0xe5616c), // red
    hex(0x8cc570), // green
    hex(0xe3b765), // yellow
    hex(0x61a8ef), // blue
    hex(0xc57bdb), // magenta
    hex(0x55b8c4), // cyan
    hex(0xb9bec9), // white
    hex(0x6b7280), // bright black
    hex(0xff7f89), // bright red
    hex(0xa9e08c), // bright green
    hex(0xffd484), // bright yellow
    hex(0x84c1ff), // bright blue
    hex(0xdf9bf2), // bright magenta
    hex(0x77d8e3), // bright cyan
    hex(0xffffff), // bright white
];

const fn hex(rgb: u32) -> Rgb {
    let [_, r, g, b] = rgb.to_be_bytes();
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
        0..=15 => ANSI[index],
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
        DIM_BLACK..=DIM_WHITE => dim(ANSI[index - DIM_BLACK]),
        _ if index == NamedColor::Background as usize => BACKGROUND,
        _ if index == NamedColor::DimForeground as usize => dim(FOREGROUND),
        _ => FOREGROUND,
    }
}

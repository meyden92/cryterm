use std::borrow::Cow;

use gpui_kit::App;

/// The family names that the font files carry.
pub(crate) const INTERFACE: &str = "Hanken Grotesk";
/// The embedded font of the terminal, which every device has.
pub const TERMINAL_FONT: &str = "JetBrains Mono";

macro_rules! embed {
    ($($file:literal),* $(,)?) => {
        vec![$(Cow::Borrowed(include_bytes!(concat!("../fonts/", $file)).as_slice())),*]
    };
}

pub(crate) fn load(cx: &App) {
    let fonts = embed![
        "hanken-grotesk/HankenGrotesk-Regular.ttf",
        "hanken-grotesk/HankenGrotesk-Medium.ttf",
        "hanken-grotesk/HankenGrotesk-SemiBold.ttf",
        "jetbrains-mono/JetBrainsMono-Regular.ttf",
        "jetbrains-mono/JetBrainsMono-Bold.ttf",
        "jetbrains-mono/JetBrainsMono-Italic.ttf",
        "jetbrains-mono/JetBrainsMono-BoldItalic.ttf",
    ];
    cx.text_system()
        .add_fonts(fonts)
        .expect("the embedded fonts are valid");
}

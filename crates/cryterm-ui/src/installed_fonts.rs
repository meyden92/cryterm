use std::sync::{Arc, OnceLock};

use gpui_kit::{App, AppContext, Global, SharedString, Task, TextSystem, font, px};

use crate::TERMINAL_FONT;

/// The font families on this device. A global, so that a test can bring its own.
pub struct InstalledFonts(Source);

enum Source {
    System {
        text_system: Arc<TextSystem>,
        families: OnceLock<Vec<String>>,
        fixed_width: Arc<OnceLock<Vec<SharedString>>>,
    },
    Fixed(Vec<SharedString>),
}

impl Global for InstalledFonts {}

impl InstalledFonts {
    pub(crate) fn of_system(cx: &App) -> Self {
        Self(Source::System {
            text_system: cx.text_system().clone(),
            families: OnceLock::new(),
            fixed_width: Arc::default(),
        })
    }

    /// Only these families are installed, and all of them have a fixed width.
    pub fn fixed(mut families: Vec<SharedString>) -> Self {
        families.sort_unstable();
        Self(Source::Fixed(families))
    }

    /// Whether this family can be used on this device. GPUI replaces any other
    /// one without a word, even by one whose width is not fixed.
    pub fn has(&self, family: &str) -> bool {
        family == TERMINAL_FONT
            || match &self.0 {
                Source::System {
                    text_system,
                    families,
                    ..
                } => families
                    .get_or_init(|| text_system.all_font_names())
                    .iter()
                    .any(|installed| installed == family),
                Source::Fixed(families) => families.iter().any(|installed| installed == family),
            }
    }

    /// All families with a fixed width, sorted. They are measured once, in the
    /// background.
    pub fn fixed_width(&self, cx: &App) -> Task<Vec<SharedString>> {
        match &self.0 {
            Source::System {
                text_system,
                fixed_width,
                ..
            } => {
                let (text_system, fixed_width) = (text_system.clone(), fixed_width.clone());
                cx.background_spawn(async move {
                    fixed_width.get_or_init(|| measure(&text_system)).clone()
                })
            }
            Source::Fixed(families) => Task::ready(families.clone()),
        }
    }
}

/// Some of the families that GPUI falls back to. Without any fallback it panics
/// about a family that does not load.
const FALLBACKS: [&str; 8] = [
    "Helvetica",
    "Segoe UI",
    "Ubuntu",
    "Adwaita Sans",
    "Cantarell",
    "Noto Sans",
    "DejaVu Sans",
    "Arial",
];

fn measure(text_system: &TextSystem) -> Vec<SharedString> {
    let families = text_system.all_font_names();
    let has_fallback = families
        .iter()
        .any(|family| FALLBACKS.contains(&family.as_str()));
    if !has_fallback {
        return Vec::new();
    }
    families
        .into_iter()
        .map(SharedString::from)
        .filter(|family| has_fixed_width(family, text_system))
        .collect()
}

fn has_fixed_width(family: &SharedString, text_system: &TextSystem) -> bool {
    // GPUI replaces a family that does not load by another one.
    let id = text_system.resolve_font(&font(family.clone()));
    let loaded = text_system
        .get_font_for_id(id)
        .is_some_and(|font| font.family == *family);
    // Large, so that no difference is lost to rounding.
    let width = |character| {
        let advance = text_system.advance(id, px(1000.), character);
        advance.ok().map(|size| size.width)
    };
    let narrow = width('i');
    loaded && narrow.is_some() && narrow == width('W') && narrow == width('0')
}

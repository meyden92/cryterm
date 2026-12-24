use std::rc::Rc;

use gpui_kit::{
    App, SharedString,
    component::{Theme, ThemeConfig, ThemeMode},
};

use crate::{
    fonts,
    tokens::{self, Color},
};

/// Applies the only theme, whatever the appearance of the system.
pub(crate) fn apply(cx: &mut App) {
    let config = Rc::new(config());
    // Loads the dark colors of GPUI Kit for source code, which the config leaves
    // out. Once the config is applied, this would load that one instead.
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |theme| {
        theme.apply_config(&config);
        // Otherwise selected rows get a color that is hard to tell from the background.
        theme.list.active_highlight = false;
    });
}

/// GPUI Kit derives every color that is left out from these.
fn config() -> ThemeConfig {
    let mut config = ThemeConfig::default();
    config.name = "CryTerm".into();
    config.mode = ThemeMode::Dark;
    config.font_family = Some(fonts::INTERFACE.into());
    config.font_size = Some(tokens::FONT_SIZE_L.into());
    config.mono_font_family = Some(fonts::TERMINAL_FONT.into());
    config.mono_font_size = Some(tokens::FONT_SIZE_M.into());
    config.radius = Some(f32::from(tokens::RADIUS_S) as usize);
    config.radius_lg = Some(f32::from(tokens::RADIUS_L) as usize);

    let colors = &mut config.colors;
    colors.background = color(tokens::BACKGROUND);
    colors.foreground = color(tokens::TEXT);
    colors.border = color(tokens::BORDER);
    colors.input = color(tokens::BORDER_STRONG);
    colors.muted = color(tokens::RAISED);
    colors.muted_foreground = color(tokens::TEXT_MUTED);
    colors.primary = color(tokens::TEXT);
    colors.primary_foreground = color(tokens::SURFACE);
    colors.secondary = color(tokens::RAISED);
    colors.secondary_hover = color(tokens::HOVER);
    colors.accent = color(tokens::HOVER);
    colors.sidebar = color(tokens::SURFACE);
    colors.tab_active = color(tokens::RAISED);
    colors.tab_foreground = color(tokens::TEXT_MUTED);
    colors.popover = color(tokens::SURFACE);
    colors.danger = color(tokens::DANGER);
    colors.ring = color(tokens::TEXT);
    config
}

fn color(color: Color) -> Option<SharedString> {
    Some(format!("#{:06x}", color.to_hex()).into())
}

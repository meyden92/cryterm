use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, Window,
    assets::IconName,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        menu::{DropdownMenu, PopupMenuItem},
    },
    prelude::*,
};

/// Lets the button at the end of a field offer names that exist already. `None` if
/// there are none.
pub(crate) fn suggestions(
    button: Button,
    names: impl Fn(&App) -> Vec<String> + 'static,
    choose: impl Fn(String, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Option<AnyElement> {
    if names(cx).is_empty() {
        return None;
    }
    let choose = Rc::new(choose);
    let menu = button
        .ghost()
        .xsmall()
        .icon(IconName::ChevronDown)
        .dropdown_menu(move |menu, _, cx| {
            let items = names(cx).into_iter().map(|name| {
                let choose = choose.clone();
                PopupMenuItem::new(name.clone())
                    .on_click(move |_, window, cx| choose(name.clone(), window, cx))
            });
            items.fold(menu.scrollable(true), |menu, item| menu.item(item))
        });
    Some(menu.into_any_element())
}

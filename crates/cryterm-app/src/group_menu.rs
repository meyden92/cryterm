use gpui_kit::{
    App, ClickEvent, IntoElement, Window,
    assets::IconName,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        menu::{DropdownMenu, PopupMenuItem},
    },
};

/// The menu beside the heading of a Group. `own` makes what only one kind of entry has.
pub(crate) fn group_menu(
    index: usize,
    group: String,
    rename: impl Fn(String, &mut Window, &mut App) + Clone + 'static,
    own: impl Fn() -> Vec<PopupMenuItem> + 'static,
    dissolve: impl Fn(String, &mut App) + Clone + 'static,
) -> impl IntoElement {
    Button::new(("group-menu", index))
        .ghost()
        .xsmall()
        .icon(IconName::Ellipsis)
        .accessibility_label(format!("Group {group}"))
        .dropdown_menu(move |menu, _, _| {
            let rename = {
                let (rename, group) = (rename.clone(), group.clone());
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    let (rename, group) = (rename.clone(), group.clone());
                    // The menu closes first and gives the keyboard back.
                    window.defer(cx, move |window, cx| rename(group, window, cx));
                }
            };
            let dissolve = {
                let (dissolve, group) = (dissolve.clone(), group.clone());
                move |_: &ClickEvent, _: &mut Window, cx: &mut App| dissolve(group.clone(), cx)
            };
            let menu = menu.item(PopupMenuItem::new("Rename").on_click(rename));
            let menu = own().into_iter().fold(menu, |menu, item| menu.item(item));
            menu.item(PopupMenuItem::new("Dissolve").on_click(dissolve))
        })
}

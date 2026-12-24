use cryterm_ui::TagChip;
use gpui_kit::{
    App, ClickEvent, IntoElement, WeakEntity, Window,
    component::menu::{ContextMenuExt, PopupMenuItem},
    div,
    prelude::*,
};

use crate::{first_click::first_click, hosts_area::HostsArea};

/// A Tag that filters the Hosts with a click, and that has a menu to change it on
/// all of them.
pub(crate) fn tag_chip(
    index: usize,
    tag: &str,
    is_tab_stop: bool,
    area: WeakEntity<HostsArea>,
) -> impl IntoElement + use<> {
    let tag = tag.to_owned();
    let filter = {
        let (area, tag) = (area.clone(), tag.clone());
        first_click(move |_, cx| {
            // The Area lives as long as the window.
            let _ = area.update(cx, |area, cx| area.filter_by_tag(&tag, cx));
        })
    };
    let chip = TagChip::new(("tag", index), tag.clone()).on_click(filter);
    div()
        .id(("tag-menu", index))
        .flex()
        .min_w_0()
        .child(match is_tab_stop {
            true => chip.tab_stop(),
            false => chip,
        })
        .context_menu(move |menu, _, _| {
            let rename = {
                let (area, tag) = (area.clone(), tag.clone());
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    let (area, tag) = (area.clone(), tag.clone());
                    // The menu closes first and gives the keyboard back.
                    window.defer(cx, move |window, cx| {
                        let _ = area.update(cx, |area, cx| {
                            area.ask_for_tag_name(tag, window, cx);
                        });
                    });
                }
            };
            let remove = {
                let (area, tag) = (area.clone(), tag.clone());
                move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    let _ = area.update(cx, |area, cx| area.change_tag(&tag, None, cx));
                }
            };
            menu.item(PopupMenuItem::new("Rename tag").on_click(rename))
                .item(PopupMenuItem::new("Remove from all hosts").on_click(remove))
        })
}

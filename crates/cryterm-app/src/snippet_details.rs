use cryterm_ui::{DetailList, SectionHeading, tokens};
use cryterm_vault::Snippet;
use gpui_kit::{App, Div, Entity, Pixels, Window, component::button::Button, div, prelude::*, px};

use crate::{
    command_text::{FirstShown, whole_command},
    first_click::first_click,
    side_panel::{section, sections},
    snippets_area::SnippetsArea,
    variables,
};

/// Leaves the buttons in reach in the smallest window, however long the command is.
const COMMAND_MAX_HEIGHT: Pixels = px(200.);

/// What the side panel shows about the selected Snippet.
pub(crate) fn snippet_details(
    snippet: &Snippet,
    area: &Entity<SnippetsArea>,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let group = snippet.group.clone();
    let group = group.map(|group| {
        DetailList::new("snippet-details")
            .row("Group", group)
            .truncated()
    });
    let command = whole_command(
        "snippet-command",
        &format!("{:?}", snippet.id),
        &snippet.command,
        COMMAND_MAX_HEIGHT,
        FirstShown::Start,
        window,
        cx,
    );
    let defaults = variables(&snippet.command).into_iter();
    let defaults = defaults.filter_map(|name| Some((name, snippet.defaults.get(name)?)));
    let mut defaults = defaults.peekable();
    let defaults = defaults.peek().is_some().then(|| {
        let list = DetailList::new("snippet-defaults")
            .terminal_font()
            .truncated();
        let list = defaults.fold(list, |list, (name, value)| {
            list.row(name.to_owned(), value.clone())
        });
        section("defaults-heading", "Default values").child(list)
    });
    let run = area.clone();
    let edit = area.clone();
    let delete = area.clone();
    sections()
        .child(SectionHeading::new(
            "side-panel-snippet",
            snippet.name.clone(),
        ))
        .children(group)
        .child(command)
        .children(defaults)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(tokens::SPACE_S)
                .child(
                    Button::new("run-on-hosts")
                        .label("Run on hosts…")
                        .on_click(first_click(move |window, cx| {
                            run.update(cx, |area, cx| area.run_on_hosts(window, cx));
                        })),
                )
                .child(
                    Button::new("edit-snippet")
                        .label("Edit")
                        .on_click(first_click(move |window, cx| {
                            edit.update(cx, |area, cx| area.edit(window, cx));
                        })),
                )
                .child(
                    Button::new("delete-snippet")
                        .label("Delete")
                        .on_click(first_click(move |_, cx| {
                            delete.update(cx, SnippetsArea::delete);
                        })),
                ),
        )
}

use cryterm_ui::{DetailList, SectionHeading, tokens};
use cryterm_vault::Workspace;
use gpui_kit::{
    App, Div, Entity, Window,
    component::button::{Button, ButtonVariants},
    div,
    prelude::*,
};

use crate::{
    AreaContext, Command, Run, first_click::first_click, hosts_area::HostsArea,
    side_panel::sections,
};

/// What the side panel shows about the selected Workspace.
pub(crate) fn workspace_details(
    workspace: &Workspace,
    area: &Entity<HostsArea>,
    context: &AreaContext,
    cx: &App,
) -> Div {
    let terminals = context.workspaces.read(cx).terminals(workspace, cx);
    let open = Command::OpenWorkspace(workspace.id);
    let (rename, delete) = (area.clone(), area.clone());
    let (id, name) = (workspace.id, workspace.name.clone());
    let buttons = div()
        .flex()
        .flex_col()
        .gap(tokens::SPACE_S)
        .child(
            Button::new("open-workspace")
                .primary()
                .label("Open")
                .on_click(first_click(move |window: &mut Window, cx: &mut App| {
                    window.dispatch_action(Box::new(Run(open.clone())), cx);
                })),
        )
        .child(
            Button::new("rename-workspace")
                .label("Rename")
                .on_click(first_click(move |window, cx| {
                    rename.update(cx, |area, cx| area.rename_workspace(id, window, cx));
                })),
        )
        .child(
            Button::new("delete-workspace")
                .label("Delete")
                .on_click(first_click(move |_, cx| {
                    delete.update(cx, |area, cx| area.delete_workspace(id, cx));
                })),
        );
    sections()
        .child(SectionHeading::new("side-panel-workspace", name))
        .child(DetailList::new("workspace-details").row("Terminals", terminals.join(", ")))
        .child(buttons)
}

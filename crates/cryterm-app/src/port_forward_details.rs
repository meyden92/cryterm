use cryterm_ui::{DetailList, SectionHeading, tokens};
use cryterm_vault::PortForward;
use gpui_kit::{App, Context, Div, Entity, Window, component::button::Button, div, prelude::*};

use crate::{
    AreaContext,
    first_click::first_click,
    forwarding_area::ForwardingArea,
    port_forwards::{destination, kind, listens_on},
    side_panel::sections,
};

/// What the side panel shows about the selected Port Forward.
pub(crate) fn port_forward_details(
    forward: &PortForward,
    area: &Entity<ForwardingArea>,
    context: &AreaContext,
    cx: &App,
) -> Div {
    let hosts = context.hosts.read(cx);
    let host = hosts.jump_host_name(forward.host, cx).unwrap_or_default();
    let reconnects = match forward.reconnects {
        true => "On",
        false => "Off",
    };
    let details = DetailList::new("port-forward-details")
        .row("Kind", kind(&forward.rule))
        .row("Listens on", listens_on(&forward.rule, &host))
        .row("Destination", destination(&forward.rule))
        .row("Host", host)
        .row("Reconnect automatically", reconnects);
    let button = |id, label, act: fn(&mut ForwardingArea, &mut Window, &mut Context<_>)| {
        let area = area.clone();
        let act = move |window: &mut Window, cx: &mut App| {
            area.update(cx, |area, cx| act(area, window, cx));
        };
        Button::new(id).label(label).on_click(first_click(act))
    };
    sections()
        .child(SectionHeading::new(
            "side-panel-port-forward",
            forward.name.clone(),
        ))
        .child(details)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(tokens::SPACE_S)
                .child(button("edit-port-forward", "Edit", ForwardingArea::edit))
                .child(button(
                    "duplicate-port-forward",
                    "Duplicate",
                    ForwardingArea::duplicate,
                ))
                .child(button("delete-port-forward", "Delete", |area, _, cx| {
                    area.delete(cx);
                })),
        )
}

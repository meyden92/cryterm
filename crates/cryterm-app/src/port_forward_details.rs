use cryterm_ui::{DetailList, LiveDot, SectionHeading, tokens};
use cryterm_vault::{PortForward, PortForwardId};
use gpui_kit::{
    App, Context, Div, Entity, Role, TestSupportExt, Window,
    component::{
        Disableable,
        button::{Button, ButtonVariants},
    },
    div,
    prelude::*,
};

use crate::{
    AreaContext, Command, ForwardState, PortForwards, Run,
    first_click::first_click,
    forward_activity::activity_details,
    forwarding_area::ForwardingArea,
    hosts_area::production_mark,
    port_forwards::{destination, kind, listens_on},
    side_panel::sections,
};

/// The button that starts a Port Forward or stops one that goes on.
pub(crate) fn toggle_text(goes_on: bool) -> &'static str {
    match goes_on {
        true => "Stop",
        false => "Start",
    }
}

/// What it does right now, and why.
fn state_section(id: PortForwardId, forwards: &PortForwards, cx: &App) -> Div {
    let state = forwards.state(id);
    let is_running = matches!(state, ForwardState::Running { .. });
    let reason = match state {
        ForwardState::Reconnecting { reason } => Some(reason.clone()),
        _ => None,
    };
    let outdated = forwards.is_outdated(id, cx);
    let outdated = outdated.then(|| "Changes count from the next start.".to_owned());
    div()
        .flex()
        .flex_col()
        .gap(tokens::SPACE_XS)
        .text_color(tokens::TEXT_MUTED)
        .child(
            div()
                .flex()
                .items_center()
                .gap(tokens::SPACE_S)
                .when(is_running, |state| state.child(LiveDot::new("live")))
                .child(text("port-forward-state", state.text(cx))),
        )
        .children(reason.map(|reason| text("port-forward-reason", reason)))
        .children(outdated.map(|outdated| text("port-forward-outdated", outdated)))
}

fn text(id: &'static str, text: String) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .role(Role::Label)
        .aria_label(text.clone())
        .min_w_0()
        .child(text)
}

fn run_buttons(id: PortForwardId, context: &AreaContext, cx: &App) -> Div {
    let forwards = context.port_forwards.read(cx);
    let state = forwards.state(id);
    let goes_on = state.goes_on();
    let obstacle = forwards.obstacle(id, cx).filter(|_| !goes_on);
    let toggle = Button::new("toggle-port-forward")
        .primary()
        .label(toggle_text(goes_on))
        .disabled(obstacle.is_some())
        .on_click(first_click(move |window, cx| {
            window.dispatch_action(Box::new(Run(Command::TogglePortForward(id))), cx);
        }));
    let show_host_keys = forwards.distrusted_host(id).map(|host| {
        let command = Command::show_host_keys(host);
        Button::new("show-host-keys")
            .label("Show host keys")
            .on_click(first_click(move |window, cx| {
                window.dispatch_action(Box::new(Run(command.clone())), cx);
            }))
    });
    let dismiss = matches!(state, ForwardState::Ended { .. }).then(|| {
        let forwards = context.port_forwards.clone();
        Button::new("dismiss-port-forward")
            .label("Dismiss")
            .on_click(first_click(move |_, cx| {
                forwards.update(cx, |forwards, cx| forwards.dismiss(id, cx));
            }))
    });
    div()
        .flex()
        .flex_col()
        .gap(tokens::SPACE_S)
        .child(toggle)
        .children(obstacle.map(|obstacle| {
            div()
                .text_color(tokens::TEXT_MUTED)
                .child(text("start-obstacle", obstacle.to_string()))
        }))
        .children(show_host_keys)
        .children(dismiss)
}

/// What the side panel shows about the selected Port Forward.
pub(crate) fn port_forward_details(
    forward: &PortForward,
    area: &Entity<ForwardingArea>,
    context: &AreaContext,
    cx: &App,
) -> Div {
    let forwards = context.port_forwards.read(cx);
    let host = forwards.host_name(forward, cx);
    let reconnects = match forward.reconnects {
        true => "On",
        false => "Off",
    };
    let details = DetailList::new("port-forward-details")
        .row("Kind", kind(&forward.rule))
        .row("Listens on", listens_on(&forward.rule, &host))
        .row("Destination", destination(&forward.rule))
        .row("Host", host.clone())
        .row("Reconnect automatically", reconnects);
    let button = |id, label, act: fn(&mut ForwardingArea, &mut Window, &mut Context<_>)| {
        let area = area.clone();
        let act = move |window: &mut Window, cx: &mut App| {
            area.update(cx, |area, cx| act(area, window, cx));
        };
        Button::new(id).label(label).on_click(first_click(act))
    };
    sections()
        .child(
            div()
                .flex()
                .flex_col()
                .gap(tokens::SPACE_XS)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(tokens::SPACE_S)
                        .child(div().flex_1().min_w_0().child(SectionHeading::new(
                            "side-panel-port-forward",
                            forward.name.clone(),
                        )))
                        .children(production_mark(forward.host, context.hosts.read(cx), cx)),
                )
                .child(state_section(forward.id, forwards, cx)),
        )
        .child(run_buttons(forward.id, context, cx))
        .child(details)
        .children(
            forwards
                .activity(forward.id)
                .map(|activity| activity_details(&activity, &host)),
        )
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

use cryterm_ui::{
    DetailList, EmptyState, LiveDot, MonitorTile, SectionHeading, TruncatedText, tokens,
};
use cryterm_vault::{Host, HostId};
use gpui_kit::{
    App, Entity, Hsla, IntoElement, RenderOnce, Role, SharedString, TestSupportExt, Window,
    component::{
        Disableable,
        button::{Button, ButtonVariants},
        scroll::ScrollableElement,
    },
    div,
    prelude::*,
};

use crate::{
    AreaContext, Command, Run, SessionState, SessionTab, first_click::first_click,
    hosts_area::HostsArea, key_details::key_details, keys_area::KeysArea,
    monitor_tile::monitor_tile, running_time::live_for,
};

/// What the side panel is about.
pub enum Subject {
    /// The Host that is selected there, if there is one, or the form for one.
    Host(Entity<HostsArea>),
    /// The Session whose tab is shown.
    Session(Entity<SessionTab>),
    /// The key that is selected there, if there is one.
    Key(Entity<KeysArea>),
}

/// Shows the details of a Host or a key beside the content of the window.
#[derive(IntoElement)]
pub struct SidePanel {
    context: AreaContext,
    subject: Subject,
}

impl SidePanel {
    pub fn new(context: AreaContext, subject: Subject) -> Self {
        Self { context, subject }
    }

    pub(crate) fn host(&self, cx: &App) -> Option<Host> {
        match &self.subject {
            Subject::Host(area) => area.read(cx).selected_host(cx).cloned(),
            Subject::Session(tab) => Some(tab.read(cx).host().clone()),
            Subject::Key(_) => None,
        }
    }

    /// The connected Session that the panel is about, if there is one.
    fn live_session(&self, host: HostId, cx: &App) -> Option<Entity<SessionTab>> {
        match &self.subject {
            Subject::Host(_) => self
                .context
                .sessions
                .read(cx)
                .live_session(host, cx)
                .cloned(),
            Subject::Session(tab) => {
                (tab.read(cx).state() == SessionState::Connected).then(|| tab.clone())
            }
            Subject::Key(_) => None,
        }
    }

    /// The title of the live Session, if the Host has others that could be meant.
    fn ambiguous_title(&self, live: &Entity<SessionTab>, cx: &App) -> Option<SharedString> {
        let Subject::Host(_) = self.subject else {
            return None;
        };
        let live = live.read(cx);
        let tabs = self.context.sessions.read(cx).live(cx);
        let is_ambiguous = tabs
            .filter(|tab| tab.read(cx).host().id == live.host().id)
            .nth(1)
            .is_some();
        is_ambiguous.then(|| live.title())
    }

    /// The connected Sessions besides the one whose tab is shown, if there are any.
    fn also_live(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let Subject::Session(shown) = &self.subject else {
            return None;
        };
        let sessions = &self.context.sessions;
        let others = sessions.read(cx).live(cx).filter(|tab| *tab != shown);
        let tiles = others.filter_map(|tab| monitor_tile(tab, sessions, cx));
        let tiles: Vec<_> = tiles.map(MonitorTile::compact).collect();
        if tiles.is_empty() {
            return None;
        }
        let list = div()
            .id("also-live")
            .role(Role::ListBox)
            .aria_label("Also live")
            .flex()
            .flex_col()
            .gap(tokens::SPACE_S)
            .children(tiles);
        let scroll_area = div()
            .flex_1()
            .min_h_0()
            // As wide as the panel, so that the scrollbar covers no tile and the
            // focus ring is not cut off.
            .mx(-tokens::SPACE_L)
            .px(tokens::SPACE_L)
            .py(tokens::SPACE_XS)
            .child(list)
            .overflow_y_scrollbar();
        let section = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_XS)
            .child(SectionHeading::new("also-live-heading", "Also live").nested())
            .child(scroll_area);
        Some(section)
    }

    fn actions(
        self,
        host: Host,
        live: Option<Entity<SessionTab>>,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<Button> {
        // In the Vault the main button changes with the state of the Session, but
        // always leads to it, so it keeps the keyboard. "Disconnect" never gets it
        // that way: a press of Enter for another button must not end a Session.
        // In a tab the terminal gets the keyboard of a button that is gone.
        let main_focus = matches!(self.subject, Subject::Host(_)).then(|| {
            let focus = window.use_keyed_state("main-button", cx, |_, cx| cx.focus_handle());
            focus.read(cx).clone()
        });
        let obstacle = self.context.sessions.read(cx).obstacle(&host, cx);
        let on_main = |button: Button| button.when_some(main_focus.as_ref(), Button::track_focus);
        let mut actions = Vec::new();
        let Some(tab) = live else {
            // In its own tab, a Session that is being connected needs nothing.
            let can_connect = match &self.subject {
                Subject::Host(_) => true,
                Subject::Session(tab) => tab.read(cx).has_ended(),
                Subject::Key(_) => false,
            };
            if can_connect {
                let connect = Button::new("connect")
                    .primary()
                    .label("Connect")
                    .disabled(obstacle.is_some())
                    .on_click(first_click(move |window, cx| {
                        self.context
                            .sessions
                            .update(cx, |sessions, cx| sessions.connect(&host, window, cx));
                    }));
                actions.push(on_main(connect));
            }
            return actions;
        };
        if let Subject::Host(_) = self.subject {
            let id = tab.entity_id();
            let open = Button::new("open-terminal")
                .primary()
                .label("Open terminal")
                .on_click(first_click(move |window, cx| {
                    self.context
                        .sessions
                        .update(cx, |sessions, cx| sessions.show(Some(id), window, cx));
                }));
            actions.push(on_main(open));
        }
        let own_focus = window.use_keyed_state("disconnect-button", cx, |_, cx| cx.focus_handle());
        let own_focus = own_focus.read(cx).clone();
        let disconnect = Button::new("disconnect")
            .label("Disconnect")
            .track_focus(&own_focus)
            .on_click(first_click(move |window, cx| {
                tab.read(cx).disconnect();
                // This button is about to go.
                if let Some(main) = &main_focus
                    && own_focus.is_focused(window)
                {
                    main.focus(window, cx);
                }
            }));
        actions.push(disconnect);
        actions
    }
}

impl RenderOnce for SidePanel {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let panel = div()
            .id("side-panel")
            .test_support()
            .role(Role::Complementary)
            .aria_label("Side panel")
            .w(tokens::SIDE_PANEL_WIDTH)
            .h_full()
            .flex_shrink_0()
            .p(tokens::SPACE_L)
            .flex()
            .flex_col()
            .gap(tokens::SPACE_L)
            .border_l_1()
            .border_color(tokens::BORDER)
            .bg(Hsla::from(tokens::SURFACE))
            .text_size(tokens::FONT_SIZE_M);
        if let Subject::Key(area) = &self.subject {
            return panel.child(key_details(area, cx));
        }
        if let Subject::Host(area) = &self.subject
            && let Some(form) = area.read(cx).form()
        {
            return panel.child(form.clone());
        }
        let Some(host) = self.host(cx) else {
            return panel.child(EmptyState::new(
                "no-host-selected",
                "No host selected",
                "Select a host to see its details.",
            ));
        };
        let live = self.live_session(host.id, cx);
        let status = live.as_ref().and_then(|tab| {
            let running_since = running_since(tab, cx)?;
            let title = self.ambiguous_title(tab, cx);
            let status = div()
                .flex()
                .gap(tokens::SPACE_S)
                .children(title.map(|title| TruncatedText::new("live-session", title)))
                .child(running_since);
            Some(status)
        });
        let also_live = self.also_live(cx);
        let sessions = self.context.sessions.read(cx);
        let has_session = sessions.has_session(host.id, cx);
        let hosts = self.context.hosts.read(cx);
        let no_access = hosts.access(&host, cx).err();
        let obstacle = no_access.map(|obstacle| {
            let text = obstacle.to_string();
            div()
                .id("connect-obstacle")
                .test_support()
                .role(Role::Label)
                .aria_label(text.clone())
                .text_color(tokens::TEXT_MUTED)
                .child(text)
        });
        let edit = match &self.subject {
            Subject::Host(area) => Some(edit_buttons(area)),
            Subject::Session(_) | Subject::Key(_) => None,
        };
        let open_another = has_session.then(|| {
            Button::new("open-another-session")
                .label("Open another session")
                .disabled(no_access.is_some())
                .on_click(first_click(|window, cx| {
                    window.dispatch_action(Box::new(Run(Command::OpenAnotherSession)), cx);
                }))
        });
        panel
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(tokens::SPACE_XS)
                    .child(SectionHeading::new("side-panel-host", host.name.clone()))
                    .children(status),
            )
            .child(
                DetailList::new("host-details")
                    .row("Address", host.address.clone())
                    .row("Port", host.port.to_string())
                    .row("User", hosts.user(&host, cx))
                    .row("Key", hosts.key_name(&host, cx))
                    .truncated(),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(tokens::SPACE_S)
                    .children(self.actions(host, live, window, cx))
                    .children(open_another)
                    .children(obstacle)
                    .children(edit.into_iter().flatten()),
            )
            .children(also_live)
    }
}

fn edit_buttons(area: &Entity<HostsArea>) -> [Button; 2] {
    let edit = {
        let area = area.clone();
        move |window: &mut Window, cx: &mut App| area.update(cx, |area, cx| area.edit(window, cx))
    };
    let delete = {
        let area = area.clone();
        move |_: &mut Window, cx: &mut App| area.update(cx, |area, cx| area.delete(cx))
    };
    [
        Button::new("edit-host")
            .label("Edit")
            .on_click(first_click(edit)),
        Button::new("delete-host")
            .label("Delete")
            .on_click(first_click(delete)),
    ]
}

fn running_since(tab: &Entity<SessionTab>, cx: &App) -> Option<impl IntoElement + use<>> {
    let text = live_for(tab.read(cx), cx)?;
    let status = div()
        .id("running-time")
        .test_support()
        .role(Role::Label)
        .aria_label(text.clone())
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(tokens::SPACE_S)
        .text_color(tokens::TEXT_MUTED)
        .child(LiveDot::new("live"))
        .child(text);
    Some(status)
}

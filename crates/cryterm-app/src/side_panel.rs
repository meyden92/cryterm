use cryterm_ssh::{HostKey, UnusableHostKey};
use cryterm_ui::{
    DetailList, EmptyState, LiveDot, MonitorTile, SectionHeading, TagChip, TruncatedText, tokens,
};
use cryterm_vault::{EntryId, Host, HostId, HostLogin};
use gpui_kit::{
    App, Div, ElementId, Entity, Hsla, IntoElement, KeyDownEvent, Pixels, RenderOnce, Role,
    ScrollHandle, SharedString, TestSupportExt, Window,
    base::SelectableText,
    component::{
        Disableable, Selectable, Sizable, ThemeStyled,
        button::{Button, ButtonGroup, ButtonVariants},
        scroll::ScrollableElement,
    },
    div, point,
    prelude::*,
    px, relative,
};

use crate::{
    AreaContext, Command, Run, SMALLEST_WINDOW, SessionPane, SessionState, ShellPane,
    conflict_section::conflicts,
    first_click::first_click,
    forwarding_area::ForwardingArea,
    history_section::history,
    host_keys_view::{forget_question, host_key_details, place},
    hosts::key_name,
    hosts_area::{HostsArea, production_mark},
    identity_details::identity_details,
    key_details::key_details,
    keys_area::KeysArea,
    monitor_tile::monitor_tile,
    port_forward_details::port_forward_details,
    question::ask,
    running_time::live_for,
    snippet_details::snippet_details,
    snippets_area::SnippetsArea,
    snippets_panel::SnippetsPanel,
    tag_chip::tag_chip,
    workspace_details::workspace_details,
};

/// What the side panel is about.
pub enum Subject {
    /// The Host that is selected there, if there is one, or the form for one.
    Host(Entity<HostsArea>),
    /// The Session in the active terminal.
    Session(Entity<SessionPane>),
    /// The Local Shell there.
    Shell(Entity<ShellPane>),
    /// The Identity or the key that is selected there, if there is one, or the form
    /// for an Identity.
    Key(Entity<KeysArea>),
    /// The Port Forward that is selected there, if there is one, or the form for one.
    PortForward(Entity<ForwardingArea>),
    /// The Snippet that is selected there, if there is one, or the form for one.
    Snippet(Entity<SnippetsArea>),
}

/// Shows the details of a Host, an Identity, a key, a Port Forward or a Snippet beside the content of the
/// window.
#[derive(IntoElement)]
pub struct SidePanel {
    context: AreaContext,
    subject: Subject,
    /// The other half of the panel, which there is only beside a terminal.
    snippets: Option<Entity<SnippetsPanel>>,
}

impl SidePanel {
    pub fn new(context: AreaContext, subject: Subject) -> Self {
        Self {
            context,
            subject,
            snippets: None,
        }
    }

    /// Lets the user switch to the Snippets.
    pub(crate) fn with_snippets(mut self, snippets: Entity<SnippetsPanel>) -> Self {
        self.snippets = Some(snippets);
        self
    }

    /// The buttons for the two halves, if there are two.
    fn switch(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let snippets = self.snippets.as_ref()?;
        let shows_snippets = snippets.read(cx).is_shown();
        let button = |id, name, leads_to_snippets| {
            let snippets = snippets.clone();
            Button::new(id)
                .small()
                .flex_1()
                .label(name)
                .selected(shows_snippets == leads_to_snippets)
                .on_click(move |_, _, cx| {
                    snippets.update(cx, |it, cx| it.set_shown(leads_to_snippets, cx));
                })
        };
        let subject = match self.subject {
            Subject::Shell(_) => "Shell",
            _ => "Host",
        };
        let buttons = ButtonGroup::new("side-panel-buttons")
            .w_full()
            .child(button("show-subject", subject, false))
            .child(button("show-snippets", "Snippets", true));
        let switch = div()
            .id("side-panel-switch")
            .test_support()
            .role(Role::Group)
            .aria_label("Content of the side panel")
            .flex_shrink_0()
            .child(buttons);
        Some(switch)
    }

    pub(crate) fn host(&self, cx: &App) -> Option<Host> {
        match &self.subject {
            Subject::Host(area) => area.read(cx).selected_host(cx).cloned(),
            Subject::Session(pane) => Some(pane.read(cx).host().clone()),
            Subject::Shell(_) | Subject::Key(_) | Subject::PortForward(_) | Subject::Snippet(_) => {
                None
            }
        }
    }

    /// The connected Session that the panel is about, if there is one.
    fn live_session(&self, host: HostId, cx: &App) -> Option<Entity<SessionPane>> {
        match &self.subject {
            Subject::Host(_) => self.context.sessions.read(cx).live_session(host, cx),
            Subject::Session(pane) => {
                (pane.read(cx).state() == SessionState::Connected).then(|| pane.clone())
            }
            Subject::Shell(_) | Subject::Key(_) | Subject::PortForward(_) | Subject::Snippet(_) => {
                None
            }
        }
    }

    /// The title of the live Session, if the Host has others that could be meant.
    fn ambiguous_title(&self, live: &Entity<SessionPane>, cx: &App) -> Option<SharedString> {
        let Subject::Host(_) = self.subject else {
            return None;
        };
        let live = live.read(cx);
        let sessions = self.context.sessions.read(cx).live(cx);
        let is_ambiguous = sessions
            .filter(|pane| pane.read(cx).host().id == live.host().id)
            .nth(1)
            .is_some();
        is_ambiguous.then(|| live.title())
    }

    /// The connected Sessions besides the one in the active terminal, if there are any.
    fn also_live(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let shown = match &self.subject {
            Subject::Session(shown) => Some(shown),
            Subject::Shell(_) => None,
            Subject::Host(_) | Subject::Key(_) | Subject::PortForward(_) | Subject::Snippet(_) => {
                return None;
            }
        };
        let sessions = &self.context.sessions;
        let others = sessions
            .read(cx)
            .live(cx)
            .filter(|pane| Some(*pane) != shown);
        let tiles = others.filter_map(|pane| monitor_tile(pane, sessions, cx));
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
        let section = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_XS)
            .child(SectionHeading::new("also-live-heading", "Also live").nested())
            .child(scrolling("also-live-scroll", list));
        Some(section)
    }

    /// The Tags of the Host, if it has some. Beside the list they filter it.
    fn tags(&self, host: &Host) -> Option<impl IntoElement + use<>> {
        if host.tags.is_empty() {
            return None;
        }
        let tags = host.tags.iter().enumerate();
        let chips = tags.map(|(index, tag)| match &self.subject {
            Subject::Host(area) => tag_chip(index, tag, true, area.downgrade()).into_any_element(),
            Subject::Session(_)
            | Subject::Shell(_)
            | Subject::Key(_)
            | Subject::PortForward(_)
            | Subject::Snippet(_) => TagChip::new(("tag", index), tag.clone()).into_any_element(),
        });
        let list = div()
            .id("host-tags")
            .role(Role::List)
            .aria_label("Tags")
            .flex()
            .flex_wrap()
            .gap(tokens::SPACE_XS)
            .children(chips);
        Some(section("tags-heading", "Tags").child(list))
    }

    fn forget_button(&self, host: &Host) -> Button {
        let context = self.context.clone();
        let (address, port, jump_host) = (host.address.clone(), host.port, host.jump_host);
        let ask_to_forget = move |window: &mut Window, cx: &mut App| {
            let hosts = context.hosts.read(cx);
            let through = jump_host.and_then(|id| hosts.jump_host_name(id, cx));
            let question = forget_question(&place(&address, port, through.as_deref()));
            let known_hosts = context.hosts.read(cx).known_hosts();
            let address = address.clone();
            // If it fails, the window tells.
            let forget = move |_: &mut Window, cx: &mut App| {
                known_hosts.forget(&address, port, jump_host, cx).detach();
            };
            ask(question, forget, context.sessions.clone(), window, cx);
        };
        Button::new("forget-host-key")
            .label("Forget host key")
            .on_click(first_click(ask_to_forget))
    }

    fn actions(
        self,
        host: Host,
        live: Option<Entity<SessionPane>>,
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
        let Some(pane) = live else {
            // In its own terminal, a Session that is being connected needs nothing.
            let can_connect = match &self.subject {
                Subject::Host(_) => true,
                Subject::Session(pane) => pane.read(cx).can_connect(cx),
                Subject::Shell(_)
                | Subject::Key(_)
                | Subject::PortForward(_)
                | Subject::Snippet(_) => false,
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
            let id = pane.entity_id();
            let open = Button::new("open-terminal")
                .primary()
                .label("Open terminal")
                .on_click(first_click(move |window, cx| {
                    self.context
                        .sessions
                        .update(cx, |sessions, cx| sessions.show_terminal(id, window, cx));
                }));
            actions.push(on_main(open));
        }
        let own_focus = window.use_keyed_state("disconnect-button", cx, |_, cx| cx.focus_handle());
        let own_focus = own_focus.read(cx).clone();
        let disconnect = Button::new("disconnect")
            .label("Disconnect")
            .track_focus(&own_focus)
            .on_click(first_click(move |window, cx| {
                pane.read(cx).disconnect();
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

    /// All about an entry that is not a Host.
    fn about_entry(
        &self,
        entry: EntryId,
        details: Div,
        window: &mut Window,
        cx: &mut App,
    ) -> impl IntoElement + use<> {
        let conflicts = conflicts(entry, &self.context.vault, window, cx);
        let history = history(entry, &self.context.vault, window, cx);
        let content = div().child(conflicts).child(details.child(history));
        scrolling(scroll_id(entry), content)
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
            .text_size(tokens::FONT_SIZE_M)
            .children(self.switch(cx));
        let snippets = self.snippets.as_ref();
        if let Some(snippets) = snippets.filter(|it| it.read(cx).is_shown()) {
            return panel.child(snippets.clone());
        }
        if let Subject::Key(area) = &self.subject {
            let keys = area.read(cx);
            if let Some(host_keys) = keys.host_keys() {
                return panel.child(host_key_details(host_keys, cx));
            }
            if let Some(form) = keys.form() {
                return panel.child(form.clone());
            }
            let (details, entry) = if let Some(identity) = keys.selected_identity(cx) {
                let details = identity_details(identity, area, &self.context, cx);
                (details, EntryId::Identity(identity.id))
            } else if let Some(key) = keys.selected_key(cx) {
                (key_details(key, area, cx), EntryId::Key(key.id))
            } else {
                return panel.child(EmptyState::new(
                    "no-key-selected",
                    "Nothing selected",
                    "Select an identity or a key to see its details.",
                ));
            };
            return panel.child(self.about_entry(entry, details, window, cx));
        }
        if let Subject::PortForward(area) = &self.subject {
            let forwarding = area.read(cx);
            if let Some(form) = forwarding.form() {
                return panel.child(form.clone());
            }
            let Some(forward) = forwarding.selected(cx) else {
                return panel.child(EmptyState::new(
                    "no-port-forward-selected",
                    "No port forward selected",
                    "Select a port forward to see its details.",
                ));
            };
            let entry = EntryId::PortForward(forward.id);
            let details = port_forward_details(forward, area, &self.context, cx);
            return panel.child(self.about_entry(entry, details, window, cx));
        }
        if let Subject::Snippet(area) = &self.subject {
            let snippets = area.read(cx);
            if let Some(form) = snippets.form() {
                return panel.child(form.clone());
            }
            let Some(snippet) = snippets.selected_snippet(cx).cloned() else {
                return panel.child(EmptyState::new(
                    "no-snippet-selected",
                    "Nothing selected",
                    "Select a snippet to see its details.",
                ));
            };
            let entry = EntryId::Snippet(snippet.id);
            let conflicts = conflicts(entry, &self.context.vault, window, cx);
            let history = history(entry, &self.context.vault, window, cx);
            let details = snippet_details(&snippet, area, window, cx);
            let content = div().child(conflicts).child(details.child(history));
            return panel.child(scrolling(scroll_id(entry), content));
        }
        if let Subject::Shell(pane) = &self.subject {
            let shell = pane.read(cx);
            let state = shell.state_label();
            let about = div()
                .flex()
                .flex_col()
                .gap(tokens::SPACE_XS)
                .child(SectionHeading::new("side-panel-shell", shell.title()))
                .child(TruncatedText::new("shell-state", state));
            return panel.child(about).children(self.also_live(cx));
        }
        if let Subject::Host(area) = &self.subject
            && let Some(form) = area.read(cx).form()
        {
            return panel.child(form.clone());
        }
        if let Subject::Host(area) = &self.subject
            && let Some(workspace) = area.read(cx).selected_workspace(cx)
        {
            let entry = EntryId::Workspace(workspace.id);
            let details = workspace_details(workspace, area, &self.context, cx);
            let conflicts = conflicts(entry, &self.context.vault, window, cx);
            let history = history(entry, &self.context.vault, window, cx);
            let content = div().child(conflicts).child(details.child(history));
            return panel.child(scrolling(scroll_id(entry), content));
        }
        let Some(host) = self.host(cx) else {
            return panel.child(EmptyState::new(
                "no-host-selected",
                "No host selected",
                "Select a host to see its details.",
            ));
        };
        let live = self.live_session(host.id, cx);
        let status = live.as_ref().and_then(|pane| {
            let running_since = running_since(pane, cx)?;
            let title = self.ambiguous_title(pane, cx);
            let status = div()
                .flex()
                .gap(tokens::SPACE_S)
                .children(title.map(|title| TruncatedText::new("live-session", title)))
                .child(running_since);
            Some(status)
        });
        // What the user has attached to the Host may have changed since its Session began.
        let current = self.context.hosts.read(cx).current(&host, cx).clone();
        let scroll = format!("about {:?}", host.id);
        let scroll = window.use_keyed_state(scroll, cx, |_, _| ScrollHandle::new());
        let scroll = scroll.read(cx).clone();
        let tags = self.tags(&current);
        let note = note(&current, scroll.clone(), window, cx);
        // Only where the Host can be changed as well. An empty one would still take
        // the gap before it.
        let entry = EntryId::Host(host.id);
        let contents = self.context.vault.read(cx).contents();
        let was_changed = contents.is_some_and(|vault| vault.history_of(entry).next().is_some());
        let can_change = matches!(self.subject, Subject::Host(_));
        let vault = &self.context.vault;
        let conflicts = can_change.then(|| conflicts(entry, vault, window, cx));
        let history = (can_change && was_changed).then(|| history(entry, vault, window, cx));
        let also_live = self.also_live(cx);
        let sessions = self.context.sessions.read(cx);
        let has_session = sessions.has_session(host.id, cx);
        let hosts = self.context.hosts.read(cx);
        let obstacle = hosts.obstacle(&host, cx);
        let is_blocked = obstacle.is_some();
        let obstacle = obstacle.map(|obstacle| {
            let text = obstacle.to_string();
            div()
                .id("connect-obstacle")
                .test_support()
                .role(Role::Label)
                .aria_label(text.clone())
                .text_color(tokens::TEXT_MUTED)
                .child(text)
        });
        let save = match &self.subject {
            Subject::Session(pane) if pane.read(cx).can_save_host(cx) => {
                let (hosts, host) = (self.context.hosts.clone(), host.clone());
                // If it fails, the window tells.
                let save = move |_: &mut Window, cx: &mut App| {
                    hosts
                        .update(cx, |hosts, cx| hosts.save(host.clone(), cx))
                        .detach();
                };
                let button = Button::new("save-as-host").label("Save as host");
                Some(button.on_click(first_click(save)))
            }
            _ => None,
        };
        let edit = match &self.subject {
            Subject::Host(area) => Some(edit_buttons(area)),
            Subject::Session(_)
            | Subject::Shell(_)
            | Subject::Key(_)
            | Subject::PortForward(_)
            | Subject::Snippet(_) => None,
        };
        // Beside a connected Session the other ones need the space, and there is
        // nothing to decide about its key.
        let is_connected = matches!(self.subject, Subject::Session(_)) && live.is_some();
        let known = (!is_connected).then(|| {
            let known_hosts = hosts.known_hosts();
            known_hosts.keys(&host.address, host.port, host.jump_host, cx)
        });
        let known = known.filter(|known| !known.as_ref().is_ok_and(Vec::is_empty));
        let forget = known.is_some().then(|| self.forget_button(&host));
        let open_another = has_session.then(|| {
            Button::new("open-another-session")
                .label("Open another session")
                .disabled(is_blocked)
                .on_click(first_click(|window, cx| {
                    window.dispatch_action(Box::new(Run(Command::OpenAnotherSession)), cx);
                }))
        });
        let id = host.id;
        let browse = Button::new("browse-files")
            .label("Browse files")
            .disabled(is_blocked)
            .on_click(first_click(move |window, cx| {
                window.dispatch_action(Box::new(Run(Command::BrowseFiles(id))), cx);
            }));
        let login = match &self.subject {
            Subject::Session(pane) => pane.read(cx).login(cx),
            _ => hosts.login(&host, cx),
        };
        let user = login.map(|login| login.user.clone()).unwrap_or_default();
        let through = match &self.subject {
            Subject::Session(pane) => pane.read(cx).through(cx),
            _ => hosts.through(&host, cx),
        };
        let contents = self.context.vault.read(cx).contents();
        let key = contents.map(|contents| key_name(contents, login.and_then(|login| login.key)));
        let identities = self.context.identities.read(cx);
        let identity = match host.login {
            HostLogin::Identity(id) => Some(id),
            HostLogin::Own(_) => None,
        };
        let identity_name = identity.and_then(|id| identities.name(id, cx));
        let details = DetailList::new("host-details")
            .row("Address", host.address.clone())
            .row("Port", host.port.to_string());
        let details = match through {
            Some(through) => details.row("Through", through),
            None => details,
        };
        let details = match identity_name {
            Some(name) => details.row("Identity", name),
            None => details,
        };
        let keys = host.forwarded_keys.iter();
        let keys = keys.filter_map(|key| Some(key_name(contents?, Some(*key))));
        let keys: Vec<_> = keys.collect();
        let keys = match keys.is_empty() {
            true => "Off".to_owned(),
            false => keys.join(", "),
        };
        // Its name is too long for a row of the list above.
        let forwarding = div()
            .id("agent-forwarding")
            .test_support()
            .role(Role::Label)
            .aria_label(format!("Agent forwarding: {keys}"))
            .flex()
            .gap(tokens::SPACE_S)
            .child(div().flex_shrink_0().child("Agent forwarding"))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(TruncatedText::new("forwarded-keys", keys)),
            );
        let production = production_mark(host.id, hosts, cx);
        let identity = identity.filter(|id| identities.get(*id, cx).is_some());
        let show_identity = identity.map(|id| {
            Button::new("show-identity")
                .label("Show identity")
                .on_click(first_click(move |window, cx| {
                    window.dispatch_action(Box::new(Run(Command::ShowIdentity(id))), cx);
                }))
        });
        let panel = panel.child(
            div()
                .flex()
                .flex_shrink_0()
                .flex_col()
                .gap(tokens::SPACE_XS)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(tokens::SPACE_S)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(SectionHeading::new("side-panel-host", host.name.clone())),
                        )
                        .children(production),
                )
                .children(status),
        );
        // The buttons come before what can be long.
        let buttons = div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_S)
            .children(self.actions(host, live, window, cx))
            .children(save)
            .children(open_another)
            .child(browse)
            .children(obstacle)
            .children(show_identity)
            .children(edit)
            .children(forget);
        let about = div()
            .id("about-host")
            .test_support()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .px(tokens::SPACE_L)
            // For the focus ring of the first and the last button.
            .py(tokens::SPACE_XS)
            .children(conflicts)
            .child(
                sections()
                    .child(
                        details
                            .row("User", user)
                            .row("Key", key.unwrap_or_default())
                            .truncated(),
                    )
                    .child(forwarding)
                    .children(known.map(|known| known_host_keys(known, window)))
                    .child(buttons)
                    .children(tags)
                    .children(note)
                    .children(history),
            );
        panel
            .child(
                div()
                    .min_h_0()
                    // The other Sessions stay in reach beside a long note.
                    .when(also_live.is_some(), |about| about.max_h(relative(0.7)))
                    // As wide as the panel, so that the scrollbar covers no text and
                    // the focus ring is not cut off.
                    .mx(-tokens::SPACE_L)
                    .relative()
                    .flex()
                    .flex_col()
                    .child(about)
                    .vertical_scrollbar(&scroll),
            )
            .children(also_live)
    }
}

/// The parts of a panel one below the other.
pub(crate) fn sections() -> Div {
    div().flex().flex_col().gap(tokens::SPACE_L)
}

/// Takes what is left of the height of the panel and scrolls what is higher.
pub(crate) fn scrolling(id: impl Into<ElementId>, content: impl IntoElement) -> impl IntoElement {
    div()
        .flex_1()
        .min_h_0()
        // As wide as the panel, so that the scrollbar covers nothing and the focus
        // ring is not cut off.
        .mx(-tokens::SPACE_L)
        .px(tokens::SPACE_L)
        .py(tokens::SPACE_XS)
        .child(content)
        .overflow_y_scrollbar()
        .id(id)
}

/// Every entry begins at its top.
fn scroll_id(entry: EntryId) -> SharedString {
    format!("scroll of {entry:?}").into()
}

/// What the user has confirmed for the address of the Host.
fn known_host_keys(
    known: Result<Vec<HostKey>, UnusableHostKey>,
    window: &Window,
) -> impl IntoElement {
    let content = match known {
        Ok(keys) => {
            let list = DetailList::new("known-host-keys").truncated();
            let list = keys.iter().fold(list, |list, key| {
                list.row("Key type", key.key_type().to_owned())
                    .row("Fingerprint", key.fingerprint())
            });
            // Shows one key in the smallest window, where the buttons below have to be
            // in reach as well. Whatever a window has beyond that is for the others.
            let room = window.viewport_size().height - SMALLEST_WINDOW.height;
            div()
                .id("known-host-keys-scroll")
                .min_h_0()
                .max_h(px(48.) + room.max(Pixels::ZERO))
                .overflow_y_scroll()
                .child(list)
                .into_any_element()
        }
        Err(UnusableHostKey) => {
            let text = "The trusted host key cannot be read.";
            div()
                .id("unreadable-host-key")
                .test_support()
                .role(Role::Label)
                .aria_label(text)
                .text_color(tokens::DANGER)
                .child(text)
                .into_any_element()
        }
    };
    section("host-key-heading", "Trusted host key").child(content)
}

/// What the user has noted about the Host, if there is something. Takes the keyboard,
/// so that what is selected can be copied, and the arrow keys scroll through it.
fn note(
    host: &Host,
    scroll: ScrollHandle,
    window: &mut Window,
    cx: &mut App,
) -> Option<impl IntoElement + use<>> {
    if host.notes.is_empty() {
        return None;
    }
    let text = SharedString::from(&host.notes);
    // What is selected belongs to this Host.
    let id = SharedString::from(format!("note {:?}", host.id));
    let focus = window.use_keyed_state(id.clone(), cx, |_, cx| cx.focus_handle().tab_stop(true));
    let focus = focus.read(cx).clone();
    let is_focused = focus.is_focused(window);
    let note = div()
        .id("note")
        .test_support()
        .role(Role::Label)
        .aria_label(text.clone())
        .rounded(tokens::RADIUS_S)
        .track_focus(&focus)
        .when(is_focused, |note| note.focus_ring_style(window, cx))
        .on_key_down(move |event, window, cx| scroll_by_key(&scroll, event, window, cx))
        .child(SelectableText::new(id, text));
    Some(section("note-heading", "Note").child(note))
}

pub(crate) fn scroll_by_key(
    scroll: &ScrollHandle,
    event: &KeyDownEvent,
    window: &mut Window,
    cx: &mut App,
) {
    let line = window.line_height();
    let page = scroll.bounds().size.height;
    let top = -scroll.offset().y;
    let top = match event.keystroke.key.as_str() {
        "up" => top - line,
        "down" => top + line,
        "pageup" => top - page,
        "pagedown" => top + page,
        "home" => px(0.),
        "end" => scroll.max_offset().y,
        _ => return,
    };
    let top = top.clamp(px(0.), scroll.max_offset().y);
    scroll.set_offset(point(px(0.), -top));
    window.refresh();
    cx.stop_propagation();
}

/// A part of what the panel tells.
pub(crate) fn section(heading: &'static str, title: &'static str) -> Div {
    div()
        .flex()
        .flex_shrink_0()
        .flex_col()
        .gap(tokens::SPACE_XS)
        .child(SectionHeading::new(heading, title).nested())
}

fn edit_buttons(area: &Entity<HostsArea>) -> impl IntoElement + use<> {
    let edit = {
        let area = area.clone();
        move |window: &mut Window, cx: &mut App| area.update(cx, |area, cx| area.edit(window, cx))
    };
    let delete = {
        let area = area.clone();
        move |window: &mut Window, cx: &mut App| area.update(cx, |area, cx| area.delete(window, cx))
    };
    div()
        .flex()
        .gap(tokens::SPACE_S)
        .child(
            Button::new("edit-host")
                .flex_1()
                .label("Edit")
                .on_click(first_click(edit)),
        )
        .child(
            Button::new("delete-host")
                .flex_1()
                .label("Delete")
                .on_click(first_click(delete)),
        )
}

fn running_since(pane: &Entity<SessionPane>, cx: &App) -> Option<impl IntoElement + use<>> {
    let text = live_for(pane.read(cx), cx)?;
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

use cryterm_ui::{EmptyState, LiveDot, tokens};
use gpui_kit::{
    AnyElement, AnyView, App, ClickEvent, Context, Entity, EntityId, Focusable, Hsla, IntoElement,
    Render, Role, ScrollHandle, SharedString, Subscription, TestSupportExt, Window,
    assets::IconName,
    component::{
        Disableable, Icon, Sizable, TitleBar, WindowExt,
        button::{Button, ButtonVariants},
        dialog::{DialogEntrance, DialogFooter, DialogId},
        kbd::Kbd,
        sidebar::{Sidebar, SidebarCollapsible, SidebarItem, SidebarMenu, SidebarMenuItem},
        tab::{Tab, TabBar},
        tooltip::Tooltip,
    },
    deferred, div,
    prelude::*,
};

use crate::{
    AREAS, AreaContext, Command, Host, Hosts, LaunchTarget, Run, SessionState, Sessions,
    command_palette,
    hosts_area::HostsArea,
    side_panel::{SidePanel, Subject},
};

/// Draws an element above the dialogs, of which at most two are open at a time.
/// The priorities of GPUI Kit rise by a thousand from dialog to dialog.
const ABOVE_DIALOGS: usize = 2500;

/// The question whether to end all Sessions.
struct CloseQuestion {
    dialog: DialogId,
    /// Of every tab. While the question is open, none can be added.
    _changes: Vec<Subscription>,
}

/// The content of CryTerm's main window.
pub struct AppWindow {
    hosts: Entity<Hosts>,
    sessions: Entity<Sessions>,
    /// The index of the shown Area in [`AREAS`].
    area: usize,
    /// The view of every Area in [`AREAS`], if it has one.
    area_views: Vec<Option<AnyView>>,
    tabs_scroll: ScrollHandle,
    /// The Command Palette while it is open.
    palette: Option<DialogId>,
    close_question: Option<CloseQuestion>,
    /// The tab that was last scrolled into view, because it was shown.
    revealed: Option<EntityId>,
    /// Whether the side panel is shown wherever there is one.
    side_panel_open: bool,
    _focus_lost: Subscription,
}

impl AppWindow {
    /// Shows the Vault, or a Session with the target.
    pub fn new(
        hosts: Vec<Host>,
        target: Option<LaunchTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let hosts = cx.new(|_| Hosts::new(hosts));
        let sessions = cx.new(|_| Sessions::default());
        if let Some(target) = target {
            sessions.update(cx, |sessions, cx| {
                sessions.connect(&target.into(), window, cx);
            });
        }
        let app_window = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            let app_window = app_window.clone();
            // Linux locks the window until this returns, and deferring would not
            // wait for that.
            window
                .spawn(cx, async move |cx| {
                    app_window.update_in(cx, |app_window, window, cx| {
                        app_window.request_close(window, cx);
                    })
                })
                .detach_and_log_err(cx);
            false
        });
        let area_views = AREAS.iter().map(|area| {
            let context = AreaContext {
                hosts: hosts.clone(),
                sessions: sessions.clone(),
            };
            area.view.map(|view| view(context, window, cx))
        });
        Self {
            area: 0,
            area_views: area_views.collect(),
            tabs_scroll: ScrollHandle::new(),
            palette: None,
            close_question: None,
            revealed: None,
            side_panel_open: true,
            _focus_lost: cx.on_focus_lost(window, Self::focus_terminal),
            hosts,
            sessions,
        }
    }

    /// Gives the shown terminal the keyboard when the element that had it is
    /// gone, for example the button that cancels connecting.
    fn focus_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // GPUI Kit keeps the keyboard in an open dialog itself.
        if !window.has_active_dialog(cx)
            && let Some(tab) = self.sessions.read(cx).active()
        {
            let terminal = tab.read(cx).terminal().focus_handle(cx);
            terminal.focus(window, cx);
            // A change at this point is not drawn by itself.
            window.defer(cx, |window, _| window.refresh());
        }
    }

    pub fn hosts(&self) -> &Entity<Hosts> {
        &self.hosts
    }

    pub fn sessions(&self) -> &Entity<Sessions> {
        &self.sessions
    }

    pub(crate) fn run(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        // It is about the whole window, so it has to be answered first.
        if self.close_question.is_some() {
            return;
        }
        // Closing gives the keyboard back, which a command may pass on.
        let palette_was_open = self.close_palette(window, cx);
        match command {
            Command::OpenCommandPalette if palette_was_open => {}
            Command::OpenCommandPalette => {
                let offer = command_palette::Offer {
                    groups: vec![
                        command_palette::sessions(self.sessions.read(cx), cx),
                        command_palette::hosts(self.hosts.read(cx)),
                        command_palette::areas(),
                        command_palette::commands(self, cx),
                    ],
                    placeholder: command_palette::PLACEHOLDER,
                    nothing_found: "Nothing found",
                };
                self.open_palette(offer, window, cx);
            }
            Command::NewSession => {
                let hosts = self.hosts.read(cx);
                let offer = command_palette::Offer {
                    groups: vec![command_palette::hosts(hosts)],
                    placeholder: "Find a host",
                    nothing_found: match hosts.list() {
                        [] => "No hosts yet. Your hosts will come with the vault.",
                        _ => "No host found",
                    },
                };
                self.open_palette(offer, window, cx);
            }
            Command::OpenAnotherSession => {
                if let Some(host) = self.host_with_session(cx) {
                    self.hosts
                        .update(cx, |hosts, cx| hosts.mark_used(host.id, cx));
                    self.sessions
                        .update(cx, |sessions, cx| sessions.open_another(&host, window, cx));
                }
            }
            Command::CloseTab => self.sessions.update(cx, |sessions, cx| {
                if let Some(tab) = sessions.active().map(Entity::entity_id) {
                    sessions.close(tab, window, cx);
                }
            }),
            Command::ToggleSidePanel => {
                if self.side_panel(cx).is_some() {
                    self.toggle_side_panel(cx);
                }
            }
            Command::ShowArea(index) => {
                self.area = index;
                self.sessions
                    .update(cx, |sessions, cx| sessions.show(None, window, cx));
            }
            Command::Connect(id) => {
                if let Some(host) = self.hosts.read(cx).get(id).cloned() {
                    self.context().connect(&host, window, cx);
                }
            }
            Command::ShowSession(tab) => self
                .sessions
                .update(cx, |sessions, cx| sessions.show(Some(tab), window, cx)),
            Command::Quit => self.request_close(window, cx),
        }
        cx.notify();
    }

    /// Closes the window, with which the app ends. Asks before that if a Session
    /// is connected.
    pub fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_question.is_some() {
            return;
        }
        self.close_palette(window, cx);
        if self.sessions.read(cx).live(cx).next().is_none() {
            window.remove_window();
            return;
        }
        // It may be minimized. On Windows this simulates a press of Alt, which an
        // active window would take for a part of a shortcut.
        if !window.is_window_active() {
            window.activate_window();
        }
        let tabs = self.sessions.read(cx).tabs().to_vec();
        let changes = tabs.iter().map(|tab| {
            cx.observe_in(tab, window, |app_window, _, window, cx| {
                // Without a connected Session there is nothing left to ask. But a
                // question about a host key would get the keys meant for this one.
                let sessions = app_window.sessions.read(cx);
                let host_key_waits = sessions
                    .active()
                    .is_some_and(|tab| tab.read(cx).state() == SessionState::AwaitingHostKey);
                if sessions.live(cx).next().is_none() && !host_key_waits {
                    app_window.keep_open(window, cx);
                }
            })
        });
        self.close_question = Some(CloseQuestion {
            _changes: changes.collect(),
            dialog: ask_to_close(&self.sessions, window, cx),
        });
        cx.notify();
    }

    fn keep_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(question) = self.close_question.take() {
            self.close_dialog(question.dialog, window, cx);
            cx.notify();
        }
    }

    fn open_palette(
        &mut self,
        offer: command_palette::Offer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let app_window = cx.weak_entity();
        self.palette = Some(command_palette::open(offer, app_window, window, cx));
    }

    /// Returns whether it was open.
    pub(crate) fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(palette) = self.palette.take() else {
            return false;
        };
        self.close_dialog(palette, window, cx);
        true
    }

    fn close_dialog(&self, dialog: DialogId, window: &mut Window, cx: &mut Context<Self>) {
        window.close_dialog_by_id(dialog, cx);
        // A question about a host key has waited until now.
        if let Some(tab) = self.sessions.read(cx).active().cloned() {
            tab.update(cx, |tab, cx| tab.review_question(window, cx));
        }
    }

    /// The Host that the window is about, if it has a Session.
    pub(crate) fn host_with_session(&self, cx: &App) -> Option<Host> {
        let host = self.side_panel(cx)?.host(cx)?;
        let sessions = self.sessions.read(cx);
        sessions.has_session(host.id, cx).then_some(host)
    }

    pub fn toggle_side_panel(&mut self, cx: &mut Context<Self>) {
        self.side_panel_open = !self.side_panel_open;
        cx.notify();
    }

    /// A title bar with nothing but the buttons of the window.
    fn empty_title_bar(cx: &Context<Self>) -> TitleBar {
        TitleBar::new()
            // Otherwise the button that GPUI Kit draws on Linux asks nobody.
            .on_close_window(cx.listener(|app_window, _, window, cx| {
                app_window.request_close(window, cx);
            }))
    }

    fn title_bar(&mut self, has_side_panel: bool, cx: &Context<Self>) -> TitleBar {
        let sessions = self.sessions.read(cx);
        let shown = sessions.active();
        let position = |tab| sessions.tabs().iter().position(|other| other == tab);
        let shown_position = shown.and_then(position);
        let shown = shown.map(Entity::entity_id);
        if shown != self.revealed {
            self.revealed = shown;
            if let Some(position) = shown_position {
                self.tabs_scroll.scroll_to_item(position);
            }
        }

        let vault = Tab::new()
            .label("Vault")
            .prefix(Icon::new(IconName::Lock).size(tokens::FONT_SIZE_L))
            .on_click(self.show_on_click(None));
        let tabs = sessions.tabs().iter().map(|tab| {
            let session = tab.read(cx);
            let id = tab.entity_id();
            Tab::new()
                .label(session.title())
                .prefix(state_mark(session.state()))
                .suffix(
                    Button::new("close")
                        .small()
                        .ghost()
                        .icon(IconName::Close)
                        .accessibility_label(format!("Close {}", session.title()))
                        .on_click(self.close_on_click(id)),
                )
                .tooltip(title_tooltip(session.title()))
                .on_click(self.show_on_click(Some(id)))
                .on_aux_click({
                    let close = self.close_on_click(id);
                    move |event, window, cx| {
                        if event.is_middle_click() {
                            close(event, window, cx);
                        }
                    }
                })
        });
        let action = match self.side_panel_open {
            true => "Hide side panel",
            false => "Show side panel",
        };
        let toggle = Button::new("toggle-side-panel")
            .ghost()
            .small()
            .icon(IconName::PanelRight)
            .tooltip(match Command::ToggleSidePanel.keys(cx) {
                Some(keys) => format!("{action} ({})", Kbd::format(&keys)),
                None => action.to_owned(),
            })
            .disabled(!has_side_panel)
            .on_click(cx.listener(|app_window, _, _, cx| app_window.toggle_side_panel(cx)));
        let sessions = self.sessions.clone();
        // In a bar of its own the Vault stays when the others scroll.
        let vault = TabBar::new("vault-tab")
            .folder()
            .when(shown.is_none(), |bar| bar.selected_index(0))
            .child(vault.text_size(tokens::FONT_SIZE_M));
        let tabs = TabBar::new("window-tabs")
            .folder()
            .track_scroll(&self.tabs_scroll)
            .max_width(tokens::TAB_MAX_WIDTH)
            .when_some(shown_position, TabBar::selected_index)
            .children(tabs.map(|tab| tab.text_size(tokens::FONT_SIZE_M)))
            .on_reorder(move |from, to, window, cx| {
                sessions.update(cx, |sessions, cx| {
                    sessions.reorder(from + 1, to + 1, cx);
                    // The press on the tab has taken the keyboard.
                    let shown = sessions.active().map(Entity::entity_id);
                    sessions.show(shown, window, cx);
                });
            });
        let new_session = Button::new("new-session")
            .small()
            .ghost()
            .icon(IconName::Plus)
            .accessibility_label("New session")
            .tooltip("New session")
            .on_click(|_, window, cx| {
                window.dispatch_action(Box::new(Run(Command::NewSession)), cx);
            });
        Self::empty_title_bar(cx)
            .child(
                div()
                    // Without a width of its own, many tabs would push the window
                    // buttons out.
                    .w_0()
                    .flex_1()
                    .flex()
                    // Windows takes a click on anything else for the title bar. On
                    // the tabs themselves, this would keep the wheel from the bar.
                    .child(div().flex_none().occlude().child(vault))
                    .child(div().min_w_0().occlude().child(tabs))
                    .child(
                        div()
                            .flex_none()
                            .self_center()
                            .px(tokens::SPACE_XS)
                            .occlude()
                            .child(new_session),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .px(tokens::SPACE_S)
                    .occlude()
                    .child(toggle),
            )
    }

    fn show_on_click(
        &self,
        tab: Option<EntityId>,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + use<> {
        let sessions = self.sessions.clone();
        move |_, window, cx| sessions.update(cx, |sessions, cx| sessions.show(tab, window, cx))
    }

    fn close_on_click(&self, tab: EntityId) -> impl Fn(&ClickEvent, &mut Window, &mut App) + use<> {
        let sessions = self.sessions.clone();
        move |_, window, cx| {
            // The click is not for the tab, which would show it.
            cx.stop_propagation();
            sessions.update(cx, |sessions, cx| sessions.close(tab, window, cx));
        }
    }

    fn vault(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let area = &AREAS[self.area];
        let content = match &self.area_views[self.area] {
            Some(view) => view.clone().into_any_element(),
            None => EmptyState::new("upcoming", format!("Upcoming: {}", area.name), area.purpose)
                .icon(area.icon)
                .into_any_element(),
        };
        div()
            .size_full()
            .flex()
            .child(self.navigation(window, cx))
            .child(div().flex_1().min_w_0().child(content))
            .into_any_element()
    }

    /// The panel for what is shown now, unless it is an Area without Hosts.
    pub(crate) fn side_panel(&self, cx: &App) -> Option<SidePanel> {
        let subject = match self.sessions.read(cx).active() {
            Some(tab) => Subject::Session(tab.clone()),
            None => {
                let area = self.area_views[self.area].clone()?;
                let area = area.downcast::<HostsArea>().ok()?;
                Subject::Host(area.read(cx).selected())
            }
        };
        Some(SidePanel::new(self.context(), subject))
    }

    fn context(&self) -> AreaContext {
        AreaContext {
            hosts: self.hosts.clone(),
            sessions: self.sessions.clone(),
        }
    }

    fn navigation(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let menu = |at_bottom| {
            let areas = AREAS.iter().enumerate();
            let areas = areas.filter(|(_, area)| area.at_bottom == at_bottom);
            SidebarMenu::new().children(areas.map(|(index, area)| {
                SidebarMenuItem::new(area.name)
                    .id(area.name)
                    .icon(Icon::new(area.icon))
                    .text_size(tokens::FONT_SIZE_M)
                    .active(index == self.area)
                    .on_click(cx.listener(move |app_window, _, _, cx| {
                        app_window.area = index;
                        cx.notify();
                    }))
            }))
        };
        let (top, bottom) = (menu(false), menu(true));
        Sidebar::new("navigation")
            .collapsible(SidebarCollapsible::None)
            .w(tokens::NAVIGATION_WIDTH)
            .child(top)
            .footer(bottom.w_full().render("navigation-bottom", window, cx))
    }
}

impl Render for AppWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.sessions.read(cx).active().cloned();
        let asking = active.as_ref().is_some_and(|tab| tab.read(cx).is_asking());
        let other_dialog = self.palette.is_some() || self.close_question.is_some();
        let content = match active {
            Some(tab) => tab.into_any_element(),
            None => self.vault(window, cx),
        };
        let side_panel = self.side_panel(cx);
        let title_bar = self.title_bar(side_panel.is_some(), cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            // The question concerns one tab only, so the others stay in reach. A
            // click there would go through any other dialog, though.
            .child(match asking && !other_dialog {
                true => above_dialogs(div().flex_none().child(title_bar)).into_any_element(),
                false => title_bar.into_any_element(),
            })
            // The palette covers the title bar, so the window gets its buttons
            // and the place to move it by once more.
            .when(self.palette.is_some(), |this| {
                let title_bar = Self::empty_title_bar(cx)
                    .bg(gpui_kit::transparent_black())
                    .border_color(gpui_kit::transparent_black());
                let title_bar = div().absolute().top_0().left_0().w_full().child(title_bar);
                this.child(above_dialogs(title_bar.id("window-buttons")))
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(div().flex_1().min_w_0().child(content))
                    .children(side_panel.filter(|_| self.side_panel_open)),
            )
    }
}

/// Draws a title bar above the dialogs. Nothing below it gets a press, or else
/// Windows takes its buttons for the backdrop of the dialog.
fn above_dialogs(title_bar: impl InteractiveElement + IntoElement) -> impl IntoElement {
    deferred(title_bar.occlude()).with_priority(ABOVE_DIALOGS)
}

/// Opens the question whether to end all Sessions. Only its main button means yes.
fn ask_to_close(
    sessions: &Entity<Sessions>,
    window: &mut Window,
    cx: &mut Context<AppWindow>,
) -> DialogId {
    let sessions = sessions.clone();
    let app_window = cx.weak_entity();
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let cancel = || {
            let app_window = app_window.clone();
            move |window: &mut Window, cx: &mut App| {
                app_window
                    .update(cx, |app_window, cx| app_window.keep_open(window, cx))
                    .ok();
            }
        };
        let (confirm, escape, cancel) = (cancel(), cancel(), cancel());
        let (title, answer) = match sessions.read(cx).live(cx).count() {
            0 => ("Quit CryTerm?".to_owned(), "Quit"),
            1 => ("Close 1 session?".to_owned(), "Close sessions"),
            count => (format!("Close {count} sessions?"), "Close sessions"),
        };
        alert
            .title(title)
            // An animated exit would go on above the next question.
            .entrance(DialogEntrance::None)
            // Enter without a focused button and Escape. The answer closes the
            // dialog.
            .on_ok(move |_, window, cx| {
                confirm(window, cx);
                false
            })
            .on_cancel(move |_, window, cx| {
                escape(window, cx);
                false
            })
            .footer(
                DialogFooter::new()
                    // The first button gets the focus.
                    .child(
                        Button::new("keep-sessions")
                            .label("Cancel")
                            .on_click(move |_, window, cx| cancel(window, cx)),
                    )
                    .child(
                        Button::new("close-sessions")
                            .primary()
                            .label(answer)
                            .on_click(|_, window, _| window.remove_window()),
                    ),
            )
    })
}

/// Tells the whole title of a tab, which may be too long for it.
fn title_tooltip(title: SharedString) -> impl Fn(&mut Window, &mut App) -> AnyView {
    move |window, cx| {
        let title = title.clone();
        let content = move |_: &mut Window, _: &mut App| {
            div()
                .id("tab-title")
                .test_support()
                .role(Role::Label)
                .aria_label(title.clone())
                .max_w(tokens::TOOLTIP_MAX_WIDTH)
                .child(title.clone())
        };
        Tooltip::element(content).build(window, cx)
    }
}

/// Shows the state of a Session beside its name.
fn state_mark(state: SessionState) -> AnyElement {
    let mark = div()
        .id("state")
        .test_support()
        .role(Role::Image)
        .size(tokens::SPACE_S)
        .rounded_full();
    match state {
        SessionState::Connected => LiveDot::new("state").into_any_element(),
        SessionState::AwaitingHostKey => mark
            .aria_label("Needs an answer")
            .bg(Hsla::from(tokens::TEXT))
            .into_any_element(),
        SessionState::Connecting | SessionState::Ended(_) => mark
            .aria_label(state.label())
            .border_1()
            .border_color(Hsla::from(tokens::TEXT_MUTED))
            .into_any_element(),
    }
}

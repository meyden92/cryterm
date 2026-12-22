use cryterm_ui::{EmptyState, LiveDot, tokens};
use gpui_kit::{
    AnyElement, AnyView, App, ClickEvent, Context, Entity, Hsla, IntoElement, Render, Role,
    TestSupportExt, Window,
    assets::IconName,
    component::{
        Disableable, Icon, Sizable, TitleBar,
        button::{Button, ButtonVariants},
        sidebar::{Sidebar, SidebarCollapsible, SidebarItem, SidebarMenu, SidebarMenuItem},
        tab::{Tab, TabBar},
    },
    div,
    prelude::*,
};

use crate::{
    AREAS, AreaContext, Host, Hosts, LaunchTarget, SessionState, SessionTab, Sessions,
    hosts_area::HostsArea,
    side_panel::{SidePanel, Subject},
};

/// The content of CryTerm's main window.
pub struct AppWindow {
    hosts: Entity<Hosts>,
    sessions: Entity<Sessions>,
    /// The index of the shown Area in [`AREAS`].
    area: usize,
    /// The view of every Area in [`AREAS`], if it has one.
    area_views: Vec<Option<AnyView>>,
    /// Whether the side panel is shown wherever there is one.
    side_panel_open: bool,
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
            side_panel_open: true,
            hosts,
            sessions,
        }
    }

    pub fn hosts(&self) -> &Entity<Hosts> {
        &self.hosts
    }

    pub fn sessions(&self) -> &Entity<Sessions> {
        &self.sessions
    }

    pub fn toggle_side_panel(&mut self, cx: &mut Context<Self>) {
        self.side_panel_open = !self.side_panel_open;
        cx.notify();
    }

    fn title_bar(&self, has_side_panel: bool, cx: &Context<Self>) -> TitleBar {
        let sessions = self.sessions.read(cx);
        let shown = sessions.active();
        let position = |tab| sessions.tabs().iter().position(|other| other == tab);
        let vault = Tab::new()
            .label("Vault")
            .prefix(Icon::new(IconName::Lock).size(tokens::FONT_SIZE_L))
            .on_click(self.show_on_click(None));
        let tabs = sessions.tabs().iter().map(|tab| {
            let session = tab.read(cx);
            Tab::new()
                .label(session.host().name.clone())
                .prefix(state_mark(session.state()))
                .on_click(self.show_on_click(Some(tab)))
        });
        let tabs = std::iter::once(vault).chain(tabs).map(|tab| {
            tab.text_size(tokens::FONT_SIZE_M)
                // Windows takes a click on anything else for the title bar.
                .occlude()
        });
        let toggle = Button::new("toggle-side-panel")
            .ghost()
            .small()
            .icon(IconName::PanelRight)
            .tooltip(if self.side_panel_open {
                "Hide side panel"
            } else {
                "Show side panel"
            })
            .disabled(!has_side_panel)
            .on_click(cx.listener(|app_window, _, _, cx| app_window.toggle_side_panel(cx)));
        TitleBar::new()
            .child(
                TabBar::new("window-tabs")
                    .folder()
                    .flex_1()
                    .min_w_0()
                    .selected_index(shown.and_then(position).map_or(0, |index| index + 1))
                    .children(tabs),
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
        tab: Option<&Entity<SessionTab>>,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + use<> {
        let sessions = self.sessions.clone();
        let tab = tab.map(Entity::entity_id);
        move |_, window, cx| sessions.update(cx, |sessions, cx| sessions.show(tab, window, cx))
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
    fn side_panel(&self, cx: &App) -> Option<SidePanel> {
        let subject = match self.sessions.read(cx).active() {
            Some(tab) => Subject::Session(tab.clone()),
            None => {
                let area = self.area_views[self.area].clone()?;
                let area = area.downcast::<HostsArea>().ok()?;
                Subject::Host(area.read(cx).selected())
            }
        };
        let context = AreaContext {
            hosts: self.hosts.clone(),
            sessions: self.sessions.clone(),
        };
        Some(SidePanel::new(context, subject))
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
        let content = match active {
            Some(tab) => tab.into_any_element(),
            None => self.vault(window, cx),
        };
        let side_panel = self.side_panel(cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.title_bar(side_panel.is_some(), cx))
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

/// Shows the state of a Session beside its name.
fn state_mark(state: SessionState) -> AnyElement {
    if state == SessionState::Connected {
        return LiveDot::new("state").into_any_element();
    }
    div()
        .id("state")
        .test_support()
        .role(Role::Image)
        .aria_label(state.label())
        .size(tokens::SPACE_S)
        .rounded_full()
        .border_1()
        .border_color(Hsla::from(tokens::TEXT_MUTED))
        .into_any_element()
}

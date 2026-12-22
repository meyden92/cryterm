use std::collections::HashMap;

use cryterm_ui::{
    Card, EmptyState, ListColumn, ListHeader, ListRow, LiveDot, SectionHeading, TruncatedText,
    tokens,
};
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, FocusHandle, FontWeight, IntoElement, KeyDownEvent,
    KeyboardButton, Pixels, Render, Role, Window,
    assets::IconName,
    component::{
        Disableable, ElementExt, Selectable,
        button::{Button, ButtonGroup},
        scroll::ScrollableElement,
    },
    div,
    prelude::*,
    px,
};

use crate::{AreaContext, Host, HostId, command_palette, last_used::last_used};

/// The cards share the width evenly, but none gets narrower than this.
const CARD_MIN_WIDTH: Pixels = px(180.);

const LIST_COLUMNS: [ListColumn; 5] = [
    ListColumn {
        title: "Name",
        share: 5.,
    },
    ListColumn {
        title: "Address",
        share: 5.,
    },
    ListColumn {
        title: "User",
        share: 3.,
    },
    ListColumn {
        title: "Key",
        share: 3.,
    },
    ListColumn {
        title: "Last used",
        share: 4.,
    },
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum HostsView {
    Cards,
    List,
}

/// The Area that shows all Hosts.
pub struct HostsArea {
    context: AreaContext,
    view: HostsView,
    selected: Option<HostId>,
    focus: HashMap<HostId, FocusHandle>,
    /// How many cards fit beside each other.
    columns: usize,
}

/// The Hosts that stand below the same heading.
struct Section {
    /// `None` for the Hosts without a Group.
    group: Option<String>,
    hosts: Vec<Host>,
}

impl HostsArea {
    pub fn new(context: AreaContext) -> Self {
        Self {
            context,
            view: HostsView::Cards,
            selected: None,
            focus: HashMap::new(),
            // Correct for the size in which the window opens.
            columns: 4,
        }
    }

    pub fn selected(&self) -> Option<HostId> {
        self.selected
    }

    /// All Hosts in the order in which they are shown.
    fn sections(&self, cx: &App) -> Vec<Section> {
        let mut sections: Vec<Section> = Vec::new();
        for host in self.context.hosts.read(cx).list() {
            let host = host.clone();
            match sections.iter_mut().find(|other| other.group == host.group) {
                Some(section) => section.hosts.push(host),
                None => sections.push(Section {
                    group: host.group.clone(),
                    hosts: vec![host],
                }),
            }
        }
        sections.sort_by_key(|section| {
            let name = section.group.as_ref().map(|group| group.to_lowercase());
            (name.is_none(), name)
        });
        sections
    }

    fn select(&mut self, id: HostId, cx: &mut Context<Self>) {
        self.selected = Some(id);
        cx.notify();
    }

    /// Moves the selection and the keyboard from the focused Host to the one
    /// that lies in the direction of the arrow key.
    fn move_selection(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let columns = match self.view {
            HostsView::Cards => self.columns,
            HostsView::List => 1,
        };
        let sections = self.sections(cx);
        let rows: Vec<&[Host]> = sections
            .iter()
            .flat_map(|section| section.hosts.chunks(columns))
            .collect();
        let is_focused = |host: &Host| self.focus[&host.id].is_focused(window);
        let position = rows.iter().enumerate().find_map(|(row, hosts)| {
            let column = hosts.iter().position(is_focused)?;
            Some((row, column))
        });
        let Some((row, column)) = position else {
            return;
        };
        let last_row = rows.len() - 1;
        let last_column = rows[row].len() - 1;
        let (row, column) = match event.keystroke.key.as_str() {
            "left" | "right" if self.view == HostsView::List => return,
            "left" if column > 0 => (row, column - 1),
            // The end of the row above.
            "left" if row > 0 => (row - 1, usize::MAX),
            "right" if column < last_column => (row, column + 1),
            "right" if row < last_row => (row + 1, 0),
            "up" => (row.saturating_sub(1), column),
            "down" => (last_row.min(row + 1), column),
            "left" | "right" => (row, column),
            _ => return,
        };
        let id = rows[row][column.min(rows[row].len() - 1)].id;
        self.select(id, cx);
        self.focus[&id].focus(window, cx);
        cx.stop_propagation();
    }

    /// The keyboard stays with the Host when the view changes.
    fn focus_handle(&mut self, id: HostId, is_tab_stop: bool, cx: &mut App) -> FocusHandle {
        let focus = self.focus.entry(id);
        let focus = focus.or_insert_with(|| cx.focus_handle());
        focus.clone().tab_stop(is_tab_stop)
    }

    /// Selects the Host, or connects to it for a double click or Enter.
    fn choose(
        &mut self,
        host: &Host,
        click: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select(host.id, cx);
        let connects = match click {
            ClickEvent::Keyboard(click) => click.button == KeyboardButton::Enter,
            _ => click.click_count() == 2,
        };
        if connects {
            self.context.connect(host, window, cx);
        }
    }

    fn is_live(&self, id: HostId, cx: &App) -> bool {
        let sessions = self.context.sessions.read(cx);
        sessions.live_session(id, cx).is_some()
    }

    fn card(&mut self, host: Host, is_tab_stop: bool, cx: &mut Context<Self>) -> Card {
        let focus = self.focus_handle(host.id, is_tab_stop, cx);
        let address = format!("{}@{}", host.target.user, host.target.host);
        Card::new(host.id, host.name.clone(), &focus)
            .selected(self.selected == Some(host.id))
            .child(name(&host, self.is_live(host.id, cx)))
            .child(
                div()
                    .text_size(tokens::FONT_SIZE_S)
                    .text_color(tokens::TEXT_MUTED)
                    .child(TruncatedText::new("address", address)),
            )
            .on_click(cx.listener(move |area, click, window, cx| {
                area.choose(&host, click, window, cx);
            }))
    }

    fn row(&mut self, host: Host, is_tab_stop: bool, cx: &mut Context<Self>) -> ListRow {
        let focus = self.focus_handle(host.id, is_tab_stop, cx);
        let is_live = self.is_live(host.id, cx);
        let last_used = match is_live {
            true => "Live".to_owned(),
            false => last_used(host.last_used),
        };
        ListRow::new(host.id, host.name.clone(), &focus, &LIST_COLUMNS)
            .selected(self.selected == Some(host.id))
            .child(name(&host, is_live))
            .child(TruncatedText::new("address", host.target.host.clone()))
            .child(TruncatedText::new("user", host.target.user.clone()))
            .child(TruncatedText::new("key", host.key_name.clone()))
            .child(
                div()
                    .when(is_live, |cell| cell.text_color(tokens::LIVE))
                    .child(TruncatedText::new("last-used", last_used)),
            )
            .on_click(cx.listener(move |area, click, window, cx| {
                area.choose(&host, click, window, cx);
            }))
    }

    fn hosts(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let sections = self.sections(cx);
        // Tab stops once, and the arrow keys lead to the others.
        let first = sections.first().map(|section| section.hosts[0].id);
        let tab_stop = self.selected.or(first);
        let sections: Vec<_> = sections
            .into_iter()
            .enumerate()
            .map(|(index, section)| {
                let title = section.group.unwrap_or_else(|| "No group".to_owned());
                let hosts = section.hosts.into_iter();
                let hosts = match self.view {
                    HostsView::Cards => div()
                        .grid()
                        .grid_cols(self.columns as u16)
                        .gap(tokens::SPACE_M)
                        .children(hosts.map(|host| {
                            let is_tab_stop = tab_stop == Some(host.id);
                            self.card(host, is_tab_stop, cx)
                        })),
                    HostsView::List => div().flex().flex_col().children(hosts.map(|host| {
                        let is_tab_stop = tab_stop == Some(host.id);
                        self.row(host, is_tab_stop, cx)
                    })),
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(tokens::SPACE_S)
                    .child(SectionHeading::new(("group", index), title).nested())
                    .child(hosts)
            })
            .collect();
        let area = cx.weak_entity();
        let columns = self.columns;
        div()
            .id("hosts")
            .role(Role::ListBox)
            .aria_label("All hosts")
            .on_key_down(cx.listener(Self::move_selection))
            .flex()
            .flex_col()
            .gap(tokens::SPACE_XL)
            .when(self.view == HostsView::List, |hosts| {
                hosts
                    .gap(tokens::SPACE_M)
                    .child(ListHeader::new(&LIST_COLUMNS))
            })
            .children(sections)
            .on_prepaint(move |bounds, window, cx| {
                let fitting = fitting_columns(bounds.size.width);
                if fitting != columns {
                    // While the window is drawn, nothing can ask for another frame.
                    window.defer(cx, move |_, cx| {
                        let _ = area.update(cx, |area, cx| {
                            area.columns = fitting;
                            cx.notify();
                        });
                    });
                }
            })
            .into_any_element()
    }

    fn view_switch(&self, cx: &mut Context<Self>) -> ButtonGroup {
        let button = |id, name, icon, view| {
            Button::new(id)
                .icon(icon)
                .tooltip(name)
                .selected(self.view == view)
                .on_click(cx.listener(move |area, _, _, cx| {
                    area.view = view;
                    cx.notify();
                }))
        };
        ButtonGroup::new("hosts-view")
            .child(button(
                "show-cards",
                "Cards",
                IconName::LayoutGrid,
                HostsView::Cards,
            ))
            .child(button("show-list", "List", IconName::List, HostsView::List))
    }
}

/// The name of a Host, with a mark while a Session is connected.
fn name(host: &Host, is_live: bool) -> impl IntoElement + use<> {
    div()
        .flex()
        .items_center()
        .gap(tokens::SPACE_S)
        .font_weight(FontWeight::MEDIUM)
        .when(is_live, |name| name.child(LiveDot::new("live")))
        .child(TruncatedText::new("name", host.name.clone()))
}

fn fitting_columns(width: Pixels) -> usize {
    let columns = (width + tokens::SPACE_M) / (CARD_MIN_WIDTH + tokens::SPACE_M);
    (columns as usize).max(1)
}

impl Render for HostsArea {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = if self.context.hosts.read(cx).list().is_empty() {
            EmptyState::new(
                "no-hosts",
                "No hosts yet",
                "Your hosts will come with the vault.",
            )
            .icon(IconName::Server)
            .into_any_element()
        } else {
            div()
                .size_full()
                .p(tokens::SPACE_XL)
                .flex()
                .flex_col()
                .gap(tokens::SPACE_L)
                .child(SectionHeading::new("all-hosts", "All hosts"))
                .child(self.hosts(cx))
                .overflow_y_scrollbar()
                .into_any_element()
        };
        let head = div()
            .flex()
            .flex_shrink_0()
            .justify_between()
            .gap(tokens::SPACE_M)
            .px(tokens::SPACE_XL)
            .py(tokens::SPACE_M)
            .border_b_1()
            .border_color(tokens::BORDER)
            .child(command_palette::field(cx))
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .gap(tokens::SPACE_M)
                    .child(self.view_switch(cx))
                    .child(
                        Button::new("new-host")
                            .icon(IconName::Plus)
                            .label("New host")
                            .tooltip("Comes with the vault")
                            // GPUI Kit makes it too dark to read when it is disabled.
                            .text_color(tokens::TEXT_MUTED)
                            .disabled(true),
                    ),
            );
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(head)
            .child(div().flex_1().min_h_0().child(content))
    }
}

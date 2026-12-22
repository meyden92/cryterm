use std::collections::HashMap;

use cryterm_ui::{Card, EmptyState, LiveDot, SectionHeading, TruncatedText, tokens};
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, FocusHandle, FontWeight, IntoElement, KeyDownEvent,
    KeyboardButton, Pixels, Render, Role, Window,
    assets::IconName,
    component::{Disableable, ElementExt, button::Button, scroll::ScrollableElement},
    div,
    prelude::*,
    px,
};

use crate::{AreaContext, Host, HostId, command_palette};

/// The cards share the width evenly, but none gets narrower than this.
const CARD_MIN_WIDTH: Pixels = px(180.);

/// The Area that shows all Hosts.
pub struct HostsArea {
    context: AreaContext,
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
        let sections = self.sections(cx);
        let rows: Vec<&[Host]> = sections
            .iter()
            .flat_map(|section| section.hosts.chunks(self.columns))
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

    fn card(&mut self, host: Host, is_tab_stop: bool, cx: &mut Context<Self>) -> Card {
        let focus = self.focus.entry(host.id);
        let focus = focus.or_insert_with(|| cx.focus_handle());
        let focus = focus.clone().tab_stop(is_tab_stop);
        let address = format!("{}@{}", host.target.user, host.target.host);
        let name = host.name.clone();
        let sessions = self.context.sessions.read(cx);
        let is_live = sessions.live_session(host.id, cx).is_some();
        let id = host.id;
        Card::new(id, name.clone(), &focus)
            .selected(self.selected == Some(id))
            .on_click(cx.listener(move |area, click: &ClickEvent, window, cx| {
                area.select(id, cx);
                let connects = match click {
                    ClickEvent::Keyboard(click) => click.button == KeyboardButton::Enter,
                    _ => click.click_count() == 2,
                };
                if connects {
                    area.context.connect(&host, window, cx);
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(tokens::SPACE_S)
                    .font_weight(FontWeight::MEDIUM)
                    .when(is_live, |name| name.child(LiveDot::new("live")))
                    .child(TruncatedText::new("name", name)),
            )
            .child(
                div()
                    .text_size(tokens::FONT_SIZE_S)
                    .text_color(tokens::TEXT_MUTED)
                    .child(TruncatedText::new("address", address)),
            )
    }

    fn cards(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let sections = self.sections(cx);
        // Tab stops once, and the arrow keys lead to the others.
        let first = sections.first().map(|section| section.hosts[0].id);
        let tab_stop = self.selected.or(first);
        let sections: Vec<_> = sections
            .into_iter()
            .enumerate()
            .map(|(index, section)| {
                let title = section.group.unwrap_or_else(|| "No group".to_owned());
                let cards: Vec<_> = section
                    .hosts
                    .into_iter()
                    .map(|host| {
                        let is_tab_stop = tab_stop == Some(host.id);
                        self.card(host, is_tab_stop, cx)
                    })
                    .collect();
                div()
                    .flex()
                    .flex_col()
                    .gap(tokens::SPACE_S)
                    .child(SectionHeading::new(("group", index), title).nested())
                    .child(
                        div()
                            .grid()
                            .grid_cols(self.columns as u16)
                            .gap(tokens::SPACE_M)
                            .children(cards),
                    )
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
                .child(self.cards(cx))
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
                Button::new("new-host")
                    .icon(IconName::Plus)
                    .label("New host")
                    .tooltip("Comes with the vault")
                    // GPUI Kit makes it too dark to read when it is disabled.
                    .text_color(tokens::TEXT_MUTED)
                    .disabled(true),
            );
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(head)
            .child(div().flex_1().min_h_0().child(content))
    }
}

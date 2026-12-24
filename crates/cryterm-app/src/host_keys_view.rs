use std::{collections::HashMap, ops::Range, rc::Rc};

use cryterm_ssh::HostKey;
use cryterm_ui::{
    DetailList, EmptyState, FilterField, FilterFieldEvent, ListColumn, ListHeader, ListRow,
    SectionHeading, TruncatedText, tokens,
};
use cryterm_vault::{Contents, HostId};
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Entity, Focusable, IntoElement, KeyDownEvent, Render,
    Role, ScrollStrategy, Subscription, UniformListScrollHandle, Window,
    assets::IconName,
    component::{
        Disableable,
        button::Button,
        input::{Escape, IndentInline, MoveDown},
        scroll::ScrollableElement,
    },
    div,
    prelude::*,
    uniform_list,
};

use crate::{
    AreaContext, VaultEvent,
    hosts::{address_with_port, contains_words},
    question::{Question, answer, ask},
    row_selection::RowSelection,
};

const COLUMNS: [ListColumn; 5] = [
    ListColumn {
        title: "Address",
        share: 5.,
    },
    ListColumn {
        title: "Through",
        share: 3.,
    },
    ListColumn {
        title: "Type",
        share: 3.,
    },
    ListColumn {
        title: "Fingerprint",
        share: 5.,
    },
    ListColumn {
        title: "Hosts",
        share: 4.,
    },
];

/// All confirmed host keys, one in each row.
pub(crate) struct HostKeysView {
    context: AreaContext,
    /// Made anew when the Vault changes, because reading a thousand keys takes too
    /// long for every frame.
    rows: Vec<Rc<Row>>,
    /// Those that match the filter.
    shown: Vec<Rc<Row>>,
    selection: RowSelection<RowId>,
    filter: Entity<FilterField>,
    scroll: UniformListScrollHandle,
    _subscriptions: [Subscription; 3],
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct RowId {
    address: String,
    port: u16,
    jump_host: Option<HostId>,
    /// As it is in the Vault.
    key: String,
}

struct Row {
    id: RowId,
    /// `None` if the key cannot be read.
    key: Option<ReadableKey>,
    /// Whether the address has no other key.
    is_only_key: bool,
    through: String,
    /// The names of the Hosts that insist on the key.
    hosts: Vec<String>,
}

struct ReadableKey {
    kind: String,
    fingerprint: String,
}

impl HostKeysView {
    pub fn new(context: AreaContext, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| FilterField::new("Filter host keys", window, cx));
        let mut view = Self {
            _subscriptions: [
                cx.observe(&context.vault, |view, _, cx| view.refresh(cx)),
                cx.subscribe_in(&context.vault, window, |view, _, event, window, cx| {
                    if *event == VaultEvent::Locked {
                        view.selection = RowSelection::default();
                        view.filter
                            .update(cx, |filter, cx| filter.clear(window, cx));
                    }
                }),
                cx.subscribe_in(&filter, window, |view, _, event, window, cx| match event {
                    FilterFieldEvent::Changed => view.apply_filter(cx),
                    FilterFieldEvent::Confirmed => {
                        if let Some(index) = view.current() {
                            view.show_row(index, window, cx);
                        }
                    }
                }),
            ],
            context,
            rows: Vec::new(),
            shown: Vec::new(),
            selection: RowSelection::default(),
            filter,
            scroll: UniformListScrollHandle::new(),
        };
        view.refresh(cx);
        view
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let contents = self.context.vault.read(cx).contents();
        self.rows = contents.map(rows).unwrap_or_default();
        self.apply_filter(cx);
    }

    fn apply_filter(&mut self, cx: &mut Context<Self>) {
        let text = self.filter.read(cx).text(cx);
        let shown = self.rows.iter().filter(|row| row.matches(&text));
        self.shown = shown.cloned().collect();
        cx.notify();
    }

    /// Filters by the address and selects its first key.
    pub fn show(
        &mut self,
        address: &str,
        port: u16,
        jump_host: Option<HostId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.filter
            .update(cx, |filter, cx| filter.set_text(address, window, cx));
        // The event of the filter comes too late for the lines below.
        self.apply_filter(cx);
        let index = self.shown.iter().position(|row| {
            row.id.address.eq_ignore_ascii_case(address)
                && row.id.port == port
                && row.id.jump_host == jump_host
        });
        match index {
            Some(index) => self.show_row(index, window, cx),
            None => {
                self.selection.selected = None;
                self.filter.focus_handle(cx).focus(window, cx);
            }
        }
    }

    /// Selects the row and gives it the keyboard.
    fn show_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selection.selected = Some(self.shown[index].id.clone());
        self.focus_row(index, window, cx);
    }

    fn focus_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.shown[index].id.clone();
        let focus = self.selection.focus_handle(id, true, cx);
        focus.focus(window, cx);
        self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// The row that the keyboard gets to first: the selected one if it is shown.
    fn current(&self) -> Option<usize> {
        let selected = self.selection.selected.as_ref();
        let index = self.shown.iter().position(|row| Some(&row.id) == selected);
        index.or((!self.shown.is_empty()).then_some(0))
    }

    fn move_selection(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ids: Vec<_> = self.shown.iter().map(|row| row.id.clone()).collect();
        if self.selection.follow_key(event, &ids, window, cx) {
            if let Some(index) = self.current() {
                self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
            }
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// Moves the keyboard from the filter to the rows, if there are any.
    fn leave_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.current() {
            Some(index) => self.focus_row(index, window, cx),
            None => cx.propagate(),
        }
    }

    /// For the head of the Area.
    pub fn filter(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        self.filter.update(cx, |field, cx| {
            // A filter that is left over can still be cleared.
            let is_disabled = self.rows.is_empty() && field.is_empty(cx);
            field.set_disabled(is_disabled, cx);
        });
        div()
            .on_action(cx.listener(|view, _: &IndentInline, window, cx| {
                view.leave_filter(window, cx);
            }))
            .on_action(cx.listener(|view, _: &MoveDown, window, cx| {
                view.leave_filter(window, cx);
            }))
            .on_action(cx.listener(|view, _: &Escape, window, cx| {
                view.leave_filter(window, cx);
            }))
            .child(self.filter.clone())
    }

    /// Those of the rows that are in view.
    fn visible_rows(
        &mut self,
        range: Range<usize>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let focused = self.shown.iter().position(|row| {
            let focus = self.selection.focus_handle(row.id.clone(), true, cx);
            focus.is_focused(window)
        });
        // An element that is not drawn loses the keyboard.
        let hidden = focused.filter(|index| !range.contains(index)).map(|index| {
            let id = self.shown[index].id.clone();
            div().track_focus(&self.selection.focus_handle(id, false, cx))
        });
        // Tab stops once, and the arrow keys lead to the others.
        let tab_stop = focused.or(self.current());
        let tab_stop = tab_stop.filter(|index| range.contains(index));
        let tab_stop = tab_stop.unwrap_or(range.start);
        let rows = range.map(|index| {
            let row = self.shown[index].clone();
            let id = row.id.clone();
            let focus = self
                .selection
                .focus_handle(id.clone(), index == tab_stop, cx);
            let (kind, fingerprint) = row.kind_and_fingerprint();
            ListRow::new(("host-key", index), row.label(), &focus, &COLUMNS)
                .selected(self.selection.selected.as_ref() == Some(&id))
                .child(TruncatedText::new("address", row.address()))
                .child(TruncatedText::new("through", row.through.clone()))
                .child(TruncatedText::new("type", kind.to_owned()))
                .child(TruncatedText::new("fingerprint", fingerprint.to_owned()))
                .child(TruncatedText::new("hosts", row.host_names()))
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.selection.selected = Some(id.clone());
                    cx.notify();
                }))
        });
        let mut rows: Vec<_> = rows.map(|row| div().w_full().child(row)).collect();
        if let Some(first) = rows.first_mut() {
            first.extend(hidden.map(IntoElement::into_any_element));
        }
        rows.into_iter()
            .map(IntoElement::into_any_element)
            .collect()
    }

    fn selected_row(&self) -> Option<&Rc<Row>> {
        let selected = self.selection.selected.as_ref()?;
        self.rows.iter().find(|row| row.id == *selected)
    }

    fn ask_to_forget(&self, window: &mut Window, cx: &mut App) {
        let Some(row) = self.selected_row() else {
            return;
        };
        let RowId {
            address,
            port,
            jump_host,
            key,
        } = row.id.clone();
        let through = jump_host.map(|_| row.through.as_str());
        let place = place(&address, port, through);
        let question = match row.is_only_key {
            true => forget_question(&place),
            false => Question {
                description: format!(
                    "CryTerm then no longer accepts this key from {place}. The \
                     other keys you trust for this address stay, and only without any does \
                     CryTerm ask again whether you trust the host."
                )
                .into(),
                ..forget_question(&place)
            },
        };
        let known_hosts = self.context.hosts.read(cx).known_hosts();
        // If it fails, the window tells.
        let forget = move |_: &mut Window, cx: &mut App| {
            known_hosts
                .forget_key(&address, port, jump_host, &key, cx)
                .detach();
        };
        ask(question, forget, self.context.sessions.clone(), window, cx);
    }
}

impl Row {
    fn address(&self) -> String {
        address_with_port(&self.id.address, self.id.port)
    }

    fn kind_and_fingerprint(&self) -> (&str, &str) {
        match &self.key {
            Some(key) => (&key.kind, &key.fingerprint),
            None => ("Unknown", "Cannot be read"),
        }
    }

    fn host_names(&self) -> String {
        match self.hosts.is_empty() {
            true => "Not saved".to_owned(),
            false => self.hosts.join(", "),
        }
    }

    /// Tells the row apart from the others for assistive technologies.
    fn label(&self) -> String {
        let (kind, fingerprint) = self.kind_and_fingerprint();
        let address = self.address();
        format!("{address}, {}, {kind}, {fingerprint}", self.through)
    }

    fn matches(&self, text: &str) -> bool {
        let address = self.address();
        let (_, fingerprint) = self.kind_and_fingerprint();
        let details = [address.as_str(), &self.through, fingerprint].into_iter();
        contains_words(text, details.chain(self.hosts.iter().map(String::as_str)))
    }
}

/// One row for each key, by address and then by the way there.
fn rows(contents: &Contents) -> Vec<Rc<Row>> {
    let mut hosts: HashMap<_, Vec<_>> = HashMap::new();
    for host in &contents.hosts {
        if host.deleted_at.is_none() {
            let place = (host.address.to_ascii_lowercase(), host.port, host.jump_host);
            hosts.entry(place).or_default().push(host.name.clone());
        }
    }
    let through = |jump_host| {
        let host = contents.hosts.iter().find(|host| host.id == jump_host);
        host.map_or("Deleted host".to_owned(), |host| host.name.clone())
    };
    let mut known_hosts: Vec<_> = contents.known_hosts.iter().collect();
    known_hosts.sort_by_cached_key(|known| {
        let through = known.jump_host.map(|id| through(id).to_lowercase());
        (known.address.to_ascii_lowercase(), known.port, through)
    });
    let rows = known_hosts.into_iter().flat_map(|known| {
        let address = known.address.to_ascii_lowercase();
        let hosts = hosts.get(&(address, known.port, known.jump_host));
        known.keys.iter().map(move |key| {
            Rc::new(Row {
                id: RowId {
                    address: known.address.clone(),
                    port: known.port,
                    jump_host: known.jump_host,
                    key: key.clone(),
                },
                key: HostKey::from_openssh(key).ok().map(|key| ReadableKey {
                    kind: key.key_type().to_owned(),
                    fingerprint: key.fingerprint(),
                }),
                is_only_key: known.keys.len() == 1,
                through: known.jump_host.map_or("Direct".to_owned(), through),
                hosts: hosts.cloned().unwrap_or_default(),
            })
        })
    });
    rows.collect()
}

/// What a host key counts for, as part of a sentence. `through` is the name of the
/// Jump Host.
pub(crate) fn place(address: &str, port: u16, through: Option<&str>) -> String {
    let way = through.map_or(String::new(), |name| format!(" through {name}"));
    format!("{address}, port {port}{way}")
}

/// What the user is asked before the last key of a [`place`] goes.
pub(crate) fn forget_question(place: &str) -> Question {
    Question {
        title: "Forget the host key?".into(),
        description: format!(
            "The next time you connect to {place}, CryTerm shows you the key of \
             the host and asks whether you trust it. Do this only if you know why the host has \
             another key, for example because it was reinstalled."
        )
        .into(),
        is_production: false,
        details: None,
        yes: || answer("Forget host key"),
    }
}

/// What the side panel shows about the selected host key.
pub(crate) fn host_key_details(view: &Entity<HostKeysView>, cx: &App) -> AnyElement {
    let Some(row) = view.read(cx).selected_row() else {
        return EmptyState::new(
            "no-host-key-selected",
            "No host key selected",
            "Select a host key to see its details.",
        )
        .into_any_element();
    };
    let (kind, fingerprint) = row.kind_and_fingerprint();
    let copied = row.key.as_ref().map(|key| key.fingerprint.clone());
    let details = DetailList::new("host-key-details")
        .row("Address", row.id.address.clone())
        .row("Port", row.id.port.to_string())
        .row("Through", row.through.clone())
        .row("Type", kind.to_owned())
        .row("Fingerprint", fingerprint.to_owned())
        .row("Hosts", row.host_names());
    let view = view.clone();
    div()
        .min_h_0()
        .flex()
        .flex_col()
        .gap(tokens::SPACE_L)
        .child(SectionHeading::new("side-panel-host-key", row.address()))
        .child(div().min_h_0().child(details).overflow_y_scrollbar())
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .flex_col()
                .gap(tokens::SPACE_S)
                .child(
                    Button::new("copy-fingerprint")
                        .label("Copy fingerprint")
                        .disabled(copied.is_none())
                        .on_click(move |_, _, cx| {
                            if let Some(fingerprint) = copied.clone() {
                                cx.write_to_clipboard(ClipboardItem::new_string(fingerprint));
                            }
                        }),
                )
                .child(
                    Button::new("forget-key")
                        .label("Forget")
                        .on_click(move |_, window, cx| {
                            view.update(cx, |view, cx| view.ask_to_forget(window, cx));
                        }),
                ),
        )
        .into_any_element()
}

impl Render for HostKeysView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.rows.is_empty() {
            return EmptyState::new(
                "no-host-keys",
                "No host keys yet",
                "When you connect to a host for the first time and trust it, its key appears here.",
            )
            .icon(IconName::KeyRound)
            .into_any_element();
        }
        if self.shown.is_empty() {
            let text = self.filter.read(cx).text(cx);
            return EmptyState::new(
                "no-host-key-match",
                "No host key matches",
                format!("Filtered by “{}”", text.trim()),
            )
            .icon(IconName::Search)
            .action(
                Button::new("clear-host-key-filter")
                    .label("Clear filter")
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.filter
                            .update(cx, |filter, cx| filter.clear(window, cx));
                        view.filter.focus_handle(cx).focus(window, cx);
                    })),
            )
            .into_any_element();
        }
        let rows = uniform_list(
            "rows",
            self.shown.len(),
            cx.processor(|view, range, window, cx| view.visible_rows(range, window, cx)),
        )
        .size_full()
        .track_scroll(&self.scroll);
        let list = div()
            .id("host-keys")
            .role(Role::ListBox)
            .aria_label("All host keys")
            .on_key_down(cx.listener(Self::move_selection))
            .relative()
            .flex_1()
            .min_h_0()
            .child(rows)
            .vertical_scrollbar(&self.scroll);
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(ListHeader::new(&COLUMNS))
            .child(list)
            .into_any_element()
    }
}

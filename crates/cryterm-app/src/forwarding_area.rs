use std::time::Duration;

use cryterm_ui::{
    EmptyState, ListColumn, ListHeader, ListRow, ProductionMark, SectionHeading, TruncatedText,
    tokens,
};
use cryterm_vault::{Contents, EntryId, PortForward, PortForwardId};
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Entity, Hsla, IntoElement, KeyDownEvent, KeyboardButton,
    Pixels, Render, Role, SharedString, Subscription, Task, TestSupportExt, Window,
    assets::IconName,
    component::{Disableable, Icon, Sizable, button::Button, scroll::ScrollableElement},
    div,
    prelude::*,
    px,
};

use crate::{
    AreaContext, Command, ForwardState, Run, VaultEvent,
    deleted_notice::DeletedNotice,
    first_click::first_click,
    forward_activity::failure_text,
    hosts_area::{Marks, production_mark},
    port_forward_details::toggle_text,
    port_forward_form::{PortForwardForm, PortForwardFormEvent, Template},
    port_forwards::{destination, kind, listens_on},
    question::{Question, answer, ask},
    row_selection::RowSelection,
};

/// What the user reads before the changes in the form are lost.
const UNSAVED_PORT_FORWARD: &str = "What you have typed about the port forward is not saved.";

const COLUMNS: [ListColumn; 6] = [
    ListColumn {
        title: "Name",
        share: 4.,
    },
    ListColumn {
        title: "State",
        share: 5.,
    },
    ListColumn {
        title: "Kind",
        share: 2.,
    },
    ListColumn {
        title: "Listens on",
        share: 5.,
    },
    ListColumn {
        title: "Destination",
        share: 5.,
    },
    ListColumn {
        title: "Host",
        share: 3.,
    },
];

/// Of the button at the end of a row, so that its text can change.
const TOGGLE_WIDTH: Pixels = px(56.);

const REFRESH_TIME: Duration = Duration::from_secs(1);

/// The Area that shows all Port Forwards.
pub struct ForwardingArea {
    context: AreaContext,
    rows: RowSelection<PortForwardId>,
    /// What the side panel shows instead of what is selected.
    form: Option<OpenForm>,
    /// Where the last click began, so that a double click is about one row only.
    clicked: Option<PortForwardId>,
    /// Draws anew what changes all the time while something is running.
    refresh: Option<Task<()>>,
    deleted_notice: Entity<DeletedNotice>,
    _vault_events: Subscription,
    _changes: Subscription,
}

struct OpenForm {
    form: Entity<PortForwardForm>,
    /// Where the user wants to go once the Port Forward is saved.
    next: Option<Next>,
    _events: Subscription,
}

/// What comes after the form that is open now.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Next {
    Select(PortForwardId),
    New,
}

impl ForwardingArea {
    pub fn new(context: AreaContext, cx: &mut Context<Self>) -> Self {
        let area = cx.weak_entity();
        let forwards = &context.port_forwards;
        forwards.update(cx, |forwards, _| forwards.set_area(area));
        Self {
            _vault_events: cx.subscribe(&context.vault, |area, _, event, cx| {
                // After restoring, the form is about a Port Forward as it was before.
                if let VaultEvent::Locked | VaultEvent::Restored = event {
                    area.form = None;
                    cx.notify();
                }
            }),
            _changes: cx.observe(&context.port_forwards, |_, _, cx| cx.notify()),
            deleted_notice: cx.new(|cx| DeletedNotice::new(context.vault.clone(), cx)),
            context,
            rows: RowSelection::default(),
            form: None,
            clicked: None,
            refresh: None,
        }
    }

    /// `None` as well if the selected Port Forward is in the Trash or gone.
    pub(crate) fn selected<'a>(&self, cx: &'a App) -> Option<&'a PortForward> {
        let forwards = self.context.port_forwards.read(cx);
        forwards.get(self.rows.selected?, cx)
    }

    /// The form for a Port Forward while it is open.
    pub(crate) fn form(&self) -> Option<&Entity<PortForwardForm>> {
        self.form.as_ref().map(|open| &open.form)
    }

    /// Tells the user what would be lost with the window or with the contents of the
    /// Vault.
    pub(crate) fn unsaved_input(&self, cx: &App) -> Option<&'static str> {
        let has_changes = self.form()?.read(cx).has_changes(cx);
        has_changes.then_some(UNSAVED_PORT_FORWARD)
    }

    /// Takes the hint about what is deleted away.
    pub(crate) fn forget_deleted(&mut self, cx: &mut Context<Self>) {
        self.deleted_notice.update(cx, DeletedNotice::forget);
    }

    /// In the order in which they are shown.
    fn sorted(&self, cx: &App) -> Vec<PortForward> {
        let port_forwards = self.context.port_forwards.read(cx);
        let mut forwards: Vec<_> = port_forwards.list(cx).cloned().collect();
        forwards.sort_by_cached_key(|forward| {
            let is_active = port_forwards.state(forward.id).is_active();
            (!is_active, forward.name.to_lowercase())
        });
        forwards
    }

    /// Selects it, unless there is a form with changes that the user wants to keep.
    pub(crate) fn select(
        &mut self,
        id: PortForwardId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.go_to(Next::Select(id), window, cx);
    }

    /// Opens the form for a new Port Forward, unless there is one with changes that the
    /// user wants to keep.
    pub(crate) fn new_port_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.go_to(Next::New, window, cx);
    }

    /// Opens the form for the selected Port Forward.
    pub(crate) fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(forward) = self.selected(cx).cloned() {
            self.open_form(Template::Edit(&forward), window, cx);
        }
    }

    /// Opens the form for one that is like the selected one.
    pub(crate) fn duplicate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(forward) = self.selected(cx).cloned() {
            self.open_form(Template::Copy(&forward), window, cx);
        }
    }

    pub(crate) fn delete(&mut self, cx: &mut Context<Self>) {
        let Some(forward) = self.selected(cx) else {
            return;
        };
        let (id, name) = (forward.id, forward.name.clone());
        let forwards = self.context.port_forwards.clone();
        let deletion = forwards.update(cx, |forwards, cx| forwards.delete(id, cx));
        self.deleted_notice.update(cx, |notice, cx| {
            let restore = move |contents: &mut Contents| contents.restore_port_forward(id);
            notice.follow(name, deletion, restore, cx);
        });
    }

    /// Returns whether it is there already. Otherwise the form has to be saved
    /// first, or the user has to decide whether to discard the changes in it.
    fn go_to(&mut self, next: Next, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(open) = &mut self.form {
            let form = open.form.read(cx);
            if form.is_saving() {
                open.next = Some(next);
                return false;
            }
            if let Next::Select(id) = next
                && form.port_forward() == Some(id)
            {
                return true;
            }
            if form.has_changes(cx) {
                self.ask_to_discard(next, window, cx);
                return false;
            }
        }
        self.discard_form(next, window, cx);
        true
    }

    fn discard_form(&mut self, next: Next, window: &mut Window, cx: &mut Context<Self>) {
        self.form = None;
        match next {
            Next::Select(id) => self.rows.selected = Some(id),
            Next::New => self.open_form(Template::New, window, cx),
        }
        cx.notify();
    }

    fn ask_to_discard(&self, next: Next, window: &mut Window, cx: &mut Context<Self>) {
        let area = cx.weak_entity();
        let discard = move |window: &mut Window, cx: &mut App| {
            // The Area lives as long as the window.
            let _ = area.update(cx, |area, cx| {
                area.discard_form(next, window, cx);
                if let Next::Select(id) = next {
                    area.focus_row(id, window, cx);
                }
            });
        };
        let question = Question {
            title: "Discard your changes?".into(),
            description: UNSAVED_PORT_FORWARD.into(),
            is_production: false,
            details: None,
            yes: || answer("Discard"),
        };
        ask(question, discard, self.context.sessions.clone(), window, cx);
    }

    fn open_form(&mut self, template: Template, window: &mut Window, cx: &mut Context<Self>) {
        let form = cx.new(|cx| PortForwardForm::new(self.context.clone(), template, window, cx));
        let events = cx.subscribe_in(&form, window, Self::handle_form_event);
        form.update(cx, |form, cx| form.focus(window, cx));
        self.form = Some(OpenForm {
            form,
            next: None,
            _events: events,
        });
        cx.notify();
    }

    fn handle_form_event(
        &mut self,
        form: &Entity<PortForwardForm>,
        event: &PortForwardFormEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let had_focus = form.read(cx).has_focus(window, cx);
        let next = self.form.as_mut().and_then(|open| open.next.take());
        let next = match event {
            PortForwardFormEvent::NotSaved => return,
            PortForwardFormEvent::Saved(id) => Some(next.unwrap_or(Next::Select(*id))),
            PortForwardFormEvent::Cancelled => None,
        };
        self.form = None;
        match next {
            Some(Next::New) => return self.open_form(Template::New, window, cx),
            Some(Next::Select(id)) => self.rows.selected = Some(id),
            None => {}
        }
        let selected = self.selected(cx).map(|forward| forward.id);
        if let Some(id) = selected
            && had_focus
        {
            self.focus_row(id, window, cx);
        }
        cx.notify();
    }

    fn focus_row(&mut self, row: PortForwardId, window: &mut Window, cx: &mut Context<Self>) {
        self.rows.focus_handle(row, true, cx).focus(window, cx);
    }

    fn move_selection(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ids: Vec<_> = self.sorted(cx).iter().map(|forward| forward.id).collect();
        if let Some(row) = self.rows.next_row(event, &ids, window) {
            cx.stop_propagation();
            if self.go_to(Next::Select(row), window, cx) {
                self.focus_row(row, window, cx);
            }
        }
    }

    /// Selects it, or starts or stops it for a double click or Enter.
    fn choose(
        &mut self,
        id: PortForwardId,
        click: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if click.click_count() <= 1 {
            self.clicked = Some(id);
        } else if self.clicked != Some(id) {
            return;
        }
        if !self.go_to(Next::Select(id), window, cx) {
            return;
        }
        let toggles = match click {
            ClickEvent::Keyboard(click) => click.button == KeyboardButton::Enter,
            _ => click.click_count() == 2,
        };
        if toggles {
            window.dispatch_action(Box::new(Run(Command::TogglePortForward(id))), cx);
        }
    }

    fn row(&mut self, forward: PortForward, is_tab_stop: bool, cx: &mut Context<Self>) -> ListRow {
        let id = forward.id;
        let focus = self.rows.focus_handle(id, is_tab_stop, cx);
        let vault = self.context.vault.read(cx);
        let has_conflict = vault.has_conflict(EntryId::PortForward(id));
        // It is about the Host, so it stands beside that one.
        let production = production_mark(forward.host, self.context.hosts.read(cx), cx);
        let forwards = self.context.port_forwards.read(cx);
        let host = forwards.host_name(&forward, cx);
        let state = forwards.state(id);
        let is_running = matches!(state, ForwardState::Running { .. });
        let failure = forwards
            .activity(id)
            .and_then(|activity| activity.last_failure);
        let failure = failure.filter(|failure| is_running && !failure.is_over);
        let state_cell = div()
            .flex()
            .items_center()
            .gap(tokens::SPACE_XS)
            .children(failure.map(|failure| failure_mark(failure_text(&failure, &host))))
            .child(TruncatedText::new("state", state.text(cx)));
        let goes_on = state.goes_on();
        let toggle = toggle_text(goes_on);
        let toggle = Button::new("toggle")
            .small()
            .w(TOGGLE_WIDTH)
            .label(toggle)
            .accessibility_label(format!("{toggle} {}", forward.name))
            // The row does the same for Enter.
            .tab_stop(false)
            .disabled(!goes_on && forwards.obstacle(id, cx).is_some())
            .on_click(first_click(move |window, cx| {
                window.dispatch_action(Box::new(Run(Command::TogglePortForward(id))), cx);
            }));
        let element_id = SharedString::from(format!("{id:?}"));
        let mut marks = Marks {
            is_live: is_running,
            production,
            has_conflict,
        };
        let label = marks.label(&forward.name);
        let host_cell = div()
            .flex()
            .items_center()
            .gap(tokens::SPACE_S)
            .child(TruncatedText::new("host", host.clone()))
            .children(marks.production.take().map(ProductionMark::short));
        ListRow::new(element_id, label, &focus, &COLUMNS)
            .selected(self.rows.selected == Some(id))
            .child(marks.beside(forward.name))
            .child(state_cell)
            .child(TruncatedText::new("kind", kind(&forward.rule)))
            .child(TruncatedText::new(
                "listens-on",
                listens_on(&forward.rule, &host),
            ))
            .child(TruncatedText::new(
                "destination",
                destination(&forward.rule),
            ))
            .child(host_cell)
            .on_click(cx.listener(move |area, click, window, cx| {
                area.choose(id, click, window, cx);
            }))
            .actions(toggle)
    }

    fn list(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let forwards = self.sorted(cx);
        let Some(first) = forwards.first() else {
            return EmptyState::new(
                "no-port-forwards",
                "No port forwards yet",
                "Add one to reach services behind a host.",
            )
            .icon(IconName::ArrowLeftRight)
            .into_any_element();
        };
        // Tab stops once, and the arrow keys lead to the others.
        let tab_stop = self.selected(cx).map_or(first.id, |forward| forward.id);
        let rows = forwards.into_iter().map(|forward| {
            let is_tab_stop = forward.id == tab_stop;
            self.row(forward, is_tab_stop, cx)
        });
        let rows: Vec<_> = rows.collect();
        div()
            .id("port-forwards")
            .role(Role::ListBox)
            .aria_label("All port forwards")
            .flex()
            .flex_col()
            .child(ListHeader::new(&COLUMNS).actions_width(TOGGLE_WIDTH))
            .children(rows)
            .into_any_element()
    }
}

/// Tells that the last connection of a program has failed. The state has to stand beside
/// it.
fn failure_mark(failure: String) -> impl IntoElement {
    div()
        .id("failure")
        .test_support()
        .role(Role::Image)
        .aria_label("The last connection failed")
        .flex_shrink_0()
        .tooltip(TruncatedText::tooltip("failure-hint", failure.into()))
        .child(
            Icon::new(IconName::TriangleAlert)
                .size(tokens::FONT_SIZE_M)
                .text_color(Hsla::from(tokens::DANGER)),
        )
}

impl Render for ForwardingArea {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.refresh.is_none() && self.context.port_forwards.read(cx).active() > 0 {
            // It ends with the last time that the Area is drawn.
            self.refresh = Some(cx.spawn(async move |area, cx| {
                cx.background_executor().timer(REFRESH_TIME).await;
                // Fails when the window is gone.
                let _ = area.update(cx, |area, cx| {
                    area.refresh = None;
                    cx.notify();
                });
            }));
        }
        let new = Button::new("new-port-forward")
            .icon(IconName::Plus)
            .label("New port forward")
            .on_click(cx.listener(|area, _, window, cx| area.new_port_forward(window, cx)));
        let head = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .gap(tokens::SPACE_M)
            .child(SectionHeading::new(
                "port-forwards-heading",
                "Port forwards",
            ))
            .child(new);
        let content = div()
            .on_key_down(cx.listener(Self::move_selection))
            .size_full()
            .p(tokens::SPACE_XL)
            .flex()
            .flex_col()
            .gap(tokens::SPACE_L)
            .child(head)
            .child(div().flex_grow(1.).child(self.list(cx)))
            .overflow_y_scrollbar();
        div()
            .size_full()
            .flex()
            .flex_col()
            // Above what scrolls, or else it would be out of view in a long list.
            .child(self.deleted_notice.clone())
            .child(div().flex_1().min_h_0().child(content))
    }
}

use std::collections::HashSet;

use cryterm_terminal::{HeldKey, TerminalViewEvent, UserInput};
use cryterm_ui::{ProductionMark, TerminalList, TerminalRow, TruncatedText, tokens};
use cryterm_vault::{Layout, Side, SplitAxis, Workspace, WorkspaceId, WorkspaceView};
use gpui_kit::{
    Along, Anchor, AnyElement, App, Bounds, ClickEvent, Context, DragMoveEvent, Empty, Entity,
    EntityId, EventEmitter, Focusable, Hsla, IntoElement, KeyDownEvent, KeyUpEvent, Pixels, Render,
    Role, ScrollHandle, SharedString, Size, Subscription, TestSupportExt, Window,
    assets::IconName,
    base::ElementExt,
    component::{
        ActiveTheme, Disableable, Sizable,
        button::{Button, ButtonVariants},
        menu::DropdownMenu,
        resizable::resize_handle,
    },
    div,
    prelude::*,
    px, relative,
};

use crate::{
    Command, Run, SessionPane, TerminalPane, Workspaces,
    risk_bar::{Answer, RiskBar, RiskQuestion},
    risky_input::Risk,
    row_selection::RowSelection,
    tab_drag::TabDrag,
    tiling::{self, fractions},
};

/// How many terminals a tab can have.
const MAX_TERMINALS: usize = 32;

/// Of the list in the Focus Mode.
const LIST_WIDTH: Pixels = px(200.);

/// Which terminals there are in the tab has changed, or where they are, or how it shows
/// them.
pub(crate) struct LayoutChanged;

/// The user has dropped another tab beside a terminal of this one.
pub(crate) struct TabDropped {
    pub tab: Entity<WorkspaceTab>,
    pub beside: EntityId,
    pub side: Side,
}

/// A divider that the user drags.
struct DividerDrag {
    tab: EntityId,
    /// Which part to take in every split on the way to the one with the divider.
    split: Vec<usize>,
    /// The index of the part before it.
    after: usize,
}

/// What happens only if the user confirms it.
enum Held {
    /// This goes to these terminals.
    Input(Vec<TerminalPane>, UserInput),
    /// A Broadcast to these begins.
    Broadcast(Vec<TerminalPane>),
}

impl Held {
    fn terminals(&self) -> &[TerminalPane] {
        match self {
            Self::Input(terminals, _) | Self::Broadcast(terminals) => terminals,
        }
    }
}

/// A terminal in the tab with what the tab wants to hear from it.
struct Followed {
    id: EntityId,
    _subscriptions: [Subscription; 2],
}

/// A tab with its terminals. It passes on what the user types.
pub struct WorkspaceTab {
    layout: Layout<TerminalPane>,
    /// The terminal that has the keyboard as long as the tab is shown.
    active: EntityId,
    /// The active one when the user last pressed the mouse, which may make another one
    /// active.
    active_before_press: EntityId,
    view: WorkspaceView,
    /// The Workspace that the tab belongs to. The user may have deleted it since.
    saved_as: Option<WorkspaceId>,
    workspaces: Entity<Workspaces>,
    followed: Vec<Followed>,
    /// Where the terminals were last drawn.
    area: Bounds<Pixels>,
    /// What waits for the answer to this question.
    held: Option<(Held, Entity<RiskBar>)>,
    /// The key of the last answer while it is still down. Repeated, it would go to the
    /// terminal.
    answered_with: HeldKey,
    /// The terminals that get what the user enters in one of them. None while Broadcast
    /// is off, and otherwise at least two.
    participants: HashSet<EntityId>,
    /// Where another tab would go if the user let go of it now.
    drop_place: Option<(EntityId, Side)>,
    /// The list in the Focus Mode.
    rows: RowSelection<EntityId>,
    list_scroll: ScrollHandle,
    /// The terminal to which the list has scrolled last.
    revealed: Option<EntityId>,
}

impl EventEmitter<LayoutChanged> for WorkspaceTab {}
impl EventEmitter<TabDropped> for WorkspaceTab {}

impl WorkspaceTab {
    pub(crate) fn new(
        layout: Layout<TerminalPane>,
        workspaces: Entity<Workspaces>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let first = layout.terminals().next();
        let active = first.expect("a layout has a terminal").id();
        let followed = layout.terminals();
        let followed = followed.map(|terminal| Self::follow(terminal, window, cx));
        Self {
            active,
            active_before_press: active,
            followed: followed.collect(),
            layout,
            view: WorkspaceView::Split,
            saved_as: None,
            workspaces,
            area: Bounds::default(),
            held: None,
            answered_with: HeldKey::default(),
            participants: HashSet::new(),
            drop_place: None,
            rows: RowSelection::default(),
            list_scroll: ScrollHandle::new(),
            revealed: None,
        }
    }

    fn follow(terminal: &TerminalPane, window: &mut Window, cx: &mut Context<Self>) -> Followed {
        let id = terminal.id();
        let input = cx.subscribe_in(
            &terminal.terminal(cx),
            window,
            move |tab, _, event, window, cx| {
                if let TerminalViewEvent::Input(input) = event {
                    tab.enter(id, input, window, cx);
                }
            },
        );
        let changes = terminal.observe(window, cx, move |tab, window, cx| {
            if let Some((held, _)) = &tab.held
                && !held.terminals().iter().all(|it| it.is_live(cx))
            {
                tab.discard_held(window, cx);
            }
            // The shell of the next connection is in another folder.
            if tab.terminal(id).is_some_and(|it| !it.is_live(cx)) {
                tab.set_takes_part(id, false, cx);
            }
            // The answer to its question makes room for the one of another.
            tab.review(window, cx);
            cx.notify();
        });
        Followed {
            id,
            _subscriptions: [input, changes],
        }
    }

    /// Every input of the user goes this way. `from` is the terminal in which they type.
    /// Nothing gets past an open question.
    fn enter(
        &mut self,
        from: EntityId,
        input: &UserInput,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.held.is_some() {
            // Only that of a Session that has just connected gets here.
            if let UserInput::Run(_) = input
                && let Some(pane) = self.terminal(from).and_then(TerminalPane::session)
            {
                pane.clone().update(cx, SessionPane::snippet_held_up);
                return;
            }
            return self.focus(window, cx);
        }
        let key = match input {
            UserInput::Key(event) => Some(event.keystroke.key.as_str()),
            _ => None,
        };
        match input {
            UserInput::Key(event) if self.answered_with.repeats(event, cx) => return,
            UserInput::Key(_) => {}
            _ => self.answered_with = HeldKey::default(),
        }
        let enter_is_down = key == Some("enter");
        // The user has chosen the terminal for it.
        let is_snippet = matches!(input, UserInput::Insert(_) | UserInput::Run(_));
        let to = self
            .terminals()
            .filter(|terminal| match is_snippet || !self.takes_part(from) {
                true => terminal.id() == from,
                false => self.takes_part(terminal.id()),
            });
        let to: Vec<_> = to.cloned().collect();
        let risks = to.iter().filter_map(|terminal| {
            let risk = terminal.risk_of(input, cx)?;
            Some((risk, terminal.title(cx)))
        });
        let (risks, hosts): (Vec<_>, Vec<_>) = risks.unzip();
        match risks.into_iter().reduce(Risk::and) {
            Some(risk) => {
                let question = RiskQuestion::Input(risk, hosts);
                let held = Held::Input(to, input.clone());
                self.hold_back(held, question, enter_is_down, window, cx);
            }
            None => {
                for terminal in to {
                    terminal.send(input, cx);
                }
            }
        }
    }

    fn hold_back(
        &mut self,
        held: Held,
        question: RiskQuestion,
        enter_is_down: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = cx.weak_entity();
        let on_answer = move |answer: Answer, window: &mut Window, cx: &mut App| {
            // Fails when the tab is gone.
            let _ = tab.update(cx, |tab, cx| tab.answer(&answer, window, cx));
        };
        let bar = cx.new(|cx| RiskBar::new(question, enter_is_down, on_answer, window, cx));
        self.held = Some((held, bar));
        cx.notify();
    }

    fn answer(&mut self, answer: &Answer, window: &mut Window, cx: &mut Context<Self>) {
        let held = self.discard_held(window, cx);
        self.answered_with = answer.key.map(HeldKey::new).unwrap_or_default();
        match held.filter(|_| answer.is_yes) {
            Some(Held::Input(terminals, input)) => {
                for terminal in terminals {
                    terminal.send(&input, cx);
                }
            }
            Some(Held::Broadcast(terminals)) => self.broadcast_to(&terminals, cx),
            None => {}
        }
    }

    /// Takes the question away without doing what it is about.
    fn discard_held(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Held> {
        let (held, bar) = self.held.take()?;
        if bar.read(cx).has_focus(window, cx) {
            self.focus(window, cx);
        }
        cx.notify();
        Some(held)
    }

    pub fn is_broadcasting(&self) -> bool {
        !self.participants.is_empty()
    }

    /// Whether the terminal gets what the user enters in another one, and the others what
    /// they enter in it.
    pub fn takes_part(&self, id: EntityId) -> bool {
        self.participants.contains(&id)
    }

    /// Only while a Broadcast is on and the terminal is connected. The Broadcast ends when
    /// fewer than two are left.
    pub fn set_takes_part(&mut self, id: EntityId, takes_part: bool, cx: &mut Context<Self>) {
        let has_changed = match takes_part {
            true => {
                let is_live = self.terminal(id).is_some_and(|it| it.is_live(cx));
                self.is_broadcasting() && is_live && self.participants.insert(id)
            }
            false => self.participants.remove(&id),
        };
        if self.participants.len() < 2 {
            self.participants.clear();
        }
        if has_changed {
            cx.notify();
        }
    }

    /// Whether [`Self::toggle_broadcast`] would do something.
    pub(crate) fn can_broadcast(&self, cx: &App) -> bool {
        self.is_broadcasting() || self.live(cx).len() > 1
    }

    /// Begins a Broadcast to all connected terminals, or ends it. With production Hosts
    /// among them, the user has to confirm it first.
    pub(crate) fn toggle_broadcast(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let terminals = self.live(cx);
        if self.is_broadcasting() || terminals.len() < 2 {
            return self.stop_broadcast(window, cx);
        }
        if self.held.is_some() {
            return self.focus(window, cx);
        }
        let production = terminals.iter().filter(|it| it.is_production(cx));
        let production: Vec<_> = production.map(|it| it.title(cx)).collect();
        match production.is_empty() {
            true => self.broadcast_to(&terminals, cx),
            false => {
                let question = RiskQuestion::Broadcast(production);
                self.hold_back(Held::Broadcast(terminals), question, false, window, cx);
            }
        }
    }

    fn broadcast_to(&mut self, terminals: &[TerminalPane], cx: &mut Context<Self>) {
        self.participants = terminals.iter().map(TerminalPane::id).collect();
        cx.notify();
    }

    fn stop_broadcast(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_broadcasting() {
            self.discard_held(window, cx);
            self.participants.clear();
            cx.notify();
        }
    }

    fn live(&self, cx: &App) -> Vec<TerminalPane> {
        let live = self.terminals().filter(|terminal| terminal.is_live(cx));
        live.cloned().collect()
    }

    /// From left to right and from top to bottom.
    pub fn terminals(&self) -> impl Iterator<Item = &TerminalPane> {
        self.layout.terminals()
    }

    pub(crate) fn terminal(&self, id: EntityId) -> Option<&TerminalPane> {
        self.terminals().find(|terminal| terminal.id() == id)
    }

    pub fn active(&self) -> &TerminalPane {
        self.terminal(self.active)
            .expect("the active terminal is in the tab")
    }

    pub fn layout(&self) -> &Layout<TerminalPane> {
        &self.layout
    }

    pub fn view(&self) -> WorkspaceView {
        self.view
    }

    /// The shares of the splits stay while the Focus Mode does not show them. A single
    /// terminal has none.
    pub(crate) fn set_view(&mut self, view: WorkspaceView, cx: &mut Context<Self>) {
        if self.view != view && self.has_several() {
            self.view = view;
            self.revealed = None;
            cx.emit(LayoutChanged);
            cx.notify();
        }
    }

    pub(crate) fn has_several(&self) -> bool {
        matches!(self.layout, Layout::Split { .. })
    }

    pub fn saved_as(&self) -> Option<WorkspaceId> {
        self.saved_as
    }

    pub(crate) fn set_saved_as(&mut self, id: WorkspaceId, cx: &mut Context<Self>) {
        self.saved_as = Some(id);
        cx.notify();
    }

    /// The Workspace that the tab belongs to, as it is in the Vault now.
    pub(crate) fn saved<'a>(&self, cx: &'a App) -> Option<&'a Workspace> {
        self.workspaces.read(cx).get(self.saved_as?, cx)
    }

    /// A single terminal is no Workspace, unless others of it are gone.
    pub(crate) fn can_be_saved(&self, cx: &App) -> bool {
        self.has_several() || self.saved(cx).is_some()
    }

    /// Whether saving the tab would change its Workspace.
    pub fn is_changed(&self, cx: &App) -> bool {
        self.saved(cx).is_some_and(|saved| {
            let has_other_view = self.has_several() && self.view != saved.view;
            has_other_view || self.layout.clone().map(|it| it.saved(cx)) != saved.layout
        })
    }

    /// The name of its Workspace, or else those of its terminals.
    pub fn title(&self, cx: &App) -> SharedString {
        if let Some(saved) = self.saved(cx) {
            return SharedString::from(&saved.name);
        }
        let titles: Vec<_> = self.terminals().map(|it| it.title(cx)).collect();
        match titles.as_slice() {
            [title] => title.clone(),
            titles => titles.join(" · ").into(),
        }
    }

    /// Whether one of its terminals leads to a production Host.
    pub(crate) fn is_production(&self, cx: &App) -> bool {
        self.terminals().any(|terminal| terminal.is_production(cx))
    }

    /// Whether one of its terminals goes on only after an answer in a dialog.
    pub(crate) fn waits(&self, cx: &App) -> bool {
        self.terminals().any(|terminal| terminal.waits(cx))
    }

    pub(crate) fn needs_answer(&self, cx: &App) -> bool {
        self.terminals().any(|terminal| terminal.needs_answer(cx))
    }

    /// Whether a question above the terminals waits, which nothing gets past.
    pub(crate) fn holds_back(&self) -> bool {
        self.held.is_some()
    }

    pub(crate) fn is_live(&self, cx: &App) -> bool {
        self.terminals().any(|terminal| terminal.is_live(cx))
    }

    /// Of a terminal that goes on, if there is one.
    pub(crate) fn state_label(&self, cx: &App) -> &'static str {
        let going_on = self.terminals().find(|terminal| !terminal.has_ended(cx));
        going_on.unwrap_or_else(|| self.active()).state_label(cx)
    }

    /// Whether a dialog above the window asks what one of its terminals has to know.
    pub(crate) fn is_asking(&self, cx: &App) -> bool {
        self.terminals().any(|terminal| terminal.is_asking(cx))
    }

    pub(crate) fn activate(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        if self.active != id && self.terminal(id).is_some() {
            self.discard_held(window, cx);
            self.active = id;
            cx.notify();
        }
    }

    /// Gives the keyboard to the active terminal, or to the question above it.
    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        if let Some((_, bar)) = &self.held {
            return bar.update(cx, |bar, cx| bar.focus(window, cx));
        }
        let terminal = self.active().terminal(cx).focus_handle(cx);
        terminal.focus(window, cx);
    }

    /// Whether there is room for the layout beside the terminal while the tab has this area.
    fn has_room(
        &self,
        area: Bounds<Pixels>,
        layout: &Layout<TerminalPane>,
        beside: EntityId,
        side: Side,
    ) -> bool {
        let count = self.terminals().count() + layout.terminals().count();
        let mut places = tiling::places(&self.layout, area).into_iter();
        let Some((_, place)) = places.find(|(terminal, _)| terminal.id() == beside) else {
            return false;
        };
        let half = tiling::half(place, side).size;
        count <= MAX_TERMINALS
            && tiling::fits(layout, half)
            // The terminal itself keeps the other half.
            && half.width >= tiling::MIN_SIZE.width
            && half.height >= tiling::MIN_SIZE.height
    }

    /// Whether the active terminal can give half of its place to another one.
    pub(crate) fn can_split(&self, side: Side) -> bool {
        let terminal = Layout::Terminal(self.active().clone());
        self.has_room(self.area, &terminal, self.active, side)
    }

    /// On which side of the active terminal another tab goes that is dropped on this one.
    /// Whoever asks tells the area, because the tab may not have been shown yet.
    pub(crate) fn side_for(&self, tab: &WorkspaceTab, area: Bounds<Pixels>) -> Option<Side> {
        let mut sides = [Side::Right, Side::Below].into_iter();
        sides.find(|side| self.has_room(area, &tab.layout, self.active, *side))
    }

    fn places(&self) -> Vec<(&TerminalPane, Bounds<Pixels>)> {
        tiling::places(&self.layout, self.area)
    }

    fn place_of(&self, id: EntityId) -> Option<Bounds<Pixels>> {
        let places = self.places();
        let mut places = places.into_iter();
        let (_, place) = places.find(|(terminal, _)| terminal.id() == id)?;
        Some(place)
    }

    /// The terminal that the user sees on this side of the active one, at the height of
    /// its cursor. In the Focus Mode, that is the one above or below it in the list.
    pub(crate) fn neighbour(&self, side: Side, cx: &App) -> Option<EntityId> {
        if self.view == WorkspaceView::Focus {
            let ids: Vec<_> = self.terminals().map(TerminalPane::id).collect();
            let active = ids.iter().position(|id| *id == self.active)?;
            let next = match side {
                Side::Above => active.checked_sub(1)?,
                Side::Below => active + 1,
                Side::Left | Side::Right => return None,
            };
            return ids.get(next).copied();
        }
        let from = self.place_of(self.active)?;
        let cursor = self.active().terminal(cx).read(cx).cursor_bounds();
        let cursor = cursor.unwrap_or(from).center();
        let neighbour = tiling::neighbour(&self.places(), from, cursor, side)?;
        Some(neighbour.id())
    }

    /// Adds the terminals beside this one, which gives them half of its place.
    pub(crate) fn insert(
        &mut self,
        layout: Layout<TerminalPane>,
        beside: EntityId,
        side: Side,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for terminal in layout.terminals() {
            self.followed.push(Self::follow(terminal, window, cx));
        }
        self.layout
            .insert(|terminal| terminal.id() == beside, side, layout);
        cx.emit(LayoutChanged);
        cx.notify();
    }

    /// Takes a terminal out of the tab without ending what runs in it. The last one
    /// stays. Whatever gets its place is active after the active one.
    pub(crate) fn remove(
        &mut self,
        id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<TerminalPane> {
        let removed = self.terminal(id)?.clone();
        let former_place = self.place_of(id)?;
        let layout = self.layout.clone();
        self.layout = layout.without(|terminal| terminal.id() == id)?;
        self.discard_held(window, cx);
        self.drop_place = None;
        self.followed.retain(|followed| followed.id != id);
        self.set_takes_part(id, false, cx);
        if self.active == id {
            let places = self.places();
            let mut places = places.iter();
            let center = former_place.center();
            let heir = places.find(|(_, place)| place.contains(&center));
            let heir = heir.map(|(terminal, _)| terminal.id());
            let first = self.terminals().next().map(TerminalPane::id);
            self.active = heir.or(first)?;
        }
        if !self.has_several() {
            self.view = WorkspaceView::Split;
        }
        cx.emit(LayoutChanged);
        cx.notify();
        Some(removed)
    }

    /// Tells the terminals whether the window shows them. When it does, the active one
    /// gets the keyboard, unless there is a question to ask.
    pub(crate) fn set_shown(&mut self, shown: bool, window: &mut Window, cx: &mut Context<Self>) {
        if shown {
            self.focus(window, cx);
        } else {
            self.discard_held(window, cx);
            self.drop_place = None;
        }
        for terminal in self.layout.terminals() {
            terminal.set_shown(shown, window, cx);
        }
    }

    /// Lets the questions go ahead that have waited for a dialog, one after the other.
    pub(crate) fn review(&self, window: &mut Window, cx: &mut App) {
        for terminal in self.terminals() {
            terminal.review(window, cx);
        }
    }

    pub(crate) fn lock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.discard_held(window, cx);
        self.stop_broadcast(window, cx);
        for terminal in self.terminals() {
            terminal.lock(window, cx);
        }
    }

    pub(crate) fn unlock(&self, window: &mut Window, cx: &mut App) {
        for terminal in self.terminals() {
            terminal.unlock(window, cx);
        }
    }

    /// Ends whatever runs in its terminals.
    pub(crate) fn cancel(&self, cx: &mut App) {
        for terminal in self.terminals() {
            terminal.cancel(cx);
        }
    }

    fn follow_divider(&mut self, event: &DragMoveEvent<DividerDrag>, cx: &mut Context<Self>) {
        let drag = event.drag(cx);
        let mut layout = &mut self.layout;
        for index in &drag.split {
            let Layout::Split { parts, .. } = layout else {
                return;
            };
            // The terminal may be closed while the user drags the divider.
            let Some(part) = parts.get_mut(*index) else {
                return;
            };
            layout = &mut part.layout;
        }
        if let Layout::Split { axis, parts } = layout {
            let axis = tiling::axis(*axis);
            let to = event.event.position - event.bounds.origin;
            let length = event.bounds.size.along(axis);
            tiling::move_divider(parts, axis, drag.after, to.along(axis), length);
            cx.emit(LayoutChanged);
            cx.notify();
        }
    }

    /// Notes where the dragged tab would go. Every terminal hears of every move.
    fn follow_tab(
        &mut self,
        over: EntityId,
        event: &DragMoveEvent<TabDrag>,
        cx: &mut Context<Self>,
    ) {
        let TabDrag(tab) = event.drag(cx);
        let position = event.event.position;
        let is_here = event.bounds.contains(&position) && *tab != cx.entity();
        let side = tiling::nearest_side(position, event.bounds);
        let place = (is_here && self.has_room(self.area, tab.read(cx).layout(), over, side))
            .then_some((over, side));
        let was_here = self.drop_place.is_some_and(|(id, _)| id == over);
        if (place.is_some() || was_here) && self.drop_place != place {
            self.drop_place = place;
            cx.notify();
        }
    }

    fn drop_tab(&mut self, TabDrag(tab): &TabDrag, cx: &mut Context<Self>) {
        if let Some((beside, side)) = self.drop_place.take() {
            let tab = tab.clone();
            cx.emit(TabDropped { tab, beside, side });
        }
    }

    /// `path` tells which part to take in every split on the way to the layout.
    fn draw(
        &self,
        layout: &Layout<TerminalPane>,
        path: &mut Vec<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (axis, parts) = match layout {
            Layout::Terminal(terminal) => return self.draw_terminal(terminal, cx),
            Layout::Split { axis, parts } => (*axis, parts),
        };
        let mut drawn = Vec::new();
        for (index, (part, fraction)) in parts.iter().zip(fractions(parts)).enumerate() {
            path.push(index);
            let layout = self.draw(&part.layout, path, cx);
            path.pop();
            let divider = index.checked_sub(1).map(|after| {
                let drag = DividerDrag {
                    tab: cx.entity_id(),
                    split: path.clone(),
                    after,
                };
                resize_handle(("divider", after), tiling::axis(axis))
                    .on_drag(drag, |_, _, _, cx| cx.new(|_| Empty))
            });
            drawn.push(
                div()
                    .id(("part", index))
                    .relative()
                    .flex_none()
                    .map(|part| match axis {
                        SplitAxis::Horizontal => part.h_full().w(relative(fraction)),
                        SplitAxis::Vertical => part.w_full().h(relative(fraction)),
                    })
                    .child(layout)
                    .children(divider),
            );
        }
        let path = path.clone();
        div()
            .size_full()
            .flex()
            .when(axis == SplitAxis::Vertical, |split| split.flex_col())
            .on_drag_move(
                cx.listener(move |tab, event: &DragMoveEvent<DividerDrag>, _, cx| {
                    let drag = event.drag(cx);
                    if drag.tab == cx.entity_id() && drag.split == path {
                        tab.follow_divider(event, cx);
                    }
                }),
            )
            .children(drawn)
            .into_any_element()
    }

    /// The active terminal beside the list of all of them.
    fn draw_focused(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let terminals: Vec<_> = self.terminals().cloned().collect();
        if self.revealed != Some(self.active) {
            self.revealed = Some(self.active);
            let position = terminals.iter().position(|it| it.id() == self.active);
            self.list_scroll.scroll_to_item(position.unwrap_or(0));
        }
        let rows: Vec<_> = terminals
            .iter()
            .map(|terminal| {
                let id = terminal.id();
                let is_active = id == self.active;
                // Tab stops once, and the arrow keys lead to the others.
                let focus = self.rows.focus_handle(id, is_active, cx);
                let state = terminal.state_label(cx);
                TerminalRow::new(("terminal-row", id), terminal.title(cx), state, &focus)
                    .selected(is_active)
                    .live(terminal.is_live(cx))
                    .needs_answer(terminal.needs_answer(cx))
                    .production(terminal.is_production(cx))
                    .when(self.is_broadcasting(), |row| {
                        row.mark(self.broadcast_sign(terminal, cx))
                    })
                    .on_click(cx.listener(move |tab, _, window, cx| {
                        tab.activate(id, window, cx);
                        tab.focus(window, cx);
                    }))
            })
            .collect();
        let active = self.active().clone();
        div()
            .size_full()
            .flex()
            .child(
                div()
                    .flex_none()
                    .w(LIST_WIDTH)
                    .h_full()
                    .border_r_1()
                    .border_color(tokens::BORDER)
                    .on_key_down(cx.listener(Self::follow_key))
                    .child(TerminalList::new(&self.list_scroll, rows)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(self.draw_terminal(&active, cx)),
            )
            .into_any_element()
    }

    /// Goes to another terminal in the list, which keeps the keyboard.
    fn follow_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ids: Vec<_> = self.terminals().map(TerminalPane::id).collect();
        if self.rows.follow_key(event, &ids, window, cx) {
            cx.stop_propagation();
            if let Some(id) = self.rows.selected {
                self.activate(id, window, cx);
            }
        }
    }

    fn draw_terminal(&self, terminal: &TerminalPane, cx: &mut Context<Self>) -> AnyElement {
        let id = terminal.id();
        let is_alone = !self.has_several();
        let tab = cx.entity();
        let drop_place = self.drop_place.filter(|_| cx.has_active_drag());
        let drop_side = drop_place.and_then(|(over, side)| (over == id).then_some(side));
        let question = self.held.as_ref().and_then(|(held, bar)| {
            let [only] = held.terminals() else {
                return None;
            };
            (only.id() == id).then(|| bar.clone())
        });
        let border = match (self.takes_part(id), id == self.active) {
            (true, _) => tokens::LIVE.into(),
            (false, true) => tokens::BORDER_STRONG.into(),
            (false, false) => gpui_kit::transparent_black(),
        };
        // The elements in it have the same names in every terminal.
        div()
            .id(("terminal-pane", id))
            .test_support()
            .role(Role::Group)
            .aria_label(terminal.title(cx))
            .relative()
            .size_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .when(!is_alone, |pane| pane.border_1().border_color(border))
            // Before whatever is pressed takes the keyboard itself.
            .capture_any_mouse_down(cx.listener(move |tab, _, window, cx| {
                if tab.active != id {
                    tab.activate(id, window, cx);
                    tab.focus(window, cx);
                }
            }))
            .on_drag_move(cx.listener(move |tab, event, _, cx| tab.follow_tab(id, event, cx)))
            .on_drop(cx.listener(|tab, drag, _, cx| tab.drop_tab(drag, cx)))
            .child(self.head(terminal, is_alone, cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .when(self.view == WorkspaceView::Focus, |content| {
                        content.on_prepaint(move |area, window, cx| {
                            size_hidden(&tab, area.size, window, cx);
                        })
                    })
                    .child(terminal.content())
                    // Above the terminal, so that its size stays.
                    .children(question.map(above)),
            )
            .children(drop_side.map(|side| drop_mark(side, cx)))
            .into_any_element()
    }

    /// Shows whether the terminal takes part in the Broadcast, and changes it.
    fn broadcast_sign(
        &self,
        terminal: &TerminalPane,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = terminal.id();
        let takes_part = self.takes_part(id);
        let title = terminal.title(cx);
        let (icon, label) = match takes_part {
            true => (
                IconName::Radio,
                format!("Take {title} out of the broadcast"),
            ),
            false => (IconName::RadioOff, format!("Broadcast to {title} as well")),
        };
        Button::new("broadcast-sign")
            .ghost()
            .small()
            .icon(icon)
            .accessibility_label(label.clone())
            .tooltip(label)
            .disabled(!terminal.is_live(cx))
            .on_click(cx.listener(move |tab, click, window, cx| {
                tab.discard_held(window, cx);
                tab.set_takes_part(id, !takes_part, cx);
                // Whoever takes out a terminal does not want to type there next.
                if let ClickEvent::Mouse(_) = click {
                    tab.activate(tab.active_before_press, window, cx);
                }
                tab.focus(window, cx);
            }))
    }

    fn broadcast_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let count = self.participants.len();
        let text = format!(
            "Broadcasting to {count} of {} terminals",
            self.terminals().count()
        );
        div()
            .id("broadcast")
            .test_support()
            .role(Role::Status)
            .aria_label(text.clone())
            .flex_none()
            .flex()
            .items_center()
            .gap(tokens::SPACE_S)
            .px(tokens::SPACE_S)
            .py(tokens::SPACE_XS)
            .bg(Hsla::from(tokens::RAISED))
            .border_b_1()
            .border_color(tokens::LIVE)
            .child(div().flex_1().min_w_0().child(text))
            .child(
                Button::new("stop-broadcast")
                    .small()
                    .label("Stop")
                    .on_click(cx.listener(|tab, _, window, cx| {
                        tab.stop_broadcast(window, cx);
                        tab.focus(window, cx);
                    })),
            )
    }

    fn head(
        &self,
        terminal: &TerminalPane,
        is_alone: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (tab, id) = (cx.weak_entity(), terminal.id());
        let menu = Button::new("terminal-menu")
            .ghost()
            .small()
            .icon(IconName::Ellipsis)
            .accessibility_label(format!("Menu for {}", terminal.title(cx)))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, window, cx| {
                // All of it is about the active one. The keyboard opens the menu of any.
                let _ = tab.update(cx, |tab, cx| tab.activate(id, window, cx));
                let can_split = |side| {
                    let tab = tab.upgrade();
                    tab.is_some_and(|tab| tab.read(cx).can_split(side))
                };
                let run = |command| Box::new(Run(command));
                menu.menu_with_enable(
                    "Split right",
                    run(Command::SplitRight),
                    can_split(Side::Right),
                )
                .menu_with_enable(
                    "Split below",
                    run(Command::SplitBelow),
                    can_split(Side::Below),
                )
                .when(!is_alone, |menu| {
                    menu.menu("Move to new tab", run(Command::MoveToNewTab))
                        .menu("Close", run(Command::CloseTerminal))
                })
            });
        let sign = self
            .is_broadcasting()
            .then(|| self.broadcast_sign(terminal, cx));
        let is_active = terminal.id() == self.active;
        let terminal = terminal.clone();
        div()
            .flex_none()
            // The frame belongs to the Broadcast then.
            .when(self.is_broadcasting() && is_active, |head| {
                head.bg(Hsla::from(tokens::RAISED))
            })
            .flex()
            .items_center()
            .gap(tokens::SPACE_S)
            .px(tokens::SPACE_S)
            .py(tokens::SPACE_XS)
            .border_b_1()
            .border_color(tokens::BORDER)
            .children(sign)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(tokens::SPACE_S)
                    .child(TruncatedText::new("session-title", terminal.heading(cx)))
                    .when(terminal.is_production(cx), |title| {
                        title.child(ProductionMark::new("production").short())
                    }),
            )
            .child(
                div()
                    .min_w_0()
                    .text_color(tokens::TEXT_MUTED)
                    .child(TruncatedText::new(
                        "terminal-state",
                        terminal.state_label(cx),
                    )),
            )
            .when(terminal.is_connecting(cx), |head| {
                head.child(
                    Button::new("cancel-connecting")
                        .small()
                        .label("Cancel")
                        .on_click(move |_, _, cx| terminal.cancel(cx)),
                )
            })
            .child(menu)
    }
}

/// Lies above what it is in, which keeps its size.
fn above(question: Entity<RiskBar>) -> impl IntoElement {
    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .max_h_full()
        .child(question)
}

/// Gives the terminals that the Focus Mode does not show the size they would have there, so
/// that going to one of them breaks no lines anew.
fn size_hidden(tab: &Entity<WorkspaceTab>, area: Size<Pixels>, window: &Window, cx: &mut App) {
    let tab = tab.read(cx);
    let hidden = tab.terminals().filter(|it| it.id() != tab.active);
    let hidden: Vec<_> = hidden.map(|terminal| terminal.terminal(cx)).collect();
    for terminal in hidden {
        let size = terminal.read(cx).size_in(area, window);
        // Telling it without need would draw it once more.
        if terminal.read(cx).size() != size {
            terminal.update(cx, |terminal, cx| terminal.set_size(size, cx));
        }
    }
}

/// Shows where a dragged tab would go.
fn drop_mark(side: Side, cx: &App) -> impl IntoElement {
    let half = relative(0.5);
    div()
        .id("drop-place")
        .test_support()
        .absolute()
        .bg(cx.theme().drop_target)
        .map(|mark| match side {
            Side::Left => mark.top_0().bottom_0().left_0().w(half),
            Side::Right => mark.top_0().bottom_0().right_0().w(half),
            Side::Above => mark.left_0().right_0().top_0().h(half),
            Side::Below => mark.left_0().right_0().bottom_0().h(half),
        })
}

impl Render for WorkspaceTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = cx.entity();
        let content = match self.view {
            WorkspaceView::Split => self.draw(&self.layout, &mut Vec::new(), cx),
            WorkspaceView::Focus => self.draw_focused(cx),
        };
        let question = self.held.as_ref();
        let question = question.filter(|(held, _)| held.terminals().len() > 1);
        let question = question.map(|(_, bar)| above(bar.clone()));
        let broadcast = self.is_broadcasting().then(|| self.broadcast_bar(cx));
        div()
            .size_full()
            .capture_any_mouse_down(cx.listener(|tab, _, _, _| {
                tab.active_before_press = tab.active;
            }))
            .capture_key_up(cx.listener(|tab, event: &KeyUpEvent, _, _| {
                tab.answered_with.release(event);
            }))
            .flex()
            .flex_col()
            .children(broadcast)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .on_prepaint(move |area, _, cx| {
                        // Telling the tab without need would draw it once more.
                        if tab.read(cx).area != area {
                            tab.update(cx, |tab, _| tab.area = area);
                        }
                    })
                    .child(content)
                    .children(question),
            )
    }
}

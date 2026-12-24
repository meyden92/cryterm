use cryterm_terminal::{TerminalViewEvent, UserInput};
use cryterm_ui::{ProductionMark, TruncatedText, tokens};
use cryterm_vault::{Layout, Side, SplitAxis, WorkspaceId, WorkspaceView};
use gpui_kit::{
    Along, Anchor, AnyElement, App, Bounds, Context, DragMoveEvent, Empty, Entity, EntityId,
    EventEmitter, Focusable, IntoElement, Pixels, Render, Role, SharedString, Subscription,
    TestSupportExt, Window,
    assets::IconName,
    base::ElementExt,
    component::{
        ActiveTheme, Sizable,
        button::{Button, ButtonVariants},
        menu::DropdownMenu,
        resizable::resize_handle,
    },
    div,
    prelude::*,
    relative,
};

use crate::{
    Command, Run, TerminalPane,
    risk_bar::RiskBar,
    risky_input::Risk,
    tab_drag::TabDrag,
    tiling::{self, fractions},
};

/// How many terminals a tab can have.
const MAX_TERMINALS: usize = 32;

/// Which terminals there are in the tab has changed, or where they are.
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

/// An input that goes to the Host only if the user confirms it.
struct HeldInput {
    terminal: TerminalPane,
    input: UserInput,
    bar: Entity<RiskBar>,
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
    view: WorkspaceView,
    /// The Workspace in the Vault that the tab belongs to.
    saved_as: Option<WorkspaceId>,
    followed: Vec<Followed>,
    /// Where the terminals were last drawn.
    area: Bounds<Pixels>,
    /// What waits for an answer.
    held: Option<HeldInput>,
    /// Whether nothing was entered since the last answer.
    has_answered: bool,
    /// Where another tab would go if the user let go of it now.
    drop_place: Option<(EntityId, Side)>,
}

impl EventEmitter<LayoutChanged> for WorkspaceTab {}
impl EventEmitter<TabDropped> for WorkspaceTab {}

impl WorkspaceTab {
    pub(crate) fn new(terminal: TerminalPane, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            active: terminal.id(),
            followed: vec![Self::follow(&terminal, window, cx)],
            layout: Layout::Terminal(terminal),
            view: WorkspaceView::Split,
            saved_as: None,
            area: Bounds::default(),
            held: None,
            has_answered: false,
            drop_place: None,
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
        let changes = terminal.observe(window, cx, |tab, window, cx| {
            if tab.held.as_ref().is_some_and(|it| !it.terminal.is_live(cx)) {
                tab.discard_held(window, cx);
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
            return self.focus(window, cx);
        }
        // The keys of the answer may still be down.
        let is_held = matches!(input, UserInput::Key(event) if event.is_held);
        if self.has_answered && is_held {
            return;
        }
        self.has_answered = false;
        let Some(terminal) = self.terminal(from).cloned() else {
            return;
        };
        match terminal.risk_of(input, cx) {
            Some(risk) => self.hold_back(terminal, input.clone(), risk, window, cx),
            None => terminal.send(input, cx),
        }
    }

    fn hold_back(
        &mut self,
        terminal: TerminalPane,
        input: UserInput,
        risk: Risk,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let hosts = vec![terminal.title(cx)];
        let tab = cx.weak_entity();
        let on_answer = move |confirmed, window: &mut Window, cx: &mut App| {
            // Fails when the tab is gone.
            let _ = tab.update(cx, |tab, cx| tab.answer(confirmed, window, cx));
        };
        let bar = cx.new(|cx| RiskBar::new(risk, hosts, on_answer, window, cx));
        self.held = Some(HeldInput {
            terminal,
            input,
            bar,
        });
        cx.notify();
    }

    fn answer(&mut self, confirmed: bool, window: &mut Window, cx: &mut Context<Self>) {
        let held = self.discard_held(window, cx);
        self.has_answered = true;
        if let Some(held) = held.filter(|_| confirmed) {
            held.terminal.send(&held.input, cx);
        }
    }

    /// Takes the question away without sending anything.
    fn discard_held(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<HeldInput> {
        let held = self.held.take()?;
        if held.bar.read(cx).has_focus(window, cx) {
            self.focus(window, cx);
        }
        cx.notify();
        Some(held)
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

    pub fn saved_as(&self) -> Option<WorkspaceId> {
        self.saved_as
    }

    pub fn title(&self, cx: &App) -> SharedString {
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
        if let Some(HeldInput { bar, .. }) = &self.held {
            return bar.update(cx, |bar, cx| bar.focus(window, cx));
        }
        let terminal = self.active().terminal(cx).focus_handle(cx);
        terminal.focus(window, cx);
    }

    /// Whether there is room for the layout beside the terminal.
    fn has_room(&self, layout: &Layout<TerminalPane>, beside: EntityId, side: Side) -> bool {
        let count = self.terminals().count() + layout.terminals().count();
        let Some(place) = self.place_of(beside) else {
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
        self.has_room(&Layout::Terminal(self.active().clone()), self.active, side)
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
    /// its cursor.
    pub(crate) fn neighbour(&self, side: Side, cx: &App) -> Option<EntityId> {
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
        self.followed.retain(|followed| followed.id != id);
        if self.active == id {
            let places = self.places();
            let mut places = places.iter();
            let center = former_place.center();
            let heir = places.find(|(_, place)| place.contains(&center));
            let heir = heir.map(|(terminal, _)| terminal.id());
            let first = self.terminals().next().map(TerminalPane::id);
            self.active = heir.or(first)?;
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
        for terminal in self.terminals() {
            terminal.lock(window, cx);
        }
    }

    pub(crate) fn unlock(&self, cx: &mut App) {
        for terminal in self.terminals() {
            terminal.unlock(cx);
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
            layout = &mut parts[*index].layout;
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
        let place =
            (is_here && self.has_room(tab.read(cx).layout(), over, side)).then_some((over, side));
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

    fn draw_terminal(&self, terminal: &TerminalPane, cx: &mut Context<Self>) -> AnyElement {
        let id = terminal.id();
        let is_alone = matches!(self.layout, Layout::Terminal(_));
        let drop_place = self.drop_place.filter(|_| cx.has_active_drag());
        let drop_side = drop_place.and_then(|(over, side)| (over == id).then_some(side));
        let held = self.held.as_ref().filter(|held| held.terminal.id() == id);
        let question = held.map(|held| held.bar.clone());
        let border = match id == self.active {
            true => tokens::BORDER_STRONG.into(),
            false => gpui_kit::transparent_black(),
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
                    .child(terminal.content())
                    // Above the terminal, so that its size stays.
                    .children(question.map(|bar| {
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .max_h_full()
                            .child(bar)
                    })),
            )
            .children(drop_side.map(|side| drop_mark(side, cx)))
            .into_any_element()
    }

    fn head(
        &self,
        terminal: &TerminalPane,
        is_alone: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let tab = cx.weak_entity();
        let menu = Button::new("terminal-menu")
            .ghost()
            .small()
            .icon(IconName::Ellipsis)
            .accessibility_label(format!("Menu for {}", terminal.title(cx)))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                // The press on the button has made its terminal the active one.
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
        let terminal = terminal.clone();
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(tokens::SPACE_S)
            .px(tokens::SPACE_S)
            .py(tokens::SPACE_XS)
            .border_b_1()
            .border_color(tokens::BORDER)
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
        div()
            .size_full()
            .on_prepaint(move |area, _, cx| {
                // Telling the tab without need would draw it once more.
                if tab.read(cx).area != area {
                    tab.update(cx, |tab, _| tab.area = area);
                }
            })
            .child(self.draw(&self.layout, &mut Vec::new(), cx))
    }
}

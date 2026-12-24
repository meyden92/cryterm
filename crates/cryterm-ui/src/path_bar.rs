use std::{ops::Range, rc::Rc};

use gpui_kit::{
    App, Context, Div, ElementId, Entity, EventEmitter, Focusable, Hsla, IntoElement, Pixels,
    Render, Role, SharedString, Stateful, Subscription, TestSupportExt, TextRun, Window,
    component::{
        ElementExt, Sizable,
        button::{Button, ButtonVariants},
        input::{Escape, Input, InputEvent, InputState},
        menu::{DropdownMenu, PopupMenuItem},
    },
    div,
    prelude::*,
    px,
};

use crate::{TruncatedText, tokens};

const HEIGHT: Pixels = px(28.);

/// A longer name is cut off, except at the end of the path.
const PART_MAX_WIDTH: Pixels = px(160.);

/// Between two parts, with the space around it.
const SEPARATOR_WIDTH: Pixels = px(12.);

/// What always stays free to click on beside the parts.
const FREE_WIDTH: Pixels = px(24.);

/// Shows where a folder is, as one part for every folder on the way there. The parts can
/// be clicked, and those in the middle are in a menu if there is no room for all. A click
/// beside them turns the bar into a text field.
pub struct PathBar {
    /// From the topmost folder down.
    parts: Vec<SharedString>,
    /// What the text field starts with.
    path: SharedString,
    text: Entity<InputState>,
    is_editing: bool,
    problem: Option<SharedString>,
    decorate: Option<Rc<Decorate>>,
    /// `None` until it is drawn for the first time.
    width: Option<Pixels>,
    _text_events: Subscription,
}

/// Adds something to a part, such as what happens when a file is dropped there.
type Decorate = dyn Fn(usize, Stateful<Div>, &mut App) -> Stateful<Div>;

pub enum PathBarEvent {
    /// The user has clicked on the part at this position.
    Chosen(usize),
    /// The user has pressed Enter. The field stays open until [`PathBar::set_path`], or
    /// says what is wrong after [`PathBar::set_problem`].
    Typed(SharedString),
    /// The field has closed and had the keyboard, which is nowhere now.
    Cancelled,
}

impl EventEmitter<PathBarEvent> for PathBar {}

impl PathBar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let text = cx.new(|cx| InputState::new(window, cx));
        Self {
            _text_events: cx.subscribe(&text, |bar, text, event, cx| match event {
                InputEvent::Change => {
                    bar.problem = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    cx.emit(PathBarEvent::Typed(text.read(cx).value()));
                }
                InputEvent::Blur => {
                    bar.is_editing = false;
                    bar.problem = None;
                    cx.notify();
                }
                InputEvent::Focus => {}
            }),
            parts: Vec::new(),
            path: SharedString::default(),
            text,
            is_editing: false,
            problem: None,
            decorate: None,
            width: None,
        }
    }

    /// Applies to every part from now on.
    pub fn decorate_parts(
        &mut self,
        decorate: impl Fn(usize, Stateful<Div>, &mut App) -> Stateful<Div> + 'static,
    ) {
        self.decorate = Some(Rc::new(decorate));
    }

    /// Shows this folder and closes the text field. The parts come from the topmost
    /// folder down.
    pub fn set_path(
        &mut self,
        path: impl Into<SharedString>,
        parts: Vec<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.path = path.into();
        self.parts = parts;
        self.is_editing = false;
        self.problem = None;
        cx.notify();
    }

    /// Says below the text field why what the user has typed is no use.
    pub fn set_problem(&mut self, problem: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.problem = Some(problem.into());
        cx.notify();
    }

    /// Whether the keyboard is in the text field.
    pub fn is_typing(&self, window: &Window, cx: &App) -> bool {
        self.is_editing && self.text.focus_handle(cx).is_focused(window)
    }

    /// Turns the bar into a text field with the whole path selected.
    pub fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.is_editing = true;
        self.text.update(cx, |text, cx| {
            text.set_value(self.path.clone(), window, cx);
            text.select_all(window, cx);
        });
        self.text.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.is_editing = false;
        self.problem = None;
        cx.emit(PathBarEvent::Cancelled);
        cx.notify();
    }

    /// The parts that do not fit. The first and the last one always stay.
    fn hidden(&self, window: &Window) -> Range<usize> {
        let count = self.parts.len();
        let Some(room) = self.width.map(|width| width - FREE_WIDTH) else {
            return 0..0;
        };
        let widths = self.parts.iter().map(|part| part_width(part, window));
        let widths: Vec<_> = widths.collect();
        let total = widths.iter().fold(px(0.), |sum, width| sum + *width);
        if total <= room || count < 3 {
            return 0..0;
        }
        let more = part_width(&MORE.into(), window);
        let mut left = room - widths[0] - more - widths[count - 1];
        let mut end = count - 1;
        while end > 2 && widths[end - 1] <= left {
            end -= 1;
            left -= widths[end];
        }
        1..end
    }

    fn part(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let is_last = index + 1 == self.parts.len();
        let name = self.parts[index].clone();
        let part = clickable(("part", index), name.clone())
            .when(!is_last, |part| part.max_w(PART_MAX_WIDTH).flex_shrink_0())
            .when(is_last, |part| part.text_color(tokens::TEXT))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(PathBarEvent::Chosen(index))));
        let part = match &self.decorate {
            Some(decorate) => decorate(index, part, cx),
            None => part,
        };
        part.test_support().child(TruncatedText::new("name", name))
    }

    /// Leads to the parts that do not fit.
    fn more(&self, hidden: Range<usize>, cx: &Context<Self>) -> impl IntoElement + use<> {
        let parts: Vec<_> = hidden.clone().zip(self.parts[hidden].to_vec()).collect();
        let bar = cx.entity().downgrade();
        Button::new("hidden-parts")
            .ghost()
            .xsmall()
            .label(MORE)
            .accessibility_label("Folders in between")
            .dropdown_menu(move |menu, _, _| {
                parts.iter().fold(menu, |menu, (index, name)| {
                    let (index, bar) = (*index, bar.clone());
                    menu.item(PopupMenuItem::new(name.clone()).on_click(move |_, _, cx| {
                        // Fails when the view is gone.
                        let _ = bar.update(cx, |_, cx| cx.emit(PathBarEvent::Chosen(index)));
                    }))
                })
            })
    }

    fn all_parts(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let hidden = self.hidden(window);
        let mut parts = Vec::new();
        for index in 0..self.parts.len() {
            if hidden.contains(&index) && index != hidden.start {
                continue;
            }
            if index > 0 {
                let separator = div()
                    .w(SEPARATOR_WIDTH)
                    .flex_shrink_0()
                    .text_center()
                    .child("›");
                parts.push(separator.into_any_element());
            }
            parts.push(match index == hidden.start && !hidden.is_empty() {
                true => self.more(hidden.clone(), cx).into_any_element(),
                false => self.part(index, cx).into_any_element(),
            });
        }
        let free = div()
            .id("type-path")
            .test_support()
            .role(Role::Button)
            .aria_label("Type a path")
            .tab_index(0)
            .flex_1()
            .min_w(FREE_WIDTH)
            .h_full()
            .cursor_text()
            .rounded(tokens::RADIUS_S)
            .focus_visible(|free| free.bg(Hsla::from(tokens::HOVER)))
            .on_click(cx.listener(|bar, _, window, cx| bar.edit(window, cx)));
        div()
            .size_full()
            .flex()
            .items_center()
            .text_size(tokens::FONT_SIZE_M)
            .text_color(tokens::TEXT_MUTED)
            .children(parts)
            .child(free)
    }

    fn field(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .id("path-field")
            .size_full()
            .on_action(cx.listener(|bar, _: &Escape, _, cx| bar.cancel(cx)))
            .child(Input::new(&self.text).id("path").small().aria_label("Path"))
    }
}

const MORE: &str = "…";

fn part_width(text: &SharedString, window: &Window) -> Pixels {
    let run = TextRun {
        len: text.len(),
        font: window.text_style().font(),
        color: Hsla::from(tokens::TEXT),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let text_system = window.text_system();
    let line = text_system.shape_line(text.clone(), tokens::FONT_SIZE_M, &[run], None);
    (line.width + 2. * tokens::SPACE_XS).min(PART_MAX_WIDTH) + SEPARATOR_WIDTH
}

fn clickable(id: impl Into<ElementId>, label: SharedString) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .tab_index(0)
        .min_w_0()
        .px(tokens::SPACE_XS)
        .rounded(tokens::RADIUS_S)
        .cursor_pointer()
        .hover(|part| part.bg(Hsla::from(tokens::HOVER)))
        .focus_visible(|part| part.bg(Hsla::from(tokens::HOVER)))
}

impl Render for PathBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.is_editing {
            true => self.field(cx).into_any_element(),
            false => self.all_parts(window, cx).into_any_element(),
        };
        let bar = cx.entity();
        let problem = self.problem.clone().map(|problem| {
            div()
                .id("path-problem")
                .test_support()
                .role(Role::Alert)
                .aria_label(problem.clone())
                .pt(tokens::SPACE_XS)
                .text_size(tokens::FONT_SIZE_S)
                .text_color(tokens::DANGER)
                .child(problem)
        });
        div()
            .id("path-bar")
            .test_support()
            .role(Role::Navigation)
            .aria_label(self.path.clone())
            .w_full()
            .min_w_0()
            .child(
                div()
                    .h(HEIGHT)
                    .on_prepaint(move |bounds, window, cx| {
                        let width = Some(bounds.size.width);
                        if bar.read(cx).width != width {
                            // Not while drawing.
                            window.defer(cx, move |_, cx| {
                                bar.update(cx, |bar, cx| {
                                    bar.width = width;
                                    cx.notify();
                                });
                            });
                        }
                    })
                    .child(content),
            )
            .children(problem)
    }
}

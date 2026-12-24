use gpui_kit::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, Hsla, IntoElement, Pixels, Render,
    Role, SharedString, Subscription, TestSupportExt, Window,
    assets::IconName,
    component::{
        ActiveTheme, Icon, Sizable, ThemeStyled,
        button::{Button, ButtonVariants},
        input::{Backspace, Escape, Input, InputEvent, InputState},
    },
    div,
    prelude::*,
    px,
};

use crate::{TruncatedText, tokens};

/// What is left for the text beside the chips. Without it, the text gets a line of
/// its own.
const TEXT_MIN_WIDTH: Pixels = px(80.);
const CHIP_MAX_WIDTH: Pixels = px(160.);

/// Narrows down what a view shows, by a text and by chips in front of it. Escape
/// clears both, and Backspace takes away the last chip once there is no text.
///
/// The view around it gets the actions `IndentInline` and `MoveDown`, and `Escape`
/// when there is nothing to clear.
pub struct FilterField {
    text: Entity<InputState>,
    chips: Vec<SharedString>,
    is_disabled: bool,
    _text_events: Subscription,
}

pub enum FilterFieldEvent {
    /// The text or the chips are different now.
    Changed,
    /// The user has pressed Enter.
    Confirmed,
}

impl EventEmitter<FilterFieldEvent> for FilterField {}

impl FilterField {
    /// The placeholder also names the field for assistive technologies.
    pub fn new(
        placeholder: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        Self {
            _text_events: cx.subscribe(&text, |_, _, event, cx| match event {
                InputEvent::Change => cx.emit(FilterFieldEvent::Changed),
                InputEvent::PressEnter { .. } => cx.emit(FilterFieldEvent::Confirmed),
                InputEvent::Focus | InputEvent::Blur => {}
            }),
            text,
            chips: Vec::new(),
            is_disabled: false,
        }
    }

    pub fn text(&self, cx: &App) -> SharedString {
        self.text.read(cx).value()
    }

    pub fn chips(&self) -> &[SharedString] {
        &self.chips
    }

    pub fn is_empty(&self, cx: &App) -> bool {
        self.chips.is_empty() && self.text(cx).is_empty()
    }

    pub fn add_chip(&mut self, chip: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.chips.push(chip.into());
        self.changed(cx);
    }

    pub fn set_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        // Emits nothing itself.
        self.text
            .update(cx, |state, cx| state.set_value(text.to_owned(), window, cx));
        self.changed(cx);
    }

    /// Takes the text and all chips away.
    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.chips.clear();
        self.set_text("", window, cx);
    }

    pub fn set_disabled(&mut self, is_disabled: bool, cx: &mut Context<Self>) {
        if self.is_disabled != is_disabled {
            self.is_disabled = is_disabled;
            cx.notify();
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(FilterFieldEvent::Changed);
        cx.notify();
    }

    fn chip(&self, index: usize, chip: &SharedString, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id(("chip", index))
            .test_support()
            .role(Role::Label)
            .aria_label(chip.clone())
            .max_w(CHIP_MAX_WIDTH)
            // As high as the text, also in a line of its own.
            .my(tokens::SPACE_XS)
            .flex()
            .items_center()
            .gap(tokens::SPACE_XS)
            .px(tokens::SPACE_XS)
            .rounded(tokens::RADIUS_S)
            .bg(Hsla::from(tokens::RAISED))
            .text_size(tokens::FONT_SIZE_S)
            .text_color(tokens::TEXT_MUTED)
            .child(TruncatedText::new("text", chip.clone()))
            .child(
                Button::new("remove")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Close)
                    .accessibility_label(format!("Remove {chip}"))
                    .on_click(cx.listener(move |field, _, window, cx| {
                        field.chips.remove(index);
                        field.text.focus_handle(cx).focus(window, cx);
                        field.changed(cx);
                    })),
            )
    }
}

impl Focusable for FilterField {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.text.focus_handle(cx)
    }
}

impl Render for FilterField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_focused = self.focus_handle(cx).is_focused(window);
        let is_clearable = !self.is_empty(cx) && !self.is_disabled;
        let chips = self.chips.iter().enumerate();
        let chips: Vec<_> = chips
            .map(|(index, chip)| self.chip(index, chip, cx).into_any_element())
            .collect();
        div()
            .id("filter-field")
            .test_support()
            .role(Role::Search)
            .on_action(cx.listener(|field, _: &Escape, window, cx| {
                if field.is_empty(cx) {
                    return cx.propagate();
                }
                field.clear(window, cx);
            }))
            .on_action(cx.listener(|field, _: &Backspace, _, cx| {
                if !field.text(cx).is_empty() || field.chips.pop().is_none() {
                    return cx.propagate();
                }
                field.changed(cx);
            }))
            .w_full()
            .relative()
            .flex()
            .items_center()
            .gap(tokens::SPACE_S)
            .px(tokens::SPACE_S)
            .rounded(tokens::RADIUS_S)
            .border_1()
            .border_color(tokens::BORDER_STRONG)
            // Like every other field.
            .bg(cx.theme().input_background())
            .when(self.is_disabled, |field| field.opacity(0.5))
            .when(is_focused, |field| field.focus_ring_style(window, cx))
            .child(
                Icon::new(IconName::Search)
                    .flex_shrink_0()
                    .size(tokens::FONT_SIZE_L)
                    .text_color(tokens::TEXT_MUTED),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(tokens::SPACE_XS)
                    .children(chips)
                    .child(
                        div().flex_1().min_w(TEXT_MIN_WIDTH).child(
                            Input::new(&self.text)
                                .id("filter")
                                .role(Role::SearchInput)
                                .appearance(false)
                                .px_0()
                                .disabled(self.is_disabled),
                        ),
                    ),
            )
            .when(is_clearable, |field| {
                field.child(
                    Button::new("clear")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Close)
                        .accessibility_label("Clear filter")
                        .on_click(cx.listener(|field, _, window, cx| {
                            field.clear(window, cx);
                            field.text.focus_handle(cx).focus(window, cx);
                        })),
                )
            })
    }
}

use cryterm_ui::{TagChip, tokens};
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable,
    IntoElement, Render, Subscription, Window,
    component::{
        Disableable,
        button::Button,
        input::{Backspace, Input, InputEvent, InputState},
    },
    div,
    prelude::*,
};

use crate::{
    Hosts,
    hosts::{TAG_SEPARATORS, add_tag, is_same_tag, split_tags, tag_problem},
    suggestions::suggestions,
    vault_form::named_problem,
};

/// The Tags of a Host in its form. Enter, a comma or a line break ends one.
pub(crate) struct TagsField {
    hosts: Entity<Hosts>,
    tags: Vec<String>,
    /// The Tag that is being typed.
    text: Entity<InputState>,
    problem: Option<&'static str>,
    is_readonly: bool,
    _text_events: Subscription,
}

/// The user has pressed Enter, but not to end a Tag.
pub(crate) struct Confirmed;

impl EventEmitter<Confirmed> for TagsField {}

impl TagsField {
    pub fn new(
        hosts: Entity<Hosts>,
        tags: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = cx.new(|cx| InputState::new(window, cx).placeholder("Add a tag"));
        Self {
            _text_events: cx.subscribe_in(&text, window, Self::handle_text_event),
            hosts,
            tags,
            text,
            problem: None,
            is_readonly: false,
        }
    }

    /// Those in the field, with the one that is being typed.
    pub fn tags(&self, cx: &App) -> Vec<String> {
        let mut tags = self.tags.clone();
        for tag in split_tags(&self.text.read(cx).value()) {
            add_tag(&mut tags, tag.to_owned());
        }
        tags
    }

    pub fn set_readonly(&mut self, is_readonly: bool, cx: &mut Context<Self>) {
        if self.is_readonly != is_readonly {
            self.is_readonly = is_readonly;
            cx.notify();
        }
    }

    /// Makes Tags of the text. What cannot be one stays there, and the field tells
    /// why. Returns whether nothing is left.
    pub fn end_tag(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.problem = None;
        let text = self.text.read(cx).value();
        let mut left = Vec::new();
        for tag in split_tags(&text) {
            match tag_problem(tag) {
                None => add_tag(&mut self.tags, tag.to_owned()),
                problem => {
                    self.problem = problem;
                    left.push(tag);
                }
            }
        }
        let left = left.join(", ");
        // Or else the cursor would move while the user corrects it.
        if left != text {
            self.text
                .update(cx, |state, cx| state.set_value(left, window, cx));
        }
        cx.notify();
        self.problem.is_none()
    }

    fn handle_text_event(
        &mut self,
        text: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value = text.read(cx).value();
        match event {
            InputEvent::Change if value.contains(TAG_SEPARATORS) => {
                self.end_tag(window, cx);
            }
            InputEvent::PressEnter { .. } if value.trim().is_empty() => cx.emit(Confirmed),
            InputEvent::PressEnter { .. } => {
                self.end_tag(window, cx);
            }
            InputEvent::Change if self.problem.is_some() => {
                let mut problems = split_tags(&value).filter_map(tag_problem);
                self.problem = problems.next();
                cx.notify();
            }
            InputEvent::Change | InputEvent::Focus | InputEvent::Blur => {}
        }
    }

    fn remove(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tags.remove(index);
        self.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// Lets the user choose among the Tags that other Hosts have, instead of typing on.
    fn suggestions(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let hosts = self.hosts.clone();
        let chosen = self.tags.clone();
        let names = move |cx: &App| {
            let mut tags = hosts.read(cx).tags(cx);
            tags.retain(|tag| !chosen.iter().any(|other| is_same_tag(tag, other)));
            tags
        };
        let field = cx.weak_entity();
        let choose = move |tag, window: &mut Window, cx: &mut App| {
            // The menu closes with the form.
            let _ = field.update(cx, |field, cx| {
                add_tag(&mut field.tags, tag);
                field.problem = None;
                field
                    .text
                    .update(cx, |text, cx| text.set_value("", window, cx));
                cx.notify();
            });
        };
        let button = Button::new("choose-tag")
            .accessibility_label("Choose a tag")
            .disabled(self.is_readonly);
        suggestions(button, names, choose, cx)
    }
}

impl Focusable for TagsField {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.text.focus_handle(cx)
    }
}

impl Render for TagsField {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let chips = self.tags.iter().enumerate().map(|(index, tag)| {
            let chip = TagChip::new(("tag", index), tag.clone());
            match self.is_readonly {
                true => chip,
                false => chip.on_remove(cx.listener(move |field, _, window, cx| {
                    field.remove(index, window, cx);
                })),
            }
        });
        let chips: Vec<_> = chips.collect();
        let text = self.text.clone();
        // The field itself would make spaces of the line breaks.
        let paste = move |item: &ClipboardItem, window: &mut Window, cx: &mut App| {
            let Some(pasted) = item.text() else {
                return false;
            };
            let tags = pasted.replace(TAG_SEPARATORS, ",");
            text.update(cx, |text, cx| text.replace(tags, window, cx));
            true
        };
        div()
            .id("host-tags-field")
            .on_action(cx.listener(|field, _: &Backspace, window, cx| {
                let is_empty = field.text.read(cx).value().is_empty();
                match field.tags.len().checked_sub(1) {
                    Some(last) if is_empty && !field.is_readonly => field.remove(last, window, cx),
                    _ => cx.propagate(),
                }
            }))
            .flex()
            .flex_col()
            .gap(tokens::SPACE_XS)
            .when(!chips.is_empty(), |field| {
                field.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(tokens::SPACE_XS)
                        .children(chips),
                )
            })
            .child(
                Input::new(&self.text)
                    .id("host-tags")
                    .aria_label("Tags")
                    .readonly(self.is_readonly)
                    .on_paste(paste)
                    .when_some(self.suggestions(cx), Input::suffix),
            )
            .children(
                self.problem
                    .map(|problem| named_problem("tags-problem", problem)),
            )
    }
}

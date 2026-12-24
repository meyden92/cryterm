use std::collections::BTreeMap;

use cryterm_ui::{SectionHeading, tokens};
use cryterm_vault::{Snippet, SnippetId};
use gpui_kit::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    KeyDownEvent, Render, SharedString, Subscription, Task, TestSupportExt, Window,
    component::{
        ActiveTheme, Disableable,
        button::{Button, ButtonVariants},
        input::{
            IndentInline, Input, InputEvent, InputState, OutdentInline, Textarea, TextareaState,
        },
    },
    div,
    prelude::*,
};

use crate::{
    AreaContext,
    panel_form::{labelled, panel_form, save_label},
    suggestions::suggestions,
    variables,
    vault_form::named_problem,
};

const COMMAND_MAX_LENGTH: usize = 10_000;
/// How many lines of the command are in view.
const COMMAND_LINES: usize = 8;

pub(crate) enum SnippetFormEvent {
    /// The Snippet is in the Vault as the form says.
    Saved(SnippetId),
    /// The Snippet could not be written. The window tells why.
    NotSaved,
    Cancelled,
}

/// Makes a Snippet or changes one.
pub(crate) struct SnippetForm {
    context: AreaContext,
    /// The Snippet as it was when the form opened. `None` for a new one.
    shown: Option<Snippet>,
    /// What the fields contained at the beginning.
    original: Fields,
    name: Entity<InputState>,
    command: Entity<TextareaState>,
    group: Entity<InputState>,
    /// For every Variable that the command has or has had, because it may come back.
    defaults: BTreeMap<String, DefaultValue>,
    problems: Problems,
    saving: Option<Task<()>>,
    focus: FocusHandle,
    _enter: [Subscription; 2],
    _command_changes: Subscription,
    _vault_changes: Subscription,
}

struct DefaultValue {
    field: Entity<InputState>,
    _enter: Subscription,
}

/// What has been typed, without what is not saved.
#[derive(Clone, Default, PartialEq, Eq)]
struct Fields {
    name: String,
    command: String,
    group: String,
    /// Only of Variables in the command, and none that is blank.
    defaults: BTreeMap<String, String>,
}

/// What is wrong with each field.
#[derive(Default)]
struct Problems {
    name: Option<&'static str>,
    command: Option<&'static str>,
}

impl SnippetForm {
    /// Shows this Snippet, or empty fields for a new one.
    pub fn new(
        context: AreaContext,
        snippet: Option<&Snippet>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let original = snippet.map(Fields::of).unwrap_or_default();
        let mut field = |text: &str, placeholder: &'static str| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(text.to_owned())
            })
        };
        let name = field(&original.name, "");
        let group = field(&original.group, "No group");
        let enter =
            [&name, &group].map(|field| cx.subscribe_in(field, window, Self::save_on_enter));
        let command = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(COMMAND_LINES)
                .default_value(original.command.clone())
        });
        let mut form = Self {
            _command_changes: cx.subscribe_in(
                &command,
                window,
                |form, _, event: &InputEvent, window, cx| {
                    if let InputEvent::Change = event {
                        form.add_default_values(window, cx);
                        cx.notify();
                    }
                },
            ),
            _vault_changes: cx.observe(&context.vault, |_, _, cx| cx.notify()),
            context,
            shown: snippet.cloned(),
            original,
            name,
            command,
            group,
            defaults: BTreeMap::new(),
            problems: Problems::default(),
            saving: None,
            focus: cx.focus_handle(),
            _enter: enter,
        };
        form.add_default_values(window, cx);
        form
    }

    fn save_on_enter(
        &mut self,
        _: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let InputEvent::PressEnter { .. } = event {
            self.save(window, cx);
        }
    }

    /// Makes a field for every Variable that is new.
    fn add_default_values(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let command = self.command.read(cx).value();
        for name in variables(&command) {
            if self.defaults.contains_key(name) {
                continue;
            }
            let shown = self.shown.as_ref();
            let value = shown.and_then(|snippet| snippet.defaults.get(name));
            let value = value.cloned().unwrap_or_default();
            let field = cx.new(|cx| InputState::new(window, cx).default_value(value));
            let default = DefaultValue {
                _enter: cx.subscribe_in(&field, window, Self::save_on_enter),
                field,
            };
            self.defaults.insert(name.to_owned(), default);
        }
    }

    /// Gives the first field the keyboard.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.name.update(cx, |name, cx| name.focus(window, cx));
    }

    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    /// The Snippet it changes, unless it makes a new one.
    pub fn snippet(&self) -> Option<SnippetId> {
        self.shown.as_ref().map(|snippet| snippet.id)
    }

    /// Whether the Snippet was deleted since the form opened.
    fn is_gone(&self, cx: &App) -> bool {
        let is_there = |id| self.context.snippets.read(cx).get(id, cx).is_some();
        self.snippet().is_some_and(|id| !is_there(id))
    }

    /// Whether something would be lost with the form. That includes what is just being
    /// saved, because it may fail.
    pub fn has_changes(&self, cx: &App) -> bool {
        self.fields(cx) != self.original
    }

    /// Until it is known whether the Snippet is saved, the form has to stay.
    pub fn is_saving(&self) -> bool {
        self.saving.is_some()
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.is_saving() {
            cx.emit(SnippetFormEvent::Cancelled);
        }
    }

    fn fields(&self, cx: &App) -> Fields {
        let text = |field: &Entity<InputState>| field.read(cx).value().trim().to_owned();
        let command = self.command.read(cx).value().trim_end().to_owned();
        let defaults = variables(&command).into_iter().filter_map(|name| {
            let value = self.defaults.get(name)?.field.read(cx).value();
            (!value.trim().is_empty()).then(|| (name.to_owned(), value.to_string()))
        });
        Fields {
            name: text(&self.name),
            group: text(&self.group),
            defaults: defaults.collect(),
            command,
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_saving() {
            return;
        }
        let fields = self.fields(cx);
        self.problems = Problems {
            name: fields.name.is_empty().then_some("The name is missing."),
            command: match fields.command.chars().count() {
                0 => Some("The command is missing."),
                1..=COMMAND_MAX_LENGTH => None,
                _ => Some("The command has at most 10,000 characters."),
            },
        };
        cx.notify();
        let wrong = [
            self.problems.name.map(|_| self.name.focus_handle(cx)),
            self.problems.command.map(|_| self.command.focus_handle(cx)),
        ];
        if let Some(focus) = wrong.into_iter().flatten().next() {
            return focus.focus(window, cx);
        }

        let is_gone = self.is_gone(cx);
        let snippets = self.context.snippets.clone();
        let (id, saved) = match self.shown.clone() {
            Some(shown) => {
                let original = self.original.clone();
                let update = move |snippet: &mut Snippet| fields.apply(&original, snippet);
                let id = match is_gone {
                    true => SnippetId::random(),
                    false => shown.id,
                };
                let saved = snippets.update(cx, |snippets, cx| match is_gone {
                    true => snippets.add_again(shown, id, update, cx),
                    false => snippets.update(shown, update, cx),
                });
                (id, saved)
            }
            None => {
                let mut snippet = Snippet {
                    id: SnippetId::random(),
                    name: String::new(),
                    command: String::new(),
                    group: None,
                    defaults: BTreeMap::new(),
                    deleted_at: None,
                };
                fields.apply(&Fields::default(), &mut snippet);
                let id = snippet.id;
                let saved = snippets.update(cx, |snippets, cx| snippets.add(snippet, cx));
                (id, saved)
            }
        };
        self.saving = Some(cx.spawn(async move |form, cx| {
            let result = saved.await;
            // Fails when the window is gone.
            let _ = form.update(cx, |form, cx| {
                form.saving = None;
                cx.emit(match result {
                    Ok(()) => SnippetFormEvent::Saved(id),
                    Err(_) => SnippetFormEvent::NotSaved,
                });
                cx.notify();
            });
        }));
    }

    /// Lets the user choose among the Groups that exist.
    fn group_menu(&self, cx: &App) -> Option<AnyElement> {
        let snippets = self.context.snippets.clone();
        let names = move |cx: &App| snippets.read(cx).groups(cx).into_iter().collect();
        let group = self.group.clone();
        let choose = move |name, window: &mut Window, cx: &mut App| {
            group.update(cx, |group, cx| group.set_value(name, window, cx));
        };
        let button = Button::new("choose-group")
            .accessibility_label("Choose a group")
            .disabled(self.is_saving());
        suggestions(button, names, choose, cx)
    }

    fn command_field(&self, cx: &App) -> impl IntoElement + use<> {
        let field = div()
            .id("snippet-command-field")
            .test_support()
            // Tab leads to the next field, as everywhere in the form.
            .capture_action(|_: &IndentInline, window, cx| {
                cx.stop_propagation();
                window.focus_next(cx);
            })
            .capture_action(|_: &OutdentInline, window, cx| {
                cx.stop_propagation();
                window.focus_prev(cx);
            })
            .child(
                Textarea::new(&self.command)
                    .aria_label("Command")
                    .font_family(cx.theme().mono_font_family.clone())
                    .readonly(self.is_saving()),
            );
        let hint = div()
            .text_size(tokens::FONT_SIZE_S)
            .text_color(tokens::TEXT_MUTED)
            .child("Write [[name]] for a part that changes.");
        let problem = self.problems.command;
        labelled("Command", field)
            .child(hint)
            .children(problem.map(|text| named_problem("command-problem", text)))
    }

    /// One field for each Variable in the command, if there is any.
    fn default_values(&self, cx: &App) -> Option<AnyElement> {
        let command = self.command.read(cx).value();
        let fields = variables(&command).into_iter().filter_map(|name| {
            let field = &self.defaults.get(name)?.field;
            let name = SharedString::from(name.to_owned());
            let input = Input::new(field)
                .id(SharedString::from(format!("default-{name}")))
                .aria_label(format!("Default value for {name}"))
                .readonly(self.is_saving());
            Some(labelled(name, input))
        });
        let fields: Vec<_> = fields.collect();
        if fields.is_empty() {
            return None;
        }
        let part = div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_S)
            .child(SectionHeading::new("default-values", "Default values").nested())
            .children(fields);
        Some(part.into_any_element())
    }
}

impl Fields {
    fn of(snippet: &Snippet) -> Self {
        let command = snippet.command.trim_end().to_owned();
        let defaults = variables(&command).into_iter().filter_map(|name| {
            let value = snippet.defaults.get(name)?;
            (!value.trim().is_empty()).then(|| (name.to_owned(), value.clone()))
        });
        Self {
            name: snippet.name.trim().to_owned(),
            group: snippet.group.clone().unwrap_or_default(),
            defaults: defaults.collect(),
            command,
        }
    }

    /// Changes only what differs from `original`, so that the rest may change elsewhere
    /// meanwhile.
    fn apply(self, original: &Self, snippet: &mut Snippet) {
        if self.name != original.name {
            snippet.name = self.name;
        }
        if self.command != original.command {
            snippet.command = self.command;
        }
        if self.group != original.group {
            snippet.group = Some(self.group).filter(|group| !group.is_empty());
        }
        if self.defaults != original.defaults {
            snippet.defaults = self.defaults;
        }
    }
}

impl EventEmitter<SnippetFormEvent> for SnippetForm {}

impl Render for SnippetForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_saving = self.is_saving();
        let input = |label, state| Input::new(state).aria_label(label).readonly(is_saving);
        let name = self.problems.name;
        let fields = [
            labelled("Name", input("Name", &self.name).id("snippet-name"))
                .children(name.map(|text| named_problem("name-problem", text)))
                .into_any_element(),
            self.command_field(cx).into_any_element(),
            labelled(
                "Group",
                input("Group", &self.group)
                    .id("snippet-group")
                    .when_some(self.group_menu(cx), Input::suffix),
            )
            .into_any_element(),
        ];
        let fields = fields.into_iter().chain(self.default_values(cx));
        let is_gone = self.is_gone(cx);
        let title = match self.shown {
            Some(_) => "Edit snippet",
            None => "New snippet",
        };
        let save = Button::new("save-snippet")
            .primary()
            .label(save_label(is_gone))
            .disabled(is_saving)
            .on_click(cx.listener(|form, _, window, cx| form.save(window, cx)));
        let cancel = Button::new("cancel-snippet")
            .label("Cancel")
            .disabled(is_saving)
            .on_click(cx.listener(|form, _, _, cx| form.cancel(cx)));
        let title = SectionHeading::new("snippet-form-title", title);
        let gone = is_gone.then_some("This snippet was deleted meanwhile.");
        panel_form(title, gone, fields, save, cancel)
            .id("snippet-form")
            .track_focus(&self.focus)
            // The fields leave Escape to the elements around them.
            .on_key_down(cx.listener(|form, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                    form.cancel(cx);
                }
            }))
    }
}

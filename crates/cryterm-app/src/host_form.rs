use cryterm_ui::{SectionHeading, tokens};
use cryterm_vault::{Host, HostId, HostLogin, KeyId};
use gpui_kit::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    KeyDownEvent, Render, Subscription, Task, TestSupportExt, Window,
    component::{
        Disableable,
        button::{Button, ButtonVariants},
        input::{
            IndentInline, Input, InputEvent, InputState, OutdentInline, Textarea, TextareaState,
        },
        menu::{DropdownMenu, PopupMenuItem},
        scroll::ScrollableElement,
    },
    div,
    prelude::*,
};

use crate::{
    AreaContext, Command, Run,
    hosts::{DEFAULT_PORT, add_tag, blank_host, is_same_tag, key_name},
    suggestions::suggestions,
    tags_field::{Confirmed, TagsField},
    vault_form::named_problem,
};

const NOTE_MAX_LENGTH: usize = 10_000;
/// How many lines of the note are in view.
const NOTE_LINES: usize = 5;

pub(crate) enum HostFormEvent {
    /// The Host is in the Vault as the form says.
    Saved(HostId),
    /// The Host could not be written. The window tells why.
    NotSaved,
    Cancelled,
}

/// Makes a Host or changes one. What it does not show of a Host stays as it is.
pub(crate) struct HostForm {
    context: AreaContext,
    /// `None` for a new one.
    host: Option<HostId>,
    /// Whether the login belongs to an Identity, so that it cannot be changed
    /// here.
    has_identity: bool,
    /// What the fields contained at the beginning.
    original: Fields,
    name: Entity<InputState>,
    address: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    group: Entity<InputState>,
    tags: Entity<TagsField>,
    key: Option<KeyId>,
    note: Entity<TextareaState>,
    problems: Problems,
    saving: Option<Task<()>>,
    focus: FocusHandle,
    _enter: [Subscription; 5],
    _enter_in_tags: Subscription,
}

/// What has been typed and chosen, without spaces around it.
#[derive(Clone, Default, PartialEq, Eq)]
struct Fields {
    /// Empty if the Host is named after its address.
    name: String,
    address: String,
    port: String,
    user: String,
    group: String,
    tags: Vec<String>,
    key: Option<KeyId>,
    note: String,
}

/// What is wrong with each field.
#[derive(Default)]
struct Problems {
    address: Option<&'static str>,
    port: Option<&'static str>,
    user: Option<&'static str>,
    note: Option<&'static str>,
}

impl HostForm {
    /// Shows this Host, or the defaults for a new one.
    pub fn new(
        context: AreaContext,
        host: Option<&Host>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let original = match host {
            Some(host) => Fields::of(host, &context, cx),
            None => Fields {
                port: DEFAULT_PORT.to_string(),
                ..Fields::default()
            },
        };
        let mut field = |text: &str, placeholder: &'static str| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(text.to_owned())
            })
        };
        let name = field(&original.name, "Same as the address");
        let address = field(&original.address, "Host name or IP address");
        let port = field(&original.port, "");
        let user = field(&original.user, "");
        let group = field(&original.group, "No group");
        let enter = [&name, &address, &port, &user, &group].map(|field| {
            cx.subscribe_in(field, window, |form: &mut Self, _, event, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    form.save(window, cx);
                }
            })
        });
        let tags = original.tags.clone();
        let tags = cx.new(|cx| TagsField::new(context.hosts.clone(), tags, window, cx));
        let note = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(NOTE_LINES)
                .default_value(original.note.clone())
        });
        Self {
            _enter_in_tags: cx.subscribe_in(&tags, window, |form, _, _: &Confirmed, window, cx| {
                form.save(window, cx);
            }),
            context,
            host: host.map(|host| host.id),
            has_identity: host.is_some_and(|host| matches!(host.login, HostLogin::Identity(_))),
            key: original.key,
            original,
            name,
            address,
            port,
            user,
            group,
            tags,
            note,
            problems: Problems::default(),
            saving: None,
            focus: cx.focus_handle(),
            _enter: enter,
        }
    }

    /// Gives the first field the keyboard.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.name.update(cx, |name, cx| name.focus(window, cx));
    }

    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    /// The Host it changes, unless it makes a new one.
    pub fn host(&self) -> Option<HostId> {
        self.host
    }

    /// Whether something would be lost with the form. That includes what is just
    /// being saved, because it may fail.
    pub fn has_changes(&self, cx: &App) -> bool {
        self.fields(cx) != self.original
    }

    /// Until it is known whether the Host is saved, the form has to stay.
    pub fn is_saving(&self) -> bool {
        self.saving.is_some()
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.is_saving() {
            cx.emit(HostFormEvent::Cancelled);
        }
    }

    fn fields(&self, cx: &App) -> Fields {
        let text = |field: &Entity<InputState>| field.read(cx).value().trim().to_owned();
        Fields {
            name: text(&self.name),
            address: text(&self.address),
            port: text(&self.port),
            user: text(&self.user),
            group: text(&self.group),
            tags: self.tags.read(cx).tags(cx),
            key: self.key,
            note: self.note.read(cx).value().trim_end().to_owned(),
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_saving() {
            return;
        }
        // Before that, a Tag that is being typed counts as one.
        let fields = self.fields(cx);
        let tags_are_fine = self.tags.update(cx, |tags, cx| tags.end_tag(window, cx));
        let port = fields.port.parse().ok().filter(|port| *port != 0);
        self.problems = Problems {
            address: fields
                .address
                .is_empty()
                .then_some("The address is missing."),
            port: port
                .is_none()
                .then_some("The port is a number from 1 to 65535."),
            user: (fields.user.is_empty() && !self.has_identity).then_some("The user is missing."),
            note: (fields.note.chars().count() > NOTE_MAX_LENGTH)
                .then_some("The note has at most 10,000 characters."),
        };
        let wrong = [
            (
                self.problems.address.is_some(),
                self.address.focus_handle(cx),
            ),
            (self.problems.port.is_some(), self.port.focus_handle(cx)),
            (self.problems.user.is_some(), self.user.focus_handle(cx)),
            (!tags_are_fine, self.tags.focus_handle(cx)),
            (self.problems.note.is_some(), self.note.focus_handle(cx)),
        ];
        let first_wrong = wrong.into_iter().find(|(is_wrong, _)| *is_wrong);
        if let Some((_, focus)) = &first_wrong {
            focus.focus(window, cx);
        }
        cx.notify();
        let (None, Some(port)) = (first_wrong, port) else {
            return;
        };

        let hosts = self.context.hosts.clone();
        let (id, saved) = match self.host {
            Some(id) => {
                let original = self.original.clone();
                let update = move |host: &mut Host| fields.apply(&original, port, host);
                (
                    id,
                    hosts.update(cx, |hosts, cx| hosts.update(id, update, cx)),
                )
            }
            None => {
                let mut host = blank_host();
                fields.apply(&Fields::default(), port, &mut host);
                (host.id, hosts.update(cx, |hosts, cx| hosts.add(host, cx)))
            }
        };
        self.saving = Some(cx.spawn(async move |form, cx| {
            let result = saved.await;
            // Fails when the window is gone.
            let _ = form.update(cx, |form, cx| {
                form.saving = None;
                cx.emit(match result {
                    Ok(()) => HostFormEvent::Saved(id),
                    Err(_) => HostFormEvent::NotSaved,
                });
                cx.notify();
            });
        }));
    }

    /// Lets the user choose among the Groups that exist.
    fn group_menu(&self, cx: &App) -> Option<AnyElement> {
        let hosts = self.context.hosts.clone();
        let names = move |cx: &App| hosts.read(cx).groups(cx).into_iter().collect();
        let group = self.group.clone();
        let choose = move |name, window: &mut Window, cx: &mut App| {
            group.update(cx, |group, cx| group.set_value(name, window, cx));
        };
        let button = Button::new("choose-group")
            .accessibility_label("Choose a group")
            .disabled(self.is_saving());
        suggestions(button, names, choose, cx)
    }

    /// Lets the user choose among the keys in the Vault, or leads to where they
    /// are imported. What has been typed is still there after that.
    fn key_menu(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let vault = self.context.vault.clone();
        let contents = vault.read(cx).contents();
        let name = contents.map(|contents| key_name(contents, self.key));
        let name = name.unwrap_or_default();
        let chosen = self.key;
        let form = cx.weak_entity();
        Button::new("choose-key")
            .outline()
            .label(name.clone())
            .accessibility_label(format!("Key: {name}"))
            .dropdown_caret(true)
            .disabled(self.has_identity || self.is_saving())
            .dropdown_menu(move |menu, _, cx| {
                let contents = vault.read(cx).contents();
                let keys = contents.into_iter().flat_map(|contents| &contents.keys);
                let keys = keys.filter(|key| key.deleted_at.is_none());
                let keys = keys.map(|key| (Some(key.id), key.name.clone()));
                let items = [(None, "None".to_owned())].into_iter().chain(keys);
                let items = items.map(|(key, name)| {
                    let form = form.clone();
                    PopupMenuItem::new(name)
                        .checked(key == chosen)
                        .on_click(move |_, _, cx| {
                            // The menu closes with the form.
                            let _ = form.update(cx, |form, cx| {
                                form.key = key;
                                cx.notify();
                            });
                        })
                });
                items
                    .fold(menu.scrollable(true), |menu, item| menu.item(item))
                    .separator()
                    .item(
                        PopupMenuItem::new("Import a key…").on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(Run(Command::ShowKeys)), cx);
                        }),
                    )
            })
    }
}

impl Fields {
    fn of(host: &Host, context: &AreaContext, cx: &App) -> Self {
        let contents = context.vault.read(cx).contents();
        let login = contents.and_then(|contents| contents.login(host));
        Self {
            name: match host.name == host.address {
                true => String::new(),
                false => host.name.clone(),
            },
            address: host.address.clone(),
            port: host.port.to_string(),
            user: login.map(|login| login.user.clone()).unwrap_or_default(),
            group: host.group.clone().unwrap_or_default(),
            tags: host.tags.clone(),
            key: login.and_then(|login| login.key),
            note: host.notes.trim_end().to_owned(),
        }
    }

    /// Changes only what differs from `original`. The Host may have changed
    /// elsewhere meanwhile, for example because its Group has a new name.
    fn apply(self, original: &Self, port: u16, host: &mut Host) {
        let has_other_name = self.name != original.name;
        let follows_address = self.name.is_empty() && host.name == host.address;
        if self.address != original.address {
            host.address = self.address;
        }
        if has_other_name || follows_address {
            host.name = match self.name.is_empty() {
                true => host.address.clone(),
                false => self.name,
            };
        }
        if self.port != original.port {
            host.port = port;
        }
        if self.group != original.group {
            host.group = Some(self.group).filter(|group| !group.is_empty());
        }
        let is_in = |tag: &String, tags: &[String]| tags.iter().any(|t| is_same_tag(t, tag));
        // The others have another name now, or are gone from all Hosts.
        host.tags
            .retain(|tag| is_in(tag, &self.tags) || !is_in(tag, &original.tags));
        for tag in self.tags {
            if !is_in(&tag, &original.tags) {
                add_tag(&mut host.tags, tag);
            }
        }
        if self.note != original.note {
            host.notes = self.note;
        }
        if let HostLogin::Own(login) = &mut host.login {
            if self.user != original.user {
                login.user = self.user;
            }
            if self.key != original.key {
                login.key = self.key;
            }
        }
    }
}

impl EventEmitter<HostFormEvent> for HostForm {}

impl Render for HostForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_saving = self.is_saving();
        self.tags
            .update(cx, |tags, cx| tags.set_readonly(is_saving, cx));
        let input = |label, state| Input::new(state).aria_label(label).readonly(is_saving);
        let login = |label, state| input(label, state).disabled(self.has_identity);
        let row = |label: &'static str, field: AnyElement| {
            div()
                .flex()
                .flex_col()
                .gap(tokens::SPACE_XS)
                .child(
                    div()
                        .text_size(tokens::FONT_SIZE_S)
                        .text_color(tokens::TEXT_MUTED)
                        .child(label),
                )
                .child(field)
        };
        let Problems {
            address,
            port,
            user,
            note,
        } = self.problems;
        let fields = div()
            .size_full()
            .px(tokens::SPACE_L)
            .py(tokens::SPACE_XS)
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .child(row(
                "Name",
                input("Name", &self.name).id("host-name").into_any_element(),
            ))
            .child(
                row(
                    "Address",
                    input("Address", &self.address)
                        .id("host-address")
                        .into_any_element(),
                )
                .children(address.map(|text| named_problem("address-problem", text))),
            )
            .child(
                row(
                    "Port",
                    input("Port", &self.port).id("host-port").into_any_element(),
                )
                .children(port.map(|text| named_problem("port-problem", text))),
            )
            .child(
                row(
                    "User",
                    login("User", &self.user).id("host-user").into_any_element(),
                )
                .children(user.map(|text| named_problem("user-problem", text))),
            )
            .child(row(
                "Group",
                input("Group", &self.group)
                    .id("host-group")
                    .when_some(self.group_menu(cx), Input::suffix)
                    .into_any_element(),
            ))
            .child(row("Tags", self.tags.clone().into_any_element()))
            .child(row("Key", self.key_menu(cx).into_any_element()))
            .when(self.has_identity, |fields| {
                fields.child(
                    div()
                        .text_color(tokens::TEXT_MUTED)
                        .child("User and key come from the identity of this host."),
                )
            })
            .child(
                row(
                    "Note",
                    div()
                        .id("host-note")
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
                            Textarea::new(&self.note)
                                .aria_label("Note")
                                .readonly(is_saving),
                        )
                        .into_any_element(),
                )
                .children(note.map(|text| named_problem("note-problem", text))),
            )
            .overflow_y_scrollbar();
        let title = match self.host {
            Some(_) => "Edit host",
            None => "New host",
        };
        div()
            .id("host-form")
            .track_focus(&self.focus)
            // The fields leave Escape to the elements around them.
            .on_key_down(cx.listener(|form, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                    form.cancel(cx);
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_L)
            .child(SectionHeading::new("host-form-title", title))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    // As wide as the panel, so that the scrollbar covers no field and
                    // the focus ring is not cut off.
                    .mx(-tokens::SPACE_L)
                    .child(fields),
            )
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .gap(tokens::SPACE_S)
                    .child(
                        Button::new("save-host")
                            .primary()
                            .label("Save")
                            .disabled(is_saving)
                            .on_click(cx.listener(|form, _, window, cx| form.save(window, cx))),
                    )
                    .child(
                        Button::new("cancel-host")
                            .label("Cancel")
                            .disabled(is_saving)
                            .on_click(cx.listener(|form, _, _, cx| form.cancel(cx))),
                    ),
            )
    }
}

use std::collections::HashSet;

use cryterm_ui::{SectionHeading, tokens};
use cryterm_vault::{Host, HostId, HostLogin, IdentityId, KeyId, Login, OwnTerminalSettings};
use gpui_kit::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    KeyDownEvent, Render, Role, SharedString, Subscription, Task, TestSupportExt, Window,
    component::{
        Disableable, Sizable,
        button::{Button, ButtonVariants},
        checkbox::Checkbox,
        input::{
            IndentInline, Input, InputEvent, InputState, OutdentInline, Textarea, TextareaState,
        },
        menu::{DropdownMenu, PopupMenuItem},
        radio::{Radio, RadioGroup},
        searchable_list::{SearchableListItem, SearchableVec},
        select::{Select, SelectEvent, SelectState},
    },
    div,
    prelude::*,
};

use crate::{
    AreaContext, Command, Run,
    hosts::{DEFAULT_PORT, blank_host, key_name},
    login_form::LoginForm,
    login_owner::LoginOwner,
    panel_form::{labelled, panel_form, save_label},
    route::jump_host_name,
    suggestions::suggestions,
    tags_field::{Confirmed, TagsField},
    terminal_dialog::open_terminal_dialog,
    terminal_settings::{SAME_AS_IN_SETTINGS, summary},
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
    /// The Host as it was when the form opened. `None` for a new one.
    shown: Option<Host>,
    /// What the fields contained at the beginning.
    original: Fields,
    name: Entity<InputState>,
    address: Entity<InputState>,
    port: Entity<InputState>,
    jump_host: Option<HostId>,
    jump_host_menu: Entity<JumpHostMenu>,
    group: Entity<InputState>,
    tags: Entity<TagsField>,
    note: Entity<TextareaState>,
    is_production: bool,
    terminal: OwnTerminalSettings,
    /// What is chosen on the other side stays until the Host is saved.
    uses_identity: bool,
    identity: Option<IdentityId>,
    own_login: Entity<LoginForm>,
    /// Whether the Host may use keys through agent forwarding.
    forwards_agent: bool,
    /// What is chosen stays while forwarding is off, until the Host is saved.
    forwarded_keys: HashSet<KeyId>,
    problems: Problems,
    saving: Option<Task<()>>,
    focus: FocusHandle,
    _enter: [Subscription; 4],
    _submitted: Subscription,
    _jump_host_events: [Subscription; 2],
    _enter_in_tags: Subscription,
    _vault_changes: Subscription,
}

type JumpHostMenu = SelectState<SearchableVec<JumpHostChoice>>;

#[derive(Clone)]
struct JumpHostChoice {
    /// `None` for a direct connection.
    id: Option<HostId>,
    title: SharedString,
}

impl SearchableListItem for JumpHostChoice {
    type Value = Option<HostId>;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.id
    }
}

/// What has been typed and chosen, without spaces around it.
#[derive(Clone, Default, PartialEq, Eq)]
struct Fields {
    /// Empty if the Host is named after its address.
    name: String,
    address: String,
    port: String,
    jump_host: Option<HostId>,
    group: String,
    tags: Vec<String>,
    note: String,
    is_production: bool,
    terminal: OwnTerminalSettings,
    uses_identity: bool,
    identity: Option<IdentityId>,
    /// In the order of the Vault.
    forwarded_keys: Vec<KeyId>,
}

/// What is wrong with each field.
#[derive(Default)]
struct Problems {
    address: Option<&'static str>,
    port: Option<&'static str>,
    identity: Option<&'static str>,
    forwarded_keys: Option<&'static str>,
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
        let forwarded_keys: HashSet<_> = host
            .into_iter()
            .flat_map(|host| host.forwarded_keys.iter().copied())
            .collect();
        let original = match host {
            Some(host) => Fields {
                forwarded_keys: in_order(&context, &forwarded_keys, cx),
                ..Fields::of(host)
            },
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
        let group = field(&original.group, "No group");
        let enter = [&name, &address, &port, &group].map(|field| {
            cx.subscribe_in(field, window, |form: &mut Self, _, event, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    form.save(window, cx);
                }
            })
        });
        let own_login = host.and_then(|host| match &host.login {
            HostLogin::Own(login) => Some((LoginOwner::Host(host.id), login)),
            HostLogin::Identity(_) => None,
        });
        let form_context = context.clone();
        let own_login =
            cx.new(|cx| LoginForm::new(form_context, "host-user", own_login, window, cx));
        let tags = original.tags.clone();
        let tags = cx.new(|cx| TagsField::new(context.hosts.clone(), tags, window, cx));
        let note = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(NOTE_LINES)
                .default_value(original.note.clone())
        });
        let id = host.map(|host| host.id);
        let jump_host = original.jump_host;
        let choices = jump_host_choices(&context, id, jump_host, cx);
        let jump_host_menu = cx.new(|cx| {
            let mut menu = SelectState::new(choices, None, window, cx).searchable(true);
            menu.set_selected_value(&jump_host, window, cx);
            menu
        });
        let chosen =
            |form: &mut Self, _: Entity<_>, event: &SelectEvent<_>, cx: &mut Context<_>| {
                let SelectEvent::Confirm(Some(jump_host)) = event else {
                    return;
                };
                form.jump_host = *jump_host;
                cx.notify();
            };
        Self {
            _jump_host_events: [
                cx.subscribe(&jump_host_menu, chosen),
                cx.observe_in(&context.hosts, window, |form, _, window, cx| {
                    let choices = jump_host_choices(&form.context, form.host(), form.jump_host, cx);
                    form.jump_host_menu
                        .update(cx, |menu, cx| menu.set_items(choices, window, cx));
                }),
            ],
            jump_host,
            jump_host_menu,
            _enter_in_tags: cx.subscribe_in(&tags, window, |form, _, _: &Confirmed, window, cx| {
                form.save(window, cx);
            }),
            _vault_changes: cx.observe(&context.vault, |_, _, cx| cx.notify()),
            context,
            shown: host.cloned(),
            is_production: original.is_production,
            uses_identity: original.uses_identity,
            identity: original.identity,
            _submitted: cx.subscribe_in(&own_login, window, |form, _, _, window, cx| {
                form.save(window, cx);
            }),
            own_login,
            forwards_agent: !original.forwarded_keys.is_empty(),
            forwarded_keys,
            terminal: original.terminal.clone(),
            original,
            name,
            address,
            port,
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
        self.shown.as_ref().map(|host| host.id)
    }

    /// Whether the Host was deleted since the form opened.
    fn is_gone(&self, cx: &App) -> bool {
        let is_there = |id| self.context.hosts.read(cx).get(id, cx).is_some();
        self.host().is_some_and(|id| !is_there(id))
    }

    /// Whether something would be lost with the form. That includes what is just
    /// being saved, because it may fail.
    pub fn has_changes(&self, cx: &App) -> bool {
        self.fields(cx) != self.original || self.own_login.read(cx).has_changes(cx)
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
            jump_host: self.jump_host,
            group: text(&self.group),
            tags: self.tags.read(cx).tags(cx),
            note: self.note.read(cx).value().trim_end().to_owned(),
            is_production: self.is_production,
            terminal: self.terminal.clone(),
            uses_identity: self.uses_identity,
            identity: self.identity,
            forwarded_keys: match self.forwards_agent {
                true => in_order(&self.context, &self.forwarded_keys, cx),
                false => Vec::new(),
            },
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
        let is_gone = self.is_gone(cx);
        let may_stay = !is_gone && fields.login() == self.original.login();
        let identities = self.context.identities.read(cx);
        let chosen = fields.identity.and_then(|id| identities.get(id, cx));
        self.problems = Problems {
            address: fields
                .address
                .is_empty()
                .then_some("The address is missing."),
            port: port
                .is_none()
                .then_some("The port is a number from 1 to 65535."),
            // One that was there before may be in the trash.
            identity: (fields.uses_identity && !may_stay && chosen.is_none())
                .then_some("Choose an identity."),
            forwarded_keys: (self.forwards_agent && fields.forwarded_keys.is_empty())
                .then_some("Choose at least one key."),
            note: (fields.note.chars().count() > NOTE_MAX_LENGTH)
                .then_some("The note has at most 10,000 characters."),
        };
        let wrong_login = match fields.uses_identity {
            true => None,
            false => self.own_login.update(cx, LoginForm::check),
        };
        let wrong = [
            self.problems.address.map(|_| self.address.focus_handle(cx)),
            self.problems.port.map(|_| self.port.focus_handle(cx)),
            wrong_login.map(|field| field.focus_handle(cx)),
            (!tags_are_fine).then(|| self.tags.focus_handle(cx)),
            self.problems.note.map(|_| self.note.focus_handle(cx)),
        ];
        let first_wrong = wrong.into_iter().flatten().next();
        if let Some(focus) = &first_wrong {
            focus.focus(window, cx);
        }
        cx.notify();
        let chosen_wrong = self.problems.identity.or(self.problems.forwarded_keys);
        let (None, None, Some(port)) = (first_wrong, chosen_wrong, port) else {
            return;
        };

        let own_login = self.own_login.read(cx).changes(cx);
        let hosts = self.context.hosts.clone();
        let (id, saved) = match self.shown.clone() {
            Some(shown) => {
                let original = self.original.clone();
                let update = move |host: &mut Host| fields.apply(&original, port, host);
                let id = match is_gone {
                    true => HostId::random(),
                    false => shown.id,
                };
                let saved = hosts.update(cx, |hosts, cx| match is_gone {
                    true => hosts.add_again(shown, id, update, own_login, cx),
                    false => hosts.update(shown, update, own_login, cx),
                });
                (id, saved)
            }
            None => {
                let mut host = blank_host();
                fields.apply(&Fields::default(), port, &mut host);
                (
                    host.id,
                    hosts.update(cx, |hosts, cx| hosts.add(host, own_login, cx)),
                )
            }
        };
        let saving = cx.spawn(async move |form, cx| {
            let result = saved.await;
            // Fails when the window is gone.
            let _ = form.update(cx, |form, cx| {
                form.set_saving(None, cx);
                cx.emit(match result {
                    Ok(()) => HostFormEvent::Saved(id),
                    Err(_) => HostFormEvent::NotSaved,
                });
            });
        });
        self.set_saving(Some(saving), cx);
    }

    fn set_saving(&mut self, saving: Option<Task<()>>, cx: &mut Context<Self>) {
        let is_readonly = saving.is_some();
        self.saving = saving;
        self.own_login
            .update(cx, |login, cx| login.set_readonly(is_readonly, cx));
        cx.notify();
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

    /// Lets the user choose between a login of its own and an Identity.
    fn login_choice(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        RadioGroup::horizontal("login-choice")
            .child(Radio::new("own-login").label("Own login"))
            .child(Radio::new("use-identity").label("Identity"))
            .selected_index(Some(self.uses_identity.into()))
            .disabled(self.is_saving())
            .on_change(cx.listener(|form, index, _, cx| {
                form.uses_identity = *index == 1;
                form.problems.identity = None;
                cx.notify();
            }))
    }

    /// Lets the user choose among the Identities, or leads to where they are made.
    /// What has been typed is still there after that.
    fn identity_menu(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let identities = self.context.identities.clone();
        let name = |id| identities.read(cx).name(id, cx);
        let name = self.identity.and_then(name);
        let name = name.unwrap_or_else(|| "None".to_owned());
        let chosen = self.identity;
        let form = cx.weak_entity();
        Button::new("choose-identity")
            .outline()
            .label(name.clone())
            .accessibility_label(format!("Identity: {name}"))
            .dropdown_caret(true)
            .disabled(self.is_saving())
            .dropdown_menu(move |menu, _, cx| {
                let items = identities.read(cx).list(cx).map(|identity| {
                    let form = form.clone();
                    let id = identity.id;
                    PopupMenuItem::new(format!("{} ({})", identity.name, identity.login.user))
                        .checked(chosen == Some(id))
                        .on_click(move |_, _, cx| {
                            // The menu closes with the form.
                            let _ = form.update(cx, |form, cx| {
                                form.identity = Some(id);
                                cx.notify();
                            });
                        })
                });
                let items: Vec<_> = items.collect();
                let has_items = !items.is_empty();
                items
                    .into_iter()
                    .fold(menu.scrollable(true), |menu, item| menu.item(item))
                    .when(has_items, |menu| menu.separator())
                    .item(
                        PopupMenuItem::new("New identity…").on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(Run(Command::NewIdentity)), cx);
                        }),
                    )
            })
    }

    /// Begins with the key of the login, because that is the one the Host knows
    /// already. Another login later changes nothing here.
    fn set_forwards_agent(&mut self, forwards_agent: bool, cx: &mut Context<Self>) {
        self.forwards_agent = forwards_agent;
        self.problems.forwarded_keys = None;
        if forwards_agent && self.forwarded_keys.is_empty() {
            let identity = self
                .identity
                .and_then(|id| self.context.identities.read(cx).get(id, cx));
            let key = match self.uses_identity {
                true => identity.and_then(|identity| identity.login.key),
                false => self.own_login.read(cx).key(),
            };
            let hosts = self.context.hosts.read(cx);
            let key = key.filter(|key| hosts.usable_key(*key, cx).is_some());
            self.forwarded_keys.extend(key);
        }
        cx.notify();
    }

    /// The values of its own and the way to change them.
    fn terminal_row(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let own = match summary(&self.terminal) {
            own if own.is_empty() => SAME_AS_IN_SETTINGS.to_owned(),
            own => own,
        };
        let change = Button::new("change-terminal")
            .small()
            .label("Change…")
            .accessibility_label("Change the terminal settings of this host")
            .disabled(self.is_saving())
            .on_click(cx.listener(|form, _, window, cx| form.change_terminal(window, cx)));
        let own = div()
            .id("own-terminal")
            .test_support()
            .role(Role::Label)
            .aria_label(own.clone())
            .min_w_0()
            .child(own);
        labelled(
            "Terminal",
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(tokens::SPACE_S)
                .child(own)
                .child(change),
        )
    }

    fn change_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = match self.name.read(cx).value().trim() {
            "" => match self.address.read(cx).value().trim() {
                "" => "Terminal".to_owned(),
                address => format!("Terminal of “{address}”"),
            },
            name => format!("Terminal of “{name}”"),
        };
        let form = cx.weak_entity();
        let on_apply = move |chosen, _: &mut Window, cx: &mut App| {
            // Fails when the form is gone.
            let _ = form.update(cx, |form, cx| {
                form.terminal = chosen;
                cx.notify();
            });
        };
        let (own, context) = (self.terminal.clone(), &self.context);
        open_terminal_dialog(title, own, Box::new(on_apply), context, window, cx);
    }

    fn forwarding(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let contents = self.context.vault.read(cx).contents();
        let keys = contents.into_iter().flat_map(|contents| {
            // One in the Trash can only be taken away.
            let keys = contents.keys.iter().filter(|key| {
                key.deleted_at.is_none() || self.original.forwarded_keys.contains(&key.id)
            });
            keys.map(|key| (key.id, key_name(contents, Some(key.id))))
        });
        let keys = keys.map(|(id, name)| {
            Checkbox::new(SharedString::from(format!("forward-{id:?}")))
                .label(name)
                .checked(self.forwarded_keys.contains(&id))
                .disabled(self.is_saving())
                .on_change(cx.listener(move |form, is_chosen, _, cx| {
                    match is_chosen {
                        true => form.forwarded_keys.insert(id),
                        false => form.forwarded_keys.remove(&id),
                    };
                    form.problems.forwarded_keys = None;
                    cx.notify();
                }))
        });
        let keys: Vec<_> = keys.collect();
        let problem = self.problems.forwarded_keys;
        let choice = self.forwards_agent.then(|| {
            div()
                .id("forwarded-keys")
                .test_support()
                .role(Role::Group)
                .aria_label("Keys for agent forwarding")
                .pl(tokens::SPACE_L)
                .flex()
                .flex_col()
                .gap(tokens::SPACE_S)
                .when(keys.is_empty(), |choice| {
                    choice.child(hint("There are no keys in the vault yet."))
                })
                .children(keys)
                .children(problem.map(|text| named_problem("forwarding-problem", text)))
        });
        labelled(
            "Agent forwarding",
            Checkbox::new("forward-agent")
                .label("Let this host use keys")
                .checked(self.forwards_agent)
                .disabled(self.is_saving())
                .on_change(cx.listener(|form, forwards_agent, _, cx| {
                    form.set_forwards_agent(*forwards_agent, cx);
                })),
        )
        .child(hint(
            "Turn this on only for hosts you trust. CryTerm asks before a host uses a key.",
        ))
        .children(choice)
    }

    fn production_switch(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_XS)
            .child(
                Checkbox::new("production-host")
                    .label("Production host")
                    .checked(self.is_production)
                    .disabled(self.is_saving())
                    .on_change(cx.listener(|form, is_production, _, cx| {
                        form.is_production = *is_production;
                        cx.notify();
                    })),
            )
            .child(hint("Shows “Production” wherever this host appears, and asks before risky commands and pasted \
                 lines go to it."))
    }
}

/// Explains a field below it.
fn hint(text: &'static str) -> impl IntoElement {
    div()
        .text_size(tokens::FONT_SIZE_S)
        .text_color(tokens::TEXT_MUTED)
        .child(text)
}

/// A Host that is `chosen` but cannot be, for example because it is in the Trash, comes
/// first, so that the user sees it and can take it away.
fn jump_host_choices(
    context: &AreaContext,
    host: Option<HostId>,
    chosen: Option<HostId>,
    cx: &App,
) -> SearchableVec<JumpHostChoice> {
    let hosts = context.hosts.read(cx);
    let choices = hosts.jump_host_choices(host, cx);
    let contents = context.vault.read(cx).contents();
    let unusual = chosen.filter(|id| !choices.iter().any(|choice| choice.id == *id));
    let unusual = unusual.and_then(|id| Some((id, jump_host_name(contents?, id))));
    let choices = choices.into_iter().map(|host| {
        let title = format!("{} ({})", host.name, hosts.user_at_host(host, cx));
        (host.id, title)
    });
    let choices = unusual.into_iter().chain(choices);
    let choices = choices.map(|(id, title)| JumpHostChoice {
        id: Some(id),
        title: title.into(),
    });
    let direct = JumpHostChoice {
        id: None,
        title: "Direct".into(),
    };
    SearchableVec::new([direct].into_iter().chain(choices).collect::<Vec<_>>())
}

/// The order decides which key a program on the Host tries first.
fn in_order(context: &AreaContext, chosen: &HashSet<KeyId>, cx: &App) -> Vec<KeyId> {
    let contents = context.vault.read(cx).contents().into_iter();
    let keys = contents.flat_map(|contents| &contents.keys);
    let keys = keys.map(|key| key.id).filter(|id| chosen.contains(id));
    keys.collect()
}

impl Fields {
    /// Leaves out the keys for agent forwarding, whose order the Host does not know.
    fn of(host: &Host) -> Self {
        let identity = match host.login {
            HostLogin::Identity(id) => Some(id),
            HostLogin::Own(_) => None,
        };
        Self {
            name: match host.name == host.address {
                true => String::new(),
                false => host.name.clone(),
            },
            address: host.address.clone(),
            port: host.port.to_string(),
            jump_host: host.jump_host,
            group: host.group.clone().unwrap_or_default(),
            tags: host.tags.clone(),
            note: host.notes.trim_end().to_owned(),
            is_production: host.is_production,
            terminal: host.terminal.clone(),
            uses_identity: identity.is_some(),
            identity,
            forwarded_keys: Vec::new(),
        }
    }

    /// The Identity that the Host is to use, or `None` for a login of its own.
    fn login(&self) -> Option<Option<IdentityId>> {
        self.uses_identity.then_some(self.identity)
    }

    /// Changes only what differs from `original`, so that the rest may change
    /// elsewhere meanwhile, for example because the Group has a new name.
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
        if self.jump_host != original.jump_host {
            host.jump_host = self.jump_host;
        }
        if self.group != original.group {
            host.group = Some(self.group).filter(|group| !group.is_empty());
        }
        if self.tags != original.tags {
            host.tags = self.tags;
        }
        if self.note != original.note {
            host.notes = self.note;
        }
        if self.is_production != original.is_production {
            host.is_production = self.is_production;
        }
        apply_terminal(self.terminal, &original.terminal, &mut host.terminal);
        if self.forwarded_keys != original.forwarded_keys {
            host.forwarded_keys = self.forwarded_keys;
        }
        match (self.uses_identity, self.identity) {
            (true, Some(id)) if !original.uses_identity || original.identity != Some(id) => {
                host.login = HostLogin::Identity(id);
            }
            (false, _) if original.uses_identity => {
                host.login = HostLogin::Own(Login {
                    user: String::new(),
                    key: None,
                    password: None,
                });
            }
            _ => {}
        }
    }
}

/// Changes only the values that differ from `original`.
fn apply_terminal(
    chosen: OwnTerminalSettings,
    original: &OwnTerminalSettings,
    host: &mut OwnTerminalSettings,
) {
    let OwnTerminalSettings {
        theme,
        font,
        font_size,
        cursor,
        backspace,
    } = chosen;
    if theme != original.theme {
        host.theme = theme;
    }
    if font != original.font {
        host.font = font;
    }
    if font_size != original.font_size {
        host.font_size = font_size;
    }
    if cursor != original.cursor {
        host.cursor = cursor;
    }
    if backspace != original.backspace {
        host.backspace = backspace;
    }
}

impl EventEmitter<HostFormEvent> for HostForm {}

impl Render for HostForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_saving = self.is_saving();
        self.tags
            .update(cx, |tags, cx| tags.set_readonly(is_saving, cx));
        let input = |label, state| Input::new(state).aria_label(label).readonly(is_saving);
        let Problems {
            address,
            port,
            identity,
            forwarded_keys: _,
            note,
        } = self.problems;
        let login: AnyElement = match self.uses_identity {
            true => labelled("Identity", self.identity_menu(cx))
                .children(identity.map(|text| named_problem("identity-problem", text)))
                .into_any_element(),
            false => self.own_login.clone().into_any_element(),
        };
        let fields: [AnyElement; 12] = [
            labelled("Name", input("Name", &self.name).id("host-name")).into_any_element(),
            labelled(
                "Address",
                input("Address", &self.address).id("host-address"),
            )
            .children(address.map(|text| named_problem("address-problem", text)))
            .into_any_element(),
            labelled("Port", input("Port", &self.port).id("host-port"))
                .children(port.map(|text| named_problem("port-problem", text)))
                .into_any_element(),
            labelled(
                "Group",
                input("Group", &self.group)
                    .id("host-group")
                    .when_some(self.group_menu(cx), Input::suffix),
            )
            .into_any_element(),
            labelled("Login", self.login_choice(cx)).into_any_element(),
            login,
            self.forwarding(cx).into_any_element(),
            labelled(
                "Connect through",
                Select::new(&self.jump_host_menu)
                    .id("choose-jump-host")
                    .accessibility_label("Connect through")
                    .search_placeholder("Search")
                    .disabled(is_saving),
            )
            .into_any_element(),
            labelled("Tags", self.tags.clone()).into_any_element(),
            self.production_switch(cx).into_any_element(),
            self.terminal_row(cx).into_any_element(),
            labelled(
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
                    ),
            )
            .children(note.map(|text| named_problem("note-problem", text)))
            .into_any_element(),
        ];
        let is_gone = self.is_gone(cx);
        let title = match self.shown {
            Some(_) => "Edit host",
            None => "New host",
        };
        let save = Button::new("save-host")
            .primary()
            .label(save_label(is_gone))
            .disabled(is_saving)
            .on_click(cx.listener(|form, _, window, cx| form.save(window, cx)));
        let cancel = Button::new("cancel-host")
            .label("Cancel")
            .disabled(is_saving)
            .on_click(cx.listener(|form, _, _, cx| form.cancel(cx)));
        let title = SectionHeading::new("host-form-title", title);
        let gone = is_gone.then_some("This host was deleted meanwhile.");
        panel_form(title, gone, fields, save, cancel)
            .id("host-form")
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

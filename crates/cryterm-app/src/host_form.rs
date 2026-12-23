use cryterm_ui::SectionHeading;
use cryterm_vault::{Host, HostId, HostLogin, IdentityId, Login};
use gpui_kit::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, IntoElement, KeyDownEvent, Render,
    Subscription, Task, Window,
    assets::IconName,
    component::{
        Disableable, Sizable,
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu, PopupMenuItem},
        radio::{Radio, RadioGroup},
    },
    prelude::*,
};

use crate::{
    AreaContext, Command, Run,
    hosts::{DEFAULT_PORT, blank_host},
    login_form::{LoginChange, LoginForm},
    panel_form::{labelled, panel_form},
    vault_form::named_problem,
};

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
    /// What the fields contained at the beginning.
    original: Fields,
    name: Entity<InputState>,
    address: Entity<InputState>,
    port: Entity<InputState>,
    group: Entity<InputState>,
    /// What is chosen on the other side stays until the Host is saved.
    uses_identity: bool,
    identity: Option<IdentityId>,
    own_login: Entity<LoginForm>,
    problems: Problems,
    saving: Option<Task<()>>,
    focus: FocusHandle,
    _enter: [Subscription; 4],
    _submitted: Subscription,
}

/// What has been typed and chosen, without spaces around it.
#[derive(Clone, Default, PartialEq, Eq)]
struct Fields {
    /// Empty if the Host is named after its address.
    name: String,
    address: String,
    port: String,
    group: String,
    uses_identity: bool,
    identity: Option<IdentityId>,
}

/// What is wrong with each field.
#[derive(Default)]
struct Problems {
    address: Option<&'static str>,
    port: Option<&'static str>,
    identity: Option<&'static str>,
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
            Some(host) => Fields::of(host),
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
            HostLogin::Own(login) => Some(login),
            HostLogin::Identity(_) => None,
        });
        let vault = context.vault.clone();
        let own_login = cx.new(|cx| LoginForm::new(vault, "host-user", own_login, window, cx));
        Self {
            context,
            host: host.map(|host| host.id),
            uses_identity: original.uses_identity,
            identity: original.identity,
            _submitted: cx.subscribe_in(&own_login, window, |form, _, _, window, cx| {
                form.save(window, cx);
            }),
            own_login,
            original,
            name,
            address,
            port,
            group,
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
            group: text(&self.group),
            uses_identity: self.uses_identity,
            identity: self.identity,
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_saving() {
            return;
        }
        let fields = self.fields(cx);
        let port = fields.port.parse().ok().filter(|port| *port != 0);
        let has_same_login = fields.login() == self.original.login();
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
            identity: (fields.uses_identity && !has_same_login && chosen.is_none())
                .then_some("Choose an identity."),
        };
        let wrong = [
            (self.problems.address, &self.address),
            (self.problems.port, &self.port),
        ];
        let wrong = wrong.into_iter().find(|(problem, _)| problem.is_some());
        let wrong = wrong.map(|(_, field)| field.clone());
        let wrong_login = match fields.uses_identity {
            true => None,
            false => self.own_login.update(cx, LoginForm::check),
        };
        let first_wrong = wrong.or(wrong_login);
        if let Some(field) = &first_wrong {
            field.update(cx, |field, cx| field.focus(window, cx));
        }
        cx.notify();
        let (None, None, Some(port)) = (first_wrong, self.problems.identity, port) else {
            return;
        };

        let own_login = self.own_login.read(cx).changes(cx);
        let hosts = self.context.hosts.clone();
        let (id, saved) = match self.host {
            Some(id) => {
                let original = self.original.clone();
                let update = move |host: &mut Host| fields.apply(&original, port, own_login, host);
                (
                    id,
                    hosts.update(cx, |hosts, cx| hosts.update(id, update, cx)),
                )
            }
            None => {
                let mut host = blank_host();
                fields.apply(&Fields::default(), port, own_login, &mut host);
                (host.id, hosts.update(cx, |hosts, cx| hosts.add(host, cx)))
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
    fn group_menu(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let hosts = self.context.hosts.clone();
        if hosts.read(cx).groups(cx).is_empty() {
            return None;
        }
        let group = self.group.clone();
        let menu = Button::new("choose-group")
            .ghost()
            .xsmall()
            .icon(IconName::ChevronDown)
            .accessibility_label("Choose a group")
            .disabled(self.is_saving())
            .dropdown_menu(move |menu, _, cx| {
                let groups = hosts.read(cx).groups(cx).into_iter();
                let items = groups.map(|name| {
                    let group = group.clone();
                    PopupMenuItem::new(name.clone()).on_click(move |_, window, cx| {
                        group.update(cx, |group, cx| group.set_value(name.clone(), window, cx));
                    })
                });
                items.fold(menu.scrollable(true), |menu, item| menu.item(item))
            });
        Some(menu)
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
}

impl Fields {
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
            group: host.group.clone().unwrap_or_default(),
            uses_identity: identity.is_some(),
            identity,
        }
    }

    /// The Identity that the Host is to use, or `None` for a login of its own.
    fn login(&self) -> Option<Option<IdentityId>> {
        self.uses_identity.then_some(self.identity)
    }

    /// Changes only what differs from `original`. The Host may have changed
    /// elsewhere meanwhile, for example because its Group has a new name.
    fn apply(self, original: &Self, port: u16, own_login: LoginChange, host: &mut Host) {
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
        match (self.uses_identity, self.identity) {
            (true, Some(id)) if !original.uses_identity || original.identity != Some(id) => {
                host.login = HostLogin::Identity(id);
            }
            (true, _) => {}
            (false, _) => {
                if original.uses_identity {
                    host.login = HostLogin::Own(Login {
                        user: String::new(),
                        key: None,
                        password: None,
                    });
                }
                if let HostLogin::Own(login) = &mut host.login {
                    own_login.apply(login);
                }
            }
        }
    }
}

impl EventEmitter<HostFormEvent> for HostForm {}

impl Render for HostForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_saving = self.is_saving();
        let input = |label, state| Input::new(state).aria_label(label).readonly(is_saving);
        let Problems {
            address,
            port,
            identity,
        } = self.problems;
        let login: AnyElement = match self.uses_identity {
            true => labelled("Identity", self.identity_menu(cx))
                .children(identity.map(|text| named_problem("identity-problem", text)))
                .into_any_element(),
            false => self.own_login.clone().into_any_element(),
        };
        let fields: [AnyElement; 6] = [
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
        ];
        let title = match self.host {
            Some(_) => "Edit host",
            None => "New host",
        };
        let save = Button::new("save-host")
            .primary()
            .label("Save")
            .disabled(is_saving)
            .on_click(cx.listener(|form, _, window, cx| form.save(window, cx)));
        let cancel = Button::new("cancel-host")
            .label("Cancel")
            .disabled(is_saving)
            .on_click(cx.listener(|form, _, _, cx| form.cancel(cx)));
        let title = SectionHeading::new("host-form-title", title);
        panel_form(title, fields, save, cancel)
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

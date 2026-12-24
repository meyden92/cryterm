use cryterm_ui::tokens;
use cryterm_vault::{Host, HostLogin, KeyId, Login, SealedSecret, SecretText, Vault};
use gpui_kit::{
    AnyElement, App, Context, ElementId, Entity, EventEmitter, IntoElement, Render, Role,
    Subscription, TestSupportExt, Window,
    component::{
        Disableable, Sizable,
        button::{Button, ButtonVariants},
        input::{Input, InputContentType, InputEvent, InputState},
        menu::{DropdownMenu, PopupMenuItem},
    },
    div,
    prelude::*,
};

use crate::{
    AreaContext, Command, Run, SecretClipboard,
    hosts::key_name,
    login_owner::LoginOwner,
    panel_form::labelled,
    question::{Question, ask},
    vault_form::{named_problem, password_field, typed_secret},
};

/// The user has pressed Enter in a field.
pub(crate) struct LoginSubmitted;

/// The part of a form that is about how to log in: with which user, key and
/// password. It belongs to a Host or to an Identity.
pub(crate) struct LoginForm {
    context: AreaContext,
    /// Where the login is in the Vault, unless it is a new one.
    owner: Option<LoginOwner>,
    /// What the fields contained at the beginning.
    original: Fields,
    user_field: ElementId,
    user: Entity<InputState>,
    key: Option<KeyId>,
    saved_password: SavedPassword,
    /// Shown unless the saved password stays.
    password: Entity<InputState>,
    user_problem: Option<&'static str>,
    copy_problem: Option<&'static str>,
    /// While the form around it is being saved.
    is_readonly: bool,
    _enter: [Subscription; 2],
}

/// What has been typed and chosen, without spaces around it.
#[derive(Clone, Default, PartialEq, Eq)]
struct Fields {
    user: String,
    key: Option<KeyId>,
}

/// What happens to the password in the Vault if no other one is typed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SavedPassword {
    None,
    Stays,
    /// It stays as well, but the user has asked for the field.
    ToReplace,
    Removed,
}

/// What the user has changed.
pub(crate) struct LoginChange<Password = SecretText> {
    user: Option<String>,
    key: Option<Option<KeyId>>,
    password: Option<Option<Password>>,
}

impl LoginChange {
    /// Has to happen in the same step as the change of the Vault, because a
    /// password that is sealed before the Master Password changes is lost.
    pub fn seal(self, vault: &Vault) -> LoginChange<SealedSecret> {
        let Self {
            user,
            key,
            password,
        } = self;
        let seal = |password| vault.seal(&password);
        LoginChange {
            user,
            key,
            password: password.map(|password| password.map(seal)),
        }
    }
}

impl LoginChange<SealedSecret> {
    /// Gives the login that the user was `shown` the password that is saved now, unless
    /// they have changed it or it belongs to another user by now. So it stays what it
    /// is, even if it arrived later. The old one may be sealed with an earlier key,
    /// and then nobody can use it.
    pub fn take_over_password(&self, owner: LoginOwner, shown: &mut Login, vault: &Vault) {
        let mut shown_password = shown.password.iter();
        let is_lost = shown_password.any(|password| vault.unseal(password).is_err());
        match owner.login(vault.contents()) {
            Some(current) if current.user == shown.user && (is_lost || self.password.is_none()) => {
                shown.password.clone_from(&current.password);
            }
            _ if is_lost => shown.password = None,
            _ => {}
        }
    }

    /// Does nothing if the Host has an Identity.
    pub fn take_over_own_password(&self, shown: &mut Host, vault: &Vault) {
        let owner = LoginOwner::Host(shown.id);
        if let HostLogin::Own(login) = &mut shown.login {
            self.take_over_password(owner, login, vault);
        }
    }

    pub fn apply(self, login: &mut Login) {
        if let Some(user) = self.user {
            login.user = user;
        }
        if let Some(key) = self.key {
            login.key = key;
        }
        if let Some(password) = self.password {
            login.password = password;
        }
    }

    /// Does nothing if the Host has an Identity.
    pub fn apply_to_own(self, host: &mut Host) {
        if let HostLogin::Own(login) = &mut host.login {
            self.apply(login);
        }
    }
}

impl LoginForm {
    /// Shows the login that is there, or an empty one.
    pub fn new(
        context: AreaContext,
        user_field: impl Into<ElementId>,
        login: Option<(LoginOwner, &Login)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let owner = login.map(|(owner, _)| owner);
        let login = login.map(|(_, login)| login);
        let original = login.map_or_else(Fields::default, |login| Fields {
            user: login.user.clone(),
            key: login.key,
        });
        let user = cx.new(|cx| InputState::new(window, cx).default_value(original.user.clone()));
        let password = cx.new(|cx| InputState::new(window, cx).masked(true));
        Self {
            _enter: [&user, &password].map(|field| {
                cx.subscribe(field, |_, _, event, cx| {
                    if let InputEvent::PressEnter { .. } = event {
                        cx.emit(LoginSubmitted);
                    }
                })
            }),
            context,
            owner,
            key: original.key,
            original,
            user_field: user_field.into(),
            user,
            saved_password: match login.is_some_and(|login| login.password.is_some()) {
                true => SavedPassword::Stays,
                false => SavedPassword::None,
            },
            password,
            user_problem: None,
            copy_problem: None,
            is_readonly: false,
        }
    }

    fn fields(&self, cx: &App) -> Fields {
        Fields {
            user: self.user.read(cx).value().trim().to_owned(),
            key: self.key,
        }
    }

    pub fn key(&self) -> Option<KeyId> {
        self.key
    }

    /// `None` if the password in the Vault stays as it is. Spaces count, also at
    /// both ends.
    fn password_change(&self, cx: &App) -> Option<Option<SecretText>> {
        let typed = typed_secret(&self.password, cx);
        if !typed.as_str().is_empty() {
            return Some(Some(typed));
        }
        (self.saved_password == SavedPassword::Removed).then_some(None)
    }

    pub fn has_changes(&self, cx: &App) -> bool {
        self.fields(cx) != self.original || self.password_change(cx).is_some()
    }

    pub fn changes(&self, cx: &App) -> LoginChange {
        let Fields { user, key } = self.fields(cx);
        LoginChange {
            user: (user != self.original.user).then_some(user),
            key: (key != self.original.key).then_some(key),
            password: self.password_change(cx),
        }
    }

    /// Shows what is wrong, and returns the field that the user has to change.
    pub fn check(&mut self, cx: &mut Context<Self>) -> Option<Entity<InputState>> {
        let is_missing = self.fields(cx).user.is_empty();
        self.user_problem = is_missing.then_some("The user is missing.");
        cx.notify();
        is_missing.then(|| self.user.clone())
    }

    pub fn set_readonly(&mut self, is_readonly: bool, cx: &mut Context<Self>) {
        self.is_readonly = is_readonly;
        cx.notify();
    }

    /// Shows the field in the place of the button that was pressed.
    fn ask_for_password(
        &mut self,
        saved_password: SavedPassword,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.saved_password = saved_password;
        self.copy_problem = None;
        self.password
            .update(cx, |password, cx| password.focus(window, cx));
        cx.notify();
    }

    fn ask_to_copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = cx.weak_entity();
        let copy = move |_: &mut Window, cx: &mut App| {
            // The form may have closed behind the question.
            let _ = form.update(cx, |form, cx| form.copy(cx));
        };
        let question = Question {
            title: "Copy the saved password?".into(),
            description: "Anyone who has it can log in as you. CryTerm clears the clipboard after \
                          30 seconds."
                .into(),
            is_production: false,
            details: None,
            yes: || {
                Button::new("confirm-copy-password")
                    .danger()
                    .label("Copy password")
            },
        };
        ask(question, copy, self.context.sessions.clone(), window, cx);
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        self.copy_problem = None;
        cx.notify();
        let contents = self.context.vault.read(cx).contents();
        let login = contents.and_then(|contents| self.owner?.login(contents));
        let Some(password) = login.and_then(|login| login.password.clone()) else {
            self.copy_problem = Some("There is no saved password any more.");
            return;
        };
        let vault = &self.context.vault;
        let password = vault.update(cx, |vault, cx| vault.unseal(&password, cx));
        cx.spawn(async move |form, cx| {
            match password.await {
                Ok(password) => cx.update_global::<SecretClipboard, _>(|clipboard, cx| {
                    clipboard.copy(password, cx);
                }),
                Err(_) => {
                    // Fails when the form is gone.
                    let _ = form.update(cx, |form, cx| {
                        form.copy_problem = Some("The password cannot be read from the vault.");
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn password(&self, cx: &mut Context<Self>) -> AnyElement {
        let kind = InputContentType::Password;
        let field = || {
            let state = &self.password;
            password_field("Password", state, kind, self.is_readonly).id("password")
        };
        if self.saved_password != SavedPassword::Stays {
            return field().into_any_element();
        }
        let button = |id, label| {
            Button::new(id)
                .small()
                .label(label)
                .disabled(self.is_readonly)
        };
        let replace = cx.listener(|form, _, window, cx| {
            form.ask_for_password(SavedPassword::ToReplace, window, cx);
        });
        let remove = cx.listener(|form, _, window, cx| {
            form.ask_for_password(SavedPassword::Removed, window, cx);
        });
        let copy = cx.listener(|form, _, window, cx| form.ask_to_copy(window, cx));
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(tokens::SPACE_S)
            .child(
                div()
                    .id("saved-password")
                    .test_support()
                    .role(Role::Label)
                    .aria_label("Saved")
                    .child("Saved"),
            )
            .child(button("replace-password", "Replace").on_click(replace))
            .child(button("remove-password", "Remove").on_click(remove))
            .child(button("copy-password", "Copy").on_click(copy))
            .into_any_element()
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
            .disabled(self.is_readonly)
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

impl EventEmitter<LoginSubmitted> for LoginForm {}

impl Render for LoginForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let user = Input::new(&self.user)
            .id(self.user_field.clone())
            .aria_label("User")
            .readonly(self.is_readonly);
        let user_problem = self.user_problem;
        let user_problem = user_problem.map(|text| named_problem("user-problem", text));
        let copy_problem = self.copy_problem;
        let copy_problem = copy_problem.map(|text| named_problem("password-problem", text));
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .child(labelled("User", user).children(user_problem))
            .child(labelled("Key", self.key_menu(cx)))
            .child(labelled("Password", self.password(cx)).children(copy_problem))
    }
}

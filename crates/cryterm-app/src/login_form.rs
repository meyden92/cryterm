use cryterm_ui::tokens;
use cryterm_vault::{KeyId, Login};
use gpui_kit::{
    App, Context, ElementId, Entity, EventEmitter, IntoElement, Render, Subscription, Window,
    component::{
        Disableable,
        button::Button,
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu, PopupMenuItem},
    },
    div,
    prelude::*,
};

use crate::{
    Command, Run, VaultState, hosts::key_name, panel_form::labelled, vault_form::named_problem,
};

/// The user has pressed Enter in a field.
pub(crate) struct LoginSubmitted;

/// The part of a form that is about how to log in: with which user and key. It
/// belongs to a Host or to an Identity.
pub(crate) struct LoginForm {
    vault: Entity<VaultState>,
    /// What the fields contained at the beginning.
    original: Fields,
    user_field: ElementId,
    user: Entity<InputState>,
    key: Option<KeyId>,
    problem: Option<&'static str>,
    /// While the form around it is being saved.
    is_readonly: bool,
    _enter: Subscription,
}

/// What has been typed and chosen, without spaces around it.
#[derive(Clone, Default, PartialEq, Eq)]
struct Fields {
    user: String,
    key: Option<KeyId>,
}

/// What the user has changed. The login may have changed elsewhere meanwhile, so
/// everything else stays as it is by then.
pub(crate) struct LoginChange {
    user: Option<String>,
    key: Option<Option<KeyId>>,
}

impl LoginChange {
    pub fn apply(self, login: &mut Login) {
        if let Some(user) = self.user {
            login.user = user;
        }
        if let Some(key) = self.key {
            login.key = key;
        }
    }
}

impl LoginForm {
    /// Shows this login, or an empty one.
    pub fn new(
        vault: Entity<VaultState>,
        user_field: impl Into<ElementId>,
        login: Option<&Login>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let original = login.map_or_else(Fields::default, |login| Fields {
            user: login.user.clone(),
            key: login.key,
        });
        let user = cx.new(|cx| InputState::new(window, cx).default_value(original.user.clone()));
        Self {
            _enter: cx.subscribe(&user, |_, _, event, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    cx.emit(LoginSubmitted);
                }
            }),
            vault,
            key: original.key,
            original,
            user_field: user_field.into(),
            user,
            problem: None,
            is_readonly: false,
        }
    }

    fn fields(&self, cx: &App) -> Fields {
        Fields {
            user: self.user.read(cx).value().trim().to_owned(),
            key: self.key,
        }
    }

    pub fn has_changes(&self, cx: &App) -> bool {
        self.fields(cx) != self.original
    }

    pub fn changes(&self, cx: &App) -> LoginChange {
        let Fields { user, key } = self.fields(cx);
        LoginChange {
            user: (user != self.original.user).then_some(user),
            key: (key != self.original.key).then_some(key),
        }
    }

    /// Shows what is wrong, and returns the field that the user has to change.
    pub fn check(&mut self, cx: &mut Context<Self>) -> Option<Entity<InputState>> {
        let is_missing = self.fields(cx).user.is_empty();
        self.problem = is_missing.then_some("The user is missing.");
        cx.notify();
        is_missing.then(|| self.user.clone())
    }

    pub fn set_readonly(&mut self, is_readonly: bool, cx: &mut Context<Self>) {
        self.is_readonly = is_readonly;
        cx.notify();
    }

    /// Lets the user choose among the keys in the Vault, or leads to where they
    /// are imported. What has been typed is still there after that.
    fn key_menu(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let vault = self.vault.clone();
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
        let problem = self.problem.map(|text| named_problem("user-problem", text));
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .child(labelled("User", user).children(problem))
            .child(labelled("Key", self.key_menu(cx)))
    }
}

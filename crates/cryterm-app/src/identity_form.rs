use cryterm_ui::SectionHeading;
use cryterm_vault::{Identity, IdentityId, Login};
use gpui_kit::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, IntoElement, KeyDownEvent, Render,
    Subscription, Task, Window,
    component::{
        Disableable,
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
    },
    prelude::*,
};

use crate::{
    AreaContext,
    login_form::LoginForm,
    login_owner::LoginOwner,
    panel_form::{labelled, panel_form, save_label},
    vault_form::named_problem,
};

pub(crate) enum IdentityFormEvent {
    /// The Identity is in the Vault as the form says.
    Saved(IdentityId),
    /// It could not be written. The window tells why.
    NotSaved,
    Cancelled,
}

/// Makes an Identity or changes one.
pub(crate) struct IdentityForm {
    context: AreaContext,
    /// The Identity as it was when the form opened. `None` for a new one.
    shown: Option<Identity>,
    original_name: String,
    name: Entity<InputState>,
    login: Entity<LoginForm>,
    name_problem: Option<&'static str>,
    saving: Option<Task<()>>,
    focus: FocusHandle,
    _enter: [Subscription; 2],
    _vault_changes: Subscription,
}

impl IdentityForm {
    /// Shows this Identity, or nothing for a new one.
    pub fn new(
        context: AreaContext,
        identity: Option<&Identity>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let original_name = identity.map(|identity| identity.name.clone());
        let original_name = original_name.unwrap_or_default();
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Such as “work” or “admin”")
                .default_value(original_name.clone())
        });
        let login = identity.map(|identity| {
            let owner = LoginOwner::Identity(identity.id);
            (owner, &identity.login)
        });
        let form_context = context.clone();
        let login = cx.new(|cx| LoginForm::new(form_context, "identity-user", login, window, cx));
        Self {
            _enter: [
                cx.subscribe_in(&name, window, |form, _, event, window, cx| {
                    if let InputEvent::PressEnter { .. } = event {
                        form.save(window, cx);
                    }
                }),
                cx.subscribe_in(&login, window, |form, _, _, window, cx| {
                    form.save(window, cx);
                }),
            ],
            _vault_changes: cx.observe(&context.vault, |_, _, cx| cx.notify()),
            context,
            shown: identity.cloned(),
            original_name,
            name,
            login,
            name_problem: None,
            saving: None,
            focus: cx.focus_handle(),
        }
    }

    /// Gives the first field the keyboard.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.name.update(cx, |name, cx| name.focus(window, cx));
    }

    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    /// The Identity it changes, unless it makes a new one.
    pub fn identity(&self) -> Option<IdentityId> {
        self.shown.as_ref().map(|identity| identity.id)
    }

    /// Whether the Identity was deleted since the form opened.
    fn is_gone(&self, cx: &App) -> bool {
        let is_there = |id| self.context.identities.read(cx).get(id, cx).is_some();
        self.identity().is_some_and(|id| !is_there(id))
    }

    fn typed_name(&self, cx: &App) -> String {
        self.name.read(cx).value().trim().to_owned()
    }

    /// Whether something would be lost with the form. That includes what is just
    /// being saved, because it may fail.
    pub fn has_changes(&self, cx: &App) -> bool {
        self.typed_name(cx) != self.original_name || self.login.read(cx).has_changes(cx)
    }

    /// Until it is known whether the Identity is saved, the form has to stay.
    pub fn is_saving(&self) -> bool {
        self.saving.is_some()
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.is_saving() {
            cx.emit(IdentityFormEvent::Cancelled);
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_saving() {
            return;
        }
        let name = self.typed_name(cx);
        self.name_problem = name.is_empty().then_some("The name is missing.");
        let wrong_name = self.name_problem.map(|_| self.name.clone());
        let wrong_login = self.login.update(cx, LoginForm::check);
        cx.notify();
        if let Some(field) = wrong_name.or(wrong_login) {
            return field.update(cx, |field, cx| field.focus(window, cx));
        }

        let login = self.login.read(cx).changes(cx);
        let has_other_name = name != self.original_name;
        let identities = self.context.identities.clone();
        let is_gone = self.is_gone(cx);
        let shown = self.shown.clone();
        let (id, saved) = identities.update(cx, |identities, cx| match shown {
            Some(shown) => {
                let update = move |identity: &mut Identity| {
                    if has_other_name {
                        identity.name = name;
                    }
                };
                if is_gone {
                    let id = IdentityId::random();
                    return (id, identities.add_again(shown, id, update, login, cx));
                }
                (shown.id, identities.update(shown, update, login, cx))
            }
            None => {
                let id = IdentityId::random();
                let identity = Identity {
                    id,
                    name,
                    login: Login {
                        user: String::new(),
                        key: None,
                        password: None,
                    },
                    deleted_at: None,
                };
                (id, identities.add(identity, login, cx))
            }
        });
        self.set_saving(
            Some(cx.spawn(async move |form, cx| {
                let result = saved.await;
                // Fails when the window is gone.
                let _ = form.update(cx, |form, cx| {
                    form.set_saving(None, cx);
                    cx.emit(match result {
                        Ok(()) => IdentityFormEvent::Saved(id),
                        Err(_) => IdentityFormEvent::NotSaved,
                    });
                });
            })),
            cx,
        );
    }

    fn set_saving(&mut self, saving: Option<Task<()>>, cx: &mut Context<Self>) {
        let is_readonly = saving.is_some();
        self.saving = saving;
        self.login
            .update(cx, |login, cx| login.set_readonly(is_readonly, cx));
        cx.notify();
    }
}

impl EventEmitter<IdentityFormEvent> for IdentityForm {}

impl Render for IdentityForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_saving = self.is_saving();
        let name = Input::new(&self.name)
            .id("identity-name")
            .aria_label("Name")
            .readonly(is_saving);
        let name_problem = self.name_problem;
        let name_problem = name_problem.map(|text| named_problem("name-problem", text));
        let fields: [AnyElement; 2] = [
            labelled("Name", name)
                .children(name_problem)
                .into_any_element(),
            self.login.clone().into_any_element(),
        ];
        let is_gone = self.is_gone(cx);
        let title = match self.shown {
            Some(_) => "Edit identity",
            None => "New identity",
        };
        let save = Button::new("save-identity")
            .primary()
            .label(save_label(is_gone))
            .disabled(is_saving)
            .on_click(cx.listener(|form, _, window, cx| form.save(window, cx)));
        let cancel = Button::new("cancel-identity")
            .label("Cancel")
            .disabled(is_saving)
            .on_click(cx.listener(|form, _, _, cx| form.cancel(cx)));
        let title = SectionHeading::new("identity-form-title", title);
        let gone = is_gone.then_some("This identity was deleted meanwhile.");
        panel_form(title, gone, fields, save, cancel)
            .id("identity-form")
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

use std::sync::Arc;

use cryterm_ssh::{PrivateKey, parse_private_key};
use cryterm_ui::tokens;
use cryterm_vault::SecretText;
use gpui_kit::{
    App, AsyncWindowContext, Context, DismissEvent, Entity, EventEmitter, IntoElement, Render,
    Task, Window,
    component::{
        WindowExt,
        input::{InputContentType, InputState},
    },
    div,
    prelude::*,
};
use tokio::sync::oneshot;

use crate::{
    Sessions,
    closed_dialogs::closed_dialogs,
    form_dialog::{DialogForm, open_form},
    key_import::KeyText,
    vault_form::{password_field, problem, progress, typed_secret},
};

/// Waits until no dialog is open, and then asks for the passphrase if the key
/// needs one. `None` if the user skips it. Fails when the window is gone, or when
/// the dialog was taken away.
pub(crate) async fn open_key(
    name: &str,
    KeyText { text, key, .. }: KeyText,
    sessions: &Entity<Sessions>,
    cx: &mut AsyncWindowContext,
) -> anyhow::Result<Option<PrivateKey>> {
    let mut closed_dialogs = cx.update(|_, cx| closed_dialogs(cx))?;
    while cx.update(|window, cx| window.has_active_dialog(cx))? {
        closed_dialogs.changed().await?;
    }
    if key.is_some() {
        return Ok(key);
    }
    let answered =
        cx.update(|window, cx| ask_for_passphrase(name, text, sessions.clone(), window, cx))?;
    Ok(answered.await?)
}

/// Asks for the passphrase of a key until one opens it. `key_name` completes
/// "Passphrase for". The answer is `None` if the user skips the key, and an error
/// if the dialog was taken away, for example because the Vault has locked.
fn ask_for_passphrase(
    key_name: &str,
    text: SecretText,
    sessions: Entity<Sessions>,
    window: &mut Window,
    cx: &mut App,
) -> oneshot::Receiver<Option<PrivateKey>> {
    let (answer, answered) = oneshot::channel();
    let form = cx.new(|cx| PassphraseForm {
        text: Arc::new(text),
        passphrase: cx.new(|cx| InputState::new(window, cx).masked(true)),
        is_wrong: false,
        opening: None,
        answer: Some(answer),
    });
    let title = format!("Passphrase for {key_name}");
    open_form(title, ("Open key", "Skip"), form, sessions, window, cx);
    answered
}

struct PassphraseForm {
    /// The key that the passphrase protects.
    text: Arc<SecretText>,
    passphrase: Entity<InputState>,
    is_wrong: bool,
    /// While a passphrase is tried.
    opening: Option<Task<()>>,
    /// Dropped together with the form.
    answer: Option<oneshot::Sender<Option<PrivateKey>>>,
}

impl PassphraseForm {
    /// Closes the dialog. `None` if the user skips the key.
    fn answer(&mut self, key: Option<PrivateKey>, cx: &mut Context<Self>) {
        if let Some(answer) = self.answer.take() {
            // Fails when nobody needs the key any more.
            let _ = answer.send(key);
        }
        cx.emit(DismissEvent);
    }

    fn finish(&mut self, opened: Option<PrivateKey>, window: &mut Window, cx: &mut Context<Self>) {
        self.opening = None;
        match opened {
            Some(key) => self.answer(Some(key), cx),
            None => {
                self.is_wrong = true;
                self.passphrase
                    .update(cx, |passphrase, cx| passphrase.focus(window, cx));
            }
        }
        cx.notify();
    }
}

impl DialogForm for PassphraseForm {
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.opening.is_some() {
            return;
        }
        let passphrase = typed_secret(&self.passphrase, cx);
        self.passphrase
            .update(cx, |passphrase, cx| passphrase.set_value("", window, cx));
        self.is_wrong = false;
        let text = self.text.clone();
        // The file says how long this takes.
        let opened = cx.background_spawn(async move {
            parse_private_key(text.as_str(), Some(passphrase.as_str())).ok()
        });
        self.opening = Some(cx.spawn_in(window, async move |form, cx| {
            let opened = opened.await;
            // Fails when the window is gone.
            let _ = form.update_in(cx, |form, window, cx| form.finish(opened, window, cx));
        }));
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.answer(None, cx);
    }
}

impl EventEmitter<DismissEvent> for PassphraseForm {}

impl Render for PassphraseForm {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let is_busy = self.opening.is_some();
        let kind = InputContentType::Password;
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .child("CryTerm needs it only once and does not keep it.")
            .child(password_field(
                "Passphrase",
                &self.passphrase,
                kind,
                is_busy,
            ))
            .when(self.is_wrong, |form| {
                form.child(problem("This is not the passphrase of this key."))
            })
            .when(is_busy, |form| form.child(progress("Opening the key…")))
    }
}

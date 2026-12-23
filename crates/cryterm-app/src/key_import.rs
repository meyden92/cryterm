//! Reading the private keys that the user imports.

use std::{mem, path::Path};

use cryterm_ssh::{
    KeyError, PrivateKey, parse_private_key, private_key_fingerprint, read_key_file,
};
use cryterm_ui::tokens;
use cryterm_vault::SecretText;
use gpui_kit::{
    App, Context, DismissEvent, Entity, EventEmitter, IntoElement, Render, Task, Window,
    component::input::{Textarea, TextareaState},
    div,
    prelude::*,
    px,
};

use crate::{
    form_dialog::{DialogForm, OnResult},
    vault_form::problem,
};

/// The text of a key that CryTerm can use.
pub(crate) struct KeyText {
    pub text: SecretText,
    /// `None` if it needs a passphrase.
    pub key: Option<PrivateKey>,
    /// What the text says about it, also before it is opened.
    pub fingerprint: Option<String>,
}

impl KeyText {
    /// Not for the UI thread, because the text may be long.
    pub fn parse(text: SecretText) -> Result<Self, KeyError> {
        let key = match parse_private_key(text.as_str(), None) {
            Ok(key) => Some(key),
            Err(KeyError::PassphraseNeeded) => None,
            Err(error) => return Err(error),
        };
        Ok(Self {
            fingerprint: private_key_fingerprint(text.as_str()),
            text,
            key,
        })
    }

    /// Not for the UI thread either.
    pub fn read(path: &Path) -> Result<Self, KeyError> {
        let text = mem::take(&mut *read_key_file(path)?);
        Self::parse(SecretText::new(text))
    }
}

/// Takes the text of a key.
pub(crate) struct PasteForm {
    text: Entity<TextareaState>,
    /// Why the text cannot be used.
    problem: Option<KeyError>,
    reading: Option<Task<()>>,
    on_key: OnResult<KeyText>,
}

impl PasteForm {
    pub fn new(
        on_key: impl Fn(KeyText, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            // The Tab key stays in the field, so Enter has to lead out of it.
            text: cx.new(|cx| TextareaState::new(window, cx).submit_on_enter(true)),
            problem: None,
            reading: None,
            on_key: Box::new(on_key),
        }
    }
}

impl DialogForm for PasteForm {
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reading.is_some() {
            return;
        }
        let text = SecretText::new(self.text.read(cx).text().to_string());
        let read = cx.background_spawn(async move { KeyText::parse(text) });
        self.reading = Some(cx.spawn_in(window, async move |form, cx| {
            let read = read.await;
            // Fails when the window is gone.
            let _ = form.update_in(cx, |form, window, cx| {
                form.reading = None;
                match read {
                    Ok(key) => {
                        cx.emit(DismissEvent);
                        (form.on_key)(key, window, cx);
                    }
                    Err(error) => form.problem = Some(error),
                }
                cx.notify();
            });
        }));
    }
}

impl EventEmitter<DismissEvent> for PasteForm {}

impl Render for PasteForm {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .child("Paste the whole text, including its first and last line.")
            .child(
                Textarea::new(&self.text)
                    .aria_label("Private key")
                    .h(px(160.)),
            )
            .children(self.problem.map(|error| {
                let reason = error.to_string();
                let (first, rest) = reason.split_at(1);
                problem(format!("{}{rest}.", first.to_uppercase()))
            }))
    }
}

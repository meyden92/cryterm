use cryterm_sync::{SignIn, SignInFor, SyncError, probe};
use cryterm_sync_protocol::{ServerAddress, SignedIn};
use cryterm_ui::tokens;
use gpui_kit::{
    ClipboardItem, Context, EventEmitter, IntoElement, Render, Task, Window,
    component::{Disableable, button::Button},
    div,
    prelude::*,
};

use crate::{
    runtime,
    vault_form::{hint, progress},
};

/// Signing in has ended. Comes once.
pub(crate) struct SignInEnded(pub Result<SignedIn, SyncError>);

/// Signs in through the browser and waits for that. Dropping it cancels.
pub(crate) struct SignInView {
    /// Once the browser has been asked to open it.
    browser_url: Option<String>,
    _signing_in: Task<()>,
}

impl SignInView {
    pub fn new(server: ServerAddress, device: SignInFor, cx: &mut Context<Self>) -> Self {
        let started = runtime::spawn(async move {
            // The browser could not tell what is wrong with the address.
            probe(&server).await?;
            SignIn::start(server, device).await
        });
        let signing_in = cx.spawn(async move |view, cx| {
            let result = match started.await {
                Ok(sign_in) => {
                    let url = sign_in.browser_url().to_owned();
                    // Fails when the view is gone.
                    let _ = view.update(cx, |view, cx| {
                        cx.open_url(&url);
                        view.browser_url = Some(url);
                        cx.notify();
                    });
                    runtime::spawn(sign_in.finish()).await
                }
                Err(error) => Err(error),
            };
            let _ = view.update(cx, |_, cx| cx.emit(SignInEnded(result)));
        });
        Self {
            browser_url: None,
            _signing_in: signing_in,
        }
    }
}

impl EventEmitter<SignInEnded> for SignInView {}

impl Render for SignInView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text = match self.browser_url {
            Some(_) => "Continue in your browser…",
            None => "Connecting to the sync server…",
        };
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .child(progress(text))
            .child(hint(
                "If no browser has opened, copy the link and open it in one on this device.",
            ))
            .child(
                div().flex().child(
                    Button::new("copy-sign-in-link")
                        .label("Copy link")
                        .disabled(self.browser_url.is_none())
                        .on_click(cx.listener(|view, _, _, cx| {
                            if let Some(url) = view.browser_url.clone() {
                                cx.write_to_clipboard(ClipboardItem::new_string(url));
                            }
                        })),
                ),
            )
    }
}

use std::sync::Arc;

use cryterm_ui::{TruncatedText, tokens};
use cryterm_vault::{Contents, VaultError};
use gpui_kit::{
    Context, Entity, IntoElement, Render, Role, Subscription, Task, TestSupportExt, Window,
    component::{Sizable, button::Button},
    div,
    prelude::*,
};

use crate::{VaultEvent, VaultState};

/// Tells what has just been moved to the Trash, and offers to take that back. It
/// goes with the next change of the Vault, and when the Vault locks.
pub(crate) struct DeletedNotice {
    vault: Entity<VaultState>,
    deleted: Option<Deleted>,
    deleting: Task<()>,
    _vault_events: Subscription,
}

struct Deleted {
    name: String,
    restore: Arc<dyn Fn(&mut Contents) + Send + Sync>,
}

impl DeletedNotice {
    pub fn new(vault: Entity<VaultState>, cx: &mut Context<Self>) -> Self {
        Self {
            _vault_events: cx.subscribe(&vault, |notice, _, event, cx| match event {
                VaultEvent::Locked => {
                    notice.deleting = Task::ready(());
                    notice.forget(cx);
                }
                // Comes before a deletion tells about itself.
                VaultEvent::Changed => notice.forget(cx),
                _ => {}
            }),
            vault,
            deleted: None,
            deleting: Task::ready(()),
        }
    }

    /// Tells about the deletion once it is written. `restore` takes it back.
    pub fn follow(
        &mut self,
        name: String,
        deletion: Task<Result<(), VaultError>>,
        restore: impl Fn(&mut Contents) + Send + Sync + 'static,
        cx: &mut Context<Self>,
    ) {
        let restore = Arc::new(restore);
        self.deleting = cx.spawn(async move |notice, cx| {
            if deletion.await.is_ok() {
                // Fails when the window is gone.
                let _ = notice.update(cx, |notice, cx| {
                    notice.deleted = Some(Deleted { name, restore });
                    cx.notify();
                });
            }
        });
    }

    pub fn forget(&mut self, cx: &mut Context<Self>) {
        self.deleted = None;
        cx.notify();
    }

    /// The window tells if this fails, and the notice stays.
    fn undo(&mut self, cx: &mut Context<Self>) {
        if let Some(deleted) = &self.deleted {
            let restore = deleted.restore.clone();
            self.vault.update(cx, |vault, cx| {
                vault.change(move |contents| restore(contents), cx).detach();
            });
        }
    }
}

impl Render for DeletedNotice {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(deleted) = &self.deleted else {
            return div().into_any_element();
        };
        let text = format!("Moved to trash: “{}”", deleted.name);
        div()
            .id("deleted-notice")
            .test_support()
            .role(Role::Status)
            .aria_label(text.clone())
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(tokens::SPACE_M)
            .px(tokens::SPACE_XL)
            .py(tokens::SPACE_M)
            .border_b_1()
            .border_color(tokens::BORDER)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(TruncatedText::new("text", text)),
            )
            .child(
                Button::new("undo-delete")
                    .small()
                    .label("Undo")
                    .on_click(cx.listener(|notice, _, _, cx| notice.undo(cx))),
            )
            .child(
                Button::new("dismiss-deleted-notice")
                    .small()
                    .label("Dismiss")
                    .on_click(cx.listener(|notice, _, _, cx| notice.forget(cx))),
            )
            .into_any_element()
    }
}

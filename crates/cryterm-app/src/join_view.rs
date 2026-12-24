use cryterm_sync::Stopped;
use gpui_kit::{IntoElement, Role, TestSupportExt, div, prelude::*};

use crate::sync_texts::why_stopped;

/// What the user can do if they have a Vault on the server already.
pub(crate) fn join_view() -> impl IntoElement {
    let text = why_stopped(Stopped::NeedsApproval);
    div()
        .id("join-sync")
        .test_support()
        .role(Role::Status)
        .aria_label(text)
        .child(text)
}

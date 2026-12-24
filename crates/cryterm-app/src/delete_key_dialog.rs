use cryterm_ui::DetailList;
use gpui_kit::{
    App, Entity, Window,
    component::button::{Button, ButtonVariants},
};

use crate::{
    Sessions,
    question::{Question, ask},
};

/// The names of all that needs a key.
pub(crate) struct KeyUsers {
    pub hosts: Vec<String>,
    pub identities: Vec<String>,
}

/// Asks whether to delete the key and names what uses it.
pub(crate) fn ask_to_delete(
    key_name: &str,
    users: KeyUsers,
    delete: impl Fn(&mut App) + Clone + 'static,
    sessions: Entity<Sessions>,
    window: &mut Window,
    cx: &mut App,
) {
    let rows = [("Hosts", users.hosts), ("Identities", users.identities)];
    let rows = rows.into_iter().filter(|(_, names)| !names.is_empty());
    let users = rows.fold(None, |users: Option<DetailList>, (kind, names)| {
        let users = users.unwrap_or_else(|| DetailList::new("key-users"));
        Some(users.row(kind, names.join(", ")))
    });
    let description = match users {
        None => "The key moves to the trash.",
        Some(_) => "The key moves to the trash. What uses it cannot log in or forward it any more:",
    };
    let question = Question {
        title: format!("Delete “{key_name}”?").into(),
        description: description.into(),
        is_production: false,
        details: users,
        yes: || Button::new("confirm-delete-key").danger().label("Delete"),
    };
    ask(question, move |_, cx| delete(cx), sessions, window, cx);
}

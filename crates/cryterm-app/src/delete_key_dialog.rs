use cryterm_ui::DetailList;
use gpui_kit::{
    App, Entity, Window,
    component::{
        WindowExt,
        button::{Button, ButtonVariants},
        dialog::{DialogEntrance, DialogFooter},
    },
    prelude::*,
};

use crate::Sessions;

/// The names of all that needs a key.
pub(crate) struct KeyUsers {
    pub hosts: Vec<String>,
    pub identities: Vec<String>,
}

/// Asks whether to delete the key and names what uses it. Only the main button
/// means yes.
pub(crate) fn ask_to_delete(
    key_name: &str,
    users: KeyUsers,
    delete: impl Fn(&mut App) + Clone + 'static,
    sessions: Entity<Sessions>,
    window: &mut Window,
    cx: &mut App,
) {
    let title = format!("Delete “{key_name}”?");
    // Whatever closes it lies in this dialog, so it is the topmost one.
    let close = move |window: &mut Window, cx: &mut App| {
        window.close_dialog(cx);
        sessions.update(cx, |sessions, cx| sessions.review_question(window, cx));
    };
    let rows = [("Hosts", users.hosts), ("Identities", users.identities)];
    let rows = rows.into_iter().filter(|(_, names)| !names.is_empty());
    let rows: Vec<_> = rows.map(|(kind, names)| (kind, names.join(", "))).collect();
    window.open_alert_dialog(cx, move |alert, _, _| {
        let (enter, escape, cancel) = (close.clone(), close.clone(), close.clone());
        let (confirm, delete) = (close.clone(), delete.clone());
        let description = match rows.is_empty() {
            true => "The key moves to the trash.",
            false => {
                "The key moves to the trash. What uses it cannot log in or forward it any \
                 more:"
            }
        };
        alert
            .title(title.clone())
            .description(description)
            // An animated exit would go on above the lock screen.
            .entrance(DialogEntrance::None)
            .when(!rows.is_empty(), |alert| {
                let users = DetailList::new("key-users");
                let users = rows
                    .iter()
                    .fold(users, |users, (kind, names)| users.row(*kind, names));
                alert.child(users)
            })
            // Enter without a focused button and Escape.
            .on_ok(move |_, window, cx| {
                enter(window, cx);
                false
            })
            .on_cancel(move |_, window, cx| {
                escape(window, cx);
                false
            })
            .footer(
                DialogFooter::new()
                    // The first button gets the focus.
                    .child(
                        Button::new("keep-key")
                            .label("Cancel")
                            .on_click(move |_, window, cx| cancel(window, cx)),
                    )
                    .child(
                        Button::new("confirm-delete-key")
                            .danger()
                            .label("Delete")
                            .on_click(move |_, window, cx| {
                                confirm(window, cx);
                                delete(cx);
                            }),
                    ),
            )
    });
}

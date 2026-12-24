//! Dialogs in which the user fills in something.

use gpui_kit::{
    App, DismissEvent, Entity, EventEmitter, Pixels, Render, SharedString, Window,
    component::{
        Disableable, WindowExt,
        button::{Button, ButtonVariants},
        dialog::{DialogEntrance, DialogFooter, DialogId},
    },
    prelude::*,
};

use crate::Sessions;

/// The content of the dialog. It asks for the dialog to be closed with a
/// [`DismissEvent`], and is gone together with it: that is how what has been
/// typed disappears when the Vault locks.
pub(crate) trait DialogForm: Render + EventEmitter<DismissEvent> {
    /// Where the usual one is too narrow. A small window makes it narrower.
    const WIDTH: Option<Pixels> = None;

    /// Runs for Enter, and for the main button by default.
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>);

    /// Runs for the main button instead, where Enter alone is not enough.
    fn press_main(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.submit(window, cx);
    }

    /// Runs for Escape and for the other button.
    fn cancel(&mut self, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    /// Whether the main button can be pressed.
    fn is_ready(&self) -> bool {
        true
    }

    /// Another name for the main button, depending on what has been typed.
    fn main_button(&self, _cx: &App) -> Option<SharedString> {
        None
    }
}

/// What a form does with its result.
pub(crate) type OnResult<T> = Box<dyn Fn(T, &mut Window, &mut App)>;

/// Opens the dialog and gives the first field the keyboard. `main` and `other`
/// are the names of the buttons. The other one closes it, and so does Escape.
pub(crate) fn open_form<F: DialogForm>(
    title: impl Into<SharedString>,
    (main, other): (&'static str, &'static str),
    form: Entity<F>,
    sessions: Entity<Sessions>,
    window: &mut Window,
    cx: &mut App,
) {
    let dialog = open_form_dialog(title, (main, other), form.clone(), window, cx);
    window
        .subscribe(&form, cx, move |_, _: &DismissEvent, window, cx| {
            window.close_dialog_by_id(dialog, cx);
            sessions.update(cx, |sessions, cx| sessions.review_questions(window, cx));
        })
        .detach();
}

/// Does the same for whoever closes the dialog itself.
pub(crate) fn open_form_dialog<F: DialogForm>(
    title: impl Into<SharedString>,
    (main, other): (&'static str, &'static str),
    form: Entity<F>,
    window: &mut Window,
    cx: &mut App,
) -> DialogId {
    let title = title.into();
    window.open_dialog(cx, move |dialog, _, cx| {
        let main = form.read(cx).main_button(cx).unwrap_or(main.into());
        let is_ready = form.read(cx).is_ready();
        let (enter, click) = (form.clone(), form.clone());
        let cancel = || {
            let form = form.clone();
            move |cx: &mut App| form.update(cx, |form, cx| form.cancel(cx))
        };
        let (escape, other_click) = (cancel(), cancel());
        dialog
            .title(title.clone())
            .when_some(F::WIDTH, |dialog, width| dialog.w(width))
            // An animated exit would go on above the lock screen.
            .entrance(DialogEntrance::None)
            .close_button(false)
            // A click beside it would lose what has been typed.
            .overlay_closable(false)
            .child(form.clone())
            // The event closes the dialog.
            .on_ok(move |_, window, cx| {
                enter.update(cx, |form, cx| form.submit(window, cx));
                false
            })
            .on_cancel(move |_, _, cx| {
                escape(cx);
                false
            })
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("cancel-form")
                            .label(other)
                            .on_click(move |_, _, cx| other_click(cx)),
                    )
                    .child(
                        Button::new("submit-form")
                            .primary()
                            .label(main)
                            .disabled(!is_ready)
                            .on_click(move |_, window, cx| {
                                click.update(cx, |form, cx| form.press_main(window, cx));
                            }),
                    ),
            )
    })
}

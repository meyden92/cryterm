use std::path::PathBuf;

use cryterm_ui::{TruncatedText, tokens};
use cryterm_vault::{Backup, Password, VaultError};
use gpui_kit::{
    App, Context, DismissEvent, Entity, EventEmitter, IntoElement, PathPromptOptions, Render,
    SharedString, Task, Window,
    component::{
        Disableable,
        button::Button,
        input::{InputContentType, InputState},
    },
    div,
    prelude::*,
};

use crate::{
    backup_texts::{log_failed_dialog, why_not_opened},
    form_dialog::{DialogForm, OnResult},
    vault_form::{password_field, problem, progress, typed_secret},
};

/// Lets the user choose a Backup and opens it. Everything it has begun ends
/// together with it.
pub(crate) struct OpenBackupForm {
    path: Option<PathBuf>,
    password: Entity<InputState>,
    problem: Option<SharedString>,
    /// While the system asks for the file.
    choosing: Option<Task<()>>,
    opening: Option<Task<()>>,
    on_backup: OnResult<Backup>,
}

impl OpenBackupForm {
    pub fn new(
        on_backup: impl Fn(Backup, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            path: None,
            password: cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(true)
                    .placeholder("Backup password")
            }),
            problem: None,
            choosing: None,
            opening: None,
            on_backup: Box::new(on_backup),
        }
    }

    pub fn password(&self) -> &Entity<InputState> {
        &self.password
    }

    /// Whether a password is being tried.
    pub fn is_opening(&self) -> bool {
        self.opening.is_some()
    }

    /// Tells why nothing has come of the Backup, which can be opened again.
    pub fn show_problem(
        &mut self,
        problem: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.problem = Some(problem);
        self.focus(window, cx);
        cx.notify();
    }

    /// Gives the field for the password the keyboard.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.password
            .update(cx, |password, cx| password.focus(window, cx));
    }

    fn choose_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        self.choosing = Some(cx.spawn_in(window, async move |form, cx| {
            let chosen = chosen.await;
            // Fails when the window is gone.
            let _ = form.update_in(cx, |form, window, cx| {
                form.choosing = None;
                cx.notify();
                match chosen {
                    Ok(Ok(paths)) => {
                        let Some(path) = paths.unwrap_or_default().pop() else {
                            return;
                        };
                        form.path = Some(path);
                        form.problem = None;
                        form.focus(window, cx);
                    }
                    // Some desktops on Linux have no dialog for files.
                    failed => {
                        log_failed_dialog(failed);
                        let problem = "The system cannot show a dialog to choose files.";
                        form.problem = Some(problem.into());
                    }
                }
            });
        }));
        cx.notify();
    }

    fn try_to_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.path.clone() else {
            let problem = "Choose the file with the backup first.";
            self.problem = Some(problem.into());
            return cx.notify();
        };
        let typed = typed_secret(&self.password, cx);
        // Nothing of it stays on the screen, whatever comes of it.
        self.password
            .update(cx, |password, cx| password.set_value("", window, cx));
        let Ok(password) = Password::new(typed.as_str()) else {
            let problem = why_not_opened(VaultError::WrongSecret);
            return self.show_problem(problem.into(), window, cx);
        };
        self.problem = None;
        let opened = cx.background_spawn(async move { Backup::open(&path, &password) });
        self.opening = Some(cx.spawn_in(window, async move |form, cx| {
            let opened = opened.await;
            // Fails when the window is gone.
            let _ = form.update_in(cx, |form, window, cx| {
                form.opening = None;
                match opened {
                    Ok(backup) => {
                        cx.emit(DismissEvent);
                        (form.on_backup)(backup, window, cx);
                    }
                    Err(error) => {
                        form.show_problem(why_not_opened(error).into(), window, cx);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl DialogForm for OpenBackupForm {
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.opening.is_none() {
            self.try_to_open(window, cx);
        }
    }
}

impl EventEmitter<DismissEvent> for OpenBackupForm {}

impl Render for OpenBackupForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_busy = self.is_opening();
        let file = self.path.as_ref().and_then(|path| path.file_name());
        let file = file.map(|file| file.to_string_lossy().into_owned());
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(tokens::SPACE_M)
                    .child(
                        Button::new("choose-backup")
                            .label("Choose file…")
                            .disabled(is_busy || self.choosing.is_some())
                            .on_click(
                                cx.listener(|form, _, window, cx| form.choose_file(window, cx)),
                            ),
                    )
                    .children(file.map(|file| {
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(TruncatedText::new("backup-file", file))
                    })),
            )
            .child(password_field(
                "Backup password",
                &self.password,
                InputContentType::Password,
                is_busy,
            ))
            .children(self.problem.clone().map(problem))
            .when(is_busy, |form| form.child(progress("Opening the backup…")))
    }
}

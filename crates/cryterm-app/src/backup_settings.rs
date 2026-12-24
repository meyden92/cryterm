use std::{cell::Cell, path::PathBuf, rc::Rc};

use cryterm_ui::tokens;
use cryterm_vault::{Backup, Password};
use gpui_kit::{
    App, Context, IntoElement, Render, Role, SharedString, Subscription, TestSupportExt, Window,
    component::{Disableable, button::Button},
    div,
    prelude::*,
};

use crate::{
    AreaContext, VaultEvent,
    backup_password_form::BackupPasswordForm,
    backup_texts::{describe, log_failed_dialog, suggested_name, why_not_restored},
    form_dialog::open_form,
    hosts_area::HostsArea,
    open_backup_form::OpenBackupForm,
    question::{Question, answer, ask},
    vault_form::{named_problem, progress},
};

/// A Backup on its way into a file, one at a time.
enum Making {
    /// The system asks where to. The password is gone once the Vault has locked,
    /// but the dialog of the system stays open.
    Choosing(Rc<Cell<Option<Password>>>),
    /// Goes on when the Vault locks, because the user has decided everything.
    Saving { file: String },
}

/// Makes Backups of the open Vault and brings its contents back from one.
pub(crate) struct BackupSettings {
    context: AreaContext,
    making: Option<Making>,
    /// Between the answer of the user and the outcome.
    is_restoring: bool,
    /// What has come of the last action. The window tells why a Backup has failed
    /// that has begun.
    outcome: Option<Result<SharedString, SharedString>>,
    _vault_events: Subscription,
}

impl BackupSettings {
    pub fn new(context: AreaContext, cx: &mut Context<Self>) -> Self {
        Self {
            _vault_events: cx.subscribe(&context.vault, |settings, _, event, cx| {
                match (event, &settings.making) {
                    (VaultEvent::Locked, Some(Making::Choosing(password))) => {
                        password.take();
                        settings.making = None;
                    }
                    (VaultEvent::BackupFinished(result), Some(Making::Saving { file })) => {
                        let saved = format!("The backup was saved as “{file}” and checked.");
                        settings.outcome = result.is_ok().then(|| Ok(saved.into()));
                        settings.making = None;
                    }
                    (VaultEvent::Replaced, _) => {
                        settings.outcome = None;
                        settings.making = None;
                    }
                    _ => return,
                }
                cx.notify();
            }),
            context,
            making: None,
            is_restoring: false,
            outcome: None,
        }
    }

    fn ask_for_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let refusal = match self.making {
            Some(Making::Choosing(_)) => "The system still asks where to save the last backup.",
            // It may be one of a former Vault.
            _ if self.context.vault.read(cx).is_saving_backup() => {
                "The last backup is still being saved."
            }
            _ => return self.open_password_form(window, cx),
        };
        self.outcome = Some(Err(refusal.into()));
        cx.notify();
    }

    fn open_password_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = cx.weak_entity();
        let form = cx.new(|cx| {
            let on_password = move |password, window: &mut Window, cx: &mut App| {
                // The settings live as long as the window.
                let _ = settings.update(cx, |settings, cx| {
                    settings.ask_for_path(password, window, cx);
                });
            };
            BackupPasswordForm::new(on_password, window, cx)
        });
        let sessions = self.context.sessions.clone();
        let title = "Create a backup";
        open_form(title, ("Continue", "Cancel"), form, sessions, window, cx);
    }

    /// Lets the system ask where to save the Backup, and about replacing a file.
    fn ask_for_path(&mut self, password: Password, window: &mut Window, cx: &mut Context<Self>) {
        self.outcome = None;
        let folder = dirs::home_dir().unwrap_or_default();
        let name = suggested_name(window, cx);
        let chosen = cx.prompt_for_new_path(&folder, Some(&name));
        let password = Rc::new(Cell::new(Some(password)));
        self.making = Some(Making::Choosing(password.clone()));
        cx.notify();
        cx.spawn(async move |settings, cx| {
            let chosen = chosen.await;
            // Fails when the window is gone.
            let _ = settings.update(cx, |settings, cx| {
                // Without it, another Backup may be on its way by now.
                let password = password.take();
                if password.is_some() {
                    settings.making = None;
                }
                match (chosen, password) {
                    (Ok(Ok(None)), _) => {}
                    (Ok(Ok(Some(path))), Some(password)) => settings.save(path, password, cx),
                    (Ok(Ok(Some(_))), None) => {
                        let reason = "The backup was not saved. The vault has locked meanwhile.";
                        settings.outcome = Some(Err(reason.into()));
                    }
                    (failed, _) => {
                        log_failed_dialog(failed);
                        let reason = "The system's dialog for saving files has failed.";
                        settings.outcome = Some(Err(reason.into()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save(&mut self, path: PathBuf, password: Password, cx: &mut Context<Self>) {
        let file = path.file_name().unwrap_or_default();
        self.making = Some(Making::Saving {
            file: file.to_string_lossy().into_owned(),
        });
        self.context
            .vault
            .update(cx, |vault, cx| vault.save_backup(path, password, cx));
    }

    fn ask_for_backup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = cx.weak_entity();
        let form = cx.new(|cx| {
            let on_backup = move |backup, window: &mut Window, cx: &mut App| {
                let settings = settings.clone();
                // The form closes first and gives the keyboard back.
                window.defer(cx, move |window, cx| {
                    // The settings live as long as the window.
                    let _ = settings.update(cx, |settings, cx| {
                        settings.ask_to_restore(backup, window, cx);
                    });
                });
            };
            OpenBackupForm::new(on_backup, window, cx)
        });
        let sessions = self.context.sessions.clone();
        let title = "Restore a backup";
        open_form(title, ("Open backup", "Cancel"), form, sessions, window, cx);
    }

    fn ask_to_restore(&self, backup: Backup, window: &mut Window, cx: &mut Context<Self>) {
        let stays = match self.context.vault.read(cx).sync_server() {
            Some(_) => "The same happens on all your devices. The settings stay",
            None => "Your master password and the settings stay",
        };
        let mut description = format!(
            "{} All hosts and keys that are in the vault now are lost for good, also those in \
             the trash. {stays}, and sessions go on.",
            describe(&backup)
        );
        for unsaved in self.context.unsaved_input(cx) {
            description = format!("{description} {unsaved}");
        }
        let question = Question {
            title: "Replace everything in the vault?".into(),
            description: description.into(),
            is_production: false,
            details: None,
            yes: || answer("Restore"),
        };
        let settings = cx.weak_entity();
        // The answer can come only once, but the dialog cannot know.
        let backup = Rc::new(Cell::new(Some(backup)));
        let restore = move |_: &mut Window, cx: &mut App| {
            if let Some(backup) = backup.take() {
                // The settings live as long as the window.
                let _ = settings.update(cx, |settings, cx| settings.restore(backup, cx));
            }
        };
        ask(question, restore, self.context.sessions.clone(), window, cx);
    }

    fn restore(&mut self, backup: Backup, cx: &mut Context<Self>) {
        self.outcome = None;
        self.is_restoring = true;
        // It must not write into the restored Vault.
        if let Some(area) = self.context.hosts.read(cx).area() {
            area.update(cx, HostsArea::end_import);
        }
        let vault = &self.context.vault;
        let restored = vault.update(cx, |vault, cx| vault.restore(backup, cx));
        cx.spawn(async move |settings, cx| {
            let result = restored.await;
            // Fails when the window is gone.
            let _ = settings.update(cx, |settings, cx| {
                settings.is_restoring = false;
                let done = "The backup was restored. It has replaced everything that was in the \
                            vault.";
                settings.outcome = Some(match result {
                    Ok(()) => Ok(done.into()),
                    Err(error) => Err(why_not_restored(error).into()),
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for BackupSettings {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let doing = self.making.as_ref().map(|making| match making {
            Making::Choosing(_) => "The system asks where to save the backup…",
            Making::Saving { .. } => "Saving and checking the backup…",
        });
        let restoring = self.is_restoring.then_some("Restoring the backup…");
        let outcome = self.outcome.clone().map(|outcome| match outcome {
            Ok(note) => div()
                .id("backup-note")
                .test_support()
                .role(Role::Status)
                .aria_label(note.clone())
                .child(note)
                .into_any_element(),
            Err(reason) => named_problem("backup-problem", reason).into_any_element(),
        });
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .child(
                div()
                    .flex()
                    .gap(tokens::SPACE_S)
                    .child(
                        Button::new("create-backup")
                            .label("Create backup…")
                            .on_click(cx.listener(|settings, _, window, cx| {
                                settings.ask_for_password(window, cx);
                            })),
                    )
                    .child(
                        Button::new("restore-backup")
                            .label("Restore backup…")
                            .disabled(self.is_restoring)
                            .on_click(cx.listener(|settings, _, window, cx| {
                                settings.ask_for_backup(window, cx)
                            })),
                    ),
            )
            .children(doing.into_iter().chain(restoring).map(progress))
            .children(outcome)
    }
}

//! Taking private keys out of the Vault: into the clipboard and into files.

use std::{
    io,
    path::{Path, PathBuf},
};

use cryterm_ssh::{parse_private_key, write_private_key};
use cryterm_vault::{KeyId, SecretText, VaultError};
use gpui_kit::{
    App, Context, Entity, EventEmitter, Subscription, Task, Window,
    component::{
        WindowExt,
        button::{Button, ButtonVariants},
        dialog::{DialogEntrance, DialogFooter},
    },
    prelude::*,
};
use tokio::sync::oneshot;

use crate::{
    SecretClipboard, Sessions, VaultEvent, VaultState,
    background::BackgroundQueue,
    form_dialog::open_form,
    save_key_form::{SAVE_UNENCRYPTED, SaveKeyForm},
    vault_state::explain,
};

const LOCKED: &str = "The vault has locked meanwhile.";
const DAMAGED: &str = "The key in the vault is damaged.";

/// What the Area "Keys" has to know about an export.
pub(crate) enum ExportEvent {
    Started,
    /// What has come of it, in words for the user.
    Finished(String),
}

/// A private key on its way into a file, one at a time.
enum Saving {
    /// The system asks where to.
    Choosing {
        /// Tells the dialogs of the system apart: one that was open when the Vault
        /// has locked stays open.
        attempt: usize,
        id: KeyId,
        name: String,
        passphrase: Option<SecretText>,
    },
    Writing {
        name: String,
    },
}

/// Copies and saves private keys once the user has confirmed it. Whatever still
/// waits for the user ends when the Vault locks.
pub(crate) struct KeyExport {
    vault: Entity<VaultState>,
    sessions: Entity<Sessions>,
    copying: Option<Task<()>>,
    saving: Option<Saving>,
    /// The number of attempts to save a key so far.
    attempts: usize,
    /// Writes the files. Quitting waits for it.
    files: BackgroundQueue<()>,
    _vault_events: Subscription,
}

impl EventEmitter<ExportEvent> for KeyExport {}

impl KeyExport {
    pub fn new(
        vault: Entity<VaultState>,
        sessions: Entity<Sessions>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            _vault_events: cx.subscribe(&vault, |export, _, event, _| {
                if *event == VaultEvent::Locked {
                    export.copying = None;
                    export
                        .saving
                        .take_if(|saving| matches!(saving, Saving::Choosing { .. }));
                }
            }),
            vault,
            sessions,
            copying: None,
            saving: None,
            attempts: 0,
            files: BackgroundQueue::new((), cx),
        }
    }

    pub fn ask_to_copy(
        &self,
        id: KeyId,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = format!("Copy the private key “{name}”?");
        let export = cx.weak_entity();
        let copy = move |cx: &mut App| {
            // It lives as long as the window.
            let _ = export.update(cx, |export, cx| export.copy(id, name.clone(), cx));
        };
        ask_to_copy(title, copy, self.sessions.clone(), window, cx);
    }

    fn copy(&mut self, id: KeyId, name: String, cx: &mut Context<Self>) {
        cx.emit(ExportEvent::Started);
        let text = self.vault.update(cx, |vault, cx| vault.private_key(id, cx));
        self.copying = Some(cx.spawn(async move |export, cx| {
            let text = text.await;
            // Fails when the window is gone.
            let _ = export.update(cx, |export, cx| match text {
                Ok(text) => cx.update_global::<SecretClipboard, _>(|clipboard, cx| {
                    clipboard.copy(text, cx);
                }),
                Err(error) => {
                    let reason = export.explain(error, cx);
                    let failure = format!("“{name}” was not copied. {reason}");
                    cx.emit(ExportEvent::Finished(failure));
                }
            });
        }));
    }

    /// The name of the key that is being written to a file.
    pub fn being_written(&self) -> Option<&str> {
        match self.saving.as_ref()? {
            Saving::Choosing { .. } => None,
            Saving::Writing { name } => Some(name),
        }
    }

    /// Why the Vault has not handed out a key.
    fn explain(&self, error: VaultError, cx: &App) -> String {
        match error {
            _ if self.vault.read(cx).contents().is_none() => LOCKED.to_owned(),
            VaultError::Missing => "The key is not in the vault any more.".to_owned(),
            VaultError::Damaged => DAMAGED.to_owned(),
            error => explain(error),
        }
    }

    pub fn ask_to_save(
        &self,
        id: KeyId,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let still_busy = self.saving.as_ref().map(|saving| match saving {
            Saving::Choosing { name, .. } => {
                format!("The system still asks where to save “{name}”.")
            }
            Saving::Writing { name } => format!("“{name}” is still being saved."),
        });
        if let Some(reason) = still_busy {
            cx.emit(ExportEvent::Started);
            return cx.emit(not_saved(&name, &reason));
        }
        let title = format!("Save “{name}” as a file");
        let export = cx.weak_entity();
        let form = cx.new(|cx| {
            let on_passphrase = move |passphrase, _: &mut Window, cx: &mut App| {
                // It lives as long as the window.
                let _ = export.update(cx, |export, cx| {
                    export.ask_for_path(id, name.clone(), passphrase, cx);
                });
            };
            SaveKeyForm::new(on_passphrase, window, cx)
        });
        let sessions = self.sessions.clone();
        open_form(
            title,
            (SAVE_UNENCRYPTED, "Cancel"),
            form,
            sessions,
            window,
            cx,
        );
    }

    /// Lets the system ask where to save the key, and about replacing a file.
    fn ask_for_path(
        &mut self,
        id: KeyId,
        name: String,
        passphrase: Option<SecretText>,
        cx: &mut Context<Self>,
    ) {
        cx.emit(ExportEvent::Started);
        let folder = dirs::home_dir().unwrap_or_default();
        let chosen = cx.prompt_for_new_path(&folder, Some(&file_name(&name)));
        self.attempts += 1;
        let attempt = self.attempts;
        self.saving = Some(Saving::Choosing {
            attempt,
            id,
            name: name.clone(),
            passphrase,
        });
        cx.spawn(async move |export, cx| {
            let chosen = match chosen.await {
                Ok(chosen) => chosen.map_err(|error| error.to_string()),
                Err(closed) => Err(closed.to_string()),
            };
            // Fails when the window is gone.
            let _ = export.update(cx, |export, cx| {
                export.follow_choice(attempt, name, chosen, cx);
            });
        })
        .detach();
    }

    fn follow_choice(
        &mut self,
        attempt: usize,
        name: String,
        chosen: Result<Option<PathBuf>, String>,
        cx: &mut Context<Self>,
    ) {
        let saving = self.saving.take_if(
            |saving| matches!(saving, Saving::Choosing { attempt: last, .. } if *last == attempt),
        );
        let path = match chosen {
            Ok(Some(path)) => path,
            Ok(None) => return,
            Err(error) => {
                tracing::error!("the system's dialog for saving files has failed: {error}");
                let reason = "The system's dialog for saving files has failed.";
                return cx.emit(not_saved(&name, reason));
            }
        };
        let Some(Saving::Choosing { id, passphrase, .. }) = saving else {
            return cx.emit(not_saved(&name, LOCKED));
        };
        self.saving = Some(Saving::Writing { name: name.clone() });
        cx.notify();
        let text = self.vault.update(cx, |vault, cx| vault.private_key(id, cx));
        cx.spawn(async move |export, cx| {
            let text = text.await;
            // Fails when the window is gone.
            let _ = export.update(cx, |export, cx| match text {
                Ok(text) => export.write(name, path, text, passphrase, cx),
                Err(error) => {
                    let reason = export.explain(error, cx);
                    export.finish(not_saved(&name, &reason), cx);
                }
            });
        })
        .detach();
    }

    /// Goes on when the Vault locks, because the user has decided everything.
    fn write(
        &self,
        name: String,
        path: PathBuf,
        text: SecretText,
        passphrase: Option<SecretText>,
        cx: &mut Context<Self>,
    ) {
        let file = path.file_name().unwrap_or_default();
        let saved = format!("“{name}” was saved as “{}”.", file.to_string_lossy());
        let (answer, answered) = oneshot::channel();
        let job = move |_: &mut ()| {
            // When the app quits, nobody is left to be told.
            let result = save(&path, &text, passphrase.as_ref()).inspect_err(|reason| {
                tracing::error!("a private key is not saved as a file: {reason}");
            });
            let _ = answer.send(result);
        };
        self.files.push(job, cx);
        cx.spawn(async move |export, cx| {
            // Fails when the app quits.
            let Ok(result) = answered.await else { return };
            let outcome = match result {
                Ok(()) => ExportEvent::Finished(saved),
                Err(reason) => not_saved(&name, &reason),
            };
            // Fails when the window is gone.
            let _ = export.update(cx, |export, cx| export.finish(outcome, cx));
        })
        .detach();
    }

    /// Lets the next key be saved.
    fn finish(&mut self, outcome: ExportEvent, cx: &mut Context<Self>) {
        self.saving = None;
        cx.emit(outcome);
        cx.notify();
    }
}

fn not_saved(name: &str, reason: &str) -> ExportEvent {
    ExportEvent::Finished(format!("“{name}” was not saved as a file. {reason}"))
}

/// The name of a key as a file name that every system accepts.
fn file_name(key_name: &str) -> String {
    /// More than enough, and all systems allow at least 255.
    const MAX_BYTES: usize = 200;
    let forbidden = |char: char| char.is_control() || r#"/\:*?"<>|"#.contains(char);
    let name = key_name.replace(forbidden, "-");
    let name = &name[..name.floor_char_boundary(MAX_BYTES)];
    // Hides the file, looks like an option, or is lost on Windows.
    let name = name.trim_matches(['.', '-', ' ']);
    if name.is_empty() {
        return "key".to_owned();
    }
    // From names such as `web.1.1`, GPUI takes the last part off on macOS, once
    // the user has chosen them. The system has asked about another file then.
    let name = match name.split('.').collect::<Vec<_>>()[..] {
        [first, second, third] if second.starts_with(third) => &format!("{first}.{second}-{third}"),
        _ => name,
    };
    // Devices on Windows, whatever comes after a dot.
    let device = name.split('.').next().unwrap_or_default();
    let device = device.trim_end().to_ascii_uppercase();
    let is_device = match device.strip_prefix("COM").or(device.strip_prefix("LPT")) {
        Some(port) => {
            let mut port = port.chars();
            matches!(port.next(), Some('1'..='9' | '¹' | '²' | '³')) && port.next().is_none()
        }
        None => ["CON", "CONIN$", "CONOUT$", "PRN", "AUX", "NUL"].contains(&device.as_str()),
    };
    match is_device {
        true => format!("_{name}"),
        false => name.to_owned(),
    }
}

/// The text is the one that the Vault holds. An error is the reason in words for
/// the user.
fn save(path: &Path, text: &SecretText, passphrase: Option<&SecretText>) -> Result<(), String> {
    let key = parse_private_key(text.as_str(), None).map_err(|_| DAMAGED)?;
    let written = write_private_key(path, &key, passphrase.map(SecretText::as_str));
    written.map_err(|error| match error.kind() {
        // The system's own errors are never of this kind.
        io::ErrorKind::Other => "The key cannot be encrypted.".to_owned(),
        reason => format!("The file cannot be written: {reason}."),
    })
}

/// Only the main button means yes.
fn ask_to_copy(
    title: String,
    copy: impl Fn(&mut App) + Clone + 'static,
    sessions: Entity<Sessions>,
    window: &mut Window,
    cx: &mut App,
) {
    // Whatever closes it lies in this dialog, so it is the topmost one.
    let close = move |window: &mut Window, cx: &mut App| {
        window.close_dialog(cx);
        sessions.update(cx, |sessions, cx| sessions.review_question(window, cx));
    };
    window.open_alert_dialog(cx, move |alert, _, _| {
        let (enter, escape, cancel) = (close.clone(), close.clone(), close.clone());
        let (confirm, copy) = (close.clone(), copy.clone());
        alert
            .title(title.clone())
            .description(
                "Anyone who has this text can log in as you. CryTerm clears the clipboard after \
                 30 seconds.",
            )
            // An animated exit would go on above the lock screen.
            .entrance(DialogEntrance::None)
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
                        Button::new("keep-private-key")
                            .label("Cancel")
                            .on_click(move |_, window, cx| cancel(window, cx)),
                    )
                    .child(
                        Button::new("confirm-copy-private-key")
                            .danger()
                            .label("Copy private key")
                            .on_click(move |_, window, cx| {
                                confirm(window, cx);
                                copy(cx);
                            }),
                    ),
            )
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The test platform of GPUI does not tell which name was suggested.
    #[test]
    fn suggests_names_that_every_system_accepts() {
        for (name, expected) in [
            ("deploy", "deploy"),
            ("me@laptop 2.0", "me@laptop 2.0"),
            ("Schlüssel für später", "Schlüssel für später"),
            ("a/b\\c:d*e?f\"g<h>i|j", "a-b-c-d-e-f-g-h-i-j"),
            ("../../.ssh/config", "ssh-config"),
            ("line\nbreak", "line-break"),
            (" ends with dots. .", "ends with dots"),
            ("..", "key"),
            ("  ", "key"),
            ("con", "_con"),
            ("NUL.txt", "_NUL.txt"),
            ("COM1", "_COM1"),
            ("COM10", "COM10"),
            ("console", "console"),
            ("com¹", "_com¹"),
            ("LPT³.key", "_LPT³.key"),
            ("COM⁴", "COM⁴"),
            ("conout$", "_conout$"),
            ("CONIN$", "_CONIN$"),
            // GPUI would take the last part off.
            ("web.1.1", "web.1-1"),
            ("dump.sql.s", "dump.sql-s"),
            ("web.1", "web.1"),
            ("web.2.1", "web.2.1"),
        ] {
            assert_eq!(file_name(name), expected, "{name:?}");
        }
        let long = file_name(&"ü".repeat(500));
        assert!(long.len() <= 200 && long.starts_with("üü"), "{long}");
    }
}

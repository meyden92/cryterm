use std::{collections::HashMap, path::Path, time::SystemTime};

use cryterm_ssh::{PrivateKey, generate_private_key};
use cryterm_ui::{
    EmptyState, ListColumn, ListHeader, ListRow, SectionHeading, TruncatedText, tokens,
};
use cryterm_vault::{Contents, Host, KeyId, Login, SecretText, SshKey};
use gpui_kit::{
    AnyElement, App, AsyncWindowContext, Context, Entity, FocusHandle, IntoElement, KeyDownEvent,
    PathPromptOptions, Render, Role, SharedString, Subscription, Task, TestSupportExt, WeakEntity,
    Window,
    assets::IconName,
    component::{Disableable, Sizable, WindowExt, button::Button, scroll::ScrollableElement},
    div,
    prelude::*,
};

use crate::{
    AreaContext, SecretClipboard, VaultEvent, VaultState,
    closed_dialogs::closed_dialogs,
    delete_key_dialog::{KeyUsers, ask_to_delete},
    form_dialog::open_form,
    key_export::{ExportEvent, KeyExport},
    key_import::{KeyText, PasteForm},
    name_form::NameForm,
    passphrase_form::ask_for_passphrase,
    vault_form::progress,
    vault_state::{explain, fingerprint},
};

const LIST_COLUMNS: [ListColumn; 4] = [
    ListColumn {
        title: "Name",
        share: 5.,
    },
    ListColumn {
        title: "Type",
        share: 4.,
    },
    ListColumn {
        title: "Fingerprint",
        share: 5.,
    },
    ListColumn {
        title: "Hosts",
        share: 2.,
    },
];

/// The Area that shows all SSH keys.
pub struct KeysArea {
    context: AreaContext,
    selected: Option<KeyId>,
    focus: HashMap<KeyId, FocusHandle>,
    /// Goes through the chosen files, one after the other.
    importing: Option<Task<()>>,
    export: Entity<KeyExport>,
    /// What the user has to know about the last import or export, one line for
    /// each key.
    notes: Vec<String>,
    _subscriptions: [Subscription; 4],
}

impl KeysArea {
    pub fn new(context: AreaContext, cx: &mut Context<Self>) -> Self {
        let export =
            cx.new(|cx| KeyExport::new(context.vault.clone(), context.sessions.clone(), cx));
        Self {
            _subscriptions: [
                cx.subscribe(&context.vault, |area, _, event, _| {
                    if *event == VaultEvent::Locked {
                        area.importing = None;
                        area.notes.clear();
                    }
                }),
                // The window shows a new Recovery Code in place of the app.
                cx.observe(&context.vault, |area, vault, cx| {
                    if !vault.read(cx).is_usable() && area.importing.take().is_some() {
                        area.note(
                            "The import has stopped. Import what is missing again.".to_owned(),
                            cx,
                        );
                    }
                }),
                cx.subscribe(&export, |area, _, event, cx| match event {
                    ExportEvent::Started => {
                        area.notes.clear();
                        cx.notify();
                    }
                    ExportEvent::Finished(outcome) => area.note(outcome.clone(), cx),
                }),
                cx.observe(&export, |_, _, cx| cx.notify()),
            ],
            export,
            context,
            selected: None,
            focus: HashMap::new(),
            importing: None,
            notes: Vec::new(),
        }
    }

    pub fn selected(&self) -> Option<KeyId> {
        self.selected
    }

    pub(crate) fn export(&self) -> &Entity<KeyExport> {
        &self.export
    }

    /// `None` as well if the selected key is in the Trash or gone.
    pub(crate) fn selected_key<'a>(&self, cx: &'a App) -> Option<&'a SshKey> {
        let selected = self.selected()?;
        self.keys(cx).find(|key| key.id == selected)
    }

    /// All keys but those in the Trash.
    fn keys<'a>(&self, cx: &'a App) -> impl Iterator<Item = &'a SshKey> + use<'a> {
        let contents = self.context.vault.read(cx).contents();
        let keys = contents.into_iter().flat_map(|contents| &contents.keys);
        keys.filter(|key| key.deleted_at.is_none())
    }

    fn select(&mut self, id: KeyId, cx: &mut Context<Self>) {
        self.selected = Some(id);
        cx.notify();
    }

    /// Moves the selection and the keyboard to the row above or below.
    fn move_selection(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let ids: Vec<_> = self.keys(cx).map(|key| key.id).collect();
        let is_focused = |id| self.focus[id].is_focused(window);
        let Some(row) = ids.iter().position(is_focused) else {
            return;
        };
        let row = match event.keystroke.key.as_str() {
            "up" => row.saturating_sub(1),
            "down" => (row + 1).min(ids.len() - 1),
            _ => return,
        };
        self.select(ids[row], cx);
        self.focus[&ids[row]].focus(window, cx);
        cx.stop_propagation();
    }

    fn ask_for_new_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let area = cx.weak_entity();
        let form = cx.new(|cx| {
            let on_name = move |name, _: &mut Window, cx: &mut App| {
                // The Area lives as long as the window.
                let _ = area.update(cx, |area, cx| area.generate(name, cx));
            };
            NameForm::new("", on_name, window, cx)
        });
        let sessions = self.context.sessions.clone();
        open_form("New key", ("Create", "Cancel"), form, sessions, window, cx);
    }

    fn generate(&mut self, name: String, cx: &mut Context<Self>) {
        self.store(name, generate_private_key(), None, cx).detach();
    }

    pub(crate) fn ask_for_other_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.selected_key(cx) else {
            return;
        };
        let (id, name) = (key.id, key.name.clone());
        let title = format!("Rename “{name}”");
        let vault = self.context.vault.clone();
        let form = cx.new(|cx| {
            let on_name = move |name, _: &mut Window, cx: &mut App| {
                let rename = move |key: &mut SshKey| key.name = name;
                vault.update(cx, |vault, cx| change_key(vault, id, rename, cx));
            };
            NameForm::new(name, on_name, window, cx)
        });
        let sessions = self.context.sessions.clone();
        open_form(title, ("Rename", "Cancel"), form, sessions, window, cx);
    }

    pub(crate) fn ask_to_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let vault = self.context.vault.read(cx);
        let (Some(key), Some(contents)) = (self.selected_key(cx), vault.contents()) else {
            return;
        };
        let id = key.id;
        let name = key.name.clone();
        let identities = contents
            .identities
            .iter()
            .filter(|identity| identity.deleted_at.is_none() && identity.login.key == Some(id));
        let users = KeyUsers {
            hosts: hosts_with_key(contents, id)
                .map(|host| host.name.clone())
                .collect(),
            identities: identities.map(|identity| identity.name.clone()).collect(),
        };
        let vault = self.context.vault.clone();
        let delete = move |cx: &mut App| {
            let delete = |key: &mut SshKey| key.deleted_at = Some(SystemTime::now());
            vault.update(cx, |vault, cx| change_key(vault, id, delete, cx));
        };
        let sessions = self.context.sessions.clone();
        ask_to_delete(&name, users, delete, sessions, window, cx);
    }

    /// Lets the user choose files and imports the keys in them. Each one is stored
    /// on its own, so what goes wrong with one does not concern the others.
    fn import_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.importing.is_some() {
            return;
        }
        self.notes.clear();
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Import".into()),
        });
        self.importing = Some(cx.spawn_in(window, async move |area, cx| {
            let paths = match chosen.await {
                Ok(Ok(paths)) => paths.unwrap_or_default(),
                // Some desktops on Linux have no dialog for files.
                Ok(Err(_)) | Err(_) => {
                    let note = "The system cannot show a dialog to choose files.";
                    let _ = area.update(cx, |area, cx| area.note(note.to_owned(), cx));
                    Vec::new()
                }
            };
            for path in paths {
                if Self::import_file(&path, &area, cx).await.is_err() {
                    break;
                }
            }
            // Fails when the window is gone.
            let _ = area.update(cx, |area, cx| {
                area.importing = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Fails when the window is gone.
    async fn import_file(
        path: &Path,
        area: &WeakEntity<Self>,
        cx: &mut AsyncWindowContext,
    ) -> gpui_kit::Result<()> {
        let name = path.file_name().unwrap_or_default();
        let name = name.to_string_lossy().into_owned();
        let read = cx.background_spawn({
            let path = path.to_owned();
            async move { KeyText::read(&path) }
        });
        let text = match read.await {
            Ok(text) => text,
            Err(error) => {
                return area.update(cx, |area, cx| area.note(format!("{name}: {error}."), cx));
            }
        };
        if let Some(key) = Self::open_key(&format!("“{name}”"), text, area, cx).await? {
            // The next file may hold the same key.
            area.update(cx, |area, cx| area.store(name, key, None, cx))?
                .await;
        }
        Ok(())
    }

    fn ask_for_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.importing.is_some() {
            return;
        }
        let area = cx.weak_entity();
        let form = cx.new(|cx| {
            let on_key = move |key, window: &mut Window, cx: &mut App| {
                // The Area lives as long as the window.
                let _ = area.update(cx, |area, cx| area.import_pasted(key, window, cx));
            };
            PasteForm::new(on_key, window, cx)
        });
        let sessions = self.context.sessions.clone();
        let title = "Paste a private key";
        open_form(title, ("Import", "Cancel"), form, sessions, window, cx);
    }

    fn import_pasted(&mut self, pasted: KeyText, window: &mut Window, cx: &mut Context<Self>) {
        self.notes.clear();
        // The clipboard still holds it.
        let copied = SecretText::new(pasted.text.as_str().to_owned());
        self.importing = Some(cx.spawn_in(window, async move |area, cx| {
            let opened = Self::open_key("the pasted key", pasted, &area, cx).await;
            // Fails when the window is gone.
            let _ = area.update(cx, |area, cx| {
                area.importing = None;
                cx.notify();
                let key = match opened {
                    Ok(Some(key)) => key,
                    Ok(None) | Err(_) => return,
                };
                let name = match key.comment().as_str_lossy().trim() {
                    "" => key.algorithm().as_str().to_owned(),
                    comment => comment.to_owned(),
                };
                area.store(name, key, Some(copied), cx).detach();
            });
        }));
        cx.notify();
    }

    /// Waits until no dialog is open, and then asks for the passphrase if the key
    /// needs one. `None` if the user skips it. Fails when the window is gone.
    async fn open_key(
        name: &str,
        KeyText { text, key }: KeyText,
        area: &WeakEntity<Self>,
        cx: &mut AsyncWindowContext,
    ) -> anyhow::Result<Option<PrivateKey>> {
        let mut closed_dialogs = cx.update(|_, cx| closed_dialogs(cx))?;
        while cx.update(|window, cx| window.has_active_dialog(cx))? {
            closed_dialogs.changed().await?;
        }
        if key.is_some() {
            return Ok(key);
        }
        let answered = area.update_in(cx, |area, window, cx| {
            let sessions = area.context.sessions.clone();
            ask_for_passphrase(name, text, sessions, window, cx)
        })?;
        Ok(answered.await?)
    }

    /// Adds the key to the Vault and selects it, or notes why not. Once a `pasted`
    /// text is safe in the Vault, it is taken out of the clipboard. The key is
    /// added even if the task is dropped.
    fn store(
        &mut self,
        name: String,
        key: PrivateKey,
        pasted: Option<SecretText>,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let fingerprint = fingerprint(&key);
        let known = self.keys(cx).find(|key| key.fingerprint == fingerprint);
        if let Some(known) = known {
            let known = &known.name;
            let note = format!("{name}: this key is already in the vault as “{known}”.");
            self.note(note, cx);
        }
        let vault = &self.context.vault;
        let added = vault.update(cx, |vault, cx| vault.add_key(name.clone(), key, cx));
        cx.spawn(async move |area, cx| {
            let id = match added.await {
                Ok(id) => id,
                Err(error) => {
                    let _ = area.update(cx, |area, cx| {
                        // Behind the lock screen, the notes are for nobody.
                        if area.context.vault.read(cx).contents().is_some() {
                            area.note(format!("{name}: not saved. {}", explain(error)), cx);
                        }
                    });
                    return;
                }
            };
            if let Some(pasted) = pasted {
                cx.update_global::<SecretClipboard, _>(|clipboard, cx| {
                    clipboard.clear_if(&pasted, cx);
                });
            }
            // Fails when the window is gone.
            let _ = area.update(cx, |area, cx| area.select(id, cx));
        })
    }

    fn note(&mut self, note: String, cx: &mut Context<Self>) {
        self.notes.push(note);
        cx.notify();
    }

    /// The notes about the last import or export, if there are any.
    fn notes(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.notes.is_empty() {
            return None;
        }
        let lines = self.notes.iter().cloned().map(|note| div().child(note));
        let notes = div()
            .id("import-notes")
            .test_support()
            .role(Role::Alert)
            .aria_label(self.notes.join("\n"))
            .flex()
            .items_start()
            .gap(tokens::SPACE_M)
            .child(div().flex_1().min_w_0().children(lines))
            .child(
                Button::new("dismiss-import-notes")
                    .small()
                    .label("Dismiss")
                    .on_click(cx.listener(|area, _, _, cx| {
                        area.notes.clear();
                        cx.notify();
                    })),
            );
        Some(notes)
    }

    fn row(&mut self, key: SshKey, hosts: usize, is_tab_stop: bool, cx: &Context<Self>) -> ListRow {
        let id = key.id;
        let focus = self.focus.entry(id).or_insert_with(|| cx.focus_handle());
        let focus = focus.clone().tab_stop(is_tab_stop);
        // No two keys have the same.
        let row = SharedString::from(key.fingerprint.clone());
        ListRow::new(row, key.name.clone(), &focus, &LIST_COLUMNS)
            .selected(self.selected == Some(id))
            .child(TruncatedText::new("name", key.name))
            .child(TruncatedText::new("type", key.algorithm))
            .child(TruncatedText::new("fingerprint", key.fingerprint))
            .child(TruncatedText::new("hosts", hosts.to_string()))
            .on_click(cx.listener(move |area, _, _, cx| area.select(id, cx)))
    }

    fn list(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let contents = self.context.vault.read(cx).contents();
        let hosts = |id| contents.map_or(0, |contents| hosts_with_key(contents, id).count());
        let keys = self.keys(cx).map(|key| (key.clone(), hosts(key.id)));
        let keys: Vec<_> = keys.collect();
        let Some((first, _)) = keys.first() else {
            return EmptyState::new(
                "no-keys",
                "No keys yet",
                "Import a key that you already use, or make a new one.",
            )
            .icon(IconName::KeyRound)
            .into_any_element();
        };
        // Tab stops once, and the arrow keys lead to the others.
        let tab_stop = self.selected_key(cx).map_or(first.id, |key| key.id);
        let rows: Vec<_> = keys
            .into_iter()
            .map(|(key, hosts)| {
                let is_tab_stop = key.id == tab_stop;
                self.row(key, hosts, is_tab_stop, cx)
            })
            .collect();
        div()
            .id("keys")
            .role(Role::ListBox)
            .aria_label("All keys")
            .on_key_down(cx.listener(Self::move_selection))
            .flex()
            .flex_col()
            .child(ListHeader::new(&LIST_COLUMNS))
            .children(rows)
            .into_any_element()
    }
}

/// Changes a key in the Vault. The window tells if that fails.
fn change_key(
    vault: &mut VaultState,
    id: KeyId,
    change: impl FnOnce(&mut SshKey) + Send + 'static,
    cx: &mut Context<VaultState>,
) {
    let change = move |contents: &mut Contents| {
        if let Some(key) = contents.keys.iter_mut().find(|key| key.id == id) {
            change(key);
        }
    };
    vault.change(change, cx).detach();
}

/// The Hosts that log in with the key or may forward it, without those in the
/// Trash.
fn hosts_with_key(contents: &Contents, id: KeyId) -> impl Iterator<Item = &Host> {
    let uses_key = move |login: &Login| login.key == Some(id);
    contents.hosts.iter().filter(move |host| {
        host.deleted_at.is_none()
            && (contents.login(host).is_some_and(uses_key) || host.forwarded_keys.contains(&id))
    })
}

impl Render for KeysArea {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_importing = self.importing.is_some();
        let head = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .gap(tokens::SPACE_M)
            .px(tokens::SPACE_XL)
            .py(tokens::SPACE_M)
            .border_b_1()
            .border_color(tokens::BORDER)
            .child(SectionHeading::new("keys-heading", "Keys"))
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .gap(tokens::SPACE_S)
                    .child(
                        Button::new("import-files")
                            .label("Import files")
                            .disabled(is_importing)
                            .on_click(
                                cx.listener(|area, _, window, cx| area.import_files(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("paste-key")
                            .label("Paste key")
                            .disabled(is_importing)
                            .on_click(
                                cx.listener(|area, _, window, cx| area.ask_for_text(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("new-key")
                            .icon(IconName::Plus)
                            .label("New key")
                            .on_click(cx.listener(|area, _, window, cx| {
                                area.ask_for_new_key(window, cx);
                            })),
                    ),
            );
        let being_written = self.export.read(cx).being_written();
        let content = div()
            .size_full()
            .p(tokens::SPACE_XL)
            .flex()
            .flex_col()
            .gap(tokens::SPACE_L)
            .children(being_written.map(|name| progress(format!("Saving “{name}”…"))))
            .children(self.notes(cx))
            .child(div().flex_grow(1.).flex_shrink_0().child(self.list(cx)))
            .overflow_y_scrollbar();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(head)
            .child(div().flex_1().min_h_0().child(content))
    }
}

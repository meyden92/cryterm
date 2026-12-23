use std::{path::Path, time::SystemTime};

use cryterm_ssh::{PrivateKey, generate_private_key};
use cryterm_ui::{
    EmptyState, ListColumn, ListHeader, ListRow, SectionHeading, TruncatedText, tokens,
};
use cryterm_vault::{Contents, Host, HostId, KeyId, Login, SecretText, SshKey, VaultError};
use gpui_kit::{
    AnyElement, App, AsyncWindowContext, Context, Entity, IntoElement, KeyDownEvent,
    PathPromptOptions, Render, Role, SharedString, Subscription, Task, TestSupportExt, WeakEntity,
    Window,
    assets::IconName,
    component::{
        Disableable, Selectable, Sizable,
        button::{Button, ButtonGroup},
        scroll::ScrollableElement,
    },
    div,
    prelude::*,
};

use crate::{
    AreaContext, SecretClipboard, VaultEvent, VaultState,
    delete_key_dialog::{KeyUsers, ask_to_delete},
    deleted_notice::DeletedNotice,
    form_dialog::open_form,
    host_import::ImportClosed,
    host_key_import::HostKeyImport,
    host_keys_view::HostKeysView,
    hosts_area::FILTER_MIN_WIDTH,
    key_export::{ExportEvent, KeyExport},
    key_import::{KeyText, PasteForm},
    name_form::NameForm,
    passphrase_form::open_key,
    row_selection::RowSelection,
    vault_form::{NO_FILE_DIALOG, progress},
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum KeysView {
    MyKeys,
    HostKeys,
}

/// The Area that shows all SSH keys, and in another view the confirmed host keys.
pub struct KeysArea {
    context: AreaContext,
    view: KeysView,
    host_keys: Entity<HostKeysView>,
    /// Takes the place of the Area.
    host_key_import: Option<(Entity<HostKeyImport>, Subscription)>,
    rows: RowSelection<KeyId>,
    /// Goes through the chosen files, one after the other.
    importing: Option<Task<()>>,
    export: Entity<KeyExport>,
    /// What the user has to know about the last import or export, one line for
    /// each key.
    notes: Vec<String>,
    deleted_notice: Entity<DeletedNotice>,
    _subscriptions: [Subscription; 4],
}

impl KeysArea {
    pub fn new(context: AreaContext, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let export =
            cx.new(|cx| KeyExport::new(context.vault.clone(), context.sessions.clone(), cx));
        Self {
            _subscriptions: [
                cx.subscribe(&context.vault, |area, _, event, _| {
                    if let VaultEvent::Locked | VaultEvent::Replaced = event {
                        area.importing = None;
                        area.host_key_import = None;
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
            deleted_notice: cx.new(|cx| DeletedNotice::new(context.vault.clone(), cx)),
            view: KeysView::MyKeys,
            host_keys: cx.new(|cx| HostKeysView::new(context.clone(), window, cx)),
            host_key_import: None,
            context,
            rows: RowSelection::default(),
            importing: None,
            notes: Vec::new(),
        }
    }

    pub fn selected(&self) -> Option<KeyId> {
        self.rows.selected
    }

    pub(crate) fn export(&self) -> &Entity<KeyExport> {
        &self.export
    }

    /// `None` while the other view is shown.
    pub(crate) fn host_keys(&self) -> Option<&Entity<HostKeysView>> {
        (self.view == KeysView::HostKeys).then_some(&self.host_keys)
    }

    pub(crate) fn show_my_keys(&mut self, cx: &mut Context<Self>) {
        self.view = KeysView::MyKeys;
        self.host_key_import = None;
        cx.notify();
    }

    pub(crate) fn show_host_keys(
        &mut self,
        address: &str,
        port: u16,
        jump_host: Option<HostId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.view = KeysView::HostKeys;
        self.host_key_import = None;
        self.host_keys.update(cx, |host_keys, cx| {
            host_keys.show(address, port, jump_host, window, cx);
        });
        cx.notify();
    }

    pub(crate) fn is_importing_host_keys(&self) -> bool {
        self.view == KeysView::HostKeys && self.host_key_import.is_some()
    }

    fn import_host_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let import = cx.new(|cx| HostKeyImport::new(self.context.clone(), window, cx));
        let closed = cx.subscribe(&import, |area, _, _: &ImportClosed, cx| {
            area.host_key_import = None;
            cx.notify();
        });
        self.host_key_import = Some((import, closed));
        cx.notify();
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

    /// Takes the hint about the deleted key away.
    pub(crate) fn forget_deleted(&mut self, cx: &mut Context<Self>) {
        self.deleted_notice.update(cx, DeletedNotice::forget);
    }

    fn select(&mut self, id: KeyId, cx: &mut Context<Self>) {
        self.rows.selected = Some(id);
        cx.notify();
    }

    fn move_selection(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ids: Vec<_> = self.keys(cx).map(|key| key.id).collect();
        if self.rows.follow_key(event, &ids, window, cx) {
            cx.stop_propagation();
            cx.notify();
        }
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
                vault.update(cx, |vault, cx| change_key(vault, id, rename, cx).detach());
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
        let notice = self.deleted_notice.clone();
        let deleted_name = name.clone();
        let delete = move |cx: &mut App| {
            let delete = |key: &mut SshKey| key.deleted_at = Some(SystemTime::now());
            let deletion = vault.update(cx, |vault, cx| change_key(vault, id, delete, cx));
            notice.update(cx, |notice, cx| {
                let restore = move |contents: &mut Contents| contents.restore_key(id);
                notice.follow(deleted_name.clone(), deletion, restore, cx);
            });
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
                    let _ = area.update(cx, |area, cx| area.note(NO_FILE_DIALOG.to_owned(), cx));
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

    /// Fails when the window or the dialog for the passphrase is gone.
    async fn import_file(
        path: &Path,
        area: &WeakEntity<Self>,
        cx: &mut AsyncWindowContext,
    ) -> anyhow::Result<()> {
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
        let sessions = area.read_with(cx, |area, _| area.context.sessions.clone())?;
        if let Some(key) = open_key(&format!("“{name}”"), text, &sessions, cx).await? {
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
        let sessions = self.context.sessions.clone();
        self.importing = Some(cx.spawn_in(window, async move |area, cx| {
            let opened = open_key("the pasted key", pasted, &sessions, cx).await;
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
        let focus = self.rows.focus_handle(id, is_tab_stop, cx);
        // No two keys have the same.
        let row = SharedString::from(key.fingerprint.clone());
        ListRow::new(row, key.name.clone(), &focus, &LIST_COLUMNS)
            .selected(self.selected() == Some(id))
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

    fn my_keys(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let being_written = self.export.read(cx).being_written();
        div()
            .size_full()
            .p(tokens::SPACE_XL)
            .flex()
            .flex_col()
            .gap(tokens::SPACE_L)
            .children(being_written.map(|name| progress(format!("Saving “{name}”…"))))
            .children(self.notes(cx))
            .child(div().flex_grow(1.).flex_shrink_0().child(self.list(cx)))
            .overflow_y_scrollbar()
    }

    fn view_switch(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let button = |id, name, view| {
            Button::new(id)
                .label(name)
                .selected(self.view == view)
                .on_click(cx.listener(move |area, _, _, cx| {
                    area.view = view;
                    cx.notify();
                }))
        };
        let buttons = ButtonGroup::new("keys-view-buttons")
            .child(button("show-my-keys", "My keys", KeysView::MyKeys))
            .child(button("show-known-keys", "Host keys", KeysView::HostKeys));
        div()
            .id("keys-view")
            .test_support()
            .role(Role::Group)
            .aria_label("View")
            .child(buttons)
    }

    fn key_buttons(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let is_importing = self.importing.is_some();
        div()
            .flex()
            .flex_shrink_0()
            .ml_auto()
            .gap(tokens::SPACE_S)
            .child(
                Button::new("import-files")
                    .label("Import files")
                    .disabled(is_importing)
                    .on_click(cx.listener(|area, _, window, cx| area.import_files(window, cx))),
            )
            .child(
                Button::new("paste-key")
                    .label("Paste key")
                    .disabled(is_importing)
                    .on_click(cx.listener(|area, _, window, cx| area.ask_for_text(window, cx))),
            )
            .child(
                Button::new("new-key")
                    .icon(IconName::Plus)
                    .label("New key")
                    .on_click(cx.listener(|area, _, window, cx| {
                        area.ask_for_new_key(window, cx);
                    })),
            )
    }
}

/// Changes a key in the Vault. The window tells if that fails.
fn change_key(
    vault: &mut VaultState,
    id: KeyId,
    change: impl FnOnce(&mut SshKey) + Send + 'static,
    cx: &mut Context<VaultState>,
) -> Task<Result<(), VaultError>> {
    let change = move |contents: &mut Contents| {
        if let Some(key) = contents.keys.iter_mut().find(|key| key.id == id) {
            change(key);
        }
    };
    vault.change(change, cx)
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
        if let Some((import, _)) = &self.host_key_import {
            return import.clone().into_any_element();
        }
        let shows_my_keys = self.view == KeysView::MyKeys;
        let tools =
            match self.view {
                KeysView::MyKeys => self.key_buttons(cx).into_any_element(),
                KeysView::HostKeys => {
                    let filter = self
                        .host_keys
                        .update(cx, |host_keys, cx| host_keys.filter(cx));
                    div()
                        .flex_1()
                        .min_w(FILTER_MIN_WIDTH)
                        .flex()
                        .gap(tokens::SPACE_M)
                        .child(div().flex_1().child(filter))
                        .child(Button::new("import-host-keys").label("Import").on_click(
                            cx.listener(|area, _, window, cx| {
                                area.import_host_keys(window, cx);
                            }),
                        ))
                        .into_any_element()
                }
            };
        let head = div()
            .flex()
            .flex_wrap()
            .flex_shrink_0()
            .items_center()
            .gap(tokens::SPACE_M)
            .px(tokens::SPACE_XL)
            .py(tokens::SPACE_M)
            .border_b_1()
            .border_color(tokens::BORDER)
            .child(SectionHeading::new("keys-heading", "Keys"))
            .child(self.view_switch(cx))
            .child(tools);
        let content = match self.view {
            KeysView::MyKeys => self.my_keys(cx).into_any_element(),
            KeysView::HostKeys => div()
                .size_full()
                .p(tokens::SPACE_XL)
                .child(self.host_keys.clone())
                .into_any_element(),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(head)
            .when(shows_my_keys, |area| {
                area.child(self.deleted_notice.clone())
            })
            .child(div().flex_1().min_h_0().child(content))
            .into_any_element()
    }
}

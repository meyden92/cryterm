use std::{path::Path, time::SystemTime};

use cryterm_ssh::{PrivateKey, generate_private_key};
use cryterm_ui::{
    DetailList, EmptyState, ListColumn, ListHeader, ListRow, SectionHeading, TruncatedText, tokens,
};
use cryterm_vault::{
    Contents, EntryId, Host, HostId, Identity, IdentityId, KeyId, Login, SecretText, SshKey,
    VaultError,
};
use gpui_kit::{
    AnyElement, App, AsyncWindowContext, Context, Div, Entity, IntoElement, KeyDownEvent,
    PathPromptOptions, Render, Role, SharedString, Subscription, Task, TestSupportExt, WeakEntity,
    Window,
    assets::IconName,
    component::{
        Disableable, Selectable, Sizable,
        button::{Button, ButtonGroup, ButtonVariants},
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
    hosts::key_name,
    hosts_area::{FILTER_MIN_WIDTH, Marks},
    identity_details::host_names,
    identity_form::{IdentityForm, IdentityFormEvent},
    key_export::{ExportEvent, KeyExport},
    key_import::{KeyText, PasteForm},
    name_form::NameForm,
    passphrase_form::open_key,
    question::{Question, answer, ask},
    row_selection::RowSelection,
    vault_form::{NO_FILE_DIALOG, progress},
    vault_state::{explain, fingerprint},
};

/// What the user reads before the changes in the form are lost.
const UNSAVED_IDENTITY: &str = "What you have typed about the identity is not saved.";

const IDENTITY_COLUMNS: [ListColumn; 4] = [
    ListColumn {
        title: "Name",
        share: 5.,
    },
    ListColumn {
        title: "User",
        share: 4.,
    },
    ListColumn {
        title: "Key",
        share: 5.,
    },
    ListColumn {
        title: "Hosts",
        share: 2.,
    },
];

const KEY_COLUMNS: [ListColumn; 4] = [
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeysSelection {
    Key(KeyId),
    Identity(IdentityId),
}

/// The Area that shows all Identities and SSH keys, and in another view the
/// confirmed host keys.
pub struct KeysArea {
    context: AreaContext,
    view: KeysView,
    host_keys: Entity<HostKeysView>,
    /// Takes the place of the Area.
    host_key_import: Option<(Entity<HostKeyImport>, Subscription)>,
    rows: RowSelection<KeysSelection>,
    /// What the side panel shows instead of what is selected. It stays open behind
    /// the other view.
    form: Option<OpenForm>,
    /// Goes through the chosen files, one after the other.
    importing: Option<Task<()>>,
    export: Entity<KeyExport>,
    /// What the user has to know about the last import or export, one line for
    /// each key.
    notes: Vec<String>,
    deleted_notice: Entity<DeletedNotice>,
    _subscriptions: [Subscription; 4],
}

struct OpenForm {
    form: Entity<IdentityForm>,
    /// Where the user wants to go once the Identity is saved.
    next: Option<Next>,
    _events: Subscription,
}

/// What comes after the form that is open now.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Next {
    Select(KeysSelection),
    NewIdentity,
}

impl KeysArea {
    pub fn new(context: AreaContext, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let area = cx.weak_entity();
        let identities = &context.identities;
        identities.update(cx, |identities, _| identities.set_area(area));
        let export =
            cx.new(|cx| KeyExport::new(context.vault.clone(), context.sessions.clone(), cx));
        Self {
            _subscriptions: [
                cx.subscribe(&context.vault, |area, _, event, cx| {
                    if let VaultEvent::Locked | VaultEvent::Replaced = event {
                        area.importing = None;
                        area.host_key_import = None;
                        area.notes.clear();
                    }
                    // After restoring, the form is about an Identity as it was before.
                    if let VaultEvent::Locked | VaultEvent::Restored = event {
                        area.form = None;
                        cx.notify();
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
            form: None,
            importing: None,
            notes: Vec::new(),
        }
    }

    pub fn selected(&self) -> Option<KeysSelection> {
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
        let KeysSelection::Key(selected) = self.selected()? else {
            return None;
        };
        self.keys(cx).find(|key| key.id == selected)
    }

    /// The same for an Identity.
    pub(crate) fn selected_identity<'a>(&self, cx: &'a App) -> Option<&'a Identity> {
        let KeysSelection::Identity(selected) = self.selected()? else {
            return None;
        };
        self.context.identities.read(cx).get(selected, cx)
    }

    /// The form for an Identity while it is open.
    pub(crate) fn form(&self) -> Option<&Entity<IdentityForm>> {
        self.form.as_ref().map(|open| &open.form)
    }

    /// Tells the user what would be lost with the window or with the contents of the
    /// Vault.
    pub(crate) fn unsaved_input(&self, cx: &App) -> Option<&'static str> {
        let has_changes = self.form()?.read(cx).has_changes(cx);
        has_changes.then_some(UNSAVED_IDENTITY)
    }

    /// All keys but those in the Trash.
    fn keys<'a>(&self, cx: &'a App) -> impl Iterator<Item = &'a SshKey> + use<'a> {
        let contents = self.context.vault.read(cx).contents();
        let keys = contents.into_iter().flat_map(|contents| &contents.keys);
        keys.filter(|key| key.deleted_at.is_none())
    }

    /// Everything that can be selected, in the order in which it is shown.
    fn ids(&self, cx: &App) -> Vec<KeysSelection> {
        let identities = self.context.identities.read(cx).list(cx);
        let identities = identities.map(|identity| KeysSelection::Identity(identity.id));
        let keys = self.keys(cx).map(|key| KeysSelection::Key(key.id));
        identities.chain(keys).collect()
    }

    /// Takes the hint about what is deleted away.
    pub(crate) fn forget_deleted(&mut self, cx: &mut Context<Self>) {
        self.deleted_notice.update(cx, DeletedNotice::forget);
    }

    /// Shows the Identity in the side panel, unless there is a form with changes
    /// that the user wants to keep.
    pub(crate) fn show_identity(
        &mut self,
        id: IdentityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let selection = KeysSelection::Identity(id);
        self.show_my_keys(cx);
        if self.go_to(Next::Select(selection), window, cx) {
            self.focus_row(selection, window, cx);
        }
    }

    /// Opens the form for a new Identity, with the same exception.
    pub(crate) fn new_identity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_my_keys(cx);
        self.go_to(Next::NewIdentity, window, cx);
    }

    /// Opens the form for the selected Identity.
    pub(crate) fn edit_identity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(identity) = self.selected_identity(cx).cloned() {
            self.open_identity_form(Some(&identity), window, cx);
        }
    }

    /// Returns whether it is there already. Otherwise the form has to be saved
    /// first, or the user has to decide whether to discard the changes in it.
    fn go_to(&mut self, next: Next, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(open) = &mut self.form {
            let form = open.form.read(cx);
            if form.is_saving() {
                open.next = Some(next);
                return false;
            }
            if let Next::Select(KeysSelection::Identity(id)) = next
                && form.identity() == Some(id)
            {
                return true;
            }
            if form.has_changes(cx) {
                self.ask_to_discard(next, window, cx);
                return false;
            }
        }
        self.discard_form(next, window, cx);
        true
    }

    fn discard_form(&mut self, next: Next, window: &mut Window, cx: &mut Context<Self>) {
        self.form = None;
        match next {
            Next::Select(selection) => self.rows.selected = Some(selection),
            Next::NewIdentity => self.open_identity_form(None, window, cx),
        }
        cx.notify();
    }

    fn ask_to_discard(&self, next: Next, window: &mut Window, cx: &mut Context<Self>) {
        let area = cx.weak_entity();
        let discard = move |window: &mut Window, cx: &mut App| {
            // The Area lives as long as the window.
            let _ = area.update(cx, |area, cx| {
                area.discard_form(next, window, cx);
                if let Next::Select(selection) = next {
                    area.focus_row(selection, window, cx);
                }
            });
        };
        let question = Question {
            title: "Discard your changes?".into(),
            description: UNSAVED_IDENTITY.into(),
            is_production: false,
            details: None,
            yes: || answer("Discard"),
        };
        ask(question, discard, self.context.sessions.clone(), window, cx);
    }

    fn open_identity_form(
        &mut self,
        identity: Option<&Identity>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let form = cx.new(|cx| IdentityForm::new(self.context.clone(), identity, window, cx));
        let events = cx.subscribe_in(&form, window, Self::handle_form_event);
        form.update(cx, |form, cx| form.focus(window, cx));
        self.form = Some(OpenForm {
            form,
            next: None,
            _events: events,
        });
        cx.notify();
    }

    fn handle_form_event(
        &mut self,
        form: &Entity<IdentityForm>,
        event: &IdentityFormEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let had_focus = form.read(cx).has_focus(window, cx);
        let next = self.form.as_mut().and_then(|open| open.next.take());
        let next = match event {
            IdentityFormEvent::NotSaved => return,
            IdentityFormEvent::Saved(id) => {
                Some(next.unwrap_or(Next::Select(KeysSelection::Identity(*id))))
            }
            IdentityFormEvent::Cancelled => None,
        };
        self.form = None;
        match next {
            Some(Next::NewIdentity) => return self.open_identity_form(None, window, cx),
            Some(Next::Select(selection)) => self.rows.selected = Some(selection),
            None => {}
        }
        if let Some(selection) = self.visible_selection(cx)
            && had_focus
        {
            self.focus_row(selection, window, cx);
        }
        cx.notify();
    }

    /// What is selected, unless it is in the Trash or gone.
    fn visible_selection(&self, cx: &App) -> Option<KeysSelection> {
        let selected = self.selected()?;
        self.ids(cx).contains(&selected).then_some(selected)
    }

    fn focus_row(&mut self, row: KeysSelection, window: &mut Window, cx: &mut Context<Self>) {
        self.rows.focus_handle(row, true, cx).focus(window, cx);
    }

    fn move_selection(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(row) = self.rows.next_row(event, &self.ids(cx), window) {
            cx.stop_propagation();
            if self.go_to(Next::Select(row), window, cx) {
                self.focus_row(row, window, cx);
            }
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
        let shown = key.clone();
        let (id, name) = (shown.id, shown.name.clone());
        let title = format!("Rename “{name}”");
        let vault = self.context.vault.clone();
        let watched = vault.clone();
        let form = cx.new(|cx| {
            let on_name = move |name, _: &mut Window, cx: &mut App| {
                let shown = shown.clone();
                let rename = move |contents: &mut Contents| rename_key(shown, name, contents);
                vault.update(cx, |vault, cx| vault.change(rename, cx).detach());
            };
            let is_gone = move |cx: &App| {
                let mut keys = watched
                    .read(cx)
                    .contents()
                    .into_iter()
                    .flat_map(|c| &c.keys);
                !keys.any(|key| key.id == id && key.deleted_at.is_none())
            };
            NameForm::new(name, on_name, window, cx).watching(is_gone)
        });
        let sessions = self.context.sessions.clone();
        open_form(title, ("Rename", "Cancel"), form, sessions, window, cx);
    }

    /// Asks whether to delete what is selected, and names what uses it.
    pub(crate) fn ask_to_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.selected() {
            Some(KeysSelection::Key(_)) => self.ask_to_delete_key(window, cx),
            Some(KeysSelection::Identity(_)) => self.ask_to_delete_identity(window, cx),
            None => {}
        }
    }

    fn ask_to_delete_identity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(identity) = self.selected_identity(cx) else {
            return;
        };
        let (id, name) = (identity.id, identity.name.clone());
        let hosts = host_names(identity, &self.context, cx);
        let (description, details) = match hosts.is_empty() {
            true => ("The identity moves to the trash.", None),
            false => (
                "The identity moves to the trash. You cannot connect to these hosts until you \
                 restore it or give them another login:",
                Some(DetailList::new("identity-users").row("Hosts", hosts.join(", "))),
            ),
        };
        let question = Question {
            title: format!("Delete “{name}”?").into(),
            description: description.into(),
            is_production: false,
            details,
            yes: || {
                Button::new("confirm-delete-identity")
                    .danger()
                    .label("Delete")
            },
        };
        let identities = self.context.identities.clone();
        let notice = self.deleted_notice.clone();
        let delete = move |_: &mut Window, cx: &mut App| {
            let deletion = identities.update(cx, |identities, cx| identities.delete(id, cx));
            notice.update(cx, |notice, cx| {
                let restore = move |contents: &mut Contents| contents.restore_identity(id);
                notice.follow(name.clone(), deletion, restore, cx);
            });
        };
        ask(question, delete, self.context.sessions.clone(), window, cx);
    }

    fn ask_to_delete_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
            let _ = area.update(cx, |area, cx| {
                // The user may have begun with an Identity meanwhile.
                if area.form.is_none() {
                    area.rows.selected = Some(KeysSelection::Key(id));
                    cx.notify();
                }
            });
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

    /// Tab stops once in both lists, and the arrow keys lead to the other rows.
    fn tab_stop(&self, cx: &App) -> Option<KeysSelection> {
        self.visible_selection(cx)
            .or_else(|| self.ids(cx).first().copied())
    }

    /// A row without its cells.
    fn row(
        &mut self,
        selection: KeysSelection,
        id: SharedString,
        name: String,
        columns: &'static [ListColumn],
        cx: &mut Context<Self>,
    ) -> ListRow {
        let is_tab_stop = self.tab_stop(cx) == Some(selection);
        let focus = self.rows.focus_handle(selection, is_tab_stop, cx);
        let entry = match selection {
            KeysSelection::Key(id) => EntryId::Key(id),
            KeysSelection::Identity(id) => EntryId::Identity(id),
        };
        let marks = Marks {
            has_conflict: self.context.vault.read(cx).has_conflict(entry),
            ..Marks::default()
        };
        ListRow::new(id, marks.label(&name), &focus, columns)
            .selected(self.selected() == Some(selection))
            .child(marks.beside(name))
            .on_click(cx.listener(move |area, _, window, cx| {
                area.go_to(Next::Select(selection), window, cx);
            }))
    }

    fn identities(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let identities = self.context.identities.read(cx).list(cx).cloned();
        let identities: Vec<_> = identities.collect();
        if identities.is_empty() {
            let text = "An identity is a user with a key, a password or both that several hosts can \
                        share. If one of them changes, you change it only here.";
            return div()
                .id("no-identities")
                .test_support()
                .role(Role::Label)
                .aria_label(text)
                .text_color(tokens::TEXT_MUTED)
                .child(text)
                .into_any_element();
        }
        let rows = identities.into_iter().map(|identity| {
            let contents = self.context.vault.read(cx).contents();
            let key = contents.map(|contents| key_name(contents, identity.login.key));
            let hosts = self.context.identities.read(cx).hosts(identity.id, cx);
            let row = SharedString::from(format!("{:?}", identity.id));
            let selection = KeysSelection::Identity(identity.id);
            self.row(selection, row, identity.name, &IDENTITY_COLUMNS, cx)
                .child(TruncatedText::new("user", identity.login.user))
                .child(TruncatedText::new("key", key.unwrap_or_default()))
                .child(TruncatedText::new(
                    "identity-hosts",
                    hosts.len().to_string(),
                ))
        });
        let rows: Vec<_> = rows.collect();
        div()
            .id("identities")
            .role(Role::ListBox)
            .aria_label("All identities")
            .flex()
            .flex_col()
            .child(ListHeader::new(&IDENTITY_COLUMNS))
            .children(rows)
            .into_any_element()
    }

    fn list(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let contents = self.context.vault.read(cx).contents();
        let hosts = |id| contents.map_or(0, |contents| hosts_with_key(contents, id).count());
        let keys = self.keys(cx).map(|key| (key.clone(), hosts(key.id)));
        let keys: Vec<_> = keys.collect();
        if keys.is_empty() {
            return EmptyState::new(
                "no-keys",
                "No keys yet",
                "Import a key that you already use, or make a new one.",
            )
            .icon(IconName::KeyRound)
            .into_any_element();
        }
        let rows = keys.into_iter().map(|(key, hosts)| {
            // No two keys have the same.
            let row = SharedString::from(key.fingerprint.clone());
            self.row(KeysSelection::Key(key.id), row, key.name, &KEY_COLUMNS, cx)
                .child(TruncatedText::new("type", key.algorithm))
                .child(TruncatedText::new("fingerprint", key.fingerprint))
                .child(TruncatedText::new("hosts", hosts.to_string()))
        });
        let rows: Vec<_> = rows.collect();
        div()
            .id("keys")
            .role(Role::ListBox)
            .aria_label("All keys")
            .flex()
            .flex_col()
            .child(ListHeader::new(&KEY_COLUMNS))
            .children(rows)
            .into_any_element()
    }

    fn my_keys(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let is_importing = self.importing.is_some();
        let new_identity = Button::new("new-identity")
            .icon(IconName::Plus)
            .label("New identity")
            .on_click(cx.listener(|area, _, window, cx| area.new_identity(window, cx)));
        let import = Button::new("import-files")
            .label("Import files")
            .disabled(is_importing)
            .on_click(cx.listener(|area, _, window, cx| area.import_files(window, cx)));
        let paste = Button::new("paste-key")
            .label("Paste key")
            .disabled(is_importing)
            .on_click(cx.listener(|area, _, window, cx| area.ask_for_text(window, cx)));
        let new_key = Button::new("new-key")
            .icon(IconName::Plus)
            .label("New key")
            .on_click(cx.listener(|area, _, window, cx| area.ask_for_new_key(window, cx)));
        let being_written = self.export.read(cx).being_written();
        let being_written = being_written.map(|name| progress(format!("Saving “{name}”…")));
        let list = self.identities(cx);
        let identities = section("identities-heading", "Identities", [new_identity], list);
        let list = self.list(cx);
        let keys = section("keys-heading", "Keys", [import, paste, new_key], list);
        div()
            .on_key_down(cx.listener(Self::move_selection))
            .size_full()
            .p(tokens::SPACE_XL)
            .flex()
            .flex_col()
            .gap(tokens::SPACE_L)
            .children(being_written)
            .children(self.notes(cx))
            .child(identities)
            .child(keys.flex_grow(1.))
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

/// Gives the key that the user was `shown` another name. If it was deleted since,
/// it comes back.
fn rename_key(shown: SshKey, name: String, contents: &mut Contents) {
    let mut keys = contents.keys.iter_mut();
    match keys.find(|key| key.fingerprint == shown.fingerprint) {
        Some(key) if key.deleted_at.is_some() || key.id != shown.id => {
            key.deleted_at = None;
            key.name = name;
        }
        Some(_) => {
            let edited = SshKey {
                name,
                ..shown.clone()
            };
            contents.apply_edit(&shown, edited);
        }
        None => contents.keys.push(SshKey {
            id: KeyId::random(),
            name,
            ..shown
        }),
    }
}

/// The Hosts that log in with the key or may forward it, without those in the
/// Trash.
pub(crate) fn hosts_with_key(contents: &Contents, id: KeyId) -> impl Iterator<Item = &Host> {
    let uses_key = move |login: &Login| login.key == Some(id);
    contents.hosts.iter().filter(move |host| {
        host.deleted_at.is_none()
            && (contents.login(host).is_some_and(uses_key) || host.forwarded_keys.contains(&id))
    })
}

/// One kind of thing in the Area, with the buttons that add one.
fn section(
    id: &'static str,
    title: &'static str,
    buttons: impl IntoIterator<Item = Button>,
    list: AnyElement,
) -> Div {
    let head = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(tokens::SPACE_M)
        .child(SectionHeading::new(id, title))
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .gap(tokens::SPACE_S)
                .children(buttons),
        );
    div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .gap(tokens::SPACE_S)
        .child(head)
        .child(div().flex_grow(1.).child(list))
}

impl Render for KeysArea {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some((import, _)) = &self.host_key_import {
            return import.clone().into_any_element();
        }
        let shows_my_keys = self.view == KeysView::MyKeys;
        let filter = (self.view == KeysView::HostKeys).then(|| {
            let filter = self
                .host_keys
                .update(cx, |host_keys, cx| host_keys.filter(cx));
            let import = Button::new("import-host-keys")
                .label("Import")
                .on_click(cx.listener(|area, _, window, cx| area.import_host_keys(window, cx)));
            div()
                .flex_1()
                .min_w(FILTER_MIN_WIDTH)
                .flex()
                .gap(tokens::SPACE_M)
                .child(div().flex_1().child(filter))
                .child(import)
        });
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
            .child(self.view_switch(cx))
            .children(filter);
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

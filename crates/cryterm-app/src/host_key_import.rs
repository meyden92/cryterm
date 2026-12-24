//! Taking over the host keys of a whole `known_hosts` file.

use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    io, mem,
    ops::Range,
    path::PathBuf,
    sync::Arc,
};

use cryterm_ssh::{HostKey, KnownHostsEntry, KnownHostsFile, SkipReason, read_known_hosts};
use cryterm_ui::{EmptyState, TruncatedText, tokens};
use cryterm_vault::{Contents, HostId, KnownHost, Vault};
use gpui_kit::{
    AnyElement, Context, EventEmitter, FocusHandle, IntoElement, KeyDownEvent, Render, Role,
    Subscription, Task, TestSupportExt, UniformListScrollHandle, Window,
    assets::IconName,
    component::{
        Disableable,
        button::{Button, ButtonVariants},
        scroll::ScrollableElement,
    },
    div,
    prelude::*,
    uniform_list,
};

use crate::{
    AreaContext, SuggestedSshConfig,
    host_import::{ImportClosed, NOT_SAVED, PROBLEM_HEIGHT, import_head, one_file},
    hosts::address_with_port,
    known_hosts::{Comparison, KnownPlace, add_known_keys, compare_known_key},
    vault_form::{NO_FILE_DIALOG, named_problem, progress},
};

const CHANGED: &str =
    "The vault has changed meanwhile. Nothing has been imported. Look at the preview again.";

/// Shows what a `known_hosts` file offers and takes over what the Vault does not know
/// yet. Nothing is written once it is dropped.
pub(crate) struct HostKeyImport {
    context: AreaContext,
    path: Option<PathBuf>,
    step: Step,
    /// While the system shows its dialog for the file.
    choosing: Option<Task<()>>,
    /// Reading a file, or comparing it with the Vault.
    reading: Option<Task<()>>,
    /// Writing the Vault.
    saving: Option<Task<()>>,
    /// Gone together with the import, so that a job of the Vault can tell.
    exists: Arc<()>,
    /// Why the last thing that the user wanted has not happened.
    failure: Option<&'static str>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    _subscription: Subscription,
}

enum Step {
    /// There is no file yet, or it cannot be read.
    NoFile(Option<io::ErrorKind>),
    Reading,
    Preview(Preview),
    Done(Offer),
}

struct Preview {
    file: Arc<KnownHostsFile>,
    /// What the offer was made for.
    basis: Basis,
    offer: Offer,
}

/// What the Vault has to do with a `known_hosts` file.
#[derive(Clone, PartialEq, Eq)]
struct Basis {
    /// Those of all Hosts that are not in the Trash.
    places: Vec<KnownPlace>,
    known_hosts: Vec<KnownHost>,
}

/// What a file has for the Vault.
struct Offer {
    new: Vec<NewKeys>,
    known: usize,
    /// Contradictions first, and then by line.
    left_out: Vec<LeftOut>,
}

#[derive(Clone)]
struct NewKeys {
    place: KnownPlace,
    keys: Vec<HostKey>,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct LeftOut {
    contradicts: Reverse<bool>,
    line: usize,
    reason: String,
}

impl Basis {
    fn new(contents: &Contents) -> Self {
        let hosts = contents.hosts.iter();
        let hosts = hosts.filter(|host| host.deleted_at.is_none());
        Self {
            places: hosts.map(KnownPlace::of).collect(),
            known_hosts: contents.known_hosts.clone(),
        }
    }

    /// Not for the UI thread, because a hashed line has to be tried for every address.
    fn compare_with(&self, file: &KnownHostsFile) -> Offer {
        let key = |address: &str, port| (address.to_ascii_lowercase(), port);
        let mut ways: HashMap<_, (&str, HashSet<Option<HostId>>)> = HashMap::new();
        for place in &self.places {
            let (_, ways) = ways
                .entry(key(&place.address, place.port))
                .or_insert((&place.address, HashSet::new()));
            ways.insert(place.jump_host);
        }
        let mut offer = Offer {
            new: Vec::new(),
            known: 0,
            left_out: Vec::new(),
        };
        let mut new = HashMap::new();
        let mut lines = HashSet::new();
        for ((_, port), (address, ways)) in &ways {
            for entry in file.entries_for(address, *port) {
                lines.insert(entry.line);
                let mut ways = ways.iter();
                match (ways.next(), ways.next()) {
                    (Some(jump_host), None) => {
                        self.compare(entry, *jump_host, &mut offer, &mut new);
                    }
                    _ => {
                        let address = address_with_port(&entry.address, entry.port);
                        let reason = format!("{address}: its hosts are reached in different ways");
                        offer.leave_out(entry.line, false, reason);
                    }
                }
            }
        }
        for entry in file.entries() {
            if !ways.contains_key(&key(&entry.address, entry.port)) {
                self.compare(entry.clone(), None, &mut offer, &mut new);
            }
        }
        for skipped in file.skipped() {
            let reason = match skipped.reason {
                SkipReason::Hashed | SkipReason::Pattern if lines.contains(&skipped.line) => {
                    continue;
                }
                SkipReason::Hashed => "hashed, and for no host in the vault",
                SkipReason::Pattern => "a pattern, and for no host in the vault",
                SkipReason::Revoked => "revoked",
                SkipReason::CertAuthority => "a certificate authority",
                SkipReason::Unreadable => "cannot be read",
            };
            offer.leave_out(skipped.line, false, reason.to_owned());
        }
        // The addresses came in no order.
        offer.left_out.sort();
        offer
    }

    /// `new` has the position of each place in [`Offer::new`].
    fn compare(
        &self,
        entry: KnownHostsEntry,
        jump_host: Option<HostId>,
        offer: &mut Offer,
        new: &mut HashMap<(String, u16, Option<HostId>), usize>,
    ) {
        let KnownHostsEntry {
            line,
            address,
            port,
            key,
            is_revoked,
        } = entry;
        let lower = address.to_ascii_lowercase();
        let place = KnownPlace {
            address,
            port,
            jump_host,
        };
        let shown = address_with_port(&place.address, port);
        if is_revoked {
            return offer.leave_out(line, false, format!("{shown}: its key is revoked"));
        }
        match compare_known_key(&self.known_hosts, &place, &key) {
            Comparison::Known => offer.known += 1,
            Comparison::New => {
                let index = *new.entry((lower, port, jump_host)).or_insert_with(|| {
                    offer.new.push(NewKeys {
                        place,
                        keys: Vec::new(),
                    });
                    offer.new.len() - 1
                });
                let keys = &mut offer.new[index].keys;
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
            Comparison::Differs => {
                let kind = key.key_type();
                let reason = format!("{shown}: its {kind} key differs from the one you trust");
                offer.leave_out(line, true, reason);
            }
            Comparison::Unreadable => {
                let reason = format!("{shown}: a key you trust cannot be read");
                offer.leave_out(line, true, reason);
            }
        }
    }
}

impl Offer {
    fn leave_out(&mut self, line: usize, contradicts: bool, reason: String) {
        self.left_out.push(LeftOut {
            contradicts: Reverse(contradicts),
            line,
            reason,
        });
    }

    /// `new` tells about the new ones.
    fn counts(&self, new: String) -> String {
        let (known, left_out) = (self.known, self.left_out.len());
        format!("{new}, known already: {known}, left out: {left_out}")
    }

    fn new_keys(&self) -> usize {
        self.new.iter().map(|new| new.keys.len()).sum()
    }
}

impl HostKeyImport {
    pub fn new(context: AreaContext, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut import = Self {
            _subscription: cx.observe_in(&context.vault, window, |import, _, window, cx| {
                import.compare_again(window, cx);
            }),
            context,
            path: None,
            step: Step::NoFile(None),
            choosing: None,
            reading: None,
            saving: None,
            exists: Arc::default(),
            failure: None,
            focus,
            scroll: UniformListScrollHandle::new(),
        };
        let suggested = cx.try_global::<SuggestedSshConfig>();
        if let Some(path) = suggested.map(|config| config.0.with_file_name("known_hosts")) {
            import.read(path, window, cx);
        }
        import
    }

    fn basis(&self, cx: &Context<Self>) -> Option<Basis> {
        let contents = self.context.vault.read(cx).contents();
        contents.map(Basis::new)
    }

    fn read(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let file = cx.background_spawn({
            let path = path.clone();
            async move { read_known_hosts(&path) }
        });
        self.path = Some(path);
        self.failure = None;
        self.step = Step::Reading;
        self.reading = Some(cx.spawn_in(window, async move |import, cx| {
            let file = file.await;
            // Fails when the window is gone.
            let _ = import.update_in(cx, |import, window, cx| match file {
                Ok(file) => import.compare(Arc::new(file), window, cx),
                Err(error) => {
                    import.step = Step::NoFile(Some(error.kind()));
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    /// Shows the preview once it is there.
    fn compare(&mut self, file: Arc<KnownHostsFile>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(basis) = self.basis(cx) else {
            return;
        };
        let compared = cx.background_spawn(async move {
            let offer = basis.compare_with(&file);
            Preview { file, basis, offer }
        });
        self.reading = Some(cx.spawn_in(window, async move |import, cx| {
            let preview = compared.await;
            // Fails when the window is gone.
            let _ = import.update_in(cx, |import, window, cx| {
                import.step = Step::Preview(preview);
                // The Vault may have changed meanwhile.
                import.compare_again(window, cx);
                cx.notify();
            });
        }));
    }

    fn compare_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Step::Preview(preview) = &self.step
            && self.saving.is_none()
            && self.basis(cx).is_some_and(|basis| basis != preview.basis)
        {
            self.compare(preview.file.clone(), window, cx);
        }
    }

    fn choose_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(one_file());
        self.choosing = Some(cx.spawn_in(window, async move |import, cx| {
            let paths = chosen.await;
            // Fails when the window is gone.
            let _ = import.update_in(cx, |import, window, cx| {
                import.choosing = None;
                cx.notify();
                match paths {
                    Ok(Ok(paths)) => {
                        if let Some(path) = paths.unwrap_or_default().pop() {
                            import.read(path, window, cx);
                        }
                    }
                    Ok(Err(_)) | Err(_) => import.failure = Some(NO_FILE_DIALOG),
                }
            });
        }));
        cx.notify();
    }

    /// Takes over everything new at once.
    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Step::Preview(preview) = &self.step else {
            return;
        };
        let new = preview.offer.new.clone();
        let basis = preview.basis.clone();
        let exists = Arc::downgrade(&self.exists);
        let write = move |vault: &mut Vault| {
            // Other jobs may come before this one, and what the user has seen would
            // not count any more.
            if exists.strong_count() == 0 || Basis::new(vault.contents()) != basis {
                return Ok(false);
            }
            vault.change(move |contents| {
                for NewKeys { place, keys } in &new {
                    add_known_keys(contents, place, keys);
                }
                true
            })
        };
        let vault = &self.context.vault;
        let saved = vault.update(cx, |vault, cx| vault.edit(write, cx));
        self.failure = None;
        // It would take the place of the summary.
        self.reading = None;
        self.saving = Some(cx.spawn_in(window, async move |import, cx| {
            let saved = saved.await;
            // Fails when the window is gone.
            let _ = import.update_in(cx, |import, window, cx| {
                import.saving = None;
                import.failure = match saved {
                    Ok(true) => {
                        import.finish();
                        None
                    }
                    Ok(false) => Some(CHANGED),
                    Err(_) => Some(NOT_SAVED),
                };
                import.compare_again(window, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn finish(&mut self) {
        self.step = match mem::replace(&mut self.step, Step::Reading) {
            Step::Preview(preview) => Step::Done(preview.offer),
            step => step,
        };
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.saving.is_none() {
            cx.emit(ImportClosed);
        }
    }

    fn head(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let is_saving = self.saving.is_some();
        let choose = Button::new("choose-known-hosts")
            .label(match self.path {
                Some(_) => "Choose another file",
                None => "Choose a file",
            })
            .disabled(is_saving || self.choosing.is_some())
            .on_click(cx.listener(|import, _, window, cx| import.choose_file(window, cx)));
        let cancel = Button::new("cancel-import")
            .label("Cancel")
            .disabled(is_saving)
            .on_click(cx.listener(|import, _, _, cx| import.close(cx)));
        import_head("Import host keys", self.path.as_deref())
            .when(!matches!(self.step, Step::Done(_)), |head| {
                head.child(choose).child(cancel)
            })
    }

    /// The counts with a button, and below them what is left out.
    fn offer(&self, counts: String, button: Button, cx: &mut Context<Self>) -> AnyElement {
        let left_out = match &self.step {
            Step::Preview(Preview { offer, .. }) | Step::Done(offer) => offer.left_out.len(),
            Step::NoFile(_) | Step::Reading => 0,
        };
        let lines = uniform_list(
            "lines",
            left_out,
            cx.processor(|import, range: Range<usize>, _, _| {
                let (Step::Preview(Preview { offer, .. }) | Step::Done(offer)) = &import.step
                else {
                    return Vec::new();
                };
                let lines = range.map(|index| {
                    let LeftOut { line, reason, .. } = &offer.left_out[index];
                    let text = format!("Line {line}: {reason}");
                    let color = match offer.left_out[index].contradicts {
                        Reverse(true) => tokens::DANGER,
                        Reverse(false) => tokens::TEXT_MUTED,
                    };
                    div()
                        .w_full()
                        .h(PROBLEM_HEIGHT)
                        .text_color(color)
                        .child(TruncatedText::new(index, text))
                });
                lines.collect()
            }),
        )
        .size_full()
        .track_scroll(&self.scroll);
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_L)
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(tokens::SPACE_M)
                    .child(button)
                    .child(
                        div()
                            .id("host-key-counts")
                            .test_support()
                            .role(Role::Status)
                            .aria_label(counts.clone())
                            .child(counts),
                    )
                    .children(self.saving.as_ref().map(|_| progress("Importing…"))),
            )
            .child(
                div()
                    .id("left-out")
                    .test_support()
                    .role(Role::List)
                    .aria_label("Not imported")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(lines)
                    .vertical_scrollbar(&self.scroll),
            )
            .into_any_element()
    }

    fn content(&self, cx: &mut Context<Self>) -> AnyElement {
        match &self.step {
            Step::NoFile(error) => {
                let hint = match error {
                    None => "Choose a known_hosts file to see its host keys.",
                    Some(io::ErrorKind::NotFound) => "The file does not exist. Choose another one.",
                    Some(_) => "The file cannot be read. Choose another one.",
                };
                EmptyState::new("no-known-hosts", "No host keys to import", hint)
                    .icon(IconName::KeyRound)
                    .into_any_element()
            }
            Step::Reading => progress("Reading the host keys…").into_any_element(),
            Step::Preview(Preview { offer, .. }) => {
                let count = offer.new_keys();
                let counts = offer.counts(format!("New: {count}"));
                let start = Button::new("start-import")
                    .primary()
                    .label(match count {
                        1 => "Import 1 host key".to_owned(),
                        count => format!("Import {count} host keys"),
                    })
                    .disabled(count == 0 || self.saving.is_some() || self.choosing.is_some())
                    .on_click(cx.listener(|import, _, window, cx| import.start(window, cx)));
                self.offer(counts, start, cx)
            }
            Step::Done(offer) => {
                let counts = offer.counts(format!("Imported: {}", offer.new_keys()));
                let finish = Button::new("finish-import")
                    .primary()
                    .label("Show host keys")
                    .on_click(cx.listener(|import, _, _, cx| import.close(cx)));
                self.offer(counts, finish, cx)
            }
        }
    }
}

impl EventEmitter<ImportClosed> for HostKeyImport {}

impl Render for HostKeyImport {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let failure = self.failure;
        div()
            .id("host-key-import")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|import, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                    import.close(cx);
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .child(self.head(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .p(tokens::SPACE_XL)
                    .flex()
                    .flex_col()
                    .gap(tokens::SPACE_L)
                    .children(failure.map(|failure| named_problem("import-failure", failure)))
                    .child(div().flex_1().min_h_0().child(self.content(cx))),
            )
    }
}

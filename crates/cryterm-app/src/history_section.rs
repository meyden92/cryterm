//! What an entry was before, and the way back to it.

use std::time::SystemTime;

use cryterm_ui::{SectionHeading, TruncatedText, tokens};
use cryterm_vault::{
    Backspace, Change, ChangeId, Contents, CursorShape, CursorStyle, DeviceId, Endpoint, EntryId,
    EntryValue, ForwardRule, HostId, HostLogin, HostValue, IdentityValue, KeyId, KeyValue, Layout,
    Login, MissingReference, PortForwardValue, SavedTerminal, SnippetValue, TerminalFont, Theme,
    WorkspaceValue, WorkspaceView,
};
use gpui_kit::{
    App, Context, Div, Entity, FocusHandle, IntoElement, Render, Role, SharedString, Subscription,
    TestSupportExt, Window,
    component::{Disableable, Sizable, button::Button},
    div,
    prelude::*,
};

use crate::{
    VaultState, backup_texts::in_utc, first_click::first_click, hosts::name_in_use,
    last_used::last_used,
};

/// How many changes are shown until the user asks for all.
const SHOWN_AT_FIRST: usize = 3;

/// Stands where a key was named that was deleted for good.
const DELETED_KEY: &str = "deleted key";
const DELETED_HOST: &str = "Deleted host";

/// Stands where a Host has no value of its own.
const SAME_AS_IN_SETTINGS: &str = "Same as in settings";

/// The value of one detail of an entry, in words for the user.
pub(crate) struct ValueText {
    pub detail: &'static str,
    pub value: String,
}

/// Puts a value into words. Of a password it only tells that there is one.
pub(crate) fn describe(value: &EntryValue, contents: &Contents) -> ValueText {
    let or = |text: &str, none: &str| match text {
        "" => none.to_owned(),
        text => text.to_owned(),
    };
    let (detail, value) = match value {
        EntryValue::Host(_, value) => match value {
            HostValue::Name(name) => ("Name", name.clone()),
            HostValue::Address(address) => ("Address", address.clone()),
            HostValue::Port(port) => ("Port", port.to_string()),
            HostValue::Login(HostLogin::Own(login)) => ("Login", login_text(login, contents)),
            HostValue::Login(HostLogin::Identity(id)) => {
                let identity = contents.identities.iter().find(|known| known.id == *id);
                let text = identity.map(|known| {
                    format!("Identity {}", name_in_use(&known.name, known.deleted_at))
                });
                ("Login", text.unwrap_or("Deleted identity".to_owned()))
            }
            HostValue::ForwardedKeys(keys) => {
                let names = keys.iter().map(|key| name_of_key(*key, contents));
                let names = names.map(|name| name.unwrap_or(DELETED_KEY.to_owned()));
                let names = names.collect::<Vec<_>>().join(", ");
                ("Forwarded keys", or(&names, "None"))
            }
            HostValue::Group(group) => ("Group", or(group.as_deref().unwrap_or(""), "None")),
            HostValue::Tags(tags) => ("Tags", or(&tags.join(", "), "None")),
            HostValue::Notes(notes) => ("Notes", or(notes, "None")),
            HostValue::JumpHost(None) => ("Jump host", "None".to_owned()),
            HostValue::JumpHost(Some(id)) => {
                let name = name_of_host(*id, contents);
                ("Jump host", name.unwrap_or(DELETED_HOST.to_owned()))
            }
            HostValue::IsProduction(is_production) => {
                ("Production host", yes_or_no(*is_production))
            }
            HostValue::Theme(theme) => ("Theme", own(theme.map(theme_name))),
            HostValue::Font(font) => ("Font", own(font.as_ref().map(font_name))),
            HostValue::FontSize(size) => {
                let size = size.map(|size| format!("{} px", size.get()));
                ("Font size", own(size.as_deref()))
            }
            HostValue::Cursor(cursor) => ("Cursor", own(cursor.map(cursor_text).as_deref())),
            HostValue::Backspace(backspace) => ("Backspace", own(backspace.map(backspace_text))),
            HostValue::DeletedAt(at) => ("Trash", trash_text(at.is_some())),
        },
        EntryValue::Identity(_, value) => match value {
            IdentityValue::Name(name) => ("Name", name.clone()),
            IdentityValue::Login(login) => ("Login", login_text(login, contents)),
            IdentityValue::DeletedAt(at) => ("Trash", trash_text(at.is_some())),
        },
        EntryValue::Key(_, value) => match value {
            KeyValue::Name(name) => ("Name", name.clone()),
            KeyValue::DeletedAt(at) => ("Trash", trash_text(at.is_some())),
        },
        EntryValue::Workspace(_, value) => match value {
            WorkspaceValue::Name(name) => ("Name", name.clone()),
            WorkspaceValue::Layout(layout) => ("Terminals", terminals_text(layout, contents)),
            WorkspaceValue::View(WorkspaceView::Split) => ("View", "All terminals".to_owned()),
            WorkspaceValue::View(WorkspaceView::Focus) => ("View", "Focus Mode".to_owned()),
            WorkspaceValue::DeletedAt(at) => ("Trash", trash_text(at.is_some())),
        },
        EntryValue::PortForward(_, value) => match value {
            PortForwardValue::Name(name) => ("Name", or(name, "None")),
            PortForwardValue::Host(id) => {
                let name = name_of_host(*id, contents);
                ("Host", name.unwrap_or(DELETED_HOST.to_owned()))
            }
            PortForwardValue::Rule(rule) => ("Rule", rule_text(rule)),
            PortForwardValue::Reconnects(reconnects) => {
                ("Reconnect automatically", yes_or_no(*reconnects))
            }
            PortForwardValue::DeletedAt(at) => ("Trash", trash_text(at.is_some())),
        },
        EntryValue::Snippet(_, value) => match value {
            SnippetValue::Name(name) => ("Name", name.clone()),
            SnippetValue::Command(command) => ("Command", command.clone()),
            SnippetValue::Group(group) => ("Group", or(group.as_deref().unwrap_or(""), "None")),
            SnippetValue::Defaults(defaults) => {
                let defaults = defaults
                    .iter()
                    .map(|(name, value)| format!("{name} = {value}"));
                let defaults = defaults.collect::<Vec<_>>().join(", ");
                ("Default values", or(&defaults, "None"))
            }
            SnippetValue::DeletedAt(at) => ("Trash", trash_text(at.is_some())),
        },
    };
    ValueText { detail, value }
}

/// What a Host has of its own.
fn own(value: Option<&str>) -> String {
    value.unwrap_or(SAME_AS_IN_SETTINGS).to_owned()
}

fn yes_or_no(is_so: bool) -> String {
    let text = match is_so {
        true => "Yes",
        false => "No",
    };
    text.to_owned()
}

fn theme_name(theme: Theme) -> &'static str {
    match theme {
        Theme::CryTerm => "CryTerm",
        Theme::Dracula => "Dracula",
        Theme::Nord => "Nord",
        Theme::TokyoNight => "Tokyo Night",
        Theme::OneDark => "One Dark",
        Theme::GruvboxDark => "Gruvbox Dark",
        Theme::GruvboxLight => "Gruvbox Light",
        Theme::SolarizedDark => "Solarized Dark",
        Theme::SolarizedLight => "Solarized Light",
        Theme::CatppuccinMocha => "Catppuccin Mocha",
        Theme::CatppuccinLatte => "Catppuccin Latte",
    }
}

fn font_name(font: &TerminalFont) -> &str {
    match font {
        TerminalFont::JetBrainsMono => "JetBrains Mono",
        TerminalFont::Installed(name) => name,
    }
}

fn cursor_text(cursor: CursorStyle) -> String {
    let shape = match cursor.shape {
        CursorShape::Block => "Block",
        CursorShape::Bar => "Bar",
        CursorShape::Underline => "Underline",
    };
    match cursor.blinks {
        true => format!("{shape}, blinking"),
        false => shape.to_owned(),
    }
}

fn backspace_text(backspace: Backspace) -> &'static str {
    match backspace {
        Backspace::Delete => "Delete (^?)",
        Backspace::ControlH => "Control-H (^H)",
    }
}

/// What the terminals connect to, from left to right and from top to bottom.
fn terminals_text(layout: &Layout<SavedTerminal>, contents: &Contents) -> String {
    let names = layout.terminals().map(|terminal| match terminal {
        SavedTerminal::Host(id) => name_of_host(*id, contents).unwrap_or("deleted host".to_owned()),
        SavedTerminal::LocalShell => "local shell".to_owned(),
    });
    names.collect::<Vec<_>>().join(", ")
}

/// Such as `Local: 127.0.0.1:5432 → db.internal:5432`.
pub(crate) fn rule_text(rule: &ForwardRule) -> String {
    match rule {
        ForwardRule::Local { bind, destination } => {
            format!(
                "Local: {} → {}",
                endpoint_text(bind),
                endpoint_text(destination)
            )
        }
        ForwardRule::Remote { bind, destination } => {
            format!(
                "Remote: {} → {}",
                endpoint_text(bind),
                endpoint_text(destination)
            )
        }
        ForwardRule::Dynamic { bind } => format!("Dynamic: {}", endpoint_text(bind)),
    }
}

pub(crate) fn endpoint_text(Endpoint { address, port }: &Endpoint) -> String {
    match address.contains(':') {
        true => format!("[{address}]:{port}"),
        false => format!("{address}:{port}"),
    }
}

fn trash_text(is_in_trash: bool) -> String {
    let text = match is_in_trash {
        true => "In the trash",
        false => "Not in the trash",
    };
    text.to_owned()
}

fn login_text(login: &Login, contents: &Contents) -> String {
    let key = match login.key {
        Some(key) => match name_of_key(key, contents) {
            Some(name) => format!("key {name}"),
            None => DELETED_KEY.to_owned(),
        },
        None => "no key".to_owned(),
    };
    let password = match login.password {
        Some(_) => ", with a password",
        None => "",
    };
    let user = match login.user.as_str() {
        "" => "No user",
        user => user,
    };
    format!("{user}, {key}{password}")
}

fn name_of_key(id: KeyId, contents: &Contents) -> Option<String> {
    let key = contents.keys.iter().find(|key| key.id == id)?;
    Some(name_in_use(&key.name, key.deleted_at))
}

fn name_of_host(id: HostId, contents: &Contents) -> Option<String> {
    let host = contents.hosts.iter().find(|host| host.id == id)?;
    Some(name_in_use(&host.name, host.deleted_at))
}

/// Whether two logins differ in nothing but the password.
pub(crate) fn is_other_password(one: &EntryValue, other: &EntryValue) -> bool {
    match (login_of(one), login_of(other)) {
        (Some(one), Some(other)) => one.user == other.user && one.key == other.key,
        _ => false,
    }
}

pub(crate) fn login_of(value: &EntryValue) -> Option<&Login> {
    match value {
        EntryValue::Host(_, HostValue::Login(HostLogin::Own(login)))
        | EntryValue::Identity(_, IdentityValue::Login(login)) => Some(login),
        _ => None,
    }
}

pub(crate) fn why_not(missing: MissingReference) -> &'static str {
    match missing {
        MissingReference::Key => "Its key was deleted for good.",
        MissingReference::Identity => "Its identity was deleted for good.",
        MissingReference::Host => "One of its hosts was deleted for good.",
    }
}

pub(crate) fn device_name(id: DeviceId, contents: &Contents) -> Option<String> {
    let device = contents.devices.iter().find(|device| device.id == id)?;
    Some(device.name.clone())
}

/// The button with a tooltip that tells why it is disabled, if it is.
pub(crate) fn with_obstacle(button: Button, obstacle: Option<&'static str>) -> impl IntoElement {
    div()
        .id("obstacle-of-button")
        .when_some(obstacle, |around, obstacle| {
            around.tooltip(TruncatedText::tooltip("obstacle", obstacle.into()))
        })
        .child(button)
}

/// When something was changed and where. Buttons fit behind it.
pub(crate) fn time_and_device(at: SystemTime, device: Option<String>) -> Div {
    let time = div()
        .id("time")
        .test_support()
        .flex_shrink_0()
        .tooltip(TruncatedText::tooltip("exact-time", in_utc(at).into()))
        .child(last_used(Some(at)));
    let device = div()
        .flex_1()
        .min_w_0()
        .children(device.map(|name| TruncatedText::new("device", name)));
    div()
        .flex()
        .items_center()
        .gap(tokens::SPACE_S)
        .text_color(tokens::TEXT_MUTED)
        .child(time)
        .child(device)
}

/// The History of the entry as a part of a view. It starts anew when the view
/// shows another entry.
pub(crate) fn history(
    entry: EntryId,
    vault: &Entity<VaultState>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<HistorySection> {
    let id = SharedString::from(format!("history of {entry:?}"));
    let vault = vault.clone();
    window.use_keyed_state(id, cx, |_, cx| HistorySection::new(entry, vault, cx))
}

/// The past changes of one entry, the newest first. Shows nothing if the entry was
/// never changed.
pub(crate) struct HistorySection {
    entry: EntryId,
    vault: Entity<VaultState>,
    shows_all: bool,
    /// Gets the keyboard of a button that is gone or has moved.
    focus: FocusHandle,
    _vault_changes: Subscription,
}

impl HistorySection {
    pub fn new(entry: EntryId, vault: Entity<VaultState>, cx: &mut Context<Self>) -> Self {
        Self {
            entry,
            _vault_changes: cx.observe(&vault, |_, _, cx| cx.notify()),
            vault,
            shows_all: false,
            focus: cx.focus_handle(),
        }
    }

    /// The window tells if this fails.
    fn bring_back(&self, change: ChangeId, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        let bring_back = move |contents: &mut Contents| {
            // Its button is disabled if it cannot be brought back. If that has
            // changed only now, the entry stays as it is.
            let _ = contents.bring_back(change);
        };
        self.vault
            .update(cx, |vault, cx| vault.change(bring_back, cx).detach());
    }

    fn show_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.shows_all = true;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn row(change: &Change, contents: &Contents, cx: &Context<Self>) -> impl IntoElement + use<> {
        let id = change.id;
        let deletion = change.before.deleted_at();
        let after = login_of(&change.before).and_then(|_| contents.value_after(change));
        let is_password = after.is_some_and(|after| is_other_password(&change.before, &after));
        let text = match deletion {
            Some(None) => "Moved to the trash".to_owned(),
            Some(Some(_)) => "Restored from the trash".to_owned(),
            None if is_password => "Password changed".to_owned(),
            None => {
                let ValueText { detail, value } = describe(&change.before, contents);
                // One line, also of notes.
                format!("{detail}: {}", value.replace('\n', " "))
            }
        };
        let ago = last_used(Some(change.at));
        let device = change.device.and_then(|id| device_name(id, contents));
        let obstacle = contents.check_references(&change.before).err().map(why_not);
        let label: Vec<_> = [text.as_str(), &ago]
            .into_iter()
            .chain(device.as_deref())
            .chain(obstacle)
            .collect();
        let section = cx.weak_entity();
        // Moving to the Trash and restoring have ways of their own, which ask what
        // has to be asked and can be undone.
        let bring_back = deletion.is_none().then(|| {
            let button = Button::new("bring-back")
                .small()
                .label("Bring back")
                .accessibility_label(match login_of(&change.before) {
                    Some(login) if is_password && login.password.is_none() => {
                        "Bring back Password: None".to_owned()
                    }
                    Some(_) if is_password => "Bring back the former password".to_owned(),
                    _ => format!("Bring back {text}"),
                })
                .disabled(obstacle.is_some())
                .on_click(first_click(move |window, cx| {
                    // The section is gone with its buttons.
                    let _ = section.update(cx, |section, cx| section.bring_back(id, window, cx));
                }));
            with_obstacle(button, obstacle)
        });
        div()
            .id(SharedString::from(format!("{id:?}")))
            .test_support()
            .role(Role::ListItem)
            .aria_label(label.join(", "))
            .flex()
            .flex_shrink_0()
            .flex_col()
            .gap(tokens::SPACE_XS)
            .child(TruncatedText::new("value", text))
            .child(time_and_device(change.at, device).children(bring_back))
    }
}

impl Render for HistorySection {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let contents = self.vault.read(cx).contents();
        let changes: Vec<_> = contents
            .into_iter()
            .flat_map(|contents| contents.history_of(self.entry).map(move |c| (c, contents)))
            .collect();
        if changes.is_empty() {
            return div().into_any_element();
        }
        let shown = match self.shows_all {
            true => changes.len(),
            false => SHOWN_AT_FIRST,
        };
        let has_more = changes.len() > shown;
        let shown = changes.into_iter().take(shown);
        let rows: Vec<_> = shown
            .map(|(change, contents)| Self::row(change, contents, cx))
            .collect();
        let show_all = has_more.then(|| {
            Button::new("show-all-changes")
                .small()
                .label("Show all")
                .on_click(cx.listener(|section, _, window, cx| section.show_all(window, cx)))
        });
        let list = div()
            .id("changes")
            .test_support()
            .role(Role::List)
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .children(rows)
            .children(show_all);
        div()
            .id("history")
            .test_support()
            .role(Role::Group)
            .aria_label("History")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .gap(tokens::SPACE_XS)
            .child(SectionHeading::new("history-heading", "History").nested())
            .child(list)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use cryterm_vault::{
        KdfCost, LayoutPart, Password, PortForwardId, SnippetId, SplitAxis, Vault, WorkspaceId,
    };

    use super::*;

    fn assert_text(value: &EntryValue, contents: &Contents, detail: &str, expected: &str) {
        let text = describe(value, contents);
        assert_eq!((text.detail, text.value.as_str()), (detail, expected));
    }

    /// No Host is in the Vault.
    #[test]
    fn puts_the_entries_without_a_side_panel_into_words() {
        let dir = tempfile::tempdir().unwrap();
        let password = Password::new("invented password").unwrap();
        let (vault, _) = Vault::create(dir.path(), &password, KdfCost::MINIMUM).unwrap();
        let contents = vault.contents();

        let part = |terminal| LayoutPart {
            share: 500,
            layout: Layout::Terminal(terminal),
        };
        let layout = Layout::Split {
            axis: SplitAxis::Horizontal,
            parts: vec![
                part(SavedTerminal::LocalShell),
                part(SavedTerminal::Host(HostId::random())),
            ],
        };
        let workspace = |value| EntryValue::Workspace(WorkspaceId::random(), value);
        for (value, detail, text) in [
            (
                WorkspaceValue::Layout(layout),
                "Terminals",
                "local shell, deleted host",
            ),
            (
                WorkspaceValue::View(WorkspaceView::Focus),
                "View",
                "Focus Mode",
            ),
            (
                WorkspaceValue::DeletedAt(Some(SystemTime::now())),
                "Trash",
                "In the trash",
            ),
        ] {
            assert_text(&workspace(value), contents, detail, text);
        }

        let endpoint = |address: &str, port| Endpoint {
            address: address.to_owned(),
            port,
        };
        let port_forward = |value| EntryValue::PortForward(PortForwardId::random(), value);
        let local = ForwardRule::Local {
            bind: endpoint("127.0.0.1", 5432),
            destination: endpoint("db.internal", 5432),
        };
        let remote = ForwardRule::Remote {
            bind: endpoint("::1", 8080),
            destination: endpoint("localhost", 3000),
        };
        let dynamic = ForwardRule::Dynamic {
            bind: endpoint("127.0.0.1", 1080),
        };
        for (value, detail, text) in [
            (
                PortForwardValue::Rule(local),
                "Rule",
                "Local: 127.0.0.1:5432 → db.internal:5432",
            ),
            (
                PortForwardValue::Rule(remote),
                "Rule",
                "Remote: [::1]:8080 → localhost:3000",
            ),
            (
                PortForwardValue::Rule(dynamic),
                "Rule",
                "Dynamic: 127.0.0.1:1080",
            ),
            (
                PortForwardValue::Reconnects(true),
                "Reconnect automatically",
                "Yes",
            ),
        ] {
            assert_text(&port_forward(value), contents, detail, text);
        }

        let snippet = |value| EntryValue::Snippet(SnippetId::random(), value);
        let defaults = [("lines", "100"), ("container", "web")];
        let defaults = defaults.map(|(name, value)| (name.to_owned(), value.to_owned()));
        for (value, detail, text) in [
            (
                SnippetValue::Command("cd /srv\nls".to_owned()),
                "Command",
                "cd /srv\nls",
            ),
            (SnippetValue::Group(None), "Group", "None"),
            (
                SnippetValue::Defaults(defaults.into()),
                "Default values",
                "container = web, lines = 100",
            ),
            (
                SnippetValue::Defaults(BTreeMap::new()),
                "Default values",
                "None",
            ),
        ] {
            assert_text(&snippet(value), contents, detail, text);
        }
    }
}

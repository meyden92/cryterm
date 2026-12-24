//! What an entry was before, and the way back to it.

use cryterm_ui::{SectionHeading, TruncatedText, tokens};
use cryterm_vault::{
    Change, ChangeId, Contents, EntryId, EntryValue, HostLogin, HostValue, IdentityValue, KeyId,
    KeyValue, Login, MissingReference,
};
use gpui_kit::{
    App, Context, Entity, FocusHandle, IntoElement, Render, Role, SharedString, Subscription,
    TestSupportExt, Window,
    component::{Disableable, Sizable, button::Button, scroll::ScrollableElement},
    div,
    prelude::*,
    px,
};

use crate::{
    VaultState, backup_texts::in_utc, first_click::first_click, hosts::key_name,
    last_used::last_used,
};

/// How many changes are shown until the user asks for all.
const SHOWN_AT_FIRST: usize = 3;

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
                let name = identity.map_or("deleted identity", |identity| &identity.name);
                ("Login", format!("Identity {name}"))
            }
            HostValue::ForwardedKeys(keys) => {
                let names = keys.iter().map(|key| name_of_key(*key, contents));
                let names = names.collect::<Vec<_>>().join(", ");
                ("Forwarded keys", or(&names, "None"))
            }
            HostValue::Group(group) => ("Group", or(group.as_deref().unwrap_or(""), "None")),
            HostValue::Tags(tags) => ("Tags", or(&tags.join(", "), "None")),
            HostValue::Notes(notes) => ("Notes", or(notes, "None")),
            HostValue::JumpHost(None) => ("Jump host", "None".to_owned()),
            HostValue::JumpHost(Some(id)) => {
                let host = contents.hosts.iter().find(|known| known.id == *id);
                let name = host.map_or("deleted host", |host| &host.name);
                ("Jump host", name.to_owned())
            }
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
    };
    ValueText { detail, value }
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
        Some(key) => format!("key {}", name_of_key(key, contents)),
        None => "no key".to_owned(),
    };
    let password = match login.password {
        Some(_) => ", with a password",
        None => "",
    };
    format!("{}, {key}{password}", login.user)
}

fn name_of_key(id: KeyId, contents: &Contents) -> String {
    match contents.keys.iter().any(|key| key.id == id) {
        true => key_name(contents, Some(id)),
        false => "deleted key".to_owned(),
    }
}

/// Whether the change was only about the password.
fn is_other_password(change: &Change, contents: &Contents) -> bool {
    let before = login_of(&change.before);
    let after = before.and_then(|_| contents.value_after(change));
    match (before, after.as_ref().and_then(login_of)) {
        (Some(before), Some(after)) => before.user == after.user && before.key == after.key,
        _ => false,
    }
}

fn login_of(value: &EntryValue) -> Option<&Login> {
    match value {
        EntryValue::Host(_, HostValue::Login(HostLogin::Own(login)))
        | EntryValue::Identity(_, IdentityValue::Login(login)) => Some(login),
        _ => None,
    }
}

fn why_not(missing: MissingReference) -> &'static str {
    match missing {
        MissingReference::Key => "Its key was deleted for good.",
        MissingReference::Identity => "Its identity was deleted for good.",
    }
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

/// The past changes of one entry, the newest first. Takes what is left of the
/// height, and shows nothing if the entry was never changed.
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
        let text = describe(&change.before, contents);
        let text = match is_other_password(change, contents) {
            true => "Password changed".to_owned(),
            // One line, also of notes.
            false => format!("{}: {}", text.detail, text.value.replace('\n', " ")),
        };
        let ago = last_used(Some(change.at));
        let device = change.device.and_then(|id| {
            let device = contents.devices.iter().find(|device| device.id == id)?;
            Some(device.name.clone())
        });
        let obstacle = contents.check_references(&change.before).err().map(why_not);
        let label: Vec<_> = [text.as_str(), &ago]
            .into_iter()
            .chain(device.as_deref())
            .chain(obstacle)
            .collect();
        let section = cx.weak_entity();
        let bring_back = Button::new("bring-back")
            .small()
            .label("Bring back")
            .accessibility_label(format!("Bring back {text}"))
            .disabled(obstacle.is_some())
            .when_some(obstacle, Button::tooltip)
            .on_click(first_click(move |window, cx| {
                // The section is gone with its buttons.
                let _ = section.update(cx, |section, cx| section.bring_back(id, window, cx));
            }));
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
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(tokens::SPACE_S)
                    .text_color(tokens::TEXT_MUTED)
                    .child(
                        div()
                            .id("time")
                            .test_support()
                            .flex_shrink_0()
                            .tooltip(TruncatedText::tooltip(
                                "exact-time",
                                in_utc(change.at).into(),
                            ))
                            .child(ago),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .children(device.map(|name| TruncatedText::new("device", name))),
                    )
                    .child(bring_back),
            )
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
        let scroll_area = div()
            .flex_1()
            .min_h_0()
            // As wide as the panel, so that the scrollbar covers nothing and the focus
            // ring is not cut off.
            .mx(-tokens::SPACE_L)
            .px(tokens::SPACE_L)
            .py(tokens::SPACE_XS)
            .child(list)
            .overflow_y_scrollbar();
        div()
            .id("history")
            .test_support()
            .role(Role::Group)
            .aria_label("History")
            .track_focus(&self.focus)
            .flex_1()
            .min_h(px(120.))
            .flex()
            .flex_col()
            .gap(tokens::SPACE_XS)
            .child(SectionHeading::new("history-heading", "History").nested())
            .child(scroll_area)
            .into_any_element()
    }
}

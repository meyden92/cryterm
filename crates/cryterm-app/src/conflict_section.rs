//! The values on which two devices disagree, and the choice between them.

use cryterm_ui::{SectionHeading, TruncatedText, tokens};
use cryterm_vault::{
    Conflict, ConflictId, Contents, EntryId, EntryValue, Resolution, SnippetValue,
};
use gpui_kit::{
    AnyElement, App, Context, Entity, FocusHandle, FontWeight, IntoElement, Render, Role,
    SharedString, Subscription, TestSupportExt, Window,
    component::{Disableable, Sizable, button::Button},
    div,
    prelude::*,
};

use crate::{
    VaultState,
    first_click::first_click,
    history_section::{
        describe, device_name, is_other_password, login_of, time_and_device, why_not, with_obstacle,
    },
    last_used::last_used,
    route::{cut_off, dependents, remedy_after_deletion},
};

/// What two devices have made of one detail, in words for the user.
pub(crate) struct Disputed {
    pub detail: &'static str,
    pub current: String,
    pub other: String,
    /// Where the other value comes from.
    pub device: String,
}

/// `None` if the entry does not exist any more.
pub(crate) fn disputed(conflict: &Conflict, contents: &Contents) -> Option<Disputed> {
    let current = contents.current_value(&conflict.other)?;
    let device = conflict.device.and_then(|id| device_name(id, contents));
    let device = device.unwrap_or("another device".to_owned());
    if is_other_password(&current, &conflict.other) {
        let password = |value, text: &str| match login_of(value)?.password {
            Some(_) => Some(text.to_owned()),
            None => Some("None".to_owned()),
        };
        return Some(Disputed {
            detail: "Password",
            current: password(&current, "The one that is saved")?,
            other: password(&conflict.other, "Another one")?,
            device,
        });
    }
    let other = describe(&conflict.other, contents);
    Some(Disputed {
        detail: other.detail,
        current: describe(&current, contents).value,
        other: other.value,
        device,
    })
}

/// Whether the other device has deleted the entry.
fn is_deletion(conflict: &Conflict) -> bool {
    conflict.other.deleted_at().flatten().is_some()
}

/// The value that applies and the other one as elements.
fn in_both(
    [current, other]: [String; 2],
    show: impl Fn(&'static str, String) -> AnyElement,
) -> [AnyElement; 2] {
    [show("current", current), show("other", other)]
}

/// Tells who cannot connect any more if the deletion applies.
fn cut_off_by(conflict: &Conflict, contents: &Contents) -> Option<String> {
    let EntryId::Host(id) = conflict.other.entry() else {
        return None;
    };
    let host = contents.hosts.iter().find(|host| host.id == id)?;
    let remedy = remedy_after_deletion(&host.name);
    cut_off(&dependents(contents, id), &host.name, &remedy)
}

/// The Conflicts of the entry as a part of a view. It starts anew when the view
/// shows another entry.
pub(crate) fn conflicts(
    entry: EntryId,
    vault: &Entity<VaultState>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ConflictSection> {
    let id = SharedString::from(format!("conflicts of {entry:?}"));
    let vault = vault.clone();
    window.use_keyed_state(id, cx, |_, cx| ConflictSection::new(entry, vault, cx))
}

/// Shows nothing if there is no Conflict about the entry.
pub(crate) struct ConflictSection {
    entry: EntryId,
    vault: Entity<VaultState>,
    /// Gets the keyboard of a button that is gone.
    focus: FocusHandle,
    _vault_changes: Subscription,
}

impl ConflictSection {
    pub fn new(entry: EntryId, vault: Entity<VaultState>, cx: &mut Context<Self>) -> Self {
        Self {
            entry,
            _vault_changes: cx.observe(&vault, |_, _, cx| cx.notify()),
            vault,
            focus: cx.focus_handle(),
        }
    }

    /// The window tells if this fails.
    fn resolve(
        &self,
        conflict: ConflictId,
        resolution: Resolution,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus.focus(window, cx);
        let resolve = move |contents: &mut Contents| {
            // Its button is disabled if the other value cannot be used. If that has
            // changed only now, the Conflict stays.
            let _ = contents.resolve(conflict, resolution);
        };
        self.vault
            .update(cx, |vault, cx| vault.change(resolve, cx).detach());
    }

    fn row(
        conflict: &Conflict,
        contents: &Contents,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let id = conflict.id;
        let Disputed {
            detail,
            current,
            other,
            device,
        } = disputed(conflict, contents)?;
        // Each line of a command matters. Everything else gets one line, also notes.
        let commands = matches!(
            conflict.other,
            EntryValue::Snippet(_, SnippetValue::Command(_))
        )
        .then(|| [format!("Now:\n{current}"), format!("Other:\n{other}")]);
        let [current, other] = [current, other].map(|value| value.replace('\n', " "));
        let obstacle = contents.check_references(&conflict.other).err();
        let obstacle = obstacle.map(why_not);
        let is_deletion = is_deletion(conflict);
        let cut_off = is_deletion
            .then(|| cut_off_by(conflict, contents))
            .flatten();
        let (title, lines, use_other) = match is_deletion {
            true => (format!("Deleted on {device}"), None, "Move to trash"),
            false => {
                let lines = [format!("Now: {current}"), format!("Other: {other}")];
                (detail.to_owned(), Some(lines), "Use this")
            }
        };
        let label = [title.clone()]
            .into_iter()
            .chain(lines.iter().flatten().cloned())
            .chain((!is_deletion).then(|| device.clone()))
            .chain([last_used(Some(conflict.at))])
            .chain(cut_off.clone())
            .chain(obstacle.map(str::to_owned));
        let label = label.collect::<Vec<_>>().join(", ");
        let section = cx.weak_entity();
        let button = |button_id, text, what: String, resolution| {
            let section = section.clone();
            Button::new(button_id)
                .small()
                .label(text)
                .accessibility_label(format!("{text}: {what}"))
                .on_click(first_click(move |window, cx| {
                    // The section is gone with its buttons.
                    let _ = section.update(cx, |section, cx| {
                        section.resolve(id, resolution, window, cx);
                    });
                }))
        };
        let (kept, used) = match is_deletion {
            true => (title.clone(), title.clone()),
            false => (format!("{detail} {current}"), format!("{detail} {other}")),
        };
        let keep = button("keep-current", "Keep", kept, Resolution::KeepCurrent);
        let use_other = button("use-other", use_other, used, Resolution::UseOther);
        let use_other = with_obstacle(use_other.disabled(obstacle.is_some()), obstacle);
        let lines = match (commands, lines) {
            (Some(commands), _) => Some(in_both(commands, |id, command| {
                div()
                    .id(id)
                    .test_support()
                    .role(Role::Label)
                    .aria_label(command.clone())
                    .child(command)
                    .into_any_element()
            })),
            (None, lines) => lines.map(|lines| {
                in_both(lines, |id, text| {
                    TruncatedText::new(id, text).into_any_element()
                })
            }),
        };
        let device = (!is_deletion).then_some(device);
        let row = div()
            .id(SharedString::from(format!("{id:?}")))
            .test_support()
            .role(Role::ListItem)
            .aria_label(label)
            .flex()
            .flex_col()
            .gap(tokens::SPACE_XS)
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(TruncatedText::new("title", title)),
            )
            .children(lines.into_iter().flatten())
            .child(time_and_device(conflict.at, device))
            .children(cut_off)
            .child(
                div()
                    .flex()
                    .gap(tokens::SPACE_S)
                    .child(keep)
                    .child(use_other),
            );
        Some(row)
    }
}

impl Render for ConflictSection {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let contents = self.vault.read(cx).contents();
        let rows: Vec<_> = contents
            .into_iter()
            .flat_map(|contents| {
                let conflicts = contents.conflicts_of(self.entry);
                conflicts.filter_map(|conflict| Self::row(conflict, contents, cx))
            })
            .collect();
        // Also without a Conflict, so that Tab goes on from here after the last one.
        let section = div().track_focus(&self.focus);
        if rows.is_empty() {
            return section.into_any_element();
        }
        let list = div()
            .id("conflict-list")
            .role(Role::List)
            .aria_label("Conflicts")
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .children(rows);
        section
            .id("conflicts")
            .test_support()
            .role(Role::Group)
            .aria_label("Conflicts")
            .pl(tokens::SPACE_M)
            .border_l_2()
            .border_color(tokens::CONFLICT)
            // Without a Conflict, not even a gap is there.
            .mb(tokens::SPACE_L)
            .flex()
            .flex_col()
            .gap(tokens::SPACE_S)
            .child(SectionHeading::new("conflicts-heading", "Conflicts").nested())
            .child(list)
            .into_any_element()
    }
}

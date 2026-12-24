//! The question before a connection if two devices disagree on how to make it.

use std::{collections::HashSet, rc::Rc};

use cryterm_ui::DetailList;
use cryterm_vault::{
    Conflict, Contents, EntryId, EntryValue, HostId, HostLogin, HostValue, IdentityValue,
    PortForward, PortForwardId, PortForwardValue,
};
use gpui_kit::{
    App, Entity, Window,
    component::{button::Button, dialog::DialogId},
};

use crate::{
    Hosts, Sessions,
    conflict_section::disputed,
    history_section::{describe, why_not},
    question::{self, Alternative, Question, answer},
};

/// What the user wants to connect.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Goal {
    Host(HostId),
    PortForward(PortForwardId),
}

/// What the user has to agree to before a connection.
pub(crate) struct DisputedWay {
    description: String,
    /// What the user reads about each detail.
    details: Vec<(&'static str, String)>,
    /// What applies now for these details.
    current: Vec<EntryValue>,
    /// The Conflicts to end if the other values are to apply. `None` if they cannot.
    others: Option<Vec<Conflict>>,
}

/// What the question says about going on.
pub(crate) struct WayWords {
    pub title: &'static str,
    /// The button for the current values.
    pub use_current: &'static str,
    /// The button for the other ones.
    pub use_others: &'static str,
}

impl WayWords {
    /// For a connection that the user begins.
    pub fn to_connect() -> Self {
        Self {
            title: "Connect with the current values?",
            use_current: "Connect with current",
            use_others: "Use this and connect",
        }
    }
}

impl DisputedWay {
    fn question(&self, words: &WayWords) -> Question<impl Fn() -> Button + 'static> {
        let use_current = words.use_current;
        let details = self.details.iter();
        let details = details.fold(DetailList::new("disputed-way"), |list, (detail, values)| {
            list.row(*detail, values.clone())
        });
        Question {
            title: words.title.into(),
            description: self.description.clone().into(),
            is_production: false,
            details: Some(details),
            yes: move || answer(use_current),
        }
    }
}

/// Lets the user decide. `on_decided` gets all values that they have read or chosen as
/// those that apply, once these are in the Vault. It gets `None` if they cancel, if the
/// Vault has locked since, or if the other values cannot be written, which the window tells.
pub(crate) fn ask_about(
    way: DisputedWay,
    words: WayWords,
    hosts: Entity<Hosts>,
    on_decided: impl Fn(Option<Rc<[EntryValue]>>, &mut Window, &mut App) + 'static,
    sessions: Entity<Sessions>,
    window: &mut Window,
    cx: &mut App,
) -> DialogId {
    let on_decided = Rc::new(on_decided);
    let question = way.question(&words);
    let current: Rc<[_]> = way.current.into();
    let alternative = way.others.map(|others| {
        let (current, on_decided) = (current.clone(), on_decided.clone());
        Alternative {
            button: move || Button::new("use-others").label(words.use_others),
            on_click: Rc::new(move |window, cx| {
                let (others, on_decided) = (others.clone(), on_decided.clone());
                use_others(others, &current, hosts.clone(), on_decided, window, cx);
            }),
        }
    });
    let decide = |values: Option<Rc<[EntryValue]>>| {
        let on_decided = on_decided.clone();
        move |window: &mut Window, cx: &mut App| on_decided(values.clone(), window, cx)
    };
    let (on_yes, on_no) = (decide(Some(current)), decide(None));
    question::open(question, alternative, on_yes, on_no, sessions, window, cx)
}

/// `current` are all values that the user has read as those that apply.
fn use_others(
    others: Vec<Conflict>,
    current: &[EntryValue],
    hosts: Entity<Hosts>,
    on_decided: Rc<impl Fn(Option<Rc<[EntryValue]>>, &mut Window, &mut App) + 'static>,
    window: &Window,
    cx: &mut App,
) {
    let values = others.iter().map(|conflict| &conflict.other);
    let decided = current.iter();
    let decided = decided.filter(|it| values.clone().all(|other| !other.is_same_detail(it)));
    let values: Rc<[_]> = values.clone().chain(decided).cloned().collect();
    let written = hosts.update(cx, |hosts, cx| hosts.use_others(others, cx));
    window
        .spawn(cx, async move |cx| {
            let is_written = written.await.is_ok();
            // Fails when the window is gone.
            let _ = cx.update(|window, cx| {
                let is_decided = is_written && hosts.read(cx).is_open(cx);
                on_decided(is_decided.then_some(values), window, cx);
            });
        })
        .detach();
}

/// `None` if nobody disagrees on what a Port Forward connects, and on how to reach the
/// Host and log in there. The name of a Host and the like do not matter. `accepted` are the values that the user has
/// chosen in the question before, if there was one. What does not apply as they
/// expect is a new question.
pub(crate) fn disputed_way(
    goal: Goal,
    accepted: Option<&[EntryValue]>,
    contents: &Contents,
) -> Option<DisputedWay> {
    let conflicts = on_the_way(goal, contents);
    let is_disputed = |value: &EntryValue| {
        let mut conflicts = conflicts.iter();
        conflicts.any(|conflict| conflict.other.is_same_detail(value))
    };
    // Another device may have decided some of it while the user was reading.
    let decided = accepted.into_iter().flatten();
    let decided = decided.filter(|value| !is_disputed(value));
    let current = conflicts.iter().map(|conflict| &conflict.other);
    let current = current.chain(decided);
    let current: Vec<_> = current
        .filter_map(|value| contents.current_value(value))
        .collect();
    let is_expected =
        |value: &EntryValue| accepted.is_some_and(|accepted| accepted.contains(value));
    if current.iter().all(is_expected) {
        return None;
    }
    let mut details: Vec<_> = conflicts
        .iter()
        .filter_map(|conflict| {
            let disputed = disputed(conflict, contents)?;
            let owner = owner(&conflict.other, goal, contents);
            let (current, other) = (disputed.current, disputed.other);
            let values = format!("{owner}{current}, or {other} from {}", disputed.device);
            Some((disputed.detail, values))
        })
        .collect();
    let surprises = current.iter();
    let surprises = surprises.filter(|value| !is_expected(value) && !is_disputed(value));
    let has_surprises = surprises.clone().next().is_some();
    details.extend(surprises.map(|value| {
        let text = describe(value, contents);
        let owner = owner(value, goal, contents);
        (text.detail, format!("{owner}{}", text.value))
    }));
    let has_several = conflicts.iter().enumerate().any(|(index, conflict)| {
        let mut before = conflicts[..index].iter();
        before.any(|before| before.other.is_same_detail(&conflict.other))
    });
    let mut references = conflicts
        .iter()
        .map(|conflict| contents.check_references(&conflict.other));
    let obstacle = match references.find_map(Result::err) {
        Some(missing) => Some(why_not(missing)),
        None => has_several.then_some("There are several. Choose one in the side panel."),
    };
    let (connect, change) = match goal {
        Goal::Host(id) => {
            let connect = format!("how to connect to “{}”", name_of(id, contents)?);
            let change = format!("Two devices have changed {connect} differently.");
            (connect, change)
        }
        Goal::PortForward(id) => {
            let connect = format!("how “{}” connects", port_forward(id, contents)?.name);
            let change = format!("Two devices disagree on {connect}.");
            (connect, change)
        }
    };
    let mut description = match conflicts.is_empty() {
        true => format!("Another device has just decided {connect}, but not like you."),
        false => change,
    };
    if has_surprises && !conflicts.is_empty() {
        description = format!("{description} Another one has just decided a part of it.");
    }
    if let Some(obstacle) = obstacle {
        description = format!("{description} The other values cannot be used here. {obstacle}");
    }
    Some(DisputedWay {
        description,
        details,
        current,
        others: match obstacle {
            None if !conflicts.is_empty() => Some(conflicts.into_iter().cloned().collect()),
            _ => None,
        },
    })
}

/// Whose value it is, as the beginning of a text. Empty for what the user connects.
fn owner(value: &EntryValue, goal: Goal, contents: &Contents) -> String {
    let name = match value.entry() {
        EntryId::Host(id) if goal != Goal::Host(id) => name_of(id, contents),
        EntryId::Identity(id) => {
            let identity = contents.identities.iter().find(|known| known.id == id);
            identity.map(|identity| format!("identity {}", identity.name))
        }
        // A Port Forward itself, or nothing on the way to a Host.
        EntryId::Workspace(_) | EntryId::PortForward(_) | EntryId::Snippet(_) => None,
        EntryId::Host(_) | EntryId::Key(_) => None,
    };
    name.map(|name| format!("{name}: ")).unwrap_or_default()
}

fn name_of(host: HostId, contents: &Contents) -> Option<String> {
    let host = contents.hosts.iter().find(|known| known.id == host)?;
    Some(host.name.clone())
}

fn port_forward(id: PortForwardId, contents: &Contents) -> Option<&PortForward> {
    let mut forwards = contents.port_forwards.iter();
    forwards.find(|forward| forward.id == id)
}

/// The Conflicts about the Port Forward, the Host, its Jump Hosts and their Identities
/// that make a difference for a connection.
fn on_the_way(goal: Goal, contents: &Contents) -> Vec<&Conflict> {
    // Two devices together can make a circle.
    let mut seen = HashSet::new();
    let mut conflicts = Vec::new();
    let mut next = match goal {
        Goal::Host(id) => Some(id),
        Goal::PortForward(id) => {
            conflicts.extend(contents.conflicts_of(EntryId::PortForward(id)));
            port_forward(id, contents).map(|forward| forward.host)
        }
    };
    while let Some(id) = next.filter(|id| seen.insert(EntryId::Host(*id))) {
        conflicts.extend(contents.conflicts_of(EntryId::Host(id)));
        let host = contents.hosts.iter().find(|known| known.id == id);
        if let Some(HostLogin::Identity(id)) = host.map(|host| &host.login)
            && seen.insert(EntryId::Identity(*id))
        {
            conflicts.extend(contents.conflicts_of(EntryId::Identity(*id)));
        }
        next = host.and_then(|host| host.jump_host);
    }
    conflicts.retain(|conflict| {
        matches!(
            conflict.other,
            EntryValue::Host(
                _,
                HostValue::Address(_)
                    | HostValue::Port(_)
                    | HostValue::Login(_)
                    | HostValue::JumpHost(_)
            ) | EntryValue::Identity(_, IdentityValue::Login(_))
                | EntryValue::PortForward(_, PortForwardValue::Host(_) | PortForwardValue::Rule(_))
        )
    });
    conflicts
}

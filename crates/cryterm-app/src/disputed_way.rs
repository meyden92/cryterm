//! The question before a connection if two devices disagree on how to make it.

use std::collections::HashSet;

use cryterm_ui::DetailList;
use cryterm_vault::{
    Conflict, ConflictId, Contents, EntryId, EntryValue, HostId, HostLogin, HostValue,
    IdentityValue,
};

use crate::{
    conflict_section::disputed,
    history_section::why_not,
    question::{Question, answer},
};

/// What two devices disagree on between here and a Host.
pub(crate) struct DisputedWay {
    /// The name of the Host.
    name: String,
    /// What the user reads about each Conflict.
    pub details: Vec<(&'static str, String)>,
    /// The Conflicts to end if the other values are to apply, or why they cannot.
    pub others: Result<Vec<ConflictId>, &'static str>,
}

impl DisputedWay {
    pub fn question(&self) -> Question {
        let details = self.details.iter();
        let details = details.fold(DetailList::new("disputed-way"), |list, (detail, values)| {
            list.row(*detail, values.clone())
        });
        let mut description = format!(
            "Two devices have changed how to connect to “{}” differently.",
            self.name
        );
        if let Err(obstacle) = &self.others {
            description = format!("{description} The other values cannot be used here. {obstacle}");
        }
        Question {
            title: "Connect with the current values?".into(),
            description: description.into(),
            details: Some(details),
            yes: || answer("Connect with current"),
        }
    }
}

/// `None` if nobody disagrees on how to reach the Host and log in there. The name
/// of a Host and the like do not matter.
pub(crate) fn disputed_way(host: HostId, contents: &Contents) -> Option<DisputedWay> {
    let conflicts = on_the_way(host, contents);
    if conflicts.is_empty() {
        return None;
    }
    let details = conflicts.iter().filter_map(|conflict| {
        let disputed = disputed(conflict, contents)?;
        let owner = match conflict.other.entry() {
            EntryId::Host(id) if id != host => name_of(id, contents),
            EntryId::Identity(id) => {
                let identity = contents.identities.iter().find(|known| known.id == id)?;
                Some(format!("identity {}", identity.name))
            }
            EntryId::Host(_) | EntryId::Key(_) => None,
        };
        let owner = owner.map(|name| format!("{name}: ")).unwrap_or_default();
        let (current, other) = (disputed.current, disputed.other);
        let values = format!("{owner}{current}, or {other} from {}", disputed.device);
        Some((disputed.detail, values))
    });
    let has_several = conflicts.iter().enumerate().any(|(index, conflict)| {
        let mut before = conflicts[..index].iter();
        before.any(|before| before.other.is_same_detail(&conflict.other))
    });
    let mut references = conflicts
        .iter()
        .map(|conflict| contents.check_references(&conflict.other));
    let missing = references.find_map(Result::err);
    Some(DisputedWay {
        name: name_of(host, contents)?,
        details: details.collect(),
        others: match missing {
            Some(missing) => Err(why_not(missing)),
            None if has_several => Err("There are several. Choose one in the side panel."),
            None => Ok(conflicts.iter().map(|conflict| conflict.id).collect()),
        },
    })
}

fn name_of(host: HostId, contents: &Contents) -> Option<String> {
    let host = contents.hosts.iter().find(|known| known.id == host)?;
    Some(host.name.clone())
}

/// The Conflicts about the Host, its Jump Hosts and their Identities that make a
/// difference for a connection.
fn on_the_way(host: HostId, contents: &Contents) -> Vec<&Conflict> {
    // Two devices together can make a circle.
    let mut seen = HashSet::new();
    let mut conflicts = Vec::new();
    let mut next = Some(host);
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
        )
    });
    conflicts
}

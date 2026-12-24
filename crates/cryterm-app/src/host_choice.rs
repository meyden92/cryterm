//! Choosing among the Hosts in the Vault.

use cryterm_vault::{Host, HostId};
use gpui_kit::{
    App, SharedString,
    component::{
        searchable_list::{SearchableListItem, SearchableVec},
        select::SelectState,
    },
};

use crate::{AreaContext, route::jump_host_name};

pub(crate) type HostMenu<Id> = SelectState<SearchableVec<HostChoice<Id>>>;

/// `Id` is that of a Host, or whatever stands for one or none.
#[derive(Clone)]
pub(crate) struct HostChoice<Id> {
    pub id: Id,
    pub title: SharedString,
}

impl<Id: Clone + PartialEq> SearchableListItem for HostChoice<Id> {
    type Value = Id;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.id
    }
}

/// These Hosts by name and login. One that is `chosen` but cannot be, for example because
/// it is in the Trash, comes first, so that the user sees it and can take it away.
pub(crate) fn host_choices<'a>(
    hosts: impl IntoIterator<Item = &'a Host>,
    chosen: Option<HostId>,
    context: &AreaContext,
    cx: &App,
) -> Vec<HostChoice<HostId>> {
    let title = |host: &Host| {
        let login = context.hosts.read(cx).user_at_host(host, cx);
        format!("{} ({login})", host.name).into()
    };
    let hosts = hosts.into_iter();
    let mut choices: Vec<_> = hosts
        .map(|host| HostChoice {
            id: host.id,
            title: title(host),
        })
        .collect();
    if let Some(id) = chosen
        && !choices.iter().any(|choice| choice.id == id)
        && let Some(contents) = context.vault.read(cx).contents()
    {
        let title = jump_host_name(contents, id).into();
        choices.insert(0, HostChoice { id, title });
    }
    choices
}

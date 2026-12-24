use std::time::SystemTime;

use cryterm_vault::{Contents, Host, VaultError, Workspace, WorkspaceId};
use gpui_kit::{App, Context, ElementId, Entity, SharedString, Subscription, Task};

use crate::{
    VaultState,
    history_section::terminal_names,
    hosts::{add_missing_host, contains_words},
};

/// The longest name, in characters.
pub(crate) const NAME_MAX_LENGTH: usize = 100;

/// Tells what is wrong with a name.
pub(crate) fn name_problem(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        Some("The workspace needs a name.")
    } else if name.chars().count() > NAME_MAX_LENGTH {
        Some("The name can have at most 100 characters.")
    } else {
        None
    }
}

/// All Workspaces in the open Vault that the user can choose from, which leaves out
/// those in the Trash. The window tells if a change cannot be written.
pub struct Workspaces {
    vault: Entity<VaultState>,
    _vault_changes: Subscription,
}

impl Workspaces {
    pub fn new(vault: Entity<VaultState>, cx: &mut Context<Self>) -> Self {
        Self {
            _vault_changes: cx.observe(&vault, |_, _, cx| cx.notify()),
            vault,
        }
    }

    pub fn list<'a>(&self, cx: &'a App) -> impl Iterator<Item = &'a Workspace> + use<'a> {
        let contents = self.vault.read(cx).contents();
        let workspaces = contents
            .into_iter()
            .flat_map(|contents| &contents.workspaces);
        workspaces.filter(|workspace| workspace.deleted_at.is_none())
    }

    pub fn get<'a>(&self, id: WorkspaceId, cx: &'a App) -> Option<&'a Workspace> {
        self.list(cx).find(|workspace| workspace.id == id)
    }

    /// Those that contain every word of the text in their name or in that of a Host,
    /// sorted by name.
    pub(crate) fn matching<'a>(&self, text: &str, cx: &'a App) -> Vec<&'a Workspace> {
        let matching = self.list(cx).filter(|workspace| {
            let terminals = self.terminals(workspace, cx);
            let details = [&workspace.name].into_iter().chain(&terminals);
            contains_words(text, details.map(String::as_str))
        });
        let mut matching: Vec<_> = matching.collect();
        matching.sort_by_cached_key(|workspace| workspace.name.to_lowercase());
        matching
    }

    /// What its terminals connect to, by name and in their order.
    pub(crate) fn terminals(&self, workspace: &Workspace, cx: &App) -> Vec<String> {
        let contents = self.vault.read(cx).contents();
        contents.map_or(Vec::new(), |contents| {
            terminal_names(&workspace.layout, contents)
        })
    }

    /// `hosts` are those in it that may not be in the Vault yet. Both are written, or
    /// neither.
    pub(crate) fn add(
        &self,
        workspace: Workspace,
        hosts: Vec<Host>,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let add = |contents: &mut Contents| {
            for host in hosts {
                add_missing_host(host, contents);
            }
            contents.workspaces.push(workspace);
            // One of the others may be gone for good meanwhile.
            contents.drop_missing_hosts();
        };
        self.change(add, cx)
    }

    /// See [`Hosts::update`](crate::Hosts::update), and [`Self::add`] for `hosts`.
    pub(crate) fn update(
        &self,
        shown: Workspace,
        edited: Workspace,
        hosts: Vec<Host>,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let update = move |contents: &mut Contents| {
            for host in hosts {
                add_missing_host(host, contents);
            }
            contents.apply_edit(&shown, edited);
        };
        self.change(update, cx)
    }

    pub fn rename(
        &self,
        shown: Workspace,
        name: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let edited = Workspace {
            name,
            ..shown.clone()
        };
        self.update(shown, edited, Vec::new(), cx)
    }

    /// Moves it to the Trash. A tab with its terminals stays.
    pub fn delete(&self, id: WorkspaceId, cx: &mut Context<Self>) -> Task<Result<(), VaultError>> {
        let delete = move |contents: &mut Contents| {
            for workspace in contents.workspaces.iter_mut().filter(|it| it.id == id) {
                workspace.deleted_at = Some(SystemTime::now());
            }
        };
        self.change(delete, cx)
    }

    fn change(
        &self,
        change: impl FnOnce(&mut Contents) + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        self.vault.update(cx, |vault, cx| vault.change(change, cx))
    }
}

/// The element that stands for this Workspace in a list of them.
pub fn workspace_element_id(id: WorkspaceId) -> ElementId {
    SharedString::from(format!("{id:?}")).into()
}

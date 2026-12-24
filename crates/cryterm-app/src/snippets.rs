use std::{collections::BTreeSet, time::SystemTime};

use cryterm_vault::{Contents, Snippet, SnippetId, VaultError};
use gpui_kit::{App, Context, Entity, Subscription, Task, WeakEntity};

use crate::{VaultState, groups::by_group, hosts::contains_words, snippets_area::SnippetsArea};

/// All Snippets in the open Vault that the user can choose from, which leaves out
/// those in the Trash. The window tells if a change cannot be written.
pub struct Snippets {
    vault: Entity<VaultState>,
    area: Option<WeakEntity<SnippetsArea>>,
    _vault_changes: Subscription,
}

impl Snippets {
    pub fn new(vault: Entity<VaultState>, cx: &mut Context<Self>) -> Self {
        Self {
            _vault_changes: cx.observe(&vault, |_, _, cx| cx.notify()),
            vault,
            area: None,
        }
    }

    pub(crate) fn set_area(&mut self, area: WeakEntity<SnippetsArea>) {
        self.area = Some(area);
    }

    /// For whoever does not know the Area.
    pub(crate) fn area(&self) -> Option<Entity<SnippetsArea>> {
        self.area.as_ref()?.upgrade()
    }

    pub fn list<'a>(&self, cx: &'a App) -> impl Iterator<Item = &'a Snippet> + use<'a> {
        let contents = self.vault.read(cx).contents();
        let snippets = contents.into_iter().flat_map(|contents| &contents.snippets);
        snippets.filter(|snippet| snippet.deleted_at.is_none())
    }

    pub fn get<'a>(&self, id: SnippetId, cx: &'a App) -> Option<&'a Snippet> {
        self.list(cx).find(|snippet| snippet.id == id)
    }

    /// By Group, each sorted by name, without a Group last. Only those that contain
    /// every word of the text in their name, command or Group.
    pub fn by_group<'a>(
        &self,
        text: &str,
        cx: &'a App,
    ) -> Vec<(Option<&'a str>, Vec<&'a Snippet>)> {
        let matching = self.list(cx).filter(|snippet| {
            let details = [&snippet.name, &snippet.command].into_iter();
            contains_words(text, details.chain(&snippet.group).map(String::as_str))
        });
        let mut matching: Vec<_> = matching.collect();
        matching.sort_by_cached_key(|snippet| snippet.name.to_lowercase());
        by_group(matching.into_iter(), |snippet| snippet.group.as_deref())
    }

    /// The same ones in the same order, for whoever follows the arrow keys.
    pub(crate) fn matching(&self, text: &str, cx: &App) -> Vec<SnippetId> {
        let groups = self.by_group(text, cx).into_iter();
        let snippets = groups.flat_map(|(_, snippets)| snippets);
        snippets.map(|snippet| snippet.id).collect()
    }

    /// The names of all Groups, sorted. They have nothing to do with those of the
    /// Hosts.
    pub fn groups(&self, cx: &App) -> BTreeSet<String> {
        let snippets = self.list(cx);
        snippets.filter_map(|it| it.group.clone()).collect()
    }

    pub fn add(&self, snippet: Snippet, cx: &mut Context<Self>) -> Task<Result<(), VaultError>> {
        self.change(|contents| contents.snippets.push(snippet), cx)
    }

    /// See [`Hosts::update`](crate::Hosts::update).
    pub fn update(
        &self,
        shown: Snippet,
        update: impl FnOnce(&mut Snippet) + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let change = move |contents: &mut Contents| {
            let mut edited = shown.clone();
            update(&mut edited);
            contents.apply_edit(&shown, edited);
        };
        self.change(change, cx)
    }

    /// The same if the Snippet is gone meanwhile: makes a new one with this ID.
    pub fn add_again(
        &self,
        shown: Snippet,
        id: SnippetId,
        update: impl FnOnce(&mut Snippet) + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let mut snippet = Snippet { id, ..shown };
        update(&mut snippet);
        self.add(snippet, cx)
    }

    /// Moves it to the Trash.
    pub fn delete(&self, id: SnippetId, cx: &mut Context<Self>) -> Task<Result<(), VaultError>> {
        let change = move |contents: &mut Contents| {
            let mut snippets = contents.snippets.iter_mut();
            if let Some(snippet) = snippets.find(|snippet| snippet.id == id) {
                snippet.deleted_at = Some(SystemTime::now());
            }
        };
        self.change(change, cx)
    }

    /// Joins the Group with the one that has the new name already, if there is one.
    pub fn rename_group(
        &self,
        from: String,
        to: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        self.change_group(from, Some(to), cx)
    }

    /// Leaves the Snippets of the Group without one.
    pub fn dissolve_group(
        &self,
        name: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        self.change_group(name, None, cx)
    }

    /// Those in the Trash change as well, so that they come back into the Group that
    /// the others are in then.
    fn change_group(
        &self,
        from: String,
        to: Option<String>,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        let change = move |contents: &mut Contents| {
            let snippets = contents.snippets.iter_mut();
            for snippet in snippets.filter(|snippet| snippet.group.as_ref() == Some(&from)) {
                snippet.group.clone_from(&to);
            }
        };
        self.change(change, cx)
    }

    fn change(
        &self,
        change: impl FnOnce(&mut Contents) + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), VaultError>> {
        self.vault.update(cx, |vault, cx| vault.change(change, cx))
    }
}

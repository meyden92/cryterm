//! Another name for something that several entries have in common.

use std::collections::BTreeSet;

use gpui_kit::{App, AppContext, Entity, Window};

use crate::{
    Sessions,
    form_dialog::open_form,
    name_form::NameForm,
    question::{Question, answer, ask},
};

pub(crate) struct Renaming<Find, F> {
    pub from: String,
    /// See [`NameForm::check`].
    pub check: fn(&str) -> Option<&'static str>,
    /// Finds another one that has the new name already. It gets the old name first.
    pub find_other: Find,
    /// What the user reads before they become one.
    pub merge_hint: &'static str,
    pub rename: F,
}

impl<Find, F> Renaming<Find, F>
where
    Find: Fn(&str, &str, &App) -> Option<String> + 'static,
    F: Fn(String, &mut App) + Clone + 'static,
{
    /// Asks for the new name.
    pub fn ask(self, sessions: Entity<Sessions>, window: &mut Window, cx: &mut App) {
        let title = format!("Rename “{}”", self.from);
        let form_sessions = sessions.clone();
        let form = cx.new(|cx| {
            let (name, check) = (self.from.clone(), self.check);
            let on_name = move |name, window: &mut Window, cx: &mut App| {
                self.rename(name, &form_sessions, window, cx);
            };
            NameForm::new(name, on_name, window, cx).check(check)
        });
        open_form(title, ("Rename", "Cancel"), form, sessions, window, cx);
    }

    /// Asks before two of them become one.
    fn rename(&self, to: String, sessions: &Entity<Sessions>, window: &mut Window, cx: &mut App) {
        let from = &self.from;
        if *from == to {
            return;
        }
        let Some(other) = (self.find_other)(from, &to, cx) else {
            return (self.rename)(to, cx);
        };
        let question = Question {
            title: format!("Merge “{from}” into “{other}”?").into(),
            description: self.merge_hint.into(),
            is_production: false,
            details: None,
            yes: || answer("Merge"),
        };
        let rename = self.rename.clone();
        let merge = move |_: &mut Window, cx: &mut App| rename(other.clone(), cx);
        let sessions = sessions.clone();
        // The form with the name closes first and gives the keyboard back.
        window.defer(cx, move |window, cx| {
            ask(question, merge, sessions, window, cx);
        });
    }
}

/// Asks for another name for a Group. `groups` are all that there are of this kind.
pub(crate) fn rename_group(
    group: String,
    groups: impl Fn(&App) -> BTreeSet<String> + 'static,
    rename: impl Fn(String, &mut App) + Clone + 'static,
    sessions: Entity<Sessions>,
    window: &mut Window,
    cx: &mut App,
) {
    let renaming = Renaming {
        from: group,
        check: |name| name.is_empty().then_some("The group needs a name."),
        find_other: move |_: &str, to: &str, cx: &App| groups(cx).take(to),
        merge_hint: "There is a group with this name already. This cannot be undone.",
        rename,
    };
    renaming.ask(sessions, window, cx);
}

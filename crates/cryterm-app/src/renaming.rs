//! Another name for something that Hosts have in common.

use gpui_kit::{App, AppContext, Window};

use crate::{
    AreaContext, Hosts,
    form_dialog::open_form,
    name_form::NameForm,
    question::{Question, answer, ask},
};

pub(crate) struct Renaming<F> {
    pub from: String,
    /// See [`NameForm::check`].
    pub check: fn(&str) -> Option<&'static str>,
    /// Finds another one that has the new name already. It gets the old name first.
    pub find_other: fn(&Hosts, &str, &str, &App) -> Option<String>,
    /// What the user reads before they become one.
    pub merge_hint: &'static str,
    pub rename: F,
}

impl<F: Fn(String, &mut App) + Clone + 'static> Renaming<F> {
    /// Asks for the new name.
    pub fn ask(self, context: &AreaContext, window: &mut Window, cx: &mut App) {
        let title = format!("Rename “{}”", self.from);
        let sessions = context.sessions.clone();
        let context = context.clone();
        let form = cx.new(|cx| {
            let (name, check) = (self.from.clone(), self.check);
            let on_name = move |name, window: &mut Window, cx: &mut App| {
                self.rename(name, &context, window, cx);
            };
            NameForm::new(name, on_name, window, cx).check(check)
        });
        open_form(title, ("Rename", "Cancel"), form, sessions, window, cx);
    }

    /// Asks before two of them become one.
    fn rename(&self, to: String, context: &AreaContext, window: &mut Window, cx: &mut App) {
        let from = &self.from;
        if *from == to {
            return;
        }
        let hosts = context.hosts.read(cx);
        let Some(other) = (self.find_other)(hosts, from, &to, cx) else {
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
        let sessions = context.sessions.clone();
        // The form with the name closes first and gives the keyboard back.
        window.defer(cx, move |window, cx| {
            ask(question, merge, sessions, window, cx);
        });
    }
}

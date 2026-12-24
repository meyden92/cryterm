//! Writes a tab into the Vault as a Workspace.

use cryterm_ui::DetailList;
use cryterm_vault::{Host, Layout, SavedTerminal, Workspace, WorkspaceId};
use gpui_kit::{App, AppContext, Entity, Window};

use crate::{
    AreaContext, WorkspaceTab,
    form_dialog::open_form,
    name_form::NameForm,
    question::{Question, answer, ask},
    workspaces::{NAME_MAX_LENGTH, name_problem},
};

const UNSAVED_HOSTS: &str = "These hosts are not in the vault yet:";
const SAVE_BOTH: &str = "Save hosts and workspace";

/// Asks for a name the first time, and whenever something in the tab connects to a Host
/// that is not in the Vault.
pub(crate) fn save_workspace(
    tab: &Entity<WorkspaceTab>,
    context: &AreaContext,
    window: &mut Window,
    cx: &mut App,
) {
    let (_, hosts) = to_save(tab, context, cx);
    let details = (!hosts.is_empty()).then(|| {
        let known = context.hosts.read(cx);
        hosts
            .iter()
            .fold(DetailList::new("unsaved-hosts"), |list, host| {
                list.row("Host", known.user_at_host(host, cx))
            })
    });
    let sessions = context.sessions.clone();
    let write = {
        let (tab, context) = (tab.clone(), context.clone());
        move |name: Option<String>, cx: &mut App| write(&tab, name, &context, cx)
    };
    if tab.read(cx).saved(cx).is_some() {
        if details.is_none() {
            return write(None, cx);
        }
        let question = Question {
            title: "Save the hosts as well?".into(),
            description: UNSAVED_HOSTS.into(),
            is_production: false,
            details,
            yes: || answer(SAVE_BOTH),
        };
        return ask(question, move |_, cx| write(None, cx), sessions, window, cx);
    }
    let main = match details {
        Some(_) => SAVE_BOTH,
        None => "Save",
    };
    let name: String = tab
        .read(cx)
        .title(cx)
        .chars()
        .take(NAME_MAX_LENGTH)
        .collect();
    let form = cx.new(|cx| {
        let on_name = move |name, _: &mut Window, cx: &mut App| write(Some(name), cx);
        let form = NameForm::new(name, on_name, window, cx).check(name_problem);
        match details {
            Some(details) => form.explain(UNSAVED_HOSTS, details),
            None => form,
        }
    });
    open_form(
        "Save workspace",
        (main, "Cancel"),
        form,
        sessions,
        window,
        cx,
    );
}

/// The window tells if this fails. With a name, the Workspace is a new one.
fn write(tab: &Entity<WorkspaceTab>, name: Option<String>, context: &AreaContext, cx: &mut App) {
    let (layout, hosts) = to_save(tab, context, cx);
    let view = tab.read(cx).view();
    match (name, tab.read(cx).saved(cx).cloned()) {
        (Some(name), _) => {
            let id = WorkspaceId::random();
            let workspace = Workspace {
                id,
                name,
                layout,
                view,
                deleted_at: None,
            };
            let workspaces = &context.workspaces;
            workspaces.update(cx, |it, cx| it.add(workspace, hosts, cx).detach());
            tab.update(cx, |tab, cx| tab.set_saved_as(id, cx));
        }
        (None, Some(shown)) => {
            let edited = Workspace {
                layout,
                view,
                ..shown.clone()
            };
            let workspaces = &context.workspaces;
            workspaces.update(cx, |it, cx| it.update(shown, edited, hosts, cx).detach());
        }
        // It was deleted while the user was asked.
        (None, None) => {}
    }
}

/// The layout as the Vault keeps it, and the Hosts in it that are not there yet.
fn to_save(
    tab: &Entity<WorkspaceTab>,
    context: &AreaContext,
    cx: &App,
) -> (Layout<SavedTerminal>, Vec<Host>) {
    let known = context.hosts.read(cx);
    let mut unsaved: Vec<Host> = Vec::new();
    let layout = tab.read(cx).layout().clone();
    let layout = layout.map(|terminal| {
        let saved = terminal.saved(cx);
        let SavedTerminal::Host(id) = saved else {
            return saved;
        };
        if known.is_known(id, cx) {
            return saved;
        }
        let host = terminal.session().map(|it| it.read(cx).host());
        let host = host.expect("only a session has a host");
        // Several terminals may have connected to the same place.
        let same = unsaved.iter().find(|it| known.is_same_way(it, host, cx));
        SavedTerminal::Host(match same {
            Some(same) => same.id,
            None => {
                unsaved.push(host.clone());
                id
            }
        })
    });
    (layout, unsaved)
}

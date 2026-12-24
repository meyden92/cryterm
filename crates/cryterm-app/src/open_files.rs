use cryterm_ui::{TransferRow, tokens};
use gpui_kit::{
    Context, Hsla, IntoElement, Render, Role, Subscription, TestSupportExt, Window,
    assets::IconName,
    component::{Disableable, Sizable, button::Button},
    div,
    prelude::*,
    px,
};

use crate::{
    AreaContext, FilesState,
    file_place::Place,
    working_copies::{CopyProblem, CopyStatus, WorkingCopies, WorkingCopyEntry, WorkingCopyId},
};

/// Below the File Panes: the files of Hosts that other programs edit on this device.
pub(crate) struct OpenFiles {
    context: AreaContext,
    _changes: Subscription,
}

impl OpenFiles {
    pub fn new(context: AreaContext, cx: &mut Context<Self>) -> Self {
        Self {
            _changes: cx.observe(&context.working_copies, |_, _, cx| cx.notify()),
            context,
        }
    }

    fn row(&self, entry: &WorkingCopyEntry, cx: &Context<Self>) -> impl IntoElement + use<> {
        let hosts = &self.context.hosts;
        let host = Place::Host(Box::new(entry.host.clone())).name(hosts, cx);
        let status = self.context.working_copies.read(cx).status(entry, cx);
        let text = match (&status, entry.problem()) {
            (CopyStatus::Waiting(FilesState::Connecting), _) => format!("Connecting to {host}…"),
            (CopyStatus::Waiting(FilesState::Closed), _) => format!("Not connected to {host}"),
            (CopyStatus::Waiting(FilesState::AwaitingAnswer) | CopyStatus::Asking, _) => {
                "Waiting for your answer".to_owned()
            }
            (CopyStatus::Waiting(_), _) => "Waiting for its turn".to_owned(),
            (CopyStatus::Loading, _) => "Loading…".to_owned(),
            (CopyStatus::Uploading, _) => "Uploading…".to_owned(),
            (CopyStatus::Idle, Some(problem)) => problem.text(),
            (CopyStatus::Idle, None) if entry.is_changed() => "Changed, not uploaded".to_owned(),
            (CopyStatus::Idle, None) => "Open".to_owned(),
        };
        let is_problem = matches!(status, CopyStatus::Idle) && entry.problem().is_some();
        TransferRow::new(
            entry.id,
            IconName::File,
            entry.name(),
            format!("On {host}"),
            text,
        )
        .problem(is_problem)
        .production(hosts.read(cx).is_production(entry.host.id, cx))
        .children(self.buttons(entry, &status))
    }

    fn buttons(&self, entry: &WorkingCopyEntry, status: &CopyStatus) -> Vec<Button> {
        let id = entry.id;
        let button = |name: &'static str,
                      label: &'static str,
                      on_click: fn(
            &mut WorkingCopies,
            WorkingCopyId,
            &mut Window,
            &mut Context<WorkingCopies>,
        )| {
            let copies = self.context.working_copies.clone();
            Button::new(name)
                .small()
                .label(label)
                .on_click(move |_, window, cx| {
                    copies.update(cx, |copies, cx| on_click(copies, id, window, cx));
                })
        };
        let next = match status {
            CopyStatus::Waiting(FilesState::Closed) => Some(button(
                "connect-for-file",
                "Connect",
                WorkingCopies::connect,
            )),
            CopyStatus::Waiting(FilesState::AwaitingAnswer) => {
                let files = self.context.files.clone();
                let answer = Button::new("answer").small().label("Answer");
                Some(answer.on_click(move |_, window, cx| {
                    files.update(cx, |files, cx| files.review_questions(window, cx));
                }))
            }
            CopyStatus::Asking => Some(button("answer", "Answer", |copies, _, window, cx| {
                copies.ask(window, cx);
            })),
            CopyStatus::Idle if !entry.is_fetched() => {
                Some(button("open-again", "Try again", WorkingCopies::fetch))
            }
            CopyStatus::Idle if entry.is_changed() => {
                Some(button("upload", "Upload", WorkingCopies::upload))
            }
            _ => None,
        };
        let open = entry
            .is_fetched()
            .then(|| button("show-file", "Open", |copies, id, _, cx| copies.show(id, cx)));
        let is_refused = matches!(
            entry.problem(),
            Some(CopyProblem::Upload(_) | CopyProblem::Save(_))
        );
        let save = is_refused.then(|| {
            button("save-file-as", "Save as…", |copies, id, _, cx| {
                copies.save_as(id, cx);
            })
        });
        let done =
            button("done-with-file", "Done", WorkingCopies::done).disabled(entry.is_uploading());
        next.into_iter()
            .chain(open)
            .chain(save)
            .chain([done])
            .collect()
    }
}

impl Render for OpenFiles {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entries = self.context.working_copies.read(cx).list();
        let rows: Vec<_> = entries.iter().map(|entry| self.row(entry, cx)).collect();
        div().when(!rows.is_empty(), |files| {
            files
                .border_t_1()
                .border_color(Hsla::from(tokens::BORDER))
                .child(
                    div()
                        .px(tokens::SPACE_S)
                        .pt(tokens::SPACE_S)
                        .child("Open files"),
                )
                .child(
                    div()
                        .id("open-files")
                        .test_support()
                        .role(Role::List)
                        .aria_label("Open files")
                        .max_h(px(200.))
                        .overflow_y_scroll()
                        .children(rows),
                )
        })
    }
}

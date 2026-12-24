use std::collections::HashSet;

use cryterm_files::Progress;
use cryterm_ui::{TransferRow, tokens};
use gpui_kit::{
    Context, Hsla, IntoElement, Render, Role, Subscription, TestSupportExt, Window,
    assets::IconName,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
    },
    div,
    prelude::*,
    px,
};

use crate::{
    AreaContext,
    file_pane::{details_button, problem_list},
    file_texts::{count, size_text},
    transfers::{TransferEntry, TransferId, TransferState, Transfers, Wait},
};

/// Below the File Panes: everything that is copied, waits or has ended.
pub(crate) struct TransferList {
    context: AreaContext,
    is_unfolded: bool,
    was_empty: bool,
    /// Those whose problems the user looks at.
    with_details: HashSet<TransferId>,
    _changes: Subscription,
}

impl TransferList {
    pub fn new(context: AreaContext, cx: &mut Context<Self>) -> Self {
        Self {
            _changes: cx.observe(&context.transfers, |list, transfers, cx| {
                let is_empty = transfers.read(cx).list().is_empty();
                if list.was_empty && !is_empty {
                    list.is_unfolded = true;
                }
                list.was_empty = is_empty;
                cx.notify();
            }),
            context,
            is_unfolded: false,
            was_empty: true,
            with_details: HashSet::new(),
        }
    }

    pub fn unfold(&mut self, cx: &mut Context<Self>) {
        self.is_unfolded = true;
        cx.notify();
    }

    fn row(&self, entry: &TransferEntry, cx: &Context<Self>) -> impl IntoElement + use<> {
        let id = entry.id;
        let hosts = &self.context.hosts;
        let title = match entry.sources.as_slice() {
            [source] => source.name_text(),
            sources => count(sources.len(), "item"),
        };
        let places = format!(
            "From {} to {} on {}",
            entry.from.name_in_text(hosts, cx),
            entry.folder.text(),
            entry.to.name_in_text(hosts, cx),
        );
        let icon = match (entry.from.host(), entry.to.host()) {
            (None, Some(_)) => IconName::ArrowUp,
            (Some(_), None) => IconName::ArrowDown,
            _ => IconName::ArrowRight,
        };
        let mut row =
            TransferRow::new(id, icon, title, places, self.status(entry, cx)).problem(match &entry
                .state
            {
                TransferState::Stopped { .. } => true,
                TransferState::Finished { problems } => !problems.is_empty(),
                _ => false,
            });
        row = row.production(entry.to.is_production(hosts, cx));
        let is_over = matches!(entry.state, TransferState::Finished { .. });
        if let Some(part) = part(&entry.progress).filter(|_| !is_over) {
            row = row.progress(part);
        }
        if let TransferState::Finished { problems } = &entry.state
            && self.with_details.contains(&id)
        {
            row = row.details(problem_list(problems));
        }
        row.children(self.buttons(entry, cx))
    }

    fn status(&self, entry: &TransferEntry, cx: &Context<Self>) -> String {
        let hosts = &self.context.hosts;
        match &entry.state {
            TransferState::Waiting => match self.context.transfers.read(cx).wait(entry, cx) {
                Wait::Turn => "Waiting for its turn".to_owned(),
                Wait::Connection(place) => format!("Connecting to {}…", place.name(hosts, cx)),
                Wait::Answer => "Waiting for your answer".to_owned(),
                Wait::Connect(place) => format!("Not connected to {}", place.name(hosts, cx)),
            },
            TransferState::Running => progress_text(&entry.progress),
            TransferState::Asking if entry.progress.is_waiting_for_answer => {
                "Waiting for your answer".to_owned()
            }
            TransferState::Asking => {
                format!(
                    "{}, and there is a question",
                    progress_text(&entry.progress)
                )
            }
            TransferState::Stopped { reason } => format!("Stopped. {reason}"),
            TransferState::Finished { problems } => match problems.len() {
                0 => "Done".to_owned(),
                1 => "Done, 1 file was not copied".to_owned(),
                problems => format!("Done, {problems} files were not copied"),
            },
        }
    }

    fn buttons(&self, entry: &TransferEntry, cx: &Context<Self>) -> Vec<Button> {
        let id = entry.id;
        let transfers = self.context.transfers.clone();
        let button = |name: &'static str,
                      label: &'static str,
                      on_click: fn(
            &mut Transfers,
            TransferId,
            &mut Window,
            &mut Context<Transfers>,
        )| {
            let transfers = transfers.clone();
            Button::new(name)
                .small()
                .label(label)
                .on_click(move |_, window, cx| {
                    transfers.update(cx, |transfers, cx| on_click(transfers, id, window, cx));
                })
        };
        let cancel = button("cancel-transfer", "Cancel", Transfers::remove);
        let clear = button("clear-transfer", "Clear", Transfers::remove);
        match &entry.state {
            TransferState::Running => vec![cancel],
            TransferState::Waiting => {
                let files = self.context.files.clone();
                let more = match self.context.transfers.read(cx).wait(entry, cx) {
                    Wait::Turn | Wait::Connection(_) => None,
                    Wait::Answer => Some(Button::new("answer").small().label("Answer").on_click(
                        move |_, window, cx| {
                            files.update(cx, |files, cx| files.review_questions(window, cx));
                        },
                    )),
                    Wait::Connect(_) => Some(button(
                        "connect-for-transfer",
                        "Connect",
                        Transfers::connect_again,
                    )),
                };
                more.into_iter().chain([cancel]).collect()
            }
            TransferState::Asking => {
                let answer = button("answer", "Answer", |transfers, _, window, cx| {
                    transfers.ask(window, cx);
                });
                vec![answer, cancel]
            }
            TransferState::Stopped { .. } => {
                vec![
                    button("resume-transfer", "Resume", Transfers::resume),
                    clear,
                ]
            }
            TransferState::Finished { problems } if problems.is_empty() => vec![clear],
            TransferState::Finished { .. } => {
                let is_open = self.with_details.contains(&id);
                let details =
                    details_button(is_open).on_click(cx.listener(move |list, _, _, cx| {
                        if !list.with_details.remove(&id) {
                            list.with_details.insert(id);
                        }
                        cx.notify();
                    }));
                let retry = button("resume-transfer", "Retry", Transfers::resume);
                vec![details, retry, clear]
            }
        }
    }

    fn head(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let transfers = self.context.transfers.read(cx);
        let states = [
            (transfers.active(), "unfinished"),
            (transfers.stopped(), "stopped"),
        ];
        let states = states.iter().filter(|(count, _)| *count > 0);
        let states: Vec<_> = states
            .map(|(count, name)| format!("{count} {name}"))
            .collect();
        let finished = transfers.list().len() - transfers.unfinished();
        let is_unfolded = self.is_unfolded;
        let fold = Button::new("transfers")
            .ghost()
            .small()
            .icon(match is_unfolded {
                true => IconName::ChevronDown,
                false => IconName::ChevronRight,
            })
            .label("Transfers")
            .on_click(cx.listener(|list, _, _, cx| {
                list.is_unfolded = !list.is_unfolded;
                cx.notify();
            }));
        let clear = self.context.transfers.clone();
        div()
            .p(tokens::SPACE_XS)
            .flex()
            .items_center()
            .gap(tokens::SPACE_S)
            .child(fold)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(tokens::FONT_SIZE_S)
                    .text_color(tokens::TEXT_MUTED)
                    .child(states.join(", ")),
            )
            .when(finished > 0, |head| {
                head.child(
                    Button::new("clear-finished")
                        .ghost()
                        .small()
                        .label("Clear finished")
                        .on_click(move |_, _, cx| {
                            clear.update(cx, Transfers::remove_finished);
                        }),
                )
            })
    }
}

impl Render for TransferList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entries = self.context.transfers.read(cx).list();
        let rows: Vec<_> = entries.iter().map(|entry| self.row(entry, cx)).collect();
        let rows = match rows.is_empty() {
            true => div()
                .p(tokens::SPACE_S)
                .text_size(tokens::FONT_SIZE_S)
                .text_color(tokens::TEXT_MUTED)
                .child("Drag files from one side to the other to copy them.")
                .into_any_element(),
            false => div()
                .id("transfer-list")
                .test_support()
                .role(Role::List)
                .aria_label("Transfers")
                .max_h(px(200.))
                .overflow_y_scroll()
                .children(rows)
                .into_any_element(),
        };
        div()
            .id("transfer-bar")
            .test_support()
            .border_t_1()
            .border_color(Hsla::from(tokens::BORDER))
            .child(self.head(cx))
            .children(self.is_unfolded.then_some(rows))
    }
}

/// How much is copied, from 0 to 1. `None` until everything has been counted.
fn part(progress: &Progress) -> Option<f32> {
    let (files, bytes) = progress.total?;
    Some(match (files, bytes) {
        (0, _) => 1.,
        (files, 0) => progress.files as f32 / files as f32,
        (_, bytes) => (progress.bytes as f64 / bytes as f64) as f32,
    })
}

/// How far a transfer is, how fast it goes and how long it takes.
fn progress_text(progress: &Progress) -> String {
    let Some((files, bytes)) = progress.total else {
        return "Counting files…".to_owned();
    };
    let done = (files > 1).then(|| format!("{} of {files} files", progress.files));
    let size = format!("{} of {}", size_text(progress.bytes), size_text(bytes));
    let speed = progress.bytes_per_second;
    let speed_text = (speed > 0).then(|| format!("{}/s", size_text(speed)));
    let left = bytes.saturating_sub(progress.bytes);
    let time = left.checked_div(speed).map(time_left);
    let parts = [done, Some(size), speed_text, time];
    parts.into_iter().flatten().collect::<Vec<_>>().join(", ")
}

fn time_left(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{} s left", seconds.max(1)),
        60..3600 => format!("{} min left", seconds.div_ceil(60)),
        _ => format!("{} h {} min left", seconds / 3600, seconds % 3600 / 60),
    }
}

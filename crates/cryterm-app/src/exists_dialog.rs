use std::cmp::Ordering;

use cryterm_files::{Entry, ExistsAnswer, FilePath};
use cryterm_ui::{DetailList, ProductionMark, tokens};
use gpui_kit::{
    App, Entity, Window,
    component::{
        WindowExt,
        button::{Button, ButtonVariants},
        checkbox::Checkbox,
        dialog::{DialogEntrance, DialogFooter, DialogId},
    },
    div,
    prelude::*,
};

use crate::{
    Hosts,
    file_texts::{modified_text, size_text},
    transfers::{TransferEntry, Transfers},
};

/// Asks what to do with a file whose name is taken. Everything but a button skips only
/// this one.
pub(crate) fn ask_about_existing(
    entry: &TransferEntry,
    transfers: Entity<Transfers>,
    hosts: &Entity<Hosts>,
    window: &mut Window,
    cx: &mut App,
) -> Option<DialogId> {
    let id = entry.id;
    let prompt = entry.prompt()?;
    let (source, target) = (prompt.source(), prompt.target());
    let folder = |file: &Entry| {
        let folder = file.path.parent();
        folder.as_ref().map(FilePath::text).unwrap_or_default()
    };
    let title = format!("“{}” already exists", target.name);
    let description = format!(
        "It is in {} on {}. The one to copy comes from {} on {}.",
        folder(target),
        entry.to.name_in_text(hosts, cx),
        folder(source),
        entry.from.name_in_text(hosts, cx),
    );
    let details = DetailList::new("existing-files")
        .row("Existing file", describe(target, source))
        .row("New file", describe(source, target));
    let for_all = cx.new(|_| false);
    let target = entry.to.clone();
    let hosts = hosts.clone();
    let dialog = window.open_alert_dialog(cx, move |alert, _, cx| {
        let is_for_all = *for_all.read(cx);
        let is_production = target.is_production(&hosts, cx);
        let answer = |answer: ExistsAnswer, for_all: bool| {
            let transfers = transfers.clone();
            move |window: &mut Window, cx: &mut App| {
                transfers.update(cx, |transfers, cx| {
                    transfers.answer(id, answer, for_all, window, cx);
                });
            }
        };
        let [skip_with_enter, skip_with_escape] =
            [(); 2].map(|()| answer(ExistsAnswer::Skip, false));
        let button = |name: &'static str, label: &'static str, choice: ExistsAnswer| {
            let answer = answer(choice, is_for_all);
            Button::new(name)
                .label(label)
                .on_click(move |_, window, cx| answer(window, cx))
        };
        let check = for_all.clone();
        alert
            .title(title.clone())
            .description(description.clone())
            // An animated exit would go on above the lock screen.
            .entrance(DialogEntrance::None)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(tokens::SPACE_M)
                    .when(is_production, |content| {
                        content.child(div().flex().child(ProductionMark::new("production")))
                    })
                    .child(details.clone())
                    .child(
                        Checkbox::new("answer-for-all")
                            .label("Do this for all files of this transfer")
                            .checked(is_for_all)
                            .on_change(move |is_for_all, window, cx| {
                                check.write(cx, *is_for_all);
                                window.refresh();
                            }),
                    ),
            )
            // Enter without a focused button and Escape.
            .on_ok(move |_, window, cx| {
                skip_with_enter(window, cx);
                false
            })
            .on_cancel(move |_, window, cx| {
                skip_with_escape(window, cx);
                false
            })
            .footer(
                DialogFooter::new()
                    // The first button gets the focus.
                    .child(button("skip-file", "Skip", ExistsAnswer::Skip))
                    .child(button(
                        "keep-both-files",
                        "Keep both",
                        ExistsAnswer::KeepBoth,
                    ))
                    .child(button("replace-file", "Replace", ExistsAnswer::Replace).primary()),
            )
    });
    Some(dialog)
}

/// The size and the date, and whether it is the newer one.
fn describe(file: &Entry, other: &Entry) -> String {
    let date = match modified_text(file.modified) {
        date if date.is_empty() => None,
        date => Some(format!("{date} UTC")),
    };
    let is_newer = file.modified.cmp(&other.modified) == Ordering::Greater;
    let newer = (is_newer && other.modified.is_some()).then(|| "newer".to_owned());
    let parts = [Some(size_text(file.size)), date, newer];
    parts.into_iter().flatten().collect::<Vec<_>>().join(", ")
}

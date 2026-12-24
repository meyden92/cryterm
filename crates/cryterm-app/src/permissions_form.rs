use std::collections::BTreeSet;

use cryterm_files::{Entry, ModeChange};
use cryterm_ui::{ProductionMark, tokens};
use gpui_kit::{
    App, Context, DismissEvent, Entity, EventEmitter, IntoElement, Render, Role, SharedString,
    Subscription, TestSupportExt, Window,
    component::{
        checkbox::Checkbox,
        input::{Input, InputEvent, InputState},
    },
    div,
    prelude::*,
    px,
};

use crate::{
    file_list::is_folder,
    form_dialog::{DialogForm, OnResult},
    vault_form::problem,
};

/// The bits that the dialog shows.
const RIGHTS: u32 = 0o777;

const NO_NUMBER: &str = "The number needs three digits from 0 to 7, such as 644.";

/// Asks for new rights of some files.
pub(crate) struct PermissionsForm {
    /// Of all files, where they agree.
    rights: u32,
    /// Where they do not agree, and the user has not decided either.
    mixed: u32,
    /// What the user has decided.
    chosen: u32,
    number: Entity<InputState>,
    has_folder: bool,
    with_contents: bool,
    /// Whose the files are.
    owner: Option<String>,
    group: Option<String>,
    /// Other bits that some of them have, such as `setuid`.
    special: Vec<&'static str>,
    is_production: bool,
    problem: Option<&'static str>,
    on_change: OnResult<ModeChange>,
    _typing: Subscription,
}

impl PermissionsForm {
    pub fn new(
        entries: &[Entry],
        is_production: bool,
        on_change: impl Fn(ModeChange, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let modes = || entries.iter().map(|entry| entry.mode);
        // Nothing is known of a file whose rights the Host does not tell.
        let everywhere = modes().fold(RIGHTS, |all, mode| all & mode.unwrap_or(0));
        let somewhere = modes().fold(0, |any, mode| any | mode.unwrap_or(RIGHTS));
        let mixed = somewhere & !everywhere & RIGHTS;
        let special = [(0o4000, "setuid"), (0o2000, "setgid"), (0o1000, "sticky")];
        let special = special.into_iter().filter(|(bit, _)| {
            let mut modes = modes().flatten();
            modes.any(|mode| mode & bit != 0)
        });
        let number = number_text(everywhere, mixed);
        let number = cx.new(|cx| InputState::new(window, cx).default_value(number));
        Self {
            rights: everywhere,
            mixed,
            chosen: 0,
            has_folder: entries.iter().any(is_folder),
            with_contents: false,
            owner: in_common(entries.iter().map(|entry| &entry.owner)),
            group: in_common(entries.iter().map(|entry| &entry.group)),
            special: special.map(|(_, name)| name).collect(),
            is_production,
            problem: None,
            on_change: Box::new(on_change),
            _typing: cx.subscribe(&number, |form, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    form.follow_number(cx);
                }
            }),
            number,
        }
    }

    fn follow_number(&mut self, cx: &mut Context<Self>) {
        let text = self.number.read(cx).value();
        if *text == number_text(self.rights, self.mixed) {
            self.problem = None;
        } else if text.len() == 3
            && let Ok(rights) = u32::from_str_radix(&text, 8)
        {
            self.rights = rights;
            self.mixed = 0;
            self.chosen = RIGHTS;
            self.problem = None;
        } else {
            self.problem = Some(NO_NUMBER);
        }
        cx.notify();
    }

    fn choose(&mut self, bit: u32, is_set: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.rights = match is_set {
            true => self.rights | bit,
            false => self.rights & !bit,
        };
        self.mixed &= !bit;
        self.chosen |= bit;
        self.problem = None;
        let number = number_text(self.rights, self.mixed);
        self.number
            .update(cx, |field, cx| field.set_value(number, window, cx));
        cx.notify();
    }

    fn checkbox(
        &self,
        whose: &'static str,
        what: &'static str,
        bit: u32,
        cx: &Context<Self>,
    ) -> Checkbox {
        let label = format!("{whose}: {what}");
        Checkbox::new(SharedString::from(&label))
            .label(what)
            .accessibility_label(label)
            .checked(self.rights & bit != 0)
            .indeterminate(self.mixed & bit != 0)
            .on_change(cx.listener(move |form, is_set, window, cx| {
                form.choose(bit, *is_set, window, cx);
            }))
    }

    fn row(
        &self,
        whose: &'static str,
        name: Option<&str>,
        first_bit: u32,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let title = match name {
            Some(name) => format!("{whose} ({name})"),
            None => whose.to_owned(),
        };
        let boxes = [("Read", 0), ("Write", 1), ("Execute", 2)];
        let boxes = boxes.map(|(what, place)| {
            let checkbox = self.checkbox(whose, what, first_bit >> place, cx);
            div().w(px(90.)).flex_shrink_0().child(checkbox)
        });
        div()
            .flex()
            .items_center()
            .gap(tokens::SPACE_S)
            .child(div().flex_1().min_w_0().truncate().child(title))
            .children(boxes)
    }

    fn hint(id: &'static str, text: impl Into<SharedString>) -> impl IntoElement {
        let text = text.into();
        div()
            .id(id)
            .test_support()
            .role(Role::Status)
            .aria_label(text.clone())
            .text_size(tokens::FONT_SIZE_S)
            .text_color(tokens::TEXT_MUTED)
            .child(text)
    }
}

/// Empty as long as no number is right for all files.
fn number_text(rights: u32, mixed: u32) -> String {
    match mixed {
        0 => format!("{rights:03o}"),
        _ => String::new(),
    }
}

/// The name that all files have in common.
fn in_common<'a>(names: impl Iterator<Item = &'a Option<String>>) -> Option<String> {
    let names: BTreeSet<_> = names.collect();
    match names.into_iter().collect::<Vec<_>>().as_slice() {
        [Some(name)] => Some(name.clone()),
        _ => None,
    }
}

impl EventEmitter<DismissEvent> for PermissionsForm {}

impl DialogForm for PermissionsForm {
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_ready() {
            return;
        }
        if self.chosen != 0 {
            let change = ModeChange {
                mask: self.chosen,
                bits: self.rights,
                with_contents: self.with_contents,
            };
            (self.on_change)(change, window, cx);
        } else if self.with_contents {
            self.problem = Some("Change a box or type a number first.");
            return cx.notify();
        }
        cx.emit(DismissEvent);
    }

    fn is_ready(&self) -> bool {
        self.problem.is_none()
    }
}

impl Render for PermissionsForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let special = (!self.special.is_empty()).then(|| {
            Self::hint(
                "special-rights",
                format!("Stays as it is: {}.", self.special.join(", ")),
            )
        });
        let mixed = (self.mixed != 0).then(|| {
            Self::hint(
                "mixed-rights",
                "The files differ where there is a dash. Those rights stay unchanged.",
            )
        });
        let contents = self.has_folder.then(|| {
            Checkbox::new("with-contents")
                .label("Apply to everything in this folder")
                .checked(self.with_contents)
                .on_change(cx.listener(|form, with_contents, _, cx| {
                    form.with_contents = *with_contents;
                    form.follow_number(cx);
                }))
        });
        let about_contents = self.with_contents.then(|| {
            Self::hint(
                "about-contents",
                "Only what you change here is applied. Files stay non-executable unless they \
                 already are. Whoever can read a folder can also open it.",
            )
        });
        div()
            .flex()
            .flex_col()
            .gap(tokens::SPACE_M)
            .when(self.is_production, |form| {
                form.child(div().flex().child(ProductionMark::new("production")))
            })
            .child(self.row("Owner", self.owner.as_deref(), 0o400, cx))
            .child(self.row("Group", self.group.as_deref(), 0o040, cx))
            .child(self.row("Others", None, 0o004, cx))
            .children(mixed)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(tokens::SPACE_S)
                    .child("Number")
                    .child(
                        div()
                            .w(px(90.))
                            .child(Input::new(&self.number).id("mode").aria_label("Number")),
                    ),
            )
            .children(special)
            .children(contents)
            .children(about_contents)
            .children(self.problem.map(problem))
    }
}

//! What both devices of a Device Approval show.

use cryterm_sync::{EndOfApproval, SyncError};
use cryterm_ui::tokens;
use cryterm_vault::ComparisonNumber;
use gpui_kit::{
    App, ClickEvent, FontWeight, IntoElement, Role, TestSupportExt, Window,
    component::button::{Button, ButtonVariants},
    div,
    prelude::*,
};

use crate::sync_texts::{TURNED_DOWN, why_not_signed_in};

/// Asks whether the other device shows the same number.
pub(crate) fn comparison(
    number: ComparisonNumber,
    on_same: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_other: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let number = number.to_string();
    div()
        .flex()
        .flex_col()
        .gap(tokens::SPACE_M)
        .child("Does the other device show the same number?")
        .child(
            div()
                .id("comparison-number")
                .test_support()
                .role(Role::Label)
                .aria_label(number.clone())
                .text_size(tokens::FONT_SIZE_XL)
                .font_weight(FontWeight::SEMIBOLD)
                .child(number),
        )
        .child(
            div()
                .flex()
                .gap(tokens::SPACE_S)
                .child(
                    Button::new("numbers-differ")
                        .label("They don't match")
                        .on_click(on_other),
                )
                .child(
                    Button::new("numbers-match")
                        .primary()
                        .label("They match")
                        .on_click(on_same),
                ),
        )
}

pub(crate) fn why_not_approved(reason: EndOfApproval) -> &'static str {
    match reason {
        EndOfApproval::Declined => {
            "The device is not approved, because the numbers did not match. If that happens \
             again, somebody may be between your devices and the sync server."
        }
        EndOfApproval::DeclinedThere => "The other device has ended the approval.",
        EndOfApproval::Expired => "The approval took longer than 10 minutes.",
        EndOfApproval::Taken => "Another device of yours has answered already. Go on there.",
        EndOfApproval::Tampered => {
            "The approval has ended, because something between the devices has changed a message."
        }
        EndOfApproval::Locked => "The approval has ended, because the vault was locked.",
        EndOfApproval::Failed(SyncError::Refused(_)) => TURNED_DOWN,
        EndOfApproval::Failed(error) => why_not_signed_in(error),
    }
}

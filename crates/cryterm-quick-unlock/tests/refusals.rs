//! What it refuses without a dialog. The dialogs of the system, and with them
//! sealing and opening, can only be tried by hand.

use cryterm_quick_unlock::{Question, QuickUnlockError};

#[test]
#[cfg(target_os = "macos")]
fn never_opens_a_damaged_envelope() {
    for envelope in [&[][..], &[0; 34], &[0xff; 700]] {
        let refused = Question::default().open(envelope, "test").unwrap_err();
        assert_eq!(refused, QuickUnlockError::Invalidated);
    }
}

#[test]
#[cfg(not(target_os = "macos"))]
fn is_not_supported_on_other_systems() {
    use cryterm_quick_unlock::{Availability, availability, seal};

    assert_eq!(availability(), Availability::Unsupported);
    assert_eq!(seal(&[0; 32]), Err(QuickUnlockError::Unavailable));
    let refused = Question::default().open(&[], "test").unwrap_err();
    assert_eq!(refused, QuickUnlockError::Unavailable);
}

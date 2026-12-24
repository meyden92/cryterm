//! Shows the dialog of the system, so it only runs by hand, on a Mac with Touch ID.
//! Nobody has to touch the sensor: `cargo test --package cryterm-quick-unlock -- --ignored`
#![cfg(target_os = "macos")]

use std::{
    thread,
    time::{Duration, Instant},
};

use cryterm_quick_unlock::{Question, QuickUnlockError, seal};

const REASON: &str = "test itself. Do not touch the sensor";

#[test]
#[ignore = "shows the dialog of Touch ID"]
fn closes_the_dialog_of_a_withdrawn_question() {
    let envelope = seal(&[7; 32]).unwrap();
    // The second one would have to wait for a dialog that stays open.
    for _ in 0..2 {
        let question = Question::default();
        thread::scope(|scope| {
            let asked = scope.spawn(|| {
                let answer = question.open(&envelope, REASON).map(drop);
                (answer, Instant::now())
            });
            thread::sleep(Duration::from_secs(2));
            assert!(!asked.is_finished(), "nobody was asked");
            let withdrawn = Instant::now();
            question.withdraw();
            let (answer, answered) = asked.join().unwrap();
            assert_eq!(answer, Err(QuickUnlockError::Cancelled));
            assert!(answered - withdrawn < Duration::from_secs(1));
        });
    }
}

#[test]
#[ignore = "takes a Secure Enclave"]
fn never_asks_a_question_that_was_withdrawn_before() {
    let envelope = seal(&[7; 32]).unwrap();
    let question = Question::default();
    question.withdraw();
    let started = Instant::now();
    let answer = question.open(&envelope, REASON).map(drop);
    assert_eq!(answer, Err(QuickUnlockError::Cancelled));
    assert!(started.elapsed() < Duration::from_secs(1));
}

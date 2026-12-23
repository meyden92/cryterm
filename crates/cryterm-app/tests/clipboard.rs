//! Secrets in the clipboard. No test touches the real one.

mod support;

use std::time::Duration;

use cryterm_app::SecretClipboard;
use cryterm_vault::SecretText;
use gpui_kit::{BorrowAppContext, TestAppContext};
use support::session::Window;

const SECRET: &str = "invented secret";

fn copy(window: &mut Window, secret: &str) {
    let secret = SecretText::new(secret.to_owned());
    window.secret_clipboard(|clipboard, cx| clipboard.copy(secret, cx));
}

#[gpui_kit::test]
async fn clears_a_secret_30_seconds_after_it_was_copied(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), None, cx).await;
    let clipboard = window.clipboard.clone();
    copy(&mut window, "an older secret");
    window.advance_clock(Duration::from_secs(20));
    copy(&mut window, SECRET);
    assert_eq!(clipboard.text().as_deref(), Some(SECRET));
    window.advance_clock(Duration::from_secs(29));
    assert_eq!(clipboard.text().as_deref(), Some(SECRET));
    window.advance_clock(Duration::from_secs(1));
    assert_eq!(clipboard.text(), None);
}

#[gpui_kit::test]
async fn clears_a_secret_when_it_locks(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), None, cx).await;
    copy(&mut window, SECRET);
    window.press_lock();
    assert_eq!(window.clipboard.text(), None);
}

/// Even if it was copied just now.
#[gpui_kit::test]
async fn clears_a_secret_when_it_quits(cx: &mut TestAppContext) {
    for closes_first in [false, true] {
        let mut window = Window::open_with(Vec::new(), None, cx).await;
        let clipboard = window.clipboard.clone();
        let secret = SecretText::new(SECRET.to_owned());
        window.update(|_, cx| {
            cx.update_global::<SecretClipboard, _>(|clipboard, cx| clipboard.copy(secret, cx));
        });
        match closes_first {
            false => window.quit(),
            true => window.close_and_quit(),
        }
        assert_eq!(clipboard.text(), None);
        cx.update(|cx| cx.clear_key_bindings());
    }
}

#[gpui_kit::test]
async fn leaves_alone_what_the_user_has_copied_since(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), None, cx).await;
    let clipboard = window.clipboard.clone();
    let copied = || clipboard.text().as_deref() == Some("something else");
    copy(&mut window, SECRET);
    clipboard.copy_elsewhere("something else");
    window.advance_clock(Duration::from_secs(30));
    assert!(copied());

    copy(&mut window, SECRET);
    clipboard.copy_elsewhere("something else");
    window.press_lock();
    assert!(copied());

    window.unlock();
    copy(&mut window, SECRET);
    clipboard.copy_elsewhere("something else");
    window.quit();
    assert!(copied());
}

#[gpui_kit::test]
async fn clears_a_secret_that_was_pasted_only_if_it_is_still_there(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), None, cx).await;
    let clipboard = window.clipboard.clone();
    let clear_if = |window: &mut Window| {
        let pasted = SecretText::new("first line\nsecond line\n".to_owned());
        window.secret_clipboard(|clipboard, cx| clipboard.clear_if(&pasted, cx));
    };
    clipboard.copy_elsewhere("first line");
    clear_if(&mut window);
    assert_eq!(clipboard.text().as_deref(), Some("first line"));
    // As Windows ends the lines.
    clipboard.copy_elsewhere("first line\r\nsecond line\r\n");
    clear_if(&mut window);
    assert_eq!(clipboard.text(), None);
}

#[gpui_kit::test]
async fn tells_when_the_clipboard_cannot_be_reached(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), None, cx).await;
    let clipboard = window.clipboard.clone();
    clipboard.set_unreachable(true);
    copy(&mut window, SECRET);
    let not_copied = "Nothing was copied. The clipboard cannot be reached.";
    let notice = |window: &mut Window| window.label("clipboard-notice");
    assert_eq!(notice(&mut window).as_deref(), Some(not_copied));
    window.click("dismiss-clipboard-notice");
    assert_eq!(notice(&mut window), None);

    clipboard.set_unreachable(false);
    copy(&mut window, SECRET);
    clipboard.set_unreachable(true);
    window.advance_clock(Duration::from_secs(30));
    let not_cleared = "A secret may still be in the clipboard, which cannot be reached. \
                       Copy something else to replace it.";
    assert_eq!(notice(&mut window).as_deref(), Some(not_cleared));

    // The lock screen tells it as well.
    window.press_lock();
    assert_eq!(notice(&mut window).as_deref(), Some(not_cleared));
    window.unlock();
    clipboard.set_unreachable(false);
    window.press_lock();
    assert_eq!(notice(&mut window), None);
    assert_eq!(clipboard.text(), None);
}

#[gpui_kit::test]
async fn leaves_no_secret_behind_when_copying_fails(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), None, cx).await;
    let clipboard = window.clipboard.clone();
    clipboard.fail_after_copying();
    copy(&mut window, SECRET);
    assert!(window.is_there("clipboard-notice"));
    assert_eq!(clipboard.text(), None);
}

#[gpui_kit::test]
async fn gives_a_secret_no_more_time_when_the_next_copy_fails(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), None, cx).await;
    let clipboard = window.clipboard.clone();
    copy(&mut window, SECRET);
    window.advance_clock(Duration::from_secs(20));
    clipboard.set_unreachable(true);
    copy(&mut window, "another secret");
    clipboard.set_unreachable(false);
    window.advance_clock(Duration::from_secs(10));
    assert_eq!(clipboard.text(), None);
}

//! The frame of the main window, without a Session.

mod support;

use gpui_kit::{TestAppContext, test::TestWindowExt};
use support::session::Window;

#[gpui_kit::test]
async fn shows_the_empty_state_when_there_are_no_hosts(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    assert_eq!(window.tabs(), [("Vault".to_owned(), None)]);
    assert_eq!(window.shown_tab(), "Vault");
    assert_eq!(window.shown_area(), "Hosts");
    window.update(|window, _| {
        let empty_state = window.find("no-hosts");
        assert!(empty_state.visible());
        assert_eq!(empty_state.label(), Some("No hosts yet"));
        assert_eq!(
            empty_state.description(),
            Some("Add the first one to connect to it.")
        );
    });
}

#[gpui_kit::test]
async fn leads_to_every_area(cx: &mut TestAppContext) {
    let mut window = Window::open_with(Vec::new(), cx).await;
    window.click_area("Snippets");
    assert_eq!(window.label("no-snippets").unwrap(), "No snippets yet");
    window.click_area("Files");
    assert_eq!(window.shown_area(), "Files");
    assert_eq!(window.label("no-hosts"), None);
    window.click_area("Hosts");
    assert_eq!(window.label("no-hosts"), Some("No hosts yet".to_owned()));
}

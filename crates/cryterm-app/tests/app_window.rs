use gpui_kit::{AppContext, TestAppContext, test::TestWindowExt};

#[gpui_kit::test]
async fn shows_the_empty_state_when_no_host_is_selected(cx: &mut TestAppContext) {
    cx.update(cryterm_app::init);
    let window = cx
        .update(cryterm_app::open_main_window)
        .await
        .expect("open the main window");

    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let empty_state = window.find("empty-state");
        assert!(empty_state.visible());
        assert_eq!(empty_state.label(), Some("No host selected"));
        assert_eq!(
            empty_state.description(),
            Some("Start CryTerm with --host, --user and --identity.")
        );
    })
    .expect("the main window is open");
}

#[test]
fn proves_that_a_failing_test_turns_the_ci_red()   { panic!("temporary, reverted right after"); }

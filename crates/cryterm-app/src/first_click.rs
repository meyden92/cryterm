use gpui_kit::{App, ClickEvent, Window};

/// Runs the handler for the first of several clicks in a row only. It changes
/// what the window shows, so the others were meant for what was here before.
pub fn first_click(
    handler: impl Fn(&mut Window, &mut App) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    move |click, window, cx| {
        // The system counts, and macOS may report 0 when the button was held down
        // for a while.
        if click.click_count() <= 1 {
            handler(window, cx);
        }
    }
}

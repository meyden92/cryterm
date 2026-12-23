use gpui_kit::{App, Global, Window, component::WindowExt};
use tokio::sync::watch;

/// Wakes what waits for the dialogs of the window to be closed. GPUI Kit tells
/// nobody, but it draws the window again.
#[derive(Default)]
struct ClosedDialogs(watch::Sender<()>);

impl Global for ClosedDialogs {}

/// Changes with every frame that shows no dialog. Whoever waits then looks whether
/// one has been opened since.
pub(crate) fn closed_dialogs(cx: &mut App) -> watch::Receiver<()> {
    cx.default_global::<ClosedDialogs>().0.subscribe()
}

/// The window calls this for every frame, so whoever closes a dialog does not have
/// to think of it.
pub(crate) fn look_for_dialogs(window: &mut Window, cx: &mut App) {
    if !window.has_active_dialog(cx) {
        cx.default_global::<ClosedDialogs>().0.send_replace(());
    }
}

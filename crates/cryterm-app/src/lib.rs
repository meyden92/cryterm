//! The CryTerm desktop app.

mod app_window;

pub use app_window::AppWindow;

use gpui_kit::{
    App, AppContext, Task, TitlebarOptions, WindowBounds, WindowHandle, WindowOptions, base::Root,
    px, size,
};

/// Registers the GPUI Kit components. Call it once, before opening a window.
pub fn init(cx: &mut App) {
    gpui_kit::init(cx);
}

/// Opens the main window with [`AppWindow`] as its content.
///
/// GPUI opens windows on a later turn of the event loop, so the result is a
/// task. Dropping it while it is pending cancels the request.
pub fn open_main_window(cx: &mut App) -> Task<anyhow::Result<WindowHandle<Root>>> {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(1000.), px(650.)), cx)),
        window_min_size: Some(size(px(400.), px(300.))),
        titlebar: Some(TitlebarOptions {
            title: Some("CryTerm".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    cx.open_window(options, |window, cx| {
        let app_window = cx.new(|cx| AppWindow::new(window, cx));
        cx.new(|cx| Root::new(app_window, window, cx))
    })
}

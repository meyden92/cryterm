use std::time::{Duration, Instant};

use gpui_kit::App;

use crate::SessionPane;

/// Tells how long the Session has been connected, if it is.
pub fn live_for(pane: &SessionPane, cx: &App) -> Option<String> {
    Some(live_since(pane.connected_since()?, cx))
}

pub(crate) fn live_since(since: Instant, cx: &App) -> String {
    let elapsed = cx.background_executor().now().duration_since(since);
    format!("Live for {}", running_time(elapsed))
}

/// How long something has been going on, to the minute, such as "2 h 14 min".
pub(crate) fn running_time(elapsed: Duration) -> String {
    let minutes = elapsed.as_secs() / 60;
    match (minutes / 60, minutes % 60) {
        (0, 0) => "less than 1 min".to_owned(),
        (0, minutes) => format!("{minutes} min"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    }
}

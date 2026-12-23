use cryterm_terminal::MonitorElement;
use cryterm_ui::MonitorTile;
use gpui_kit::{App, Entity};

use crate::{SessionTab, Sessions, running_time::live_for};

/// The tile of a Session, which leads to its tab. Only a connected one has it.
pub fn monitor_tile(
    tab: &Entity<SessionTab>,
    sessions: &Entity<Sessions>,
    cx: &App,
) -> Option<MonitorTile> {
    let id = tab.entity_id();
    let session = tab.read(cx);
    let picture = MonitorElement::new(session.monitor()?.clone());
    let sessions = sessions.clone();
    let tile = MonitorTile::new(
        ("monitor", id),
        session.title(),
        live_for(session, cx)?,
        picture,
    )
    .on_click(move |click, window, cx| {
        // The second click of a double click was meant for the tile that was
        // here before the first one.
        if click.click_count() > 1 {
            return;
        }
        sessions.update(cx, |sessions, cx| sessions.show(Some(id), window, cx));
    });
    Some(tile)
}

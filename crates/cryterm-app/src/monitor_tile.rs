use cryterm_terminal::MonitorElement;
use cryterm_ui::MonitorTile;
use gpui_kit::{App, Entity};

use crate::{SessionPane, Sessions, first_click::first_click, running_time::live_for};

/// The tile of a Session, which leads to its terminal. Only a connected one has it.
pub fn monitor_tile(
    pane: &Entity<SessionPane>,
    sessions: &Entity<Sessions>,
    cx: &App,
) -> Option<MonitorTile> {
    let id = pane.entity_id();
    let session = pane.read(cx);
    let picture = MonitorElement::new(session.monitor()?.clone());
    let sessions = sessions.clone();
    let tile = MonitorTile::new(
        ("monitor", id),
        session.title(),
        live_for(session, cx)?,
        picture,
    )
    .production(session.is_production(cx))
    .on_click(first_click(move |window, cx| {
        sessions.update(cx, |sessions, cx| sessions.show_terminal(id, window, cx));
    }));
    Some(tile)
}

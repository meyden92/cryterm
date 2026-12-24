use std::{mem, rc::Rc};

use cryterm_ssh::{FilesHandle, ForwardHandle, SessionHandle};
use gpui_kit::{App, Global};

/// Every connection to a Host that is not over yet. The app quits after its window and
/// with it their owners are gone, but still has to say goodbye to the Hosts.
#[derive(Default)]
struct OpenConnections(Vec<OpenConnection>);

impl Global for OpenConnections {}

pub(crate) enum OpenConnection {
    Session(Rc<SessionHandle>),
    PortForward(Rc<ForwardHandle>),
    Files(FilesHandle),
}

impl OpenConnection {
    fn is_ended(&self) -> bool {
        match self {
            Self::Session(session) => session.is_ended(),
            Self::PortForward(forward) => forward.is_ended(),
            Self::Files(files) => files.is_ended(),
        }
    }

    fn close(&self) {
        match self {
            Self::Session(session) => session.close(),
            Self::PortForward(forward) => forward.stop(),
            Self::Files(files) => files.close(),
        }
    }

    async fn ended(&self) {
        match self {
            Self::Session(session) => session.ended().await,
            Self::PortForward(forward) => forward.ended().await,
            Self::Files(files) => files.ended().await,
        }
    }
}

/// Lets [`end_all`] end the connection.
pub(crate) fn remember(connection: OpenConnection, cx: &mut App) {
    let open = &mut cx.default_global::<OpenConnections>().0;
    open.retain(|connection| !connection.is_ended());
    open.push(connection);
}

/// Ends all connections and waits until the Hosts have been told.
pub(crate) fn end_all(cx: &mut App) -> impl Future<Output = ()> + use<> {
    let connections = mem::take(&mut cx.default_global::<OpenConnections>().0);
    for connection in &connections {
        connection.close();
    }
    async move {
        for connection in connections {
            connection.ended().await;
        }
    }
}

use std::{mem, pin::Pin, rc::Rc};

use cryterm_ssh::{FilesHandle, SessionHandle};
use gpui_kit::{App, Global};

/// Every connection to a Host that is not over yet, no matter what for. The app quits
/// after its window and with it the owners are gone, but still has to say goodbye to
/// the Hosts.
#[derive(Default)]
struct OpenConnections(Vec<Rc<dyn Connection>>);

impl Global for OpenConnections {}

pub(crate) trait Connection {
    fn close(&self);
    fn is_ended(&self) -> bool;
    /// Resolves once the Host has been told.
    fn ended(&self) -> Pin<Box<dyn Future<Output = ()>>>;
}

impl Connection for SessionHandle {
    fn close(&self) {
        self.close();
    }

    fn is_ended(&self) -> bool {
        self.is_ended()
    }

    fn ended(&self) -> Pin<Box<dyn Future<Output = ()>>> {
        Box::pin(self.ended())
    }
}

impl Connection for FilesHandle {
    fn close(&self) {
        self.close();
    }

    fn is_ended(&self) -> bool {
        self.is_ended()
    }

    fn ended(&self) -> Pin<Box<dyn Future<Output = ()>>> {
        Box::pin(self.ended())
    }
}

/// Lets [`end_all`] know of the connection. Its owner still has to close it.
pub(crate) fn remember(connection: Rc<dyn Connection>, cx: &mut App) {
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

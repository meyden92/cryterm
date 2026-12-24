use std::{cell::RefCell, collections::VecDeque, rc::Rc};

use gpui_kit::{App, Global, Task};
use tokio::sync::oneshot;

/// How many connections may be set up at once. `sshd` turns some away by chance if there
/// are ten that have not logged in yet, and others may connect to the same Host.
const PLACES: usize = 4;

/// Lets only a few connections to Hosts be set up at the same time, no matter what for.
/// There is one queue for the whole app.
#[derive(Clone, Default)]
pub struct ConnectionQueue(Rc<RefCell<Queue>>);

/// Who has begun a connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// The user, who watches. Comes before all that is automatic.
    ByHand,
    Automatic,
}

#[derive(Default)]
struct Queue {
    taken: usize,
    /// Each in the order in which they have come. Nobody waits while there is a free
    /// place, except those who have given up since.
    by_hand: VecDeque<oneshot::Sender<Place>>,
    automatic: VecDeque<oneshot::Sender<Place>>,
}

/// Entitles to set up one connection. Is free again when it drops.
pub struct Place(ConnectionQueue);

impl ConnectionQueue {
    /// Dropping the task leaves the queue.
    pub fn wait(start: Start, cx: &mut App) -> Task<Place> {
        let queue = cx.default_global::<Self>().clone();
        let (sender, place) = oneshot::channel();
        {
            let mut queue = queue.0.borrow_mut();
            match start {
                Start::ByHand => queue.by_hand.push_back(sender),
                Start::Automatic => queue.automatic.push_back(sender),
            }
        }
        queue.fill();
        cx.spawn(async move |_| place.await.expect("the queue drops nobody who waits"))
    }

    /// Gives the free places to those who wait.
    fn fill(&self) {
        loop {
            // Its own statement, because a place that comes back needs the queue.
            let next = self.0.borrow_mut().next();
            let Some(next) = next else {
                return;
            };
            // Comes back at once if nobody waits for it any more.
            let _ = next.send(Place(self.clone()));
        }
    }
}

impl Queue {
    /// Takes a place for whoever is next.
    fn next(&mut self) -> Option<oneshot::Sender<Place>> {
        if self.taken == PLACES {
            return None;
        }
        let next = self.by_hand.pop_front();
        let next = next.or_else(|| self.automatic.pop_front())?;
        self.taken += 1;
        Some(next)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.0.0.borrow_mut().taken -= 1;
        self.0.fill();
    }
}

impl Global for ConnectionQueue {}

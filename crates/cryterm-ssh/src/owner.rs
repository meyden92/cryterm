use std::time::Duration;

use tokio::{
    select,
    sync::{mpsc, oneshot, watch},
    time::{error::Elapsed, timeout},
};

use crate::{SessionEvent, Stop};

/// How long the Host may take to check an answer. It may wait for something in
/// turn, such as a tap on a phone. OpenSSH allows as much for the whole login.
const CHECK_TIMEOUT: Duration = Duration::from_secs(120);

/// Asks the owner of a session while it connects.
#[derive(Clone)]
pub(crate) struct Owner {
    /// Which Host the questions are about.
    pub(crate) stop: Stop,
    pub(crate) events: mpsc::Sender<SessionEvent>,
    /// Whether the owner is being asked, or the Host checks the answer. Neither
    /// counts as time for connecting.
    pub(crate) asking: watch::Sender<bool>,
}

impl Owner {
    /// Waits for the answer to `question`, which is `None` when the owner does not
    /// give one. Fails when `hung_up` tells first that the Host is gone.
    pub(crate) async fn ask<A, E>(
        &self,
        question: SessionEvent,
        answer: oneshot::Receiver<A>,
        hung_up: impl Future<Output = E>,
    ) -> Result<Option<A>, E> {
        self.asking.send_replace(true);
        // Without a receiver the question is dropped, which means no answer.
        let _ = self.events.send(question).await;
        let answer = select! {
            answer = answer => answer.ok(),
            error = hung_up => return Err(error),
        };
        self.asking.send_replace(false);
        Ok(answer)
    }

    /// Waits for what the Host makes of an answer of the owner.
    pub(crate) async fn check<T>(&self, result: impl Future<Output = T>) -> Result<T, Elapsed> {
        self.asking.send_replace(true);
        let result = timeout(CHECK_TIMEOUT, result).await;
        self.asking.send_replace(false);
        result
    }
}

use tokio::{
    select,
    sync::{mpsc, oneshot, watch},
};

use crate::SessionEvent;

/// Asks the owner of a session while it connects.
#[derive(Clone)]
pub(crate) struct Owner {
    pub(crate) events: mpsc::Sender<SessionEvent>,
    /// Whether an answer is being waited for, which does not count as time for
    /// connecting.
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
}

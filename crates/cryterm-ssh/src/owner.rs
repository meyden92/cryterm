use std::{pin::Pin, sync::Arc, time::Duration};

use tokio::{
    select,
    sync::{mpsc, oneshot, watch},
    time::{error::Elapsed, timeout},
};

use crate::{HostKeyPrompt, LoginPrompt, Stop};

/// How long the Host may take to check an answer. It may wait for something in
/// turn, such as a tap on a phone. OpenSSH allows as much for the whole login.
const CHECK_TIMEOUT: Duration = Duration::from_secs(120);

pub(crate) enum Question {
    HostKey(HostKeyPrompt),
    Login(LoginPrompt),
}

/// Takes questions to the owner, as events of whatever is being connected.
pub(crate) trait AsksOwner: Send + Sync {
    /// Without an owner the question is dropped, which means no answer.
    fn ask(&self, stop: Stop, question: Question) -> Pin<Box<dyn Future<Output = ()> + Send + '_>>;
}

impl<E: From<(Stop, Question)> + Send> AsksOwner for mpsc::Sender<E> {
    fn ask(&self, stop: Stop, question: Question) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            let _ = self.send((stop, question).into()).await;
        })
    }
}

/// Asks the owner of a connection while it is made.
#[derive(Clone)]
pub(crate) struct Owner {
    /// Which Host the questions are about.
    pub(crate) stop: Stop,
    pub(crate) asks: Arc<dyn AsksOwner>,
    /// Whether the owner is being asked, or the Host checks the answer. Neither
    /// counts as time for connecting.
    pub(crate) asking: watch::Sender<bool>,
}

impl Owner {
    /// Waits for the answer to `question`, which is `None` when the owner does not
    /// give one. Fails when `hung_up` tells first that the Host is gone.
    pub(crate) async fn ask<A, E>(
        &self,
        question: Question,
        answer: oneshot::Receiver<A>,
        hung_up: impl Future<Output = E>,
    ) -> Result<Option<A>, E> {
        self.asking.send_replace(true);
        self.asks.ask(self.stop, question).await;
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

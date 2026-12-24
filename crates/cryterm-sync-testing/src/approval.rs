use std::time::Duration;

use cryterm_sync::{
    ApprovalQuestion, ApprovalRequest, EndOfApproval, JoinQuestion, approve, is_open, join,
};
use cryterm_vault::JoinedKey;
use tokio::{sync::oneshot, task::JoinHandle, time::timeout};

use crate::{NewTestDevice, TestDevice};

/// How long the other device may need to learn something.
const SOON: Duration = Duration::from_secs(5);

/// One device in a Device Approval that is under way.
pub struct TestApproval<Q, T> {
    question: oneshot::Receiver<Q>,
    answer: Option<oneshot::Sender<bool>>,
    pub result: JoinHandle<Result<T, EndOfApproval>>,
}

impl<Q, T> TestApproval<Q, T> {
    /// What the user has to compare. `None` if the approval ends before.
    pub async fn question(&mut self) -> Option<Q> {
        let question = timeout(SOON, &mut self.question).await;
        question.expect("it comes soon").ok()
    }

    pub fn question_now(&mut self) -> Option<Q> {
        self.question.try_recv().ok()
    }

    pub fn answer(&mut self, is_the_same: bool) {
        let answer = self.answer.take().expect("it is the first");
        answer.send(is_the_same).expect("somebody waits for it");
    }

    pub async fn result(self) -> Result<T, EndOfApproval> {
        let result = timeout(SOON, self.result).await;
        result.expect("it ends soon").unwrap()
    }
}

impl NewTestDevice {
    pub fn join(&self) -> TestApproval<JoinQuestion, JoinedKey> {
        let (question, asked) = oneshot::channel();
        let (answer, answered) = oneshot::channel();
        TestApproval {
            question: asked,
            answer: Some(answer),
            result: tokio::spawn(join(self.join.clone(), question, answered)),
        }
    }
}

impl TestDevice {
    /// Waits until the device knows of a new one that nobody has answered yet.
    pub async fn request(&mut self) -> ApprovalRequest {
        let open = async {
            loop {
                let request = self.requests.recv().await.expect("the sync runs");
                if is_open(self.access(), request).await {
                    break request;
                }
            }
        };
        timeout(SOON, open).await.expect("it learns of it")
    }

    pub fn approve(&self, request: ApprovalRequest) -> TestApproval<ApprovalQuestion, ()> {
        let (question, asked) = oneshot::channel();
        let (answer, answered) = oneshot::channel();
        TestApproval {
            question: asked,
            answer: Some(answer),
            result: tokio::spawn(approve(self.access(), request, question, answered)),
        }
    }
}

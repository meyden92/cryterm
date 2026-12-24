use std::sync::LazyLock;

use tokio::{
    runtime::{self, Runtime},
    task::JoinSet,
};

/// The only Tokio runtime of the app. Its threads carry all sessions, so there is
/// nothing but network on them. It is never shut down, because that would wait for a
/// name lookup that is still running.
pub(crate) static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| {
    runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("the system can start threads")
});

/// Runs `future` on the runtime until it is finished or the result is dropped, which
/// can be awaited anywhere.
pub(crate) fn spawn<T: Send + 'static>(
    future: impl Future<Output = T> + Send + 'static,
) -> impl Future<Output = T> {
    let mut tasks = JoinSet::new();
    tasks.spawn_on(future, RUNTIME.handle());
    async move {
        let finished = tasks.join_next().await.expect("there is one");
        finished.expect("the task does not panic")
    }
}

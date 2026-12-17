//! Bounded blocking work with independently delivered completions.

use std::sync::Arc;
use tokio::{
    runtime::Handle,
    sync::{Semaphore, mpsc},
    task::JoinError,
};
use tracing::Span;

pub struct Completion<K, T> {
    pub key: K,
    pub parent: Span,
    pub result: Result<T, JoinError>,
}

pub struct ParallelJobs<K, T> {
    sender: mpsc::Sender<Completion<K, T>>,
    results: mpsc::Receiver<Completion<K, T>>,
    workers: Arc<Semaphore>,
}

impl<K: Send + 'static, T: Send + 'static> ParallelJobs<K, T> {
    pub fn new(capacity: usize, concurrency: usize) -> Self {
        let (sender, results) = mpsc::channel(capacity);
        Self {
            sender,
            results,
            workers: Arc::new(Semaphore::new(concurrency)),
        }
    }

    /// A reserved completion slot bounds queued, running and completed work together.
    pub fn submit(
        &self,
        runtime: &Handle,
        key: K,
        job: impl FnOnce() -> T + Send + 'static,
    ) -> bool {
        let sender = self.sender.clone();
        let Ok(completion) = sender.clone().try_reserve_owned() else {
            return false;
        };
        let workers = Arc::clone(&self.workers);
        let parent = Span::current();
        runtime.spawn(async move {
            let Ok(worker) = workers.acquire_owned().await else {
                return;
            };
            if sender.is_closed() {
                return;
            }
            let job_parent = parent.clone();
            let result = tokio::task::spawn_blocking(move || {
                let _worker = worker;
                job_parent.in_scope(job)
            })
            .await;
            completion.send(Completion {
                key,
                parent,
                result,
            });
        });
        true
    }

    pub async fn recv(&mut self) -> Option<Completion<K, T>> {
        self.results.recv().await
    }

    pub fn try_recv(&mut self) -> Option<Completion<K, T>> {
        self.results.try_recv().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use wot_screenplay::Actor;

    #[tokio::test]
    async fn blocked_work_does_not_delay_other_completions_or_bypass_capacity() {
        let mut scheduler = Actor::named("Scheduler").who_can(ParallelJobs::new(2, 2));
        let runtime = Handle::current();
        let (started, starting) = tokio::sync::oneshot::channel();
        let (release, blocked) = std::sync::mpsc::channel::<()>();
        assert!(
            scheduler.attempts_to(|jobs| jobs.submit(&runtime, 1, move || {
                started.send(()).unwrap();
                let _ = blocked.recv_timeout(Duration::from_secs(5));
            }))
        );
        starting.await.unwrap();
        assert!(scheduler.attempts_to(|jobs| jobs.submit(&runtime, 2, || ())));
        assert!(!scheduler.attempts_to(|jobs| jobs.submit(&runtime, 3, || ())));
        let second = tokio::time::timeout(
            Duration::from_secs(2),
            scheduler.attempts_to(ParallelJobs::recv),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(second.key, 2);
        second.result.unwrap();

        drop(release);
        let first = scheduler.attempts_to(ParallelJobs::recv).await.unwrap();
        assert_eq!(first.key, 1);
        first.result.unwrap();
    }
}

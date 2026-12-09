//! Owns the bounded mailbox for arena preparation and keeps map loads off the tick task.

use super::worker::BattleQueueError;
use crate::contract::{
    BattleEntityIds, BattleLaunch, BattleLaunchRejection, BattlePreparationId, PreparedBattle,
};
use anyhow::Result;
use tokio::{runtime::Handle, sync::mpsc, task::JoinHandle};
use tracing::Span;

const REQUEST_CAPACITY: usize = 8;
const RESULT_CAPACITY: usize = 8;

struct Request {
    id: BattlePreparationId,
    roster: Box<dyn FnOnce() -> Result<BattleLaunch> + Send>,
    entity_ids: Vec<BattleEntityIds>,
    parent: Span,
}

pub enum BattlePreparation {
    Ready(Box<PreparedBattle>),
    Rejected(BattleLaunchRejection),
}

pub struct BattlePrepared {
    pub request: BattlePreparationId,
    pub result: Result<BattlePreparation>,
}

pub(super) struct PreparationWorker {
    requests: mpsc::Sender<Request>,
    results: mpsc::Receiver<BattlePrepared>,
    task: JoinHandle<()>,
    last_id: u64,
}

impl PreparationWorker {
    pub(super) fn spawn(
        runtime: &Handle,
        mut prepare: impl FnMut(BattleLaunch, Vec<BattleEntityIds>) -> Result<BattlePreparation>
        + Send
        + 'static,
    ) -> Self {
        let (requests, mut inbox) = mpsc::channel::<Request>(REQUEST_CAPACITY);
        let (outbox, results) = mpsc::channel(RESULT_CAPACITY);
        let task = runtime.spawn_blocking(move || {
            while !outbox.is_closed()
                && let Some(request) = inbox.blocking_recv()
            {
                let result = request
                    .parent
                    .in_scope(|| prepare((request.roster)()?, request.entity_ids));
                if outbox
                    .blocking_send(BattlePrepared {
                        request: request.id,
                        result,
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            requests,
            results,
            task,
            last_id: 0,
        }
    }

    pub(super) fn submit(
        &mut self,
        roster: impl FnOnce() -> Result<BattleLaunch> + Send + 'static,
        entity_ids: Vec<BattleEntityIds>,
    ) -> Result<BattlePreparationId, BattleQueueError> {
        let next = self
            .last_id
            .checked_add(1)
            .ok_or(BattleQueueError::Closed)?;
        let id = BattlePreparationId(next);
        self.requests.try_send(Request {
            id,
            roster: Box::new(roster),
            entity_ids,
            parent: Span::current(),
        })?;
        self.last_id = next;
        Ok(id)
    }

    pub(super) fn try_prepared(&mut self) -> Option<BattlePrepared> {
        self.results.try_recv().ok()
    }

    pub(super) fn is_stopped(&self) -> bool {
        self.requests.is_closed() && self.results.is_empty()
    }

    pub(super) fn close(self) -> JoinHandle<()> {
        drop(self.requests);
        drop(self.results);
        self.task
    }
}

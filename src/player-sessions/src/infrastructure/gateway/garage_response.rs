use super::{
    Account, ClientKey, Completion, EntityKey, FAILURE, Gateway, Pickle, SUCCESS, TracedCompletion,
};
use std::fmt::Display;
use std::sync::mpsc::SyncSender;
use tokio::sync::OwnedSemaphorePermit;
use wot_accounts::contract::garage::GarageWrite;

pub(super) struct GarageCommandCompletion<E> {
    pub client: ClientKey,
    pub account_id: i64,
    pub request_id: i16,
    pub result: anyhow::Result<GarageWrite<E>>,
}

pub(super) async fn queue_response(
    sender: SyncSender<TracedCompletion>,
    permit: OwnedSemaphorePermit,
    completion: Completion,
) {
    let traced = TracedCompletion::new(completion);
    let _ = tokio::task::spawn_blocking(wot_platform::observability::in_current_span(move || {
        let _permit = permit;
        let _ = sender.send(traced);
    }))
    .await;
}

impl Gateway {
    pub(super) fn finish_garage_command<E: Display>(
        &mut self,
        completion: GarageCommandCompletion<E>,
    ) -> Option<EntityKey<Account>> {
        let GarageCommandCompletion {
            client,
            account_id,
            request_id,
            result,
        } = completion;
        let span = tracing::Span::current();
        span.record(
            "output.outcome",
            match &result {
                Ok(GarageWrite::Committed { .. }) => "committed",
                Ok(GarageWrite::Unchanged) => "unchanged",
                Ok(GarageWrite::Rejected(_)) => "rejected",
                Ok(GarageWrite::Stale) => "stale",
                Err(error) => {
                    span.record("otel.status_code", "ERROR");
                    tracing::error!(%error, account_id, "Garage command failed");
                    "error"
                }
            },
        );
        self.account_writes.release(account_id);
        let Some((session, entity)) = self.sessions.get_mut(&client).and_then(|session| {
            session
                .location
                .garage_entity()
                .map(|entity| (session, entity))
        }) else {
            span.record("output.delivery", "unavailable");
            return None;
        };
        let response = self
            .base
            .entity(entity)
            .and_then(|mut account| match result {
                Ok(GarageWrite::Committed { change, receipt }) => {
                    session.account = change.prepared;
                    account.update(Pickle(change.diff))?;
                    account.onCmdResponseExt(request_id, SUCCESS, String::new(), Pickle(receipt))
                }
                Ok(GarageWrite::Unchanged) => account.onCmdResponseExt(
                    request_id,
                    SUCCESS,
                    String::new(),
                    Pickle(wot_platform::pickle!({})),
                ),
                Ok(GarageWrite::Rejected(error)) => {
                    account.onCmdResponse(request_id, FAILURE, error.to_string())
                }
                Ok(GarageWrite::Stale) => {
                    account.onCmdResponse(request_id, FAILURE, "accountChanged".into())
                }
                Err(_) => account.onCmdResponse(request_id, FAILURE, "databaseUnavailable".into()),
            });
        match response {
            Ok(()) => {
                span.record("output.delivery", "queued");
            }
            Err(error) => {
                span.record("output.delivery", "failed");
                span.record("otel.status_code", "ERROR");
                tracing::error!(%error, account_id, "Send garage command response failed");
            }
        }
        Some(entity)
    }
}

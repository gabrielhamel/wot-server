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
        let Some(session) = self.sessions.get_mut(&client) else {
            span.record("output.delivery", "unavailable");
            return None;
        };
        let entity = session.location.garage_entity();
        let receipt = match result {
            Ok(GarageWrite::Committed { change, receipt }) => {
                if !session.apply_garage_change(&mut self.base, client, entity, *change) {
                    return None;
                }
                Ok(receipt)
            }
            Ok(GarageWrite::Unchanged) => Ok(wot_platform::pickle!({})),
            Ok(GarageWrite::Rejected(error)) => Err(error.to_string()),
            Ok(GarageWrite::Stale) => Err("accountChanged".into()),
            Err(_) => Err("databaseUnavailable".into()),
        };
        let Some(entity) = entity else {
            span.record("output.delivery", "unavailable");
            return None;
        };
        let response = self
            .base
            .entity(entity)
            .and_then(|mut account| match receipt {
                Ok(receipt) => {
                    account.onCmdResponseExt(request_id, SUCCESS, String::new(), Pickle(receipt))
                }
                Err(reason) => account.onCmdResponse(request_id, FAILURE, reason),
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

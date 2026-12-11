use super::{Completion as GatewayCompletion, Gateway};
use crate::{
    GrantDelivery, GrantRequestError,
    application::grants::{GrantRequest, GrantResult},
};
use tokio::sync::oneshot;
use wot_accounts::contract::garage::{GarageCommit, GrantCommit};
use wot_accounts::contract::{AccountNotFound, PreparedAccount};

pub(super) struct Completion {
    account_id: i64,
    reply: oneshot::Sender<GrantResult>,
    result: anyhow::Result<(GrantCommit, Option<Box<PreparedAccount>>)>,
}

impl Gateway {
    pub(super) fn start_grant(&mut self, request: GrantRequest) {
        let GrantRequest {
            parent,
            account_id,
            operation,
            grant,
            reply,
        } = request;
        let _request = parent.enter();
        let span = tracing::info_span!(
            "player_sessions.gateway.grant",
            "ddd.bounded_context.name" = "player_sessions",
            "user.id" = account_id,
            input.grant = ?grant,
            output.outcome = tracing::field::Empty,
        );
        let _grant = span.enter();
        let Some(permit) = self.reserve_worker_write(account_id) else {
            span.record("output.outcome", "busy");
            let _ = reply.send(Err(GrantRequestError::Busy));
            return;
        };
        span.record("output.outcome", "queued");
        let cached_revision = operation.as_ref().and_then(|_| {
            self.sessions
                .values()
                .map(|session| session.account.as_ref())
                .chain(self.tickets.values().map(|ticket| &ticket.account))
                .find(|account| account.snapshot.id() == account_id)
                .map(|account| account.snapshot.revision())
        });
        let catalog = self.catalog.clone();
        let garage = self.garage.clone();
        let sender = self.sender.clone();
        self.runtime
            .spawn(tracing::Instrument::in_current_span(async move {
                let result = match operation {
                    Some(operation) => garage.grant_once(account_id, operation, grant).await,
                    None => garage
                        .grant(account_id, grant)
                        .await
                        .map(|result| match result {
                            GarageCommit::Committed(change) => GrantCommit::Committed(change),
                            GarageCommit::Stale => GrantCommit::Stale,
                            GarageCommit::Rejected(error) => GrantCommit::Rejected(error),
                        }),
                };
                tokio::task::spawn_blocking(wot_platform::observability::in_current_span(
                    move || {
                        let _permit = permit;
                        let result = result.and_then(|commit| {
                            let recovery = if let GrantCommit::Replayed { snapshot, .. } = &commit
                                && cached_revision
                                    .is_some_and(|cached| cached < snapshot.revision())
                            {
                                Some(Box::new(catalog.prepare((**snapshot).clone())?))
                            } else {
                                None
                            };
                            Ok((commit, recovery))
                        });
                        let _ = sender.send(super::TracedCompletion::new(
                            GatewayCompletion::Grant(Completion {
                                account_id,
                                reply,
                                result,
                            }),
                        ));
                    },
                ))
                .await
                .ok();
            }));
    }

    #[tracing::instrument(name = "player_sessions.gateway.grant_response", skip_all, fields(ddd.bounded_context.name = "player_sessions", user.id = completion.account_id, output.success = tracing::field::Empty, output.outcome = tracing::field::Empty, output.cache_recovery = tracing::field::Empty, otel.status_code = tracing::field::Empty))]
    pub(super) fn complete_grant(&mut self, completion: Completion) {
        let Completion {
            account_id,
            reply,
            result,
        } = completion;
        self.finish_account_write(account_id);
        let span = tracing::Span::current();
        let result = result.map(|(commit, recovery)| {
            if let Some(prepared) = recovery {
                span.record(
                    "output.cache_recovery",
                    self.recover_replayed_garage(*prepared),
                );
            }
            commit
        });
        let (outcome, result) = match result {
            Ok(GrantCommit::Committed(committed)) => {
                let snapshot = committed.prepared.snapshot.clone();
                let delivery = self.publish_account_change(*committed);
                tracing::info!(
                    account_id,
                    revision = snapshot.revision(),
                    ?delivery,
                    "Committed admin grant"
                );
                ("committed", Ok((snapshot, delivery)))
            }
            Ok(GrantCommit::Replayed {
                snapshot,
                committed_revision,
            }) => (
                "replayed",
                Ok((
                    *snapshot,
                    GrantDelivery::AlreadyApplied { committed_revision },
                )),
            ),
            Ok(GrantCommit::OperationConflict) => (
                "operation_conflict",
                Err(GrantRequestError::OperationConflict),
            ),
            Ok(GrantCommit::Stale) => ("stale", Err(GrantRequestError::Busy)),
            Ok(GrantCommit::Rejected(error)) => ("rejected", Err(error.into())),
            Err(error) if error.is::<AccountNotFound>() => {
                ("not_found", Err(GrantRequestError::NotFound))
            }
            Err(error) => {
                span.record("otel.status_code", "ERROR");
                tracing::error!(%error, "Could not complete admin grant");
                ("error", Err(error.into()))
            }
        };
        span.record("output.success", result.is_ok());
        span.record("output.outcome", outcome);
        let _ = reply.send(result);
    }
}

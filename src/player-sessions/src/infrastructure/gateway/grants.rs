use super::{Completion as GatewayCompletion, Gateway};
use crate::{
    GrantRequestError,
    application::grants::{GrantRequest, GrantResult},
};
use tokio::sync::oneshot;
use wot_accounts::contract::AccountNotFound;
use wot_accounts::contract::garage::{CommittedGarageChange, GarageCommit};

pub(super) struct Completion {
    account_id: i64,
    reply: oneshot::Sender<GrantResult>,
    result: Result<Box<CommittedGarageChange>, GrantRequestError>,
}

impl Gateway {
    pub(super) fn start_grant(&mut self, request: GrantRequest) {
        let GrantRequest {
            parent,
            account_id,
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
        let garage = self.garage.clone();
        let sender = self.sender.clone();
        self.runtime
            .spawn(tracing::Instrument::in_current_span(async move {
                let result = match garage.grant(account_id, grant).await {
                    Ok(GarageCommit::Committed(change)) => Ok(change),
                    Ok(GarageCommit::Stale) => Err(GrantRequestError::Busy),
                    Ok(GarageCommit::Rejected(error)) => Err(error.into()),
                    Err(error) if error.is::<AccountNotFound>() => Err(GrantRequestError::NotFound),
                    Err(error) => Err(error.into()),
                };
                tokio::task::spawn_blocking(wot_platform::observability::in_current_span(
                    move || {
                        let _permit = permit;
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

    #[tracing::instrument(name = "player_sessions.gateway.grant_response", skip_all, fields(ddd.bounded_context.name = "player_sessions", user.id = completion.account_id, output.success = completion.result.is_ok()))]
    pub(super) fn complete_grant(&mut self, completion: Completion) {
        let Completion {
            account_id,
            reply,
            result,
        } = completion;
        self.account_writes.release(account_id);
        let result = result.map(|committed| {
            let snapshot = committed.prepared.snapshot.clone();
            let delivery = self.publish_account_change(*committed);
            tracing::info!(
                account_id,
                revision = snapshot.revision(),
                ?delivery,
                "Committed admin grant"
            );
            (snapshot, delivery)
        });
        let _ = reply.send(result);
    }
}

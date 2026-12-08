use super::{Account, ClientKey, EntityKey, Gateway, Pickle, Session, base};
use crate::GrantDelivery;
use wot_accounts::contract::garage::CommittedGarageChange;

impl Gateway {
    pub(super) fn finish_account_write(&mut self, account_id: i64) {
        if self.account_writes.release(account_id) {
            self.admissions.account_write_completed(account_id);
        }
    }

    pub(super) fn reserve_worker_write(
        &mut self,
        account_id: i64,
    ) -> Option<tokio::sync::OwnedSemaphorePermit> {
        if self.account_writes.is_pending(account_id) {
            return None;
        }
        let permit = self.workers.clone().try_acquire_owned().ok()?;
        self.account_writes.reserve(account_id).then_some(permit)
    }

    #[tracing::instrument(name = "player_sessions.publish_account_change", skip_all, fields(ddd.bounded_context.name = "player_sessions", user.id = change.prepared.snapshot.id(), input.previous_revision = change.previous_revision, output.revision = change.prepared.snapshot.revision(), output.delivery = tracing::field::Empty, otel.status_code = tracing::field::Empty))]
    pub(super) fn publish_account_change(
        &mut self,
        change: CommittedGarageChange,
    ) -> GrantDelivery {
        let account_id = change.prepared.snapshot.id();
        let mut delivery = GrantDelivery::OnNextSync;
        if let Some((client, session)) = self
            .sessions
            .iter_mut()
            .find(|(_, session)| session.account.snapshot.id() == account_id)
        {
            let entity = session.location.synchronized_entity();
            if session.apply_garage_change(&mut self.base, *client, entity, change) {
                delivery = GrantDelivery::QueuedForGarage;
            }
        } else if let Some(ticket) = self
            .tickets
            .values_mut()
            .find(|ticket| ticket.account.snapshot.id() == account_id)
        {
            ticket.account = change.prepared;
        }
        tracing::Span::current().record(
            "output.delivery",
            match delivery {
                GrantDelivery::QueuedForGarage => "queued",
                GrantDelivery::OnNextSync => "next_sync",
            },
        );
        delivery
    }
}

impl Session {
    pub(super) fn apply_garage_change(
        &mut self,
        base: &mut base::App,
        client: ClientKey,
        entity: Option<EntityKey<Account>>,
        change: CommittedGarageChange,
    ) -> bool {
        let previous_revision = self.account.snapshot.revision();
        self.account = change.prepared;
        let Some(entity) = entity else {
            tracing::Span::current().record("output.delivery", "unavailable");
            return false;
        };
        let delivery = if previous_revision == change.previous_revision {
            base.entity(entity)
                .and_then(|mut account| account.update(Pickle(change.diff)))
        } else {
            Err(std::io::Error::other(
                "garage revision differs from the change base",
            ))
        };
        match delivery {
            Ok(()) => true,
            Err(error) => {
                let span = tracing::Span::current();
                span.record("output.delivery", "failed");
                span.record("otel.status_code", "ERROR");
                tracing::warn!(%error, account_id = self.account.snapshot.id(), previous_revision,
                    change_base = change.previous_revision, "Reclaiming garage session after account update delivery failed");
                base.disconnect_client(client);
                false
            }
        }
    }
}

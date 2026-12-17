use super::{Account, ClientKey, EntityKey, Gateway, Pickle, Session, base};
use crate::GrantDelivery;
use wot_accounts::contract::garage::{CommittedGarageChange, DepotStockItem, GarageDelta};
use wot_accounts::contract::{GrantCurrency, PreparedAccount};
use wot_platform::client_formats::pickle::Value;

fn native_garage_diff(delta: GarageDelta, previous_revision: i64, revision: i64) -> Value {
    match delta {
        GarageDelta::Currency { currency, balance } => {
            let key = match currency {
                GrantCurrency::Credits => "credits",
                GrantCurrency::Gold => "gold",
                GrantCurrency::Bonds => "crystal",
                GrantCurrency::FreeXp => "freeXP",
                GrantCurrency::EquipmentComponents => "equipCoin",
            };
            wot_platform::pickle!({
                "prevRev": previous_revision,
                "rev": revision,
                "stats": {(key): balance}
            })
        }
        GarageDelta::DepotStock { item, total, stats } => {
            let inventory = native_depot_inventory(item, total);
            wot_platform::pickle!({
                "prevRev": previous_revision, "rev": revision, "inventory": inventory,
                "recycleBin": {}, "stats": (stats.into_native_depot_stats())
            })
        }
        GarageDelta::Native(diff) => diff,
    }
}

fn native_depot_inventory(item: DepotStockItem, total: u32) -> Value {
    match item {
        DepotStockItem::Equipment(id) => wot_platform::pickle!({9: {(id): total}}),
        DepotStockItem::CrewBook(id) => wot_platform::pickle!({14: {(id): total}}),
        DepotStockItem::CrewSkin(id) => wot_platform::pickle!({13: {1: {(i32::from(id)): total}}}),
    }
}

impl Gateway {
    pub(super) fn recover_replayed_garage(&mut self, prepared: PreparedAccount) -> &'static str {
        let account_id = prepared.snapshot.id();
        let revision = prepared.snapshot.revision();
        if let Some((client, session)) = self.sessions.iter_mut().find(|(_, session)| {
            session.account.snapshot.id() == account_id
                && session.account.snapshot.revision() < revision
        }) {
            session.account = prepared.into();
            if session.location.synchronized_entity().is_some() {
                self.base.disconnect_client(*client);
                return "reconnect";
            }
            return "session_refreshed";
        }
        if let Some(ticket) = self.tickets.values_mut().find(|ticket| {
            ticket.account.snapshot.id() == account_id
                && ticket.account.snapshot.revision() < revision
        }) {
            ticket.account = prepared;
            return "ticket_refreshed";
        }
        "unneeded"
    }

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
        tracing::Span::current().record("output.delivery", delivery.outcome());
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
        self.account = change.prepared.into();
        let Some(entity) = entity else {
            tracing::Span::current().record("output.delivery", "unavailable");
            return false;
        };
        let delivery = if previous_revision == change.previous_revision {
            base.entity(entity).and_then(|mut account| {
                let diff = native_garage_diff(
                    change.delta,
                    change.previous_revision,
                    self.account.snapshot.revision(),
                );
                account.update(Pickle(diff))
            })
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

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    #[test]
    fn depot_grants_encode_committed_stock_in_the_native_item_table() {
        let gateway = Actor::named("Gateway").who_can(native_depot_inventory);
        for (item, expected) in [
            (
                DepotStockItem::Equipment(265),
                wot_platform::pickle!({9: {265: 5}}),
            ),
            (
                DepotStockItem::CrewBook(286),
                wot_platform::pickle!({14: {286: 5}}),
            ),
            (
                DepotStockItem::CrewSkin(197),
                wot_platform::pickle!({13: {1: {197: 5}}}),
            ),
        ] {
            assert_eq!(gateway.asks(|encode| encode(item, 5)), expected);
        }
    }

    #[test]
    fn currency_updates_encode_the_committed_balance_and_revisions() {
        let gateway = Actor::named("Gateway").who_can(native_garage_diff);
        for (currency, key) in [
            (GrantCurrency::Credits, "credits"),
            (GrantCurrency::Gold, "gold"),
            (GrantCurrency::Bonds, "crystal"),
            (GrantCurrency::FreeXp, "freeXP"),
            (GrantCurrency::EquipmentComponents, "equipCoin"),
        ] {
            let delta = GarageDelta::Currency {
                currency,
                balance: 12_345,
            };
            assert_eq!(
                gateway.asks(|encode| encode(delta, 8, 9)),
                wot_platform::pickle!({"prevRev": 8, "rev": 9, "stats": {(key): 12_345}})
            );
        }
    }
}

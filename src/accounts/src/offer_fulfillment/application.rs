use super::domain::{StoreItemFacts, StoreOffer, StoreOrderError};
use crate::application::{
    GarageMutation, OwnedVehicleChange,
    crew::{CrewSkinOwnership, check_crew_skin_limit},
};
use crate::{
    AccountSnapshot, ConsumableRules, CrewRoster, DirectiveRules, EquipmentRules,
    ProgressionChange, ProgressionError, VehiclePurchaseRules,
};

pub(crate) trait StorePurchaseCatalog {
    fn eligibility_facts(
        &self,
        account: &AccountSnapshot,
        offer: &StoreOffer,
    ) -> StoreItemFacts<'_>;
    fn fulfillment(
        &self,
        account: &AccountSnapshot,
        offer: &StoreOffer,
    ) -> Result<StoreFulfillment<'_>, ProgressionError>;
}

pub(crate) enum StoreFulfillment<'a> {
    Premium {
        days: i32,
    },
    Vehicle {
        rules: VehiclePurchaseRules,
        roster: CrewRoster,
    },
    Style {
        id: u16,
        limit: Option<u32>,
    },
    CrewSkin(&'a dyn CrewSkinOwnership),
    Equipment(&'a EquipmentRules),
    Consumable(&'a ConsumableRules),
    Directive(&'a DirectiveRules),
}

#[tracing::instrument(name = "accounts.store.plan_purchase", skip_all, fields(ddd.bounded_context.name = "accounts", user.id = account.id, input.revision = account.revision, input.previous_revision = expected_revision, input.item = offer.item, input.price.currency = offer.price.currency(), input.price.amount = offer.price.amount(), output.eligibility = tracing::field::Empty), err)]
pub(crate) fn plan_store_purchase(
    catalog: &impl StorePurchaseCatalog,
    mut account: AccountSnapshot,
    expected_revision: i64,
    offer: &StoreOffer,
) -> Result<ProgressionChange, StoreOrderError> {
    if expected_revision != account.revision {
        return Err(StoreOrderError::Stale);
    }

    let eligibility = offer.check_eligibility(&account, catalog.eligibility_facts(&account, offer));
    tracing::Span::current().record(
        "output.eligibility",
        eligibility.map_or_else(|reason| reason.outcome(), |()| "available"),
    );
    eligibility?;
    let mut mutation = GarageMutation::Progression(OwnedVehicleChange::None);
    match catalog.fulfillment(&account, offer)? {
        StoreFulfillment::Premium { days } => {
            account.extend_premium(days, crate::unix_now())?;
            mutation = GarageMutation::PremiumAccount;
        }
        StoreFulfillment::Vehicle { rules, roster } => {
            account.crew = Some(roster);
            let inventory_id = rules.buy_store_vehicle(&mut account, offer.price)?;
            account.progression.unlocks.insert(offer.item);
            mutation = GarageMutation::Progression(OwnedVehicleChange::Acquired(inventory_id));
        }
        StoreFulfillment::Style { id, limit } => {
            account.progression.cosmetics.add_style(id, 1, limit)?;
            offer.price.charge(&mut account)?;
        }
        StoreFulfillment::CrewSkin(ownership) => {
            check_crew_skin_limit(ownership, &account, offer.item, 1)?;
            let stock = account
                .progression
                .depot
                .get(&offer.item)
                .copied()
                .unwrap_or_default()
                .checked_add(1)
                .ok_or(ProgressionError::InvalidRequest)?;
            offer.price.charge(&mut account)?;
            account.progression.depot.insert(offer.item, stock);
        }
        StoreFulfillment::Equipment(rules) => rules.buy(&mut account, offer.item, 1)?,
        StoreFulfillment::Consumable(rules) => rules.buy(&mut account, offer.item, 1)?,
        StoreFulfillment::Directive(rules) => rules.buy(&mut account, offer.item, 1)?,
    }
    let previous_revision = account.revision;
    account.revision = previous_revision
        .checked_add(1)
        .ok_or(ProgressionError::InvalidRequest)?;
    Ok(ProgressionChange {
        mutation,
        consumable_purchases: Vec::new(),
        shell_purchases: Vec::new(),
        hired_crew_member: None,
        snapshot: account,
        previous_revision,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::offer_fulfillment::domain::{StoreCategory, StorePrice, StoreRestriction};
    use crate::{Balances, DirectivePrice};
    use wot_screenplay::Actor;

    #[derive(Default)]
    struct DirectiveCatalog {
        rules: DirectiveRules,
        fulfillment_calls: std::cell::Cell<u32>,
    }

    impl StorePurchaseCatalog for DirectiveCatalog {
        fn eligibility_facts(&self, _: &AccountSnapshot, _: &StoreOffer) -> StoreItemFacts<'_> {
            StoreItemFacts::Unrestricted
        }

        fn fulfillment(
            &self,
            _: &AccountSnapshot,
            _: &StoreOffer,
        ) -> Result<StoreFulfillment<'_>, ProgressionError> {
            self.fulfillment_calls.set(self.fulfillment_calls.get() + 1);
            Ok(StoreFulfillment::Directive(&self.rules))
        }
    }

    fn directive_offer() -> StoreOffer {
        StoreOffer {
            item: 12,
            name: "Directive".into(),
            category: StoreCategory::EquipmentDirectives,
            price: StorePrice::Bonds(7),
            nation: None,
            tier: None,
        }
    }

    fn account(bonds: i64) -> AccountSnapshot {
        AccountSnapshot {
            id: 8,
            display_name: "Commander".into(),
            revision: 3,
            balances: Balances {
                bonds,
                ..Default::default()
            },
            vehicles: Vec::new(),
            crew: None,
            depot_shells: Default::default(),
            settings: Default::default(),
            progression: Default::default(),
        }
    }

    fn checkout(
        bonds: i64,
        revision: i64,
        offer: &StoreOffer,
    ) -> impl FnOnce(&DirectiveCatalog) -> Result<ProgressionChange, StoreOrderError> {
        move |catalog| plan_store_purchase(catalog, account(bonds), revision, offer)
    }

    #[test]
    fn checkout_charges_the_directive_and_advances_one_revision() {
        let offer = directive_offer();
        let buyer = Actor::named("Buyer").who_can(DirectiveCatalog {
            rules: DirectiveRules {
                items: [(offer.item, Some(DirectivePrice::Bonds(7)))].into(),
            },
            ..Default::default()
        });
        let change = buyer.asks(checkout(10, 3, &offer)).unwrap();
        assert_eq!(buyer.asks(|catalog| catalog.fulfillment_calls.get()), 1);
        assert_eq!(change.previous_revision, 3);
        assert_eq!(change.snapshot.revision, 4);
        assert_eq!(change.snapshot.balances.bonds, 3);
        assert_eq!(change.snapshot.progression.depot.get(&offer.item), Some(&1));
    }

    #[test]
    fn checkout_checks_revision_and_funds_before_item_fulfillment() {
        let offer = directive_offer();
        let buyer = Actor::named("Buyer").who_can(DirectiveCatalog::default());
        assert!(matches!(
            buyer.asks(checkout(0, 2, &offer)),
            Err(StoreOrderError::Stale)
        ));
        assert!(matches!(
            buyer.asks(checkout(0, 3, &offer)),
            Err(StoreOrderError::Restricted(
                StoreRestriction::InsufficientFunds
            ))
        ));
        assert_eq!(buyer.asks(|catalog| catalog.fulfillment_calls.get()), 0);
    }
}

use super::crew::check_crew_skin_limit;
use crate::{
    AccountSnapshot, GarageCatalog, ProgressionChange, ProgressionCommand, ProgressionError,
    StoreCategory, StoreOffer, StoreOrderError, VehicleCost, VehiclePurchaseOptions,
    domain::store::collector_tier_unlocked,
};

#[tracing::instrument(name = "accounts.store.plan_purchase", skip_all, fields(ddd.bounded_context.name = "accounts", user.id = account.id, input.revision = account.revision, input.previous_revision = expected_revision, input.item = offer.item, input.price.currency = offer.price.currency(), input.price.amount = offer.price.amount()), err)]
pub(crate) fn plan_store_purchase(
    catalog: &GarageCatalog,
    mut account: AccountSnapshot,
    expected_revision: i64,
    offer: &StoreOffer,
) -> Result<ProgressionChange, StoreOrderError> {
    if expected_revision != account.revision {
        return Err(StoreOrderError::Stale);
    }

    let acquired_vehicle = match offer.category {
        StoreCategory::PremiumAccount => {
            return Ok(super::progression::plan_progression(
                catalog,
                account,
                ProgressionCommand::BuyPremium { days: -offer.item },
            )?);
        }
        category if category.is_vehicle() => {
            if category == StoreCategory::CollectorsVehicles
                && !collector_tier_unlocked(
                    catalog.researched_tier_for_vehicle(&account, offer.item),
                    offer.tier,
                )
            {
                return Err(StoreOrderError::ResearchRequired);
            }
            let mut rules = catalog
                .purchase_rules(offer.item)
                .map_err(GarageCatalog::catalog_failure)?;
            account.crew = Some(
                catalog
                    .crew_roster(&account)
                    .map_err(GarageCatalog::catalog_failure)?,
            );
            // The Store quote covers the vehicle. Crew and ammunition are acquired separately in the garage.
            offer.price.charge(&mut account)?;
            rules.price = Some(VehicleCost::default());
            rules.requires_research = false;
            let inventory_id = rules.buy(
                &mut account,
                VehiclePurchaseOptions {
                    crew: None,
                    ammunition: false,
                },
                false,
            )?;
            account.progression.unlocks.insert(offer.item);
            Some(inventory_id)
        }
        category if category.is_style() => {
            let (id, limit) = catalog.store_style_rules(offer.item);
            account.progression.cosmetics.add_style(id, 1, limit)?;
            offer.price.charge(&mut account)?;
            None
        }
        StoreCategory::CrewSkins => {
            check_crew_skin_limit(catalog, &account, offer.item, 1)?;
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
            None
        }
        _ => {
            return Ok(super::progression::plan_progression(
                catalog,
                account,
                ProgressionCommand::Buy {
                    item: offer.item,
                    count: 1,
                },
            )?);
        }
    };
    let previous_revision = account.revision;
    account.revision = previous_revision
        .checked_add(1)
        .ok_or(ProgressionError::InvalidRequest)?;
    Ok(ProgressionChange {
        acquired_vehicle,
        sold_vehicle: None,
        consumable_purchases: Vec::new(),
        shell_purchases: Vec::new(),
        hired_crew_member: None,
        snapshot: account,
        previous_revision,
    })
}

use super::{GarageMutation, OwnedVehicleChange};
use crate::{
    AccountSnapshot, DepotGrantKind, GarageCatalog, GrantError, PlayerGrant, ProgressionChange,
    ProgressionError,
};

pub enum GrantReceipt {
    Applied { revision: i64 },
    OperationConflict,
}

pub enum GrantWrite {
    Committed,
    Existing(GrantReceipt),
    Stale,
}

#[tracing::instrument(name = "accounts.grants.plan_grant", skip_all, fields(ddd.bounded_context.name = "accounts", user.id = snapshot.id, input.revision = snapshot.revision, input.grant = ?grant, output.revision = tracing::field::Empty), err)]
pub(crate) fn plan_grant(
    catalog: &GarageCatalog,
    mut snapshot: AccountSnapshot,
    grant: PlayerGrant,
) -> Result<ProgressionChange, GrantError> {
    let previous_revision = snapshot.revision;
    let mut hired_crew_member = None;
    let mutation = match grant {
        PlayerGrant::Currency { currency, amount } => {
            currency.grant(&mut snapshot.balances, amount)?;
            GarageMutation::Balance(currency)
        }
        PlayerGrant::CrewBook { id, count } => {
            if !catalog.grantable_depot_item(DepotGrantKind::CrewBook, id) {
                return Err(GrantError::UnknownCrewBook);
            }
            GarageMutation::DepotStock(snapshot.progression.grant_depot_stock(id, count)?)
        }
        PlayerGrant::ImprovedEquipment { id, count } => {
            if !catalog.grantable_depot_item(DepotGrantKind::ImprovedEquipment, id) {
                return Err(GrantError::UnknownImprovedEquipment);
            }
            GarageMutation::DepotStock(snapshot.progression.grant_depot_stock(id, count)?)
        }
        PlayerGrant::BountyEquipment { id, count } => {
            if !catalog.grantable_depot_item(DepotGrantKind::BountyEquipment, id) {
                return Err(GrantError::UnknownBountyEquipment);
            }
            GarageMutation::DepotStock(snapshot.progression.grant_depot_stock(id, count)?)
        }
        PlayerGrant::ExperimentalEquipment { id, count } => {
            if !catalog.grantable_depot_item(DepotGrantKind::ExperimentalEquipment, id) {
                return Err(GrantError::UnknownExperimentalEquipment);
            }
            GarageMutation::DepotStock(snapshot.progression.grant_depot_stock(id, count)?)
        }
        PlayerGrant::Style2d { id, count } | PlayerGrant::Style3d { id, count } => {
            if !(1..=100).contains(&count) {
                return Err(GrantError::InvalidDepotCount);
            }
            let limit = catalog
                .style_grant_limit(id, matches!(grant, PlayerGrant::Style3d { .. }))
                .ok_or(GrantError::UnknownStyle)?;
            snapshot
                .progression
                .cosmetics
                .add_style(id, count, limit)
                .map_err(|_| GrantError::StyleLimit)?;
            GarageMutation::Progression(OwnedVehicleChange::None)
        }
        PlayerGrant::CrewSkin { id, count } => {
            if !(1..=100).contains(&count) {
                return Err(GrantError::InvalidDepotCount);
            }
            let item = catalog
                .grantable_crew_skin_item(id)
                .ok_or(GrantError::UnknownCrewSkin)?;
            super::crew::check_crew_skin_limit(catalog, &snapshot, item, count).map_err(
                |error| match error {
                    ProgressionError::InvalidRequest => GrantError::CrewSkinLimit,
                    other => GrantError::Vehicle(other),
                },
            )?;
            GarageMutation::DepotStock(snapshot.progression.grant_depot_stock(item, count)?)
        }
        PlayerGrant::SpecialRecruit { id } => {
            hired_crew_member = Some(add_special_recruit(catalog, &mut snapshot, id)?);
            GarageMutation::Progression(OwnedVehicleChange::None)
        }
        PlayerGrant::Attachment { id, count } => {
            let limit = catalog
                .attachment_grant_limit(id)
                .ok_or(GrantError::UnknownAttachment)?;
            snapshot
                .progression
                .cosmetics
                .grant_attachment(id, count, limit)?;
            GarageMutation::Progression(OwnedVehicleChange::None)
        }
        PlayerGrant::StatTracker { vehicle, id, count } => {
            let (vehicle_type, limit) = catalog
                .stat_tracker_grant_limit(&snapshot, vehicle, id)
                .ok_or(GrantError::IncompatibleStatTracker)?;
            snapshot
                .progression
                .cosmetics
                .grant_stat_tracker(vehicle_type, id, count, limit)?;
            GarageMutation::Progression(OwnedVehicleChange::None)
        }
        PlayerGrant::Vehicle { vehicle } => {
            let key = catalog
                .grantable_vehicle_key(vehicle)
                .ok_or(ProgressionError::VehicleNotFound)?;
            snapshot.check_vehicle_capacity(key)?;
            let template = catalog
                .vehicle(key)
                .map_err(GarageCatalog::catalog_failure)?;
            let ammunition = template
                .ammunition_rules(&template.module_rules().stock)
                .ok_or(ProgressionError::CatalogUnavailable)?
                .defaults
                .clone();
            let mut roster = catalog
                .crew_roster(&snapshot)
                .map_err(GarageCatalog::catalog_failure)?;
            let inventory_id = snapshot.next_vehicle_id()?;
            snapshot.add_vehicle(inventory_id, key, ammunition, true);
            let spec = catalog.owned_crew_vehicle(&snapshot, inventory_id)?;
            catalog.add_vehicle_crew(&mut roster, &spec)?;
            snapshot.crew = Some(roster);
            snapshot.progression.unlocks.insert(vehicle);
            GarageMutation::Progression(OwnedVehicleChange::Acquired(inventory_id))
        }
    };
    snapshot.revision = previous_revision
        .checked_add(1)
        .ok_or(ProgressionError::InvalidRequest)?;
    tracing::Span::current().record("output.revision", snapshot.revision);
    Ok(ProgressionChange {
        mutation,
        consumable_purchases: Vec::new(),
        shell_purchases: Vec::new(),
        hired_crew_member,
        snapshot,
        previous_revision,
    })
}

#[tracing::instrument(name = "accounts.grants.add_special_recruit", skip_all, fields(ddd.bounded_context.name = "accounts", user.id = snapshot.id, input.item = id, output.member = tracing::field::Empty), err)]
fn add_special_recruit(
    catalog: &GarageCatalog,
    snapshot: &mut AccountSnapshot,
    id: i32,
) -> Result<i64, GrantError> {
    let recruit = catalog
        .special_recruit_profile(id)
        .ok_or(GrantError::UnknownSpecialRecruit)?;
    let roster = catalog
        .crew_roster(snapshot)
        .map_err(GarageCatalog::catalog_failure)?;
    let (roster, member) = roster.grant_special_recruit(
        recruit,
        catalog.special_recruit_vehicles(snapshot, recruit.nation),
        snapshot.balances.berths,
    )?;
    snapshot.crew = Some(roster);
    tracing::Span::current().record("output.member", member);
    Ok(member)
}

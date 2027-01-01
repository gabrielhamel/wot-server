use super::{CommittedGarageChange, GarageCommands, GarageDelta};
use crate::{
    AccountSnapshot, BattleParticipation, BattlePayout, BattleSettlement, GarageCatalog,
    ProgressionChange,
    application::{GarageMutation, OwnedVehicleChange},
    contract::{AccountView, BattleVehicle},
};
use anyhow::{Context, Result, ensure};
use std::sync::Arc;
use wot_platform::observability::in_current_span;

const MAX_ATTEMPTS: u8 = 4;
const MAX_DETAILS_BYTES: usize = 1 << 20;
const MAX_NOTIFICATION_BYTES: usize = 64 << 10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BattleReport {
    pub details: Vec<u8>,
    pub notification: Vec<u8>,
}

pub struct SettledBattle {
    pub change: Option<Box<CommittedGarageChange>>,
    pub replayed: bool,
    pub report: BattleReport,
}

pub enum BattleWrite {
    Committed,
    Replayed(BattleReport),
    Stale,
}

#[async_trait::async_trait]
pub trait BattleRepository: Send + Sync {
    async fn save_battle(
        &self,
        account_id: i64,
        arena_id: i64,
        change: Option<&ProgressionChange>,
        report: &BattleReport,
    ) -> Result<BattleWrite>;
    async fn battle_report(&self, account_id: i64, arena_id: i64) -> Result<Option<BattleReport>>;
    async fn unread_battle_notifications(&self, account_id: i64) -> Result<Vec<(u64, Vec<u8>)>>;
    async fn acknowledge_battle_notification(&self, account_id: i64, arena_id: i64)
    -> Result<bool>;
}

impl AccountView {
    pub fn battle_participation(
        &self,
        inventory_id: i64,
        vehicle: &BattleVehicle,
    ) -> BattleParticipation {
        BattleParticipation {
            account_id: self.id(),
            inventory_id,
            vehicle_type_id: vehicle.vehicle_type_id,
            economics: vehicle.economics.clone(),
            crew: self.0.crew.seats(inventory_id, vehicle.crew_size),
            accelerated_training: self.0.crew.accelerated_training_enabled(inventory_id),
            premium_expires_at: self.0.progression.premium_expires_at,
            directive: vehicle.fittings.directive,
            consumables: self.0.progression.vehicle_consumables(inventory_id).layout,
        }
    }
}

struct Plan {
    change: ProgressionChange,
    committed: Box<CommittedGarageChange>,
}

fn prepare(
    catalog: &GarageCatalog,
    previous: AccountSnapshot,
    battle: &BattleSettlement,
    seat: &BattleParticipation,
) -> Result<(Plan, BattlePayout)> {
    let mut snapshot = previous.clone();
    let payout = snapshot.apply_battle(battle, seat, catalog.service_prices())?;
    snapshot.revision = previous
        .revision
        .checked_add(1)
        .context("Garage revision overflow")?;
    let vehicle = |account: &AccountSnapshot| {
        account
            .vehicles
            .iter()
            .find(|owned| owned.inventory_id == seat.inventory_id)
            .map(|owned| owned.ammunition.clone())
    };
    let mutation = if vehicle(&previous) != vehicle(&snapshot) {
        OwnedVehicleChange::Ammunition(seat.inventory_id)
    } else {
        OwnedVehicleChange::None
    };
    let change = ProgressionChange {
        previous_revision: previous.revision,
        snapshot,
        mutation: GarageMutation::Progression(mutation),
        consumable_purchases: Vec::new(),
        shell_purchases: Vec::new(),
        hired_crew_member: None,
    };
    let committed = Box::new(CommittedGarageChange {
        previous_revision: previous.revision,
        delta: GarageDelta::Native(catalog.progression_diff(&previous, &change)?),
        prepared: catalog.prepare(change.snapshot.clone())?,
    });
    Ok((Plan { change, committed }, payout))
}

impl GarageCommands {
    /// The encoder must be deterministic and side-effect free. A racing garage revision
    /// can change the first victory or supply costs and require a new projection.
    #[tracing::instrument(name = "accounts.battle.settle", skip_all, fields(
        ddd.bounded_context.name = "accounts", user.id = account_id,
        input.arena.id = battle.arena_id, input.eligible = battle.participation.is_some(),
        output.outcome = tracing::field::Empty, output.revision = tracing::field::Empty,
        output.attempts = tracing::field::Empty, output.bytes = tracing::field::Empty,
    ), err)]
    pub async fn settle_battle(
        &self,
        account_id: i64,
        battle: BattleSettlement,
        encode: impl Fn(BattlePayout) -> Result<BattleReport> + Send + Sync + 'static,
    ) -> Result<SettledBattle> {
        let span = tracing::Span::current();
        let arena_id = i64::try_from(battle.arena_id)?;
        ensure!(arena_id > 0, "Invalid arena ID");
        let repository = &self.accounts.repository;
        let encode = Arc::new(encode);
        let battle = Arc::new(battle);
        for attempt in 1..=MAX_ATTEMPTS {
            span.record("output.attempts", attempt);
            let previous = if battle.participation.is_some() {
                Some(self.accounts.snapshot(account_id).await?)
            } else {
                None
            };
            let battle = battle.clone();
            let catalog = self.catalog.clone();
            let encode = encode.clone();
            let (plan, report) = tokio::task::spawn_blocking(in_current_span(move || {
                let (plan, payout) = match (previous, battle.participation.as_ref()) {
                    (Some(previous), Some(seat)) => {
                        let (plan, payout) = prepare(&catalog, previous, &battle, seat)?;
                        (Some(plan), payout)
                    }
                    _ => (None, BattlePayout::default()),
                };
                let report = encode(payout)?;
                ensure!(
                    (1..=MAX_DETAILS_BYTES).contains(&report.details.len())
                        && (1..=MAX_NOTIFICATION_BYTES).contains(&report.notification.len()),
                    "Invalid battle report size"
                );
                Ok::<_, anyhow::Error>((plan, report))
            }))
            .await??;
            let proposed = plan.as_ref().map(|plan| &plan.change);
            let result = repository
                .save_battle(account_id, arena_id, proposed, &report)
                .await?;
            match result {
                BattleWrite::Stale => continue,
                BattleWrite::Committed => {
                    if let Some(change) = proposed {
                        span.record("output.revision", change.snapshot.revision);
                    }
                    span.record("output.outcome", "committed");
                    span.record("output.bytes", report.details.len());
                    return Ok(SettledBattle {
                        change: plan.map(|plan| plan.committed),
                        replayed: false,
                        report,
                    });
                }
                BattleWrite::Replayed(report) => {
                    span.record("output.outcome", "replayed");
                    span.record("output.bytes", report.details.len());
                    return Ok(SettledBattle {
                        change: None,
                        replayed: true,
                        report,
                    });
                }
            }
        }
        span.record("output.outcome", "stale");
        anyhow::bail!("Garage revision kept changing during battle settlement")
    }

    pub async fn battle_report(
        &self,
        account_id: i64,
        arena_id: u64,
    ) -> Result<Option<BattleReport>> {
        let Ok(arena_id) = i64::try_from(arena_id) else {
            return Ok(None);
        };
        self.accounts
            .repository
            .battle_report(account_id, arena_id)
            .await
    }

    pub async fn unread_battle_notifications(
        &self,
        account_id: i64,
    ) -> Result<Vec<(u64, Vec<u8>)>> {
        self.accounts
            .repository
            .unread_battle_notifications(account_id)
            .await
    }

    pub async fn acknowledge_battle_notification(
        &self,
        account_id: i64,
        arena_id: u64,
    ) -> Result<bool> {
        let Ok(arena_id) = i64::try_from(arena_id) else {
            return Ok(false);
        };
        self.accounts
            .repository
            .acknowledge_battle_notification(account_id, arena_id)
            .await
    }
}

use super::{CommittedGarageChange, GarageCommands, GarageDelta};
use crate::{
    AccountSnapshot, BattleParticipation, BattlePayout, BattleSettlement, GarageCatalog,
    PreparedAccount, ProgressionChange,
    application::{GarageMutation, OwnedVehicleChange},
    contract::{AccountView, BattleVehicle},
};
use anyhow::{Context, Result, ensure};
use std::{sync::Arc, time::Duration};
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
    /// Refresh an older session when the original commit never reached the gateway.
    pub recovery: Option<Box<PreparedAccount>>,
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
    fn transient_battle_failure(&self, error: &anyhow::Error) -> bool;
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

async fn retry_settlement<T, F: Future<Output = Result<Option<T>>>>(
    mut operation: impl FnMut() -> F,
    transient: impl Fn(&anyhow::Error) -> bool,
) -> Result<T> {
    let span = tracing::Span::current();
    for attempt in 1..=MAX_ATTEMPTS {
        span.record("output.attempts", attempt);
        match operation().await {
            Ok(Some(settled)) => return Ok(settled),
            Ok(None) => continue,
            Err(error) if attempt < MAX_ATTEMPTS && transient(&error) => {
                tracing::warn!(
                    attempt,
                    "Retrying battle settlement after transient storage failure"
                );
                tokio::time::sleep(Duration::from_millis(100 * u64::from(attempt))).await;
            }
            Err(error) => {
                span.record("output.outcome", "failed");
                return Err(error);
            }
        }
    }
    span.record("output.outcome", "stale");
    anyhow::bail!("Garage revision kept changing during battle settlement")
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
        let arena_id = i64::try_from(battle.arena_id)?;
        ensure!(arena_id > 0, "Invalid arena ID");
        let encode = Arc::new(encode);
        let battle = Arc::new(battle);
        retry_settlement(
            || self.settle_once(account_id, arena_id, battle.clone(), encode.clone()),
            |error| self.accounts.repository.transient_battle_failure(error),
        )
        .await
    }

    async fn settle_once(
        &self,
        account_id: i64,
        arena_id: i64,
        battle: Arc<BattleSettlement>,
        encode: Arc<impl Fn(BattlePayout) -> Result<BattleReport> + Send + Sync + 'static>,
    ) -> Result<Option<SettledBattle>> {
        let span = tracing::Span::current();
        let repository = &self.accounts.repository;
        let previous = if battle.participation.is_some() {
            Some(self.accounts.snapshot(account_id).await?)
        } else {
            None
        };
        let catalog = self.catalog.clone();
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
            BattleWrite::Stale => Ok(None),
            BattleWrite::Committed => {
                if let Some(change) = proposed {
                    span.record("output.revision", change.snapshot.revision);
                }
                span.record("output.outcome", "committed");
                span.record("output.bytes", report.details.len());
                Ok(Some(SettledBattle {
                    change: plan.map(|plan| plan.committed),
                    recovery: None,
                    replayed: false,
                    report,
                }))
            }
            BattleWrite::Replayed(report) => {
                let recovery = if proposed.is_some() {
                    let current = self.accounts.snapshot(account_id).await?;
                    let catalog = self.catalog.clone();
                    let prepared = tokio::task::spawn_blocking(in_current_span(move || {
                        catalog.prepare(current)
                    }))
                    .await??;
                    span.record("output.revision", prepared.snapshot.revision());
                    Some(Box::new(prepared))
                } else {
                    None
                };
                span.record("output.outcome", "replayed");
                span.record("output.bytes", report.details.len());
                Ok(Some(SettledBattle {
                    change: None,
                    recovery,
                    replayed: true,
                    report,
                }))
            }
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn transient_storage_failures_and_stale_revisions_share_one_attempt_budget() {
        let transient = |error: &anyhow::Error| error.is::<std::io::Error>();
        let mut attempts = 0;
        let result = retry_settlement(
            || {
                attempts += 1;
                std::future::ready(match attempts {
                    1 => Err(std::io::Error::from(std::io::ErrorKind::ConnectionReset).into()),
                    2 => Ok(None),
                    _ => Ok(Some(42)),
                })
            },
            transient,
        )
        .await;
        assert_eq!((attempts, result.unwrap()), (3, 42));

        attempts = 0;
        let failed = retry_settlement::<(), _>(
            || {
                attempts += 1;
                std::future::ready(if attempts < MAX_ATTEMPTS {
                    Ok(None)
                } else {
                    Err(std::io::Error::from(std::io::ErrorKind::TimedOut).into())
                })
            },
            transient,
        )
        .await;
        assert!(failed.unwrap_err().is::<std::io::Error>());
        assert_eq!(attempts, MAX_ATTEMPTS);

        attempts = 0;
        let permanent = retry_settlement::<(), _>(
            || {
                attempts += 1;
                std::future::ready(Err(anyhow::anyhow!("Invalid battle report")))
            },
            transient,
        )
        .await;
        assert!(permanent.is_err());
        assert_eq!(attempts, 1);
    }
}

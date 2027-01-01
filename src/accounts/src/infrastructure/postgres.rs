use crate::application::grants::{GrantReceipt, GrantWrite};
use crate::application::{GarageMutation, OwnedVehicleChange};
use crate::contract::{AccountView, SettingsOutcome};
use crate::{
    AccountNotFound, AccountRepository, AccountSnapshot, AmmunitionChange, Balances, CrewRoster,
    OwnedVehicle, ProgressionChange, ProgressionState, ShellStock, VehicleAmmunition,
};
use crate::{GrantOperationId, PlayerGrant};
use anyhow::{Context, Result};
use sqlx::{PgPool, Row};
use std::collections::BTreeMap;

mod battle_reports;
mod grant_receipts;

#[derive(Clone)]
pub struct PostgresAccounts {
    pool: PgPool,
}

impl PostgresAccounts {
    pub fn connection_pool(&self) -> PgPool {
        self.pool.clone()
    }

    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    #[tracing::instrument(name = "accounts.postgres.catalog_keys", skip_all, fields(ddd.bounded_context.name = "accounts", input.collection = "account_vehicles"), err)]
    pub async fn catalog_keys(&self) -> Result<Vec<String>> {
        Ok({
            let statement =
                "SELECT DISTINCT catalog_key FROM accounts.owned_vehicles ORDER BY catalog_key";
            wot_platform::observability::database(
                "accounts",
                statement,
                sqlx::query_scalar(statement).fetch_all(&self.pool),
            )
            .await
        }?)
    }
}

async fn save_granted_balance(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    change: &ProgressionChange,
    currency: crate::GrantCurrency,
) -> Result<bool> {
    let statement = match currency {
        crate::GrantCurrency::Credits => {
            "UPDATE accounts.accounts SET credits=$3, revision=$4 WHERE id=$1 AND revision=$2"
        }
        crate::GrantCurrency::Gold => {
            "UPDATE accounts.accounts SET gold=$3, revision=$4 WHERE id=$1 AND revision=$2"
        }
        crate::GrantCurrency::Bonds => {
            "UPDATE accounts.accounts SET bonds=$3, revision=$4 WHERE id=$1 AND revision=$2"
        }
        crate::GrantCurrency::FreeXp => {
            "UPDATE accounts.accounts SET free_xp=$3, revision=$4 WHERE id=$1 AND revision=$2"
        }
        crate::GrantCurrency::EquipmentComponents => {
            "UPDATE accounts.accounts SET equipment_components=$3, revision=$4 WHERE id=$1 AND revision=$2"
        }
    };
    let snapshot = &change.snapshot;
    let updated = wot_platform::observability::database(
        "accounts",
        statement,
        sqlx::query(statement)
            .bind(snapshot.id)
            .bind(change.previous_revision)
            .bind(currency.balance(&snapshot.balances))
            .bind(snapshot.revision)
            .execute(&mut **tx),
    )
    .await?;
    Ok(updated.rows_affected() == 1)
}

async fn save_granted_depot_stock(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    change: &ProgressionChange,
    stock: &crate::GrantedDepotStock,
) -> Result<bool> {
    let statement = "UPDATE accounts.accounts SET progression=jsonb_set(progression,ARRAY['depot',$3],to_jsonb($4::bigint)), revision=$5 WHERE id=$1 AND revision=$2";
    let updated = wot_platform::observability::database(
        "accounts",
        statement,
        sqlx::query(statement)
            .bind(change.snapshot.id)
            .bind(change.previous_revision)
            .bind(stock.item.to_string())
            .bind(i64::from(stock.total))
            .bind(change.snapshot.revision)
            .execute(&mut **tx),
    )
    .await?;
    Ok(updated.rows_affected() == 1)
}

async fn finish_progression(
    tx: sqlx::Transaction<'_, sqlx::Postgres>,
    result: Result<bool>,
) -> Result<bool> {
    if matches!(result, Ok(true)) {
        wot_platform::observability::database("accounts", "COMMIT", tx.commit()).await?;
        tracing::Span::current().record("output.outcome", "committed");
    } else {
        wot_platform::observability::database("accounts", "ROLLBACK", tx.rollback()).await?;
        tracing::Span::current().record(
            "output.outcome",
            if result.is_err() { "failed" } else { "stale" },
        );
    }
    result
}

async fn save_premium_purchase(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    change: &ProgressionChange,
) -> Result<bool> {
    let snapshot = &change.snapshot;
    let statement = "UPDATE accounts.accounts SET gold=$3, progression=jsonb_set(progression,'{premium_expires_at}',to_jsonb($4::bigint)), revision=$5 WHERE id=$1 AND revision=$2";
    let updated = wot_platform::observability::database(
        "accounts",
        statement,
        sqlx::query(statement)
            .bind(snapshot.id)
            .bind(change.previous_revision)
            .bind(snapshot.balances.gold)
            .bind(i64::from(snapshot.progression.premium_expires_at))
            .bind(snapshot.revision)
            .execute(&mut **tx),
    )
    .await?;
    Ok(updated.rows_affected() == 1)
}

async fn save_garage_progression(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    change: &ProgressionChange,
    vehicle_change: OwnedVehicleChange,
) -> Result<bool> {
    let snapshot = &change.snapshot;
    let retained_ids: Vec<_> = snapshot
        .vehicles
        .iter()
        .map(|vehicle| vehicle.inventory_id)
        .filter(|&id| Some(id) != change.acquired_vehicle())
        .collect();
    let statement = "UPDATE accounts.accounts SET credits=$3, free_xp=$4, progression=$5, depot_shells=$6, revision=$7, gold=$8, berths=$9, crew_roster=$10, bonds=$11, slots=$12, equipment_components=$13 WHERE id=$1 AND revision=$2
        RETURNING (SELECT COUNT(*) FROM accounts.owned_vehicles WHERE account_id=$1 AND inventory_id=ANY($14))";
    let retained: Option<i64> = wot_platform::observability::database(
        "accounts",
        statement,
        sqlx::query_scalar(statement)
            .bind(snapshot.id)
            .bind(change.previous_revision)
            .bind(snapshot.balances.credits)
            .bind(snapshot.balances.free_xp)
            .bind(sqlx::types::Json(&snapshot.progression))
            .bind(sqlx::types::Json(&snapshot.depot_shells))
            .bind(snapshot.revision)
            .bind(snapshot.balances.gold)
            .bind(snapshot.balances.berths)
            .bind(sqlx::types::Json(&snapshot.crew))
            .bind(snapshot.balances.bonds)
            .bind(snapshot.balances.slots)
            .bind(snapshot.balances.equipment_components)
            .bind(&retained_ids)
            .fetch_optional(&mut **tx),
    )
    .await?;
    let Some(retained) = retained else {
        return Ok(false);
    };
    anyhow::ensure!(
        usize::try_from(retained)? == retained_ids.len(),
        "Owned vehicle no longer exists"
    );

    match vehicle_change {
        OwnedVehicleChange::None => {}
        OwnedVehicleChange::Sold(inventory_id) => {
            let statement =
                "DELETE FROM accounts.owned_vehicles WHERE account_id=$1 AND inventory_id=$2";
            let deleted = wot_platform::observability::database(
                "accounts",
                statement,
                sqlx::query(statement)
                    .bind(snapshot.id)
                    .bind(inventory_id)
                    .execute(&mut **tx),
            )
            .await?;
            anyhow::ensure!(
                deleted.rows_affected() == 1,
                "Sold vehicle no longer exists"
            );
        }
        OwnedVehicleChange::Acquired(id) => {
            let vehicle = snapshot
                .vehicles
                .iter()
                .find(|vehicle| vehicle.inventory_id == id)
                .context("Acquired vehicle missing from planned garage")?;
            let statement = "INSERT INTO accounts.owned_vehicles(account_id,inventory_id,catalog_key,ammunition) VALUES($1,$2,$3,$4)";
            wot_platform::observability::database(
                "accounts",
                statement,
                sqlx::query(statement)
                    .bind(snapshot.id)
                    .bind(vehicle.inventory_id)
                    .bind(&vehicle.catalog_key)
                    .bind(sqlx::types::Json(&vehicle.ammunition))
                    .execute(&mut **tx),
            )
            .await?;
        }
        OwnedVehicleChange::Ammunition(id) => {
            let ammunition = snapshot
                .vehicles
                .iter()
                .find(|vehicle| vehicle.inventory_id == id)
                .map(|vehicle| &vehicle.ammunition)
                .context("Ammunition missing from planned vehicle")?;
            save_vehicle_ammunition(tx, snapshot.id, id, ammunition).await?;
        }
    }
    Ok(true)
}

async fn apply_progression(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    change: &ProgressionChange,
) -> Result<bool> {
    match &change.mutation {
        GarageMutation::Balance(currency) => save_granted_balance(tx, change, *currency).await,
        GarageMutation::DepotStock(stock) => save_granted_depot_stock(tx, change, stock).await,
        GarageMutation::PremiumAccount => save_premium_purchase(tx, change).await,
        GarageMutation::Progression(vehicle) => save_garage_progression(tx, change, *vehicle).await,
    }
}

async fn save_vehicle_ammunition(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    account_id: i64,
    inventory_id: i64,
    ammunition: &VehicleAmmunition,
) -> Result<()> {
    let statement =
        "UPDATE accounts.owned_vehicles SET ammunition=$3 WHERE account_id=$1 AND inventory_id=$2";
    let updated = wot_platform::observability::database(
        "accounts",
        statement,
        sqlx::query(statement)
            .bind(account_id)
            .bind(inventory_id)
            .bind(sqlx::types::Json(ammunition))
            .execute(&mut **tx),
    )
    .await?;
    anyhow::ensure!(
        updated.rows_affected() == 1,
        "Owned vehicle no longer exists"
    );
    Ok(())
}

#[async_trait::async_trait]
impl AccountRepository for PostgresAccounts {
    #[tracing::instrument(name = "accounts.postgres.credentials", skip_all, fields(ddd.bounded_context.name = "accounts", input.username.bytes = username.len()), err)]
    async fn credentials(&self, username: &str) -> Result<Option<(i64, String)>> {
        Ok({
            let statement = "SELECT id,password_hash FROM accounts.accounts WHERE username=$1";
            wot_platform::observability::database(
                "accounts",
                statement,
                sqlx::query_as(statement)
                    .bind(username)
                    .fetch_optional(&self.pool),
            )
            .await
        }?)
    }

    #[tracing::instrument(name = "accounts.postgres.snapshot", skip_all, fields(ddd.bounded_context.name = "accounts", input.id = id), err)]
    async fn snapshot(&self, id: i64) -> Result<AccountSnapshot> {
        let mut tx =
            wot_platform::observability::database("accounts", "BEGIN", self.pool.begin()).await?;
        {
            let statement = "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY";
            wot_platform::observability::database(
                "accounts",
                statement,
                sqlx::query(statement).execute(&mut *tx),
            )
            .await
        }?;
        let snapshot = read_snapshot(&mut tx, id).await?;
        wot_platform::observability::database("accounts", "COMMIT", tx.commit()).await?;
        Ok(snapshot)
    }

    #[tracing::instrument(name = "accounts.postgres.save_progression", skip_all, fields(ddd.bounded_context.name = "accounts", user.id = change.snapshot.id, input.previous_revision = change.previous_revision, output.outcome = tracing::field::Empty), err)]
    async fn save_progression(&self, change: &ProgressionChange) -> Result<bool> {
        let mut tx =
            wot_platform::observability::database("accounts", "BEGIN", self.pool.begin()).await?;
        let updated = apply_progression(&mut tx, change).await;
        finish_progression(tx, updated).await
    }

    async fn grant_receipt(
        &self,
        account_id: i64,
        operation: &GrantOperationId,
        grant: PlayerGrant,
    ) -> Result<Option<GrantReceipt>> {
        grant_receipts::find(&self.pool, account_id, operation, grant).await
    }

    async fn save_grant(
        &self,
        change: &ProgressionChange,
        operation: &GrantOperationId,
        grant: PlayerGrant,
    ) -> Result<GrantWrite> {
        grant_receipts::save(&self.pool, change, operation, grant).await
    }

    #[tracing::instrument(name = "accounts.postgres.save_ammunition", skip_all, fields(ddd.bounded_context.name = "accounts", user.id = change.snapshot.id, input.previous_revision = change.previous_revision), err)]
    async fn save_ammunition(&self, change: &AmmunitionChange) -> Result<bool> {
        let snapshot = &change.snapshot;
        let ammunition = change
            .ammunition()
            .context("Missing proposed vehicle ammunition")?;
        let mut tx =
            wot_platform::observability::database("accounts", "BEGIN", self.pool.begin()).await?;
        let updated = {
            let statement = "UPDATE accounts.accounts SET credits=$3, gold=$4, depot_shells=$5, revision=$6 WHERE id=$1 AND revision=$2";
            wot_platform::observability::database(
                "accounts",
                statement,
                sqlx::query(statement)
                    .bind(snapshot.id)
                    .bind(change.previous_revision)
                    .bind(snapshot.balances.credits)
                    .bind(snapshot.balances.gold)
                    .bind(sqlx::types::Json(&snapshot.depot_shells))
                    .bind(snapshot.revision)
                    .execute(&mut *tx),
            )
            .await
        }?;
        if updated.rows_affected() == 0 {
            return Ok(false);
        }

        save_vehicle_ammunition(&mut tx, snapshot.id, change.inventory_id, ammunition).await?;
        wot_platform::observability::database("accounts", "COMMIT", tx.commit()).await?;
        Ok(true)
    }

    #[tracing::instrument(name = "accounts.postgres.save_settings", skip_all, fields(ddd.bounded_context.name = "accounts", input.id = id, input.settings.count = settings.len(), output.outcome = tracing::field::Empty, output.revision = tracing::field::Empty), err)]
    async fn save_settings(
        &self,
        id: i64,
        settings: BTreeMap<i32, i32>,
    ) -> Result<SettingsOutcome> {
        let mut tx =
            wot_platform::observability::database("accounts", "BEGIN", self.pool.begin()).await?;
        let outcome = async {
            let statement = "SELECT revision, settings @> $2::jsonb FROM accounts.accounts WHERE id=$1 FOR UPDATE";
            let (previous_revision, unchanged): (i64, bool) = wot_platform::observability::database(
                "accounts",
                statement,
                sqlx::query_as(statement)
                    .bind(id)
                    .bind(sqlx::types::Json(&settings))
                    .fetch_optional(&mut *tx),
            )
            .await?
            .ok_or(AccountNotFound(id))?;
            if unchanged {
                return Ok(SettingsOutcome::Unchanged {
                    revision: previous_revision,
                });
            }

            let statement = "UPDATE accounts.accounts SET settings=settings || $2::jsonb, revision=revision+1 WHERE id=$1";
            wot_platform::observability::database(
                "accounts",
                statement,
                sqlx::query(statement)
                    .bind(id)
                    .bind(sqlx::types::Json(settings))
                    .execute(&mut *tx),
            )
            .await?;
            let snapshot = read_snapshot(&mut tx, id).await?;
            Ok(SettingsOutcome::Committed {
                previous_revision,
                snapshot: Box::new(AccountView(snapshot)),
            })
        }
        .await;
        match outcome {
            Ok(outcome) => {
                wot_platform::observability::database("accounts", "COMMIT", tx.commit()).await?;
                let (label, revision) = match &outcome {
                    SettingsOutcome::Unchanged { revision } => ("unchanged", *revision),
                    SettingsOutcome::Committed { snapshot, .. } => {
                        ("committed", snapshot.revision())
                    }
                };
                let span = tracing::Span::current();
                span.record("output.outcome", label);
                span.record("output.revision", revision);
                Ok(outcome)
            }
            Err(error) => {
                wot_platform::observability::database("accounts", "ROLLBACK", tx.rollback())
                    .await?;
                Err(error)
            }
        }
    }
}

#[tracing::instrument(name = "accounts.postgres.read_snapshot", skip_all, fields(ddd.bounded_context.name = "accounts", input.id = id), err)]
pub(super) async fn read_snapshot(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    id: i64,
) -> Result<AccountSnapshot> {
    let statement = "SELECT display_name, revision, credits, gold, bonds, free_xp, slots, berths, settings, depot_shells, progression, crew_roster, equipment_components FROM accounts.accounts WHERE id=$1";
    let row = wot_platform::observability::database(
        "accounts",
        statement,
        sqlx::query(statement).bind(id).fetch_optional(&mut **tx),
    )
    .await?
    .ok_or(AccountNotFound(id))?;
    let vehicles = {
        let statement = "SELECT inventory_id,catalog_key,ammunition FROM accounts.owned_vehicles WHERE account_id=$1 ORDER BY inventory_id";
        wot_platform::observability::database(
            "accounts",
            statement,
            sqlx::query(statement).bind(id).fetch_all(&mut **tx),
        )
        .await
    }?;
    let snapshot = AccountSnapshot {
        id,
        display_name: row.try_get("display_name")?,
        revision: row.try_get("revision")?,
        balances: Balances {
            credits: row.try_get("credits")?,
            gold: row.try_get("gold")?,
            bonds: row.try_get("bonds")?,
            equipment_components: row.try_get("equipment_components")?,
            free_xp: row.try_get("free_xp")?,
            slots: row.try_get("slots")?,
            berths: row.try_get("berths")?,
        },
        crew: row
            .try_get::<sqlx::types::Json<CrewRoster>, _>("crew_roster")?
            .0,
        progression: row
            .try_get::<sqlx::types::Json<ProgressionState>, _>("progression")?
            .0,
        settings: row
            .try_get::<sqlx::types::Json<BTreeMap<i32, i32>>, _>("settings")?
            .0,
        depot_shells: row
            .try_get::<sqlx::types::Json<ShellStock>, _>("depot_shells")?
            .0,
        vehicles: vehicles
            .into_iter()
            .map(|vehicle| {
                Ok(OwnedVehicle {
                    inventory_id: vehicle.try_get("inventory_id")?,
                    catalog_key: vehicle.try_get("catalog_key")?,
                    ammunition: vehicle
                        .try_get::<sqlx::types::Json<VehicleAmmunition>, _>("ammunition")?
                        .0,
                })
            })
            .collect::<Result<_>>()?,
    };
    Ok(snapshot)
}

#[cfg(test)]
async fn test_pool() -> PgPool {
    use sqlx::migrate::Migrate;
    let pool = PgPool::connect(&std::env::var("WOT_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let mut migration = pool.acquire().await.unwrap();
    migration.close_on_drop();
    migration.lock().await.unwrap();
    sqlx::query("CREATE SCHEMA IF NOT EXISTS accounts")
        .execute(&mut *migration)
        .await
        .unwrap();
    sqlx::query("SET search_path TO accounts")
        .execute(&mut *migration)
        .await
        .unwrap();
    crate::postgres::migrations()
        .run_direct(&mut *migration)
        .await
        .unwrap();
    migration.unlock().await.unwrap();
    drop(migration);

    pool
}

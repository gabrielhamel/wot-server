use super::PostgresAccounts;
use crate::{
    ProgressionChange,
    application::garage::battle::{BattleReport, BattleRepository, BattleWrite},
};
use anyhow::{Context, Result};
use sqlx::{Executor, Postgres, Transaction};
use wot_platform::observability::database;

#[cfg(test)]
mod tests;

async fn read<'a>(
    executor: impl Executor<'a, Database = Postgres>,
    account_id: i64,
    arena_id: i64,
) -> Result<Option<BattleReport>> {
    let statement = "SELECT details, notification FROM accounts.battle_reports WHERE account_id=$1 AND arena_id=$2 AND details IS NOT NULL";
    let row: Option<(Vec<u8>, Vec<u8>)> = database(
        "accounts",
        statement,
        sqlx::query_as(statement)
            .bind(account_id)
            .bind(arena_id)
            .fetch_optional(executor),
    )
    .await?;
    Ok(row.map(|(details, notification)| BattleReport {
        details,
        notification,
    }))
}

async fn apply(
    tx: &mut Transaction<'_, Postgres>,
    account_id: i64,
    arena_id: i64,
    change: Option<&ProgressionChange>,
    report: &BattleReport,
) -> Result<BattleWrite> {
    let statement = "SELECT id FROM accounts.accounts WHERE id=$1 FOR UPDATE";
    database(
        "accounts",
        statement,
        sqlx::query(statement).bind(account_id).fetch_one(&mut **tx),
    )
    .await?;
    let statement = "INSERT INTO accounts.battle_reports(account_id,arena_id,details,notification) VALUES($1,$2,$3,$4) ON CONFLICT (account_id,arena_id) DO NOTHING";
    let inserted = database(
        "accounts",
        statement,
        sqlx::query(statement)
            .bind(account_id)
            .bind(arena_id)
            .bind(&report.details)
            .bind(&report.notification)
            .execute(&mut **tx),
    )
    .await?;
    if inserted.rows_affected() == 0 {
        let report = read(&mut **tx, account_id, arena_id)
            .await?
            .context("Battle already settled and report expired")?;
        return Ok(BattleWrite::Replayed(report));
    }
    if let Some(change) = change
        && !super::apply_progression(tx, change).await?
    {
        return Ok(BattleWrite::Stale);
    }
    let statement =
        "UPDATE accounts.battle_reports SET details=NULL, notification=NULL, acknowledged=TRUE
        WHERE account_id=$1 AND arena_id IN (SELECT arena_id FROM accounts.battle_reports
            WHERE account_id=$1 AND details IS NOT NULL ORDER BY receipt_id DESC OFFSET 50)";
    database(
        "accounts",
        statement,
        sqlx::query(statement).bind(account_id).execute(&mut **tx),
    )
    .await?;
    Ok(BattleWrite::Committed)
}

#[async_trait::async_trait]
impl BattleRepository for PostgresAccounts {
    fn transient_battle_failure(&self, error: &anyhow::Error) -> bool {
        match error.downcast_ref::<sqlx::Error>() {
            Some(sqlx::Error::Io(_) | sqlx::Error::PoolTimedOut) => true,
            Some(sqlx::Error::Database(database)) => matches!(
                database.code().as_deref(),
                Some(
                    "40001"
                        | "40P01"
                        | "08000"
                        | "08003"
                        | "08006"
                        | "08007"
                        | "57P01"
                        | "57P02"
                        | "57P03"
                )
            ),
            _ => false,
        }
    }

    #[tracing::instrument(name = "accounts.postgres.save_battle", skip_all, fields(
        ddd.bounded_context.name = "accounts", user.id = account_id, input.arena.id = arena_id,
        input.previous_revision = change.map(|change| change.previous_revision), input.bytes = report.details.len(),
        output.outcome = tracing::field::Empty,
    ), err)]
    async fn save_battle(
        &self,
        account_id: i64,
        arena_id: i64,
        change: Option<&ProgressionChange>,
        report: &BattleReport,
    ) -> Result<BattleWrite> {
        let mut tx = database("accounts", "BEGIN", self.pool.begin()).await?;
        let result = apply(&mut tx, account_id, arena_id, change, report).await;
        if matches!(result, Ok(BattleWrite::Committed)) {
            database("accounts", "COMMIT", tx.commit()).await?;
        } else {
            database("accounts", "ROLLBACK", tx.rollback()).await?;
        }
        tracing::Span::current().record(
            "output.outcome",
            match result {
                Ok(BattleWrite::Committed) => "committed",
                Ok(BattleWrite::Replayed(_)) => "replayed",
                Ok(BattleWrite::Stale) => "stale",
                Err(_) => "failed",
            },
        );
        result
    }

    #[tracing::instrument(name = "accounts.battle.report", skip_all, fields(
        ddd.bounded_context.name = "accounts", user.id = account_id, input.arena.id = arena_id,
        output.outcome = tracing::field::Empty, output.bytes = tracing::field::Empty,
    ), err)]
    async fn battle_report(&self, account_id: i64, arena_id: i64) -> Result<Option<BattleReport>> {
        let report = read(&self.pool, account_id, arena_id).await?;
        let span = tracing::Span::current();
        if let Some(report) = &report {
            span.record("output.outcome", "found");
            span.record("output.bytes", report.details.len());
        } else {
            span.record("output.outcome", "missing");
        }
        Ok(report)
    }

    #[tracing::instrument(name = "accounts.battle.unread", skip_all, fields(
        ddd.bounded_context.name = "accounts", user.id = account_id, output.count = tracing::field::Empty,
    ), err)]
    async fn unread_battle_notifications(&self, account_id: i64) -> Result<Vec<(u64, Vec<u8>)>> {
        let statement = "SELECT arena_id, notification FROM accounts.battle_reports WHERE account_id=$1 AND details IS NOT NULL AND NOT acknowledged ORDER BY receipt_id DESC LIMIT 10";
        let rows: Vec<(i64, Vec<u8>)> = database(
            "accounts",
            statement,
            sqlx::query_as(statement)
                .bind(account_id)
                .fetch_all(&self.pool),
        )
        .await?;
        tracing::Span::current().record("output.count", rows.len());
        rows.into_iter()
            .rev()
            .map(|(id, data)| Ok((u64::try_from(id)?, data)))
            .collect()
    }

    #[tracing::instrument(name = "accounts.battle.acknowledge", skip_all, fields(
        ddd.bounded_context.name = "accounts", user.id = account_id, input.arena.id = arena_id,
        output.outcome = tracing::field::Empty,
    ), err)]
    async fn acknowledge_battle_notification(
        &self,
        account_id: i64,
        arena_id: i64,
    ) -> Result<bool> {
        let statement = "UPDATE accounts.battle_reports SET acknowledged=TRUE WHERE account_id=$1 AND arena_id=$2 AND NOT acknowledged";
        let updated = database(
            "accounts",
            statement,
            sqlx::query(statement)
                .bind(account_id)
                .bind(arena_id)
                .execute(&self.pool),
        )
        .await?
        .rows_affected()
            > 0;
        tracing::Span::current().record(
            "output.outcome",
            if updated { "acknowledged" } else { "unchanged" },
        );
        Ok(updated)
    }
}

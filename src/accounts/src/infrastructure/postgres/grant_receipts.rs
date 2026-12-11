use crate::application::grants::{GrantReceipt, GrantWrite};
use crate::{GrantOperationId, PlayerGrant, ProgressionChange};
use anyhow::{Context, Result};
use sqlx::{Executor, PgPool, Postgres, Transaction, types::Json};
use wot_platform::observability::database;

#[cfg(test)]
mod tests;

#[tracing::instrument(name = "accounts.grants.find_receipt", skip_all, fields(
    ddd.bounded_context.name = "accounts", user.id = account_id,
    output.outcome = tracing::field::Empty, output.revision = tracing::field::Empty
), err)]
pub(super) async fn find<'e>(
    executor: impl Executor<'e, Database = Postgres>,
    account_id: i64,
    operation: &GrantOperationId,
    grant: PlayerGrant,
) -> Result<Option<GrantReceipt>> {
    let statement = "SELECT account_id = $2 AND grant_payload = $3, committed_revision FROM accounts.grant_receipts WHERE operation_id = $1";
    let row: Option<(bool, i64)> = database(
        "accounts",
        statement,
        sqlx::query_as(statement)
            .bind(operation.as_str())
            .bind(account_id)
            .bind(Json(grant))
            .fetch_optional(executor),
    )
    .await?;
    let span = tracing::Span::current();
    let receipt = match row {
        Some((true, revision)) => {
            span.record("output.outcome", "replayed");
            span.record("output.revision", revision);
            Some(GrantReceipt::Applied { revision })
        }
        Some((false, _)) => {
            span.record("output.outcome", "operation_conflict");
            Some(GrantReceipt::OperationConflict)
        }
        None => {
            span.record("output.outcome", "missing");
            None
        }
    };
    Ok(receipt)
}

#[tracing::instrument(name = "accounts.postgres.save_grant", skip_all, fields(
    ddd.bounded_context.name = "accounts", user.id = change.snapshot.id,
    input.previous_revision = change.previous_revision, output.outcome = tracing::field::Empty,
    output.revision = tracing::field::Empty
), err)]
pub(super) async fn save(
    pool: &PgPool,
    change: &ProgressionChange,
    operation: &GrantOperationId,
    grant: PlayerGrant,
) -> Result<GrantWrite> {
    let span = tracing::Span::current();
    let mut tx = database("accounts", "BEGIN", pool.begin()).await?;
    let result = reserve_and_apply(&mut tx, change, operation, grant).await;
    if matches!(result, Ok(GrantWrite::Committed)) {
        database("accounts", "COMMIT", tx.commit()).await?;
    } else {
        database("accounts", "ROLLBACK", tx.rollback()).await?;
    }
    let outcome = match &result {
        Ok(GrantWrite::Committed) => {
            span.record("output.revision", change.snapshot.revision);
            "committed"
        }
        Ok(GrantWrite::Existing(GrantReceipt::Applied { revision })) => {
            span.record("output.revision", revision);
            "replayed"
        }
        Ok(GrantWrite::Existing(GrantReceipt::OperationConflict)) => "operation_conflict",
        Ok(GrantWrite::Stale) => "stale",
        Err(_) => "failed",
    };
    span.record("output.outcome", outcome);
    result
}

async fn reserve_and_apply(
    tx: &mut Transaction<'_, Postgres>,
    change: &ProgressionChange,
    operation: &GrantOperationId,
    grant: PlayerGrant,
) -> Result<GrantWrite> {
    let snapshot = &change.snapshot;
    let statement = "INSERT INTO accounts.grant_receipts(operation_id, account_id, grant_payload, committed_revision) VALUES ($1, $2, $3, $4) ON CONFLICT (operation_id) DO NOTHING";
    let inserted = database(
        "accounts",
        statement,
        sqlx::query(statement)
            .bind(operation.as_str())
            .bind(snapshot.id)
            .bind(Json(grant))
            .bind(snapshot.revision)
            .execute(&mut **tx),
    )
    .await?;
    if inserted.rows_affected() == 0 {
        let receipt = find(&mut **tx, snapshot.id, operation, grant)
            .await?
            .context("Conflicting grant receipt disappeared")?;
        return Ok(GrantWrite::Existing(receipt));
    }
    if super::apply_progression(tx, change).await? {
        Ok(GrantWrite::Committed)
    } else {
        Ok(GrantWrite::Stale)
    }
}

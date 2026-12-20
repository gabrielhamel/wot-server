use super::*;
use crate::application::GarageMutation;
use crate::infrastructure::postgres::PostgresAccounts;
use crate::{AccountRepository, AccountSnapshot, GrantCurrency};
use sqlx::migrate::Migrate;
use wot_screenplay::Actor;

fn grant_bonds(amount: i64) -> PlayerGrant {
    PlayerGrant::Currency {
        currency: GrantCurrency::Bonds,
        amount,
    }
}

fn plan(mut snapshot: AccountSnapshot, amount: i64) -> ProgressionChange {
    let previous_revision = snapshot.revision;
    GrantCurrency::Bonds
        .grant(&mut snapshot.balances, amount)
        .unwrap();
    snapshot.revision += 1;
    ProgressionChange {
        mutation: GarageMutation::Balance(GrantCurrency::Bonds),
        consumable_purchases: Vec::new(),
        shell_purchases: Vec::new(),
        hired_crew_member: None,
        snapshot,
        previous_revision,
    }
}

fn account_snapshot(id: i64) -> impl AsyncFnOnce(&PostgresAccounts) -> AccountSnapshot {
    async move |repository: &PostgresAccounts| repository.snapshot(id).await.unwrap()
}

fn commit_grant(
    change: &ProgressionChange,
    key: &GrantOperationId,
    grant: PlayerGrant,
) -> impl AsyncFnOnce(&mut PgPool) -> Result<GrantWrite> {
    async move |pool: &mut PgPool| save(pool, change, key, grant).await
}

fn receipt_for(
    account: i64,
    key: &GrantOperationId,
    grant: PlayerGrant,
) -> impl AsyncFnOnce(&PgPool) -> Option<GrantReceipt> {
    async move |pool: &PgPool| find(pool, account, key, grant).await.unwrap()
}

#[tokio::test]
#[ignore = "Requires WOT_TEST_DATABASE_URL; uses temporary accounts in that database"]
async fn grant_receipts_serialize_retries_and_roll_back_stale_operations() {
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

    let name = format!(
        "grant-receipt-{}",
        std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos()
    );
    let ids: Vec<i64> = sqlx::query_scalar("INSERT INTO accounts.accounts(username, display_name, password_hash) VALUES ($1, 'Grant', 'fixture'), ($2, 'Other', 'fixture') RETURNING id")
        .bind(&name).bind(format!("{name}-other")).fetch_all(&pool).await.unwrap();
    let account = ids[0];
    let other = ids[1];
    let reader = Actor::named("Account reader").who_can(PostgresAccounts::new(pool.clone()));
    let mut admin = Actor::named("Administrator").who_can(pool.clone());
    let key = GrantOperationId::parse(&name).unwrap();
    let next_key = GrantOperationId::parse(&format!("{name}-next")).unwrap();
    let grant = grant_bonds(7);
    let fresh = reader.asks_async(account_snapshot(account)).await;
    assert_eq!(fresh.balances, crate::Balances::default());
    assert_eq!(fresh.crew, crate::CrewRoster::default());
    assert_eq!(fresh.progression, crate::ProgressionState::default());
    let change = plan(fresh, 7);
    let mut retry = Actor::named("Retrying administrator").who_can(pool.clone());
    let (a, b) = tokio::try_join!(
        admin.attempts_to_async(commit_grant(&change, &key, grant)),
        retry.attempts_to_async(commit_grant(&change, &key, grant)),
    )
    .unwrap();
    assert!(matches!(
        (a, b),
        (
            GrantWrite::Committed,
            GrantWrite::Existing(GrantReceipt::Applied { revision: 2 })
        ) | (
            GrantWrite::Existing(GrantReceipt::Applied { revision: 2 }),
            GrantWrite::Committed
        )
    ));
    let after = reader.asks_async(account_snapshot(account)).await;
    assert_eq!((after.revision, after.balances.bonds), (2, 7));

    assert!(matches!(
        admin
            .asks_async(receipt_for(account, &key, grant_bonds(8)))
            .await,
        Some(GrantReceipt::OperationConflict)
    ));
    let other_change = plan(reader.asks_async(account_snapshot(other)).await, 7);
    assert!(matches!(
        admin
            .attempts_to_async(commit_grant(&other_change, &key, grant))
            .await
            .unwrap(),
        GrantWrite::Existing(GrantReceipt::OperationConflict)
    ));
    assert_eq!(
        reader
            .asks_async(account_snapshot(other))
            .await
            .balances
            .bonds,
        0
    );

    assert!(matches!(
        admin
            .attempts_to_async(commit_grant(&change, &next_key, grant))
            .await
            .unwrap(),
        GrantWrite::Stale
    ));
    assert!(
        admin
            .asks_async(receipt_for(account, &next_key, grant))
            .await
            .is_none()
    );
    let next = plan(after, 7);
    assert!(matches!(
        admin
            .attempts_to_async(commit_grant(&next, &next_key, grant))
            .await
            .unwrap(),
        GrantWrite::Committed
    ));
    assert!(matches!(
        admin.asks_async(receipt_for(account, &key, grant)).await,
        Some(GrantReceipt::Applied { revision: 2 })
    ));
    let after = reader.asks_async(account_snapshot(account)).await;
    assert_eq!((after.revision, after.balances.bonds), (3, 14));
    sqlx::query("DELETE FROM accounts.accounts WHERE id = ANY($1)")
        .bind(ids)
        .execute(&pool)
        .await
        .unwrap();
}

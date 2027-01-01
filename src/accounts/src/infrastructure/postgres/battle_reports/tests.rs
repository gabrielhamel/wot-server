use super::*;
use crate::{
    AccountRepository,
    application::{GarageMutation, OwnedVehicleChange},
};
use wot_screenplay::Actor;

fn settle<'a>(
    account: i64,
    arena: i64,
    change: Option<&'a ProgressionChange>,
    report: &'a BattleReport,
) -> impl AsyncFnOnce(&mut PostgresAccounts) -> Result<BattleWrite> + 'a {
    async move |repo| repo.save_battle(account, arena, change, report).await
}

#[tokio::test]
#[ignore = "Requires WOT_TEST_DATABASE_URL; uses temporary accounts in that database"]
async fn battle_reports_are_private_and_committed_once() {
    let pool = super::super::test_pool().await;
    let name = format!(
        "battle-result-{}",
        std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos()
    );
    let ids: Vec<i64> = sqlx::query_scalar("INSERT INTO accounts.accounts(username, display_name, password_hash) VALUES ($1, 'Driver', 'fixture'), ($2, 'Rival', 'fixture') RETURNING id")
        .bind(&name).bind(format!("{name}-other")).fetch_all(&pool).await.unwrap();
    let (account, other) = (ids[0], ids[1]);
    let mut driver = Actor::named("Driver").who_can(PostgresAccounts::new(pool.clone()));
    let mut retry = Actor::named("Retry worker").who_can(PostgresAccounts::new(pool.clone()));
    let mut snapshot = driver
        .asks_async(async |repo| repo.snapshot(account).await.unwrap())
        .await;
    let credits = snapshot.balances.credits;
    snapshot.balances.credits += 123;
    snapshot.revision += 1;
    let change = ProgressionChange {
        previous_revision: snapshot.revision - 1,
        snapshot,
        mutation: GarageMutation::Progression(OwnedVehicleChange::None),
        consumable_purchases: Vec::new(),
        shell_purchases: Vec::new(),
        hired_crew_member: None,
    };
    let report = BattleReport {
        details: vec![1],
        notification: vec![2],
    };
    let (a, b) = tokio::try_join!(
        driver.attempts_to_async(settle(account, 1, Some(&change), &report)),
        retry.attempts_to_async(settle(account, 1, Some(&change), &report)),
    )
    .unwrap();
    assert!(
        matches!((a,b), (BattleWrite::Committed, BattleWrite::Replayed(saved)) |
        (BattleWrite::Replayed(saved), BattleWrite::Committed) if saved == report)
    );
    assert!(matches!(
        driver
            .attempts_to_async(settle(account, 2, Some(&change), &report))
            .await
            .unwrap(),
        BattleWrite::Stale
    ));
    let reader = Actor::named("Returning player").who_can(PostgresAccounts::new(pool.clone()));
    let repo = reader.ability();
    assert!(repo.transient_battle_failure(&sqlx::Error::PoolTimedOut.into()));
    let interrupted = sqlx::Error::Io(std::io::ErrorKind::ConnectionReset.into());
    assert!(repo.transient_battle_failure(&anyhow::Error::new(interrupted).context("COMMIT")));
    assert!(!repo.transient_battle_failure(&sqlx::Error::RowNotFound.into()));
    for (state, retry) in [("40001", true), ("40P01", true), ("23505", false)] {
        let statement = format!("DO $$ BEGIN RAISE SQLSTATE '{state}'; END $$");
        let error = sqlx::query(&statement).execute(&pool).await.unwrap_err();
        assert_eq!(repo.transient_battle_failure(&error.into()), retry);
    }
    let reconnected = repo.snapshot(account).await.unwrap();
    assert_eq!(
        (reconnected.revision, reconnected.balances.credits),
        (2, credits + 123)
    );
    assert_eq!(repo.battle_report(account, 2).await.unwrap(), None);
    assert_eq!(repo.battle_report(other, 1).await.unwrap(), None);
    assert!(
        !repo
            .acknowledge_battle_notification(other, 1)
            .await
            .unwrap()
    );
    assert_eq!(
        repo.unread_battle_notifications(account).await.unwrap(),
        [(1, vec![2])]
    );
    assert!(
        repo.acknowledge_battle_notification(account, 1)
            .await
            .unwrap()
    );
    assert!(
        !repo
            .acknowledge_battle_notification(account, 1)
            .await
            .unwrap()
    );
    assert!(
        repo.unread_battle_notifications(account)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        repo.battle_report(account, 1).await.unwrap().as_ref(),
        Some(&report)
    );

    for arena in (2..=51).rev() {
        driver
            .attempts_to_async(settle(account, arena, None, &report))
            .await
            .unwrap();
    }
    let pending = repo.unread_battle_notifications(account).await.unwrap();
    assert_eq!(pending.len(), 10);
    assert_eq!((pending[0].0, pending[9].0), (11, 2));
    assert_eq!(repo.battle_report(account, 1).await.unwrap(), None);
    assert_eq!(
        repo.battle_report(account, 2).await.unwrap().as_ref(),
        Some(&report)
    );
    assert!(
        driver
            .attempts_to_async(settle(account, 1, None, &report))
            .await
            .is_err()
    );
    assert_eq!(repo.snapshot(account).await.unwrap().revision, 2);
    sqlx::query("DELETE FROM accounts.accounts WHERE id = ANY($1)")
        .bind(ids)
        .execute(&pool)
        .await
        .unwrap();
}

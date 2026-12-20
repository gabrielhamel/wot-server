use anyhow::{Context, Result};
use sqlx::{
    PgConnection, PgPool,
    migrate::{Migrate, Migrator},
    postgres::PgPoolOptions,
};
use std::time::Duration;

use wot_platform::observability::database;

#[tracing::instrument(name = "server.connect_database", skip_all, fields(ddd.bounded_context.name = "server", input.pool.max_connections = connections), err)]
pub async fn connect_database(url: &str, connections: u32) -> Result<PgPool> {
    let pool = PgPoolOptions::new()
        .max_connections(connections)
        .acquire_timeout(Duration::from_secs(5))
        .connect(url)
        .await
        .context("Connect to PostgreSQL")?;
    migrate(&pool).await?;
    Ok(pool)
}

#[tracing::instrument(name = "server.migrate_database", skip_all, fields(ddd.bounded_context.name = "server"), err)]
async fn migrate(pool: &PgPool) -> Result<()> {
    let mut conn = pool.acquire().await?;
    // A failed or cancelled migration may leave session settings or a SQLx lock.
    conn.close_on_drop();
    // SQLx's PostgreSQL lock is reentrant on this connection. Hold it across
    // all schema initializations.
    conn.lock().await?;
    for statement in [
        "CREATE SCHEMA IF NOT EXISTS accounts",
        "CREATE SCHEMA IF NOT EXISTS social",
        "CREATE SCHEMA IF NOT EXISTS player_administration",
    ] {
        database(
            "server",
            statement,
            sqlx::query(statement).execute(&mut *conn),
        )
        .await?;
    }
    migrate_context(&mut conn, "accounts", wot_accounts::postgres::migrations()).await?;
    migrate_context(&mut conn, "social", wot_social::postgres::migrations()).await?;
    migrate_context(
        &mut conn,
        "player_administration",
        wot_player_administration::postgres::migrations(),
    )
    .await?;
    conn.unlock().await?;
    Ok(())
}

#[tracing::instrument(name = "server.migrate_context", skip_all, fields(ddd.bounded_context.name = "server", input.schema = schema), err)]
async fn migrate_context(
    conn: &mut PgConnection,
    schema: &'static str,
    migrator: &Migrator,
) -> Result<()> {
    let statement = "SELECT pg_catalog.set_config('search_path', $1, false)";
    database(
        "server",
        statement,
        sqlx::query(statement).bind(schema).execute(&mut *conn),
    )
    .await?;
    migrator
        .run_direct(conn)
        .await
        .with_context(|| format!("Migrate {schema} schema"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::{ConnectOptions, postgres::PgConnectOptions};
    use wot_screenplay::Actor;
    use wot_social::contract::{
        FriendshipAction, FriendshipChange, FriendshipRejection, PrivateMessageRejection,
    };

    #[tokio::test]
    #[ignore = "Requires WOT_TEST_DATABASE_URL with permission to create a test database"]
    async fn initializes_context_storage() {
        let url = std::env::var("WOT_TEST_DATABASE_URL").unwrap();
        let pool = PgPool::connect(&url).await.unwrap();
        let name = format!(
            "context_storage_{}",
            std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos()
        );
        sqlx::query(&format!("CREATE DATABASE {name}"))
            .execute(&pool)
            .await
            .unwrap();
        let options = url.parse::<PgConnectOptions>().unwrap().database(&name);
        let database_url = options.to_url_lossy().to_string();
        let initialized = connect_database(&database_url, 1).await.unwrap();
        let ids: Vec<i64> = sqlx::query_scalar("INSERT INTO accounts.accounts(username, display_name, password_hash) VALUES ('alice', 'Alice', 'fixture'), ('bob', 'Bob', 'fixture') RETURNING id")
            .fetch_all(&initialized).await.unwrap();
        let [alice, bob] = ids.as_slice() else {
            panic!("Expected two accounts")
        };
        let mut player = Actor::named("Chat participant").who_can(wot_social::postgres::service(
            initialized.clone(),
            wot_accounts::postgres::directory(initialized.clone()),
        ));
        player
            .attempts_to_async(async |social| {
                social
                    .friendship(*alice, *bob, FriendshipAction::Save)
                    .await
            })
            .await
            .unwrap()
            .committed()
            .unwrap();
        assert!(
            player
                .asks_async(async |social| social.history(*alice, *bob).await)
                .await
                .unwrap()
                .is_empty()
        );
        let saved_pairs: i64 =
            sqlx::query_scalar("SELECT count(*) FROM social.private_conversations")
                .fetch_one(&initialized)
                .await
                .unwrap();
        assert_eq!(saved_pairs, 0);
        let message = player
            .attempts_to_async(async |social| {
                social
                    .send_private_message(*alice, *bob, "Saved before restart")
                    .await
            })
            .await
            .unwrap()
            .unwrap()
            .id;
        assert_eq!(
            player
                .asks_async(async |social| social.history(*alice, *bob).await)
                .await
                .unwrap()[0]
                .id,
            message
        );
        initialized.close().await;

        let restarted = connect_database(&database_url, 1).await.unwrap();
        let mut player = Actor::named("Chat participant").who_can(wot_social::postgres::service(
            restarted.clone(),
            wot_accounts::postgres::directory(restarted.clone()),
        ));
        let roster = player
            .asks_async(async |social| social.roster(*alice).await)
            .await
            .unwrap();
        assert_eq!(roster[0].player.name, "Bob");
        for (reader, peer) in [(alice, bob), (bob, alice)] {
            let rooms = player
                .asks_async(async |social| social.restore(*reader).await)
                .await
                .unwrap();
            assert_eq!(rooms.len(), 1);
            assert_eq!(rooms[0].peer(*reader).unwrap().id, *peer);
            assert_eq!(rooms[0].history[0].id, message);
            assert_eq!(rooms[0].history[0].text, "Saved before restart");
        }
        assert_eq!(
            player
                .attempts_to_async(async |social| social
                    .friendship(*alice, i64::MAX, FriendshipAction::Save)
                    .await)
                .await
                .unwrap(),
            FriendshipChange::Rejected(FriendshipRejection::UnknownPlayer)
        );
        assert_eq!(
            player
                .attempts_to_async(async |social| social
                    .send_private_message(*alice, i64::MAX, "Unknown recipient")
                    .await)
                .await
                .unwrap()
                .unwrap_err(),
            PrivateMessageRejection::InvalidRecipient
        );

        let cross_context_keys: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_constraint c JOIN pg_class src ON src.oid=c.conrelid JOIN pg_class dst ON dst.oid=c.confrelid WHERE c.contype='f' AND src.relnamespace IN ('accounts'::regnamespace, 'social'::regnamespace, 'player_administration'::regnamespace) AND src.relnamespace<>dst.relnamespace",
        ).fetch_one(&restarted).await.unwrap();
        assert_eq!(cross_context_keys, 0);
        let public_objects_absent: bool =
            sqlx::query_scalar("SELECT to_regclass('public._sqlx_migrations') IS NULL AND to_regclass('public.account_directory') IS NULL")
                .fetch_one(&restarted)
                .await
                .unwrap();
        assert!(public_objects_absent);
        for (schema, migrator) in [
            ("accounts", wot_accounts::postgres::migrations()),
            ("social", wot_social::postgres::migrations()),
            (
                "player_administration",
                wot_player_administration::postgres::migrations(),
            ),
        ] {
            let query = format!(
                "SELECT version, checksum, success FROM {schema}._sqlx_migrations ORDER BY version"
            );
            let applied: Vec<(i64, Vec<u8>, bool)> =
                sqlx::query_as(&query).fetch_all(&restarted).await.unwrap();
            let expected: Vec<_> = migrator
                .iter()
                .filter(|migration| migration.migration_type.is_up_migration())
                .map(|migration| (migration.version, migration.checksum.to_vec(), true))
                .collect();
            assert_eq!(applied, expected, "{schema} migration history");
        }
        restarted.close().await;
        sqlx::query(&format!("DROP DATABASE {name}"))
            .execute(&pool)
            .await
            .unwrap();
    }
}

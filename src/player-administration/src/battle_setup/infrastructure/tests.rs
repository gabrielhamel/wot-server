use super::{BattleRepository, BattleSetup, Collection, Page, PgPool, PostgresBattleLibrary};
use sqlx::postgres::PgConnectOptions;
use wot_screenplay::Actor;

struct Administrator {
    id: i64,
    library: PostgresBattleLibrary,
}

fn administrator(id: i64, pool: &PgPool) -> Actor<Administrator> {
    Actor::named("Administrator").who_can(Administrator {
        id,
        library: PostgresBattleLibrary::new(pool.clone()),
    })
}

fn record_launch(battle: u32, launch: u8) -> impl AsyncFnOnce(&mut Administrator) {
    async move |admin: &mut Administrator| {
        let setup: BattleSetup = serde_json::from_value(serde_json::json!({
            "arena_type": launch, "duration_seconds": 900, "players": [],
            "bots": [
                {"team": 1, "behavior": "stationary", "loadout": {"vehicle": 1}},
                {"team": 2, "behavior": "stationary", "loadout": {"vehicle": 1}}
            ],
            "parameters": {}
        }))
        .unwrap();
        admin
            .library
            .record(
                admin.id,
                battle,
                &[launch; 16],
                &format!("Map {launch}"),
                &setup,
            )
            .await
            .unwrap();
    }
}

fn history(page: u32) -> impl AsyncFnOnce(&Administrator) -> Page {
    async move |admin: &Administrator| {
        admin
            .library
            .list(admin.id, Collection::History, page)
            .await
            .unwrap()
    }
}

fn load(id: i64) -> impl AsyncFnOnce(&Administrator) -> Option<BattleSetup> {
    async move |admin: &Administrator| {
        admin
            .library
            .load(admin.id, Collection::History, id)
            .await
            .unwrap()
    }
}

async fn connect(options: &PgConnectOptions) -> PgPool {
    let pool = PgPool::connect_with(options.clone()).await.unwrap();
    let mut migration = pool.acquire().await.unwrap();
    migration.close_on_drop();
    sqlx::query("CREATE SCHEMA IF NOT EXISTS player_administration")
        .execute(&mut *migration)
        .await
        .unwrap();
    sqlx::query("SET search_path TO player_administration")
        .execute(&mut *migration)
        .await
        .unwrap();
    crate::postgres::migrations()
        .run_direct(&mut *migration)
        .await
        .unwrap();
    pool
}

#[tokio::test]
#[ignore = "Requires WOT_TEST_DATABASE_URL with permission to create a test database"]
async fn battle_history_preserves_launches_across_restarts() {
    let url = std::env::var("WOT_TEST_DATABASE_URL").unwrap();
    let root = PgPool::connect(&url).await.unwrap();
    let name = format!(
        "battle_history_{}",
        std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos()
    );
    sqlx::query(&format!("CREATE DATABASE {name}"))
        .execute(&root)
        .await
        .unwrap();
    let options = url.parse::<PgConnectOptions>().unwrap().database(&name);
    let pool = connect(&options).await;
    let mut owner = administrator(1, &pool);
    for launch in 1..=30 {
        owner
            .attempts_to_async(record_launch(u32::from(launch), launch))
            .await;
    }
    pool.close().await;

    let restarted = connect(&options).await;
    let mut owner = administrator(1, &restarted);
    owner.attempts_to_async(record_launch(1, 1)).await;
    assert_eq!(owner.asks_async(history(1)).await.total, 30);
    owner.attempts_to_async(record_launch(1, 31)).await;
    let mut other = administrator(2, &restarted);
    other.attempts_to_async(record_launch(2, 32)).await;

    let first = owner.asks_async(history(1)).await;
    let second = owner.asks_async(history(2)).await;
    assert_eq!((first.total, second.total), (31, 31));
    assert_eq!((first.data.len(), second.data.len()), (30, 1));
    let maps = first
        .data
        .iter()
        .chain(&second.data)
        .map(|row| row.map_name.as_str());
    assert!(maps.eq((1..=31).rev().map(|n| format!("Map {n}"))));
    assert!(owner.asks_async(history(3)).await.data.is_empty());
    for (row, arena) in [(&first.data[0], 31), (&second.data[0], 1)] {
        let id = row.id.parse().unwrap();
        assert_eq!(owner.asks_async(load(id)).await.unwrap().arena_type, arena);
        assert!(other.asks_async(load(id)).await.is_none());
    }
    assert_eq!(other.asks_async(history(1)).await.total, 1);
    restarted.close().await;
    sqlx::query(&format!("DROP DATABASE {name}"))
        .execute(&root)
        .await
        .unwrap();
}

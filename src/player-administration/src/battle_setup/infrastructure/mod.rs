use super::application::BattleRepository;
use super::domain::{BattleSetup, Collection, PAGE_SIZE, Page, Summary};
use anyhow::Result;
use sqlx::{PgPool, types::Json};
use wot_platform::observability::database;

const CONTEXT: &str = "player_administration";

pub(super) struct PostgresBattleLibrary {
    pool: PgPool,
}

impl PostgresBattleLibrary {
    pub(super) fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

fn table(collection: Collection) -> &'static str {
    match collection {
        Collection::Saved => "player_administration.saved_battles",
        Collection::History => "player_administration.battle_history",
    }
}

#[async_trait::async_trait]
impl BattleRepository for PostgresBattleLibrary {
    async fn save(
        &self,
        admin: i64,
        name: &str,
        map: &str,
        setup: &BattleSetup,
    ) -> Result<Option<i64>> {
        let sql = "INSERT INTO player_administration.saved_battles
                   (admin_id, name, name_key, map_name, setup) VALUES ($1, $2, $3, $4, $5)
                   ON CONFLICT (admin_id, name_key) DO NOTHING RETURNING id";
        Ok(database(
            CONTEXT,
            sql,
            sqlx::query_scalar(sql)
                .bind(admin)
                .bind(name)
                .bind(name.to_lowercase())
                .bind(map)
                .bind(Json(setup))
                .fetch_optional(&self.pool),
        )
        .await?)
    }

    async fn list(&self, admin: i64, collection: Collection, page: u32) -> Result<Page> {
        let table = table(collection);
        let name = match collection {
            Collection::Saved => "name",
            Collection::History => "NULL::text",
        };
        let sql = format!(
            "SELECT (SELECT count(*) FROM {table} WHERE admin_id = $1),
                    COALESCE(jsonb_agg(entry ORDER BY entry.id::bigint DESC), '[]'::jsonb)
             FROM (
                 SELECT id::text AS id, {name} AS name, map_name,
                        jsonb_array_length(setup->'players') AS player_count,
                        jsonb_array_length(setup->'bots') AS bot_count,
                        floor(extract(epoch FROM created_at) * 1000)::bigint AS created_at
                 FROM {table} WHERE admin_id = $1
                 ORDER BY {table}.id DESC LIMIT $2 OFFSET $3
             ) AS entry"
        );
        let offset = i64::from(page.saturating_sub(1)) * PAGE_SIZE;
        let (total, Json(data)): (i64, Json<Vec<Summary>>) = database(
            CONTEXT,
            &sql,
            sqlx::query_as(&sql)
                .bind(admin)
                .bind(PAGE_SIZE)
                .bind(offset)
                .fetch_one(&self.pool),
        )
        .await?;
        Ok(Page { data, total })
    }

    async fn load(
        &self,
        admin: i64,
        collection: Collection,
        id: i64,
    ) -> Result<Option<BattleSetup>> {
        let sql = format!(
            "SELECT setup FROM {} WHERE admin_id = $1 AND id = $2",
            table(collection)
        );
        let setup: Option<Json<BattleSetup>> = database(
            CONTEXT,
            &sql,
            sqlx::query_scalar(&sql)
                .bind(admin)
                .bind(id)
                .fetch_optional(&self.pool),
        )
        .await?;
        Ok(setup.map(|Json(value)| value))
    }

    async fn record(
        &self,
        admin: i64,
        battle: u32,
        key: &[u8; 16],
        map: &str,
        setup: &BattleSetup,
    ) -> Result<()> {
        let sql = "INSERT INTO player_administration.battle_history
                   (admin_id, battle_id, launch_key, map_name, setup) VALUES ($1, $2, $3, $4, $5)
                   ON CONFLICT (launch_key) DO NOTHING";
        database(CONTEXT, sql, async {
            tokio::time::timeout(
                std::time::Duration::from_secs(2),
                sqlx::query(sql)
                    .bind(admin)
                    .bind(i64::from(battle))
                    .bind(key.as_slice())
                    .bind(map)
                    .bind(Json(setup))
                    .execute(&self.pool),
            )
            .await??;
            Ok::<_, anyhow::Error>(())
        })
        .await
    }
}

#[cfg(test)]
mod tests;

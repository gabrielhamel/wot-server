use super::domain::{BattleSetup, Collection, Page};
use anyhow::Result;
use argon2::password_hash::rand_core::{OsRng, RngCore};
use std::sync::Arc;
use tracing::Instrument;

#[async_trait::async_trait]
pub(super) trait BattleRepository: Send + Sync + 'static {
    async fn save(
        &self,
        admin: i64,
        name: &str,
        map: &str,
        setup: &BattleSetup,
    ) -> Result<Option<i64>>;
    async fn list(&self, admin: i64, collection: Collection, page: u32) -> Result<Page>;
    async fn load(
        &self,
        admin: i64,
        collection: Collection,
        id: i64,
    ) -> Result<Option<BattleSetup>>;
    async fn record(
        &self,
        admin: i64,
        battle: u32,
        key: &[u8; 16],
        map: &str,
        setup: &BattleSetup,
    ) -> Result<()>;
}

#[derive(Clone)]
pub struct BattleLibrary {
    repository: Arc<dyn BattleRepository>,
}

pub(super) enum SaveResult {
    Saved(i64),
    Invalid(&'static str),
    Conflict,
}

impl BattleLibrary {
    pub(super) fn new(repository: impl BattleRepository) -> Self {
        Self {
            repository: Arc::new(repository),
        }
    }

    pub(super) async fn save(
        &self,
        admin: i64,
        name: &str,
        map: &str,
        mut setup: BattleSetup,
    ) -> Result<SaveResult> {
        let name = name.trim();
        if let Err(message) = setup.prepare_save(name, map) {
            return Ok(SaveResult::Invalid(message));
        }
        Ok(
            match self.repository.save(admin, name, map, &setup).await? {
                Some(id) => SaveResult::Saved(id),
                None => SaveResult::Conflict,
            },
        )
    }

    pub(super) async fn list(&self, admin: i64, collection: Collection, page: u32) -> Result<Page> {
        self.repository.list(admin, collection, page).await
    }

    pub(super) async fn load(
        &self,
        admin: i64,
        collection: Collection,
        id: i64,
    ) -> Result<Option<BattleSetup>> {
        self.repository.load(admin, collection, id).await
    }

    #[tracing::instrument(name = "admin.record_battle_start", skip_all, fields(
        ddd.bounded_context.name = "player_administration", user.id = admin, input.battle.id = battle,
        input.arena_type_id = setup.arena_type, input.players.count = setup.players.len(),
        input.bots.count = setup.bots.len(), output.outcome = tracing::field::Empty,
        otel.status_code = tracing::field::Empty,
    ))]
    pub(super) async fn record_start(
        &self,
        admin: i64,
        battle: u32,
        map: String,
        setup: BattleSetup,
    ) -> bool {
        let repository = self.repository.clone();
        let write = async move {
            let mut key = [0; 16];
            OsRng
                .try_fill_bytes(&mut key)
                .map_err(|_| anyhow::anyhow!("Could not allocate a launch key"))?;
            if repository
                .record(admin, battle, &key, &map, &setup)
                .await
                .is_err()
            {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                repository.record(admin, battle, &key, &map, &setup).await?;
            }
            Ok::<_, anyhow::Error>(())
        };
        let span = tracing::Span::current();
        if matches!(tokio::spawn(write.in_current_span()).await, Ok(Ok(()))) {
            span.record("output.outcome", "recorded");
            true
        } else {
            span.record("output.outcome", "failed");
            span.record("otel.status_code", "ERROR");
            tracing::error!("Battle started but its history could not be confirmed");
            false
        }
    }
}

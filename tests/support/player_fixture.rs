use anyhow::Result;
use argon2::{
    Argon2, PasswordHasher,
    password_hash::{SaltString, rand_core::OsRng},
};
use std::sync::{Arc, OnceLock};
use wot_accounts::test_support::{AccountSnapshot, GarageCatalog, PostgresAccounts};
use wot_platform::mercury::app::dispatch::ScriptDispatch;
use wot_resources::ResourceBundle;
use wot_screenplay::Actor;

pub struct SessionResources {
    pub bundle: ResourceBundle,
    pub starter: [String; 1],
    pub catalog: Arc<GarageCatalog>,
    pub script: Arc<ScriptDispatch>,
}

pub struct TestServer {
    pub database_url: String,
    resource_dir: std::path::PathBuf,
}

impl TestServer {
    pub fn from_environment() -> Self {
        Self {
            database_url: std::env::var("WOT_TEST_DATABASE_URL").expect("WOT_TEST_DATABASE_URL"),
            resource_dir: std::env::var_os("WOT_RESOURCE_DIR")
                .expect("WOT_RESOURCE_DIR")
                .into(),
        }
    }

    pub fn resources(&self) -> ResourceBundle {
        ResourceBundle::open(&self.resource_dir).unwrap()
    }

    pub fn session_resources(&self) -> &'static SessionResources {
        static RESOURCES: OnceLock<SessionResources> = OnceLock::new();
        RESOURCES.get_or_init(|| {
            let bundle = self.resources();
            let starter = ["usa:A01_T1_Cunningham".to_owned()];
            let catalog = GarageCatalog::load(bundle.clone(), &starter).unwrap();
            let script = ScriptDispatch::new(wot_platform::mercury::script::load(&bundle).unwrap());
            SessionResources {
                bundle,
                starter,
                catalog: Arc::new(catalog),
                script: Arc::new(script),
            }
        })
    }

    pub async fn repository(&self, connections: u32) -> PostgresAccounts {
        PostgresAccounts::new(
            wot_server_runtime::test_support::connect_database(&self.database_url, connections)
                .await
                .unwrap(),
        )
    }
}

pub fn server_operator() -> Actor<TestServer> {
    Actor::named("Server operator").who_can(TestServer::from_environment())
}

pub async fn insert_player(
    repository: &PostgresAccounts,
    username: &str,
    display_name: &str,
    password: &str,
    vehicles: &[String],
) -> Result<i64> {
    insert_player_with_inventory(repository, username, display_name, password, 1, vehicles).await
}

pub async fn insert_player_with_inventory(
    repository: &PostgresAccounts,
    username: &str,
    display_name: &str,
    password: &str,
    first_id: i64,
    vehicles: &[String],
) -> Result<i64> {
    let catalog = &TestServer::from_environment().session_resources().catalog;
    let mut snapshot = AccountSnapshot {
        id: 0,
        display_name: display_name.into(),
        revision: 1,
        balances: Default::default(),
        crew: Default::default(),
        vehicles: vec![],
        depot_shells: Default::default(),
        progression: Default::default(),
        settings: Default::default(),
    };
    for (inventory_id, key) in (first_id..).zip(vehicles) {
        catalog.add_stock_vehicle(&mut snapshot, inventory_id, key)?;
    }
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &SaltString::generate(&mut OsRng))
        .map_err(|error| anyhow::anyhow!("Hash fixture password: {error}"))?
        .to_string();
    let pool = repository.connection_pool();
    let mut tx = pool.begin().await?;
    let id = sqlx::query_scalar(
        "INSERT INTO accounts.accounts(username, display_name, password_hash, crew_roster, credits, gold) VALUES($1,$2,$3,$4,100000000,1000000) RETURNING id",
    )
    .bind(username)
    .bind(display_name)
    .bind(hash)
    .bind(sqlx::types::Json(snapshot.crew))
    .fetch_one(&mut *tx)
    .await?;
    for vehicle in snapshot.vehicles {
        sqlx::query(
            "INSERT INTO accounts.owned_vehicles(account_id, inventory_id, catalog_key, ammunition) VALUES($1,$2,$3,$4)",
        )
        .bind(id)
        .bind(vehicle.inventory_id)
        .bind(vehicle.catalog_key)
        .bind(sqlx::types::Json(vehicle.ammunition))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(id)
}

pub fn gateway_accounts(
    repository: &PostgresAccounts,
    catalog: &Arc<GarageCatalog>,
) -> wot_player_sessions::GatewayAccounts {
    use wot_accounts::test_support::{Accounts, game_accounts, garage_commands, garage_queries};

    let accounts = Accounts::new(repository.clone());
    wot_player_sessions::GatewayAccounts {
        accounts: game_accounts(accounts.clone()),
        catalog: garage_queries(catalog.clone()),
        garage: garage_commands(accounts, catalog.clone()),
    }
}

/// Advance the persisted revision after planning and before the conditional write.
pub fn race_garage_commit<T>(
    accounts: &wot_accounts::test_support::Accounts,
    account_id: i64,
    request: impl FnOnce() -> T,
) -> T {
    let (planning_finished, resume) = super::telemetry_capture::pause_next_transition(
        "accounts.garage.commit_progression",
        Some(account_id),
    );
    let runtime = tokio::runtime::Handle::current();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            planning_finished
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();
            runtime
                .block_on(accounts.save_settings(account_id, [(102, 8)].into()))
                .unwrap();
            resume.send(()).unwrap();
        });
        request()
    })
}

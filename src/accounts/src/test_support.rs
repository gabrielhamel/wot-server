//! Accounts fixtures for verification of storage and garage decisions.

use std::sync::Arc;

use super::{
    contract::{
        AccountView, GameAccounts, PlayerAccess, PlayerDirectory,
        garage::{GarageCommands, GarageQueries},
    },
    infrastructure::directory::PostgresPlayerDirectory,
};

pub use super::application::{
    AccountNotFound, AccountRepository, Accounts, DepotSaleRequest, PlayerProvision,
    ProgressionChange, ProgressionCommand,
};
pub use super::domain::*;
pub use super::infrastructure::{
    client::{GarageCatalog, decode_outfits},
    players::PostgresPlayers,
    postgres::PostgresAccounts,
};
pub use super::offer_fulfillment::{
    BondVehicleOffer, StoreCategory, StoreOffer, StoreOrderError, StorePrice, StoreRestriction,
};

pub fn account_snapshot(account: &AccountView) -> &AccountSnapshot {
    &account.0
}

pub fn currency_balance(currency: GrantCurrency, balances: &Balances) -> i64 {
    currency.balance(balances)
}

pub fn garage_queries(catalog: Arc<GarageCatalog>) -> GarageQueries {
    GarageQueries::new(catalog)
}

pub fn garage_commands(accounts: Accounts, catalog: Arc<GarageCatalog>) -> GarageCommands {
    GarageCommands::new(accounts, catalog)
}

pub fn game_accounts(accounts: Accounts) -> GameAccounts {
    GameAccounts::new(accounts)
}

pub fn player_access(repository: PostgresPlayers) -> PlayerAccess {
    PlayerAccess::new(repository)
}

pub fn directory(pool: sqlx::PgPool) -> Arc<dyn PlayerDirectory> {
    Arc::new(PostgresPlayerDirectory::new(pool))
}

pub fn plan_store_fulfillment(
    catalog: &GarageCatalog,
    account: AccountSnapshot,
    offer: &StoreOffer,
) -> Result<ProgressionChange, StoreOrderError> {
    let revision = account.revision;
    super::offer_fulfillment::plan_store_purchase(catalog, account, revision, offer)
}

impl GarageCatalog {
    pub fn add_stock_vehicle(
        &self,
        snapshot: &mut AccountSnapshot,
        inventory_id: i64,
        catalog_key: &str,
    ) -> anyhow::Result<()> {
        let template = self.vehicle(catalog_key)?;
        let ammunition = template
            .ammunition_rules(&template.module_rules().stock)
            .ok_or(ProgressionError::CatalogUnavailable)?;
        snapshot.add_vehicle(inventory_id, catalog_key, ammunition.defaults.clone());
        let vehicle = self.owned_crew_vehicle(snapshot, inventory_id)?;
        self.add_vehicle_crew(&mut snapshot.crew, &vehicle)?;
        Ok(())
    }

    pub fn plan_grant(
        &self,
        account: AccountSnapshot,
        grant: PlayerGrant,
    ) -> Result<ProgressionChange, GrantError> {
        super::application::grants::plan_grant(self, account, grant)
    }

    pub fn plan_progression(
        &self,
        account: AccountSnapshot,
        command: ProgressionCommand,
    ) -> Result<ProgressionChange, ProgressionError> {
        super::application::progression::plan_progression(self, account, command)
    }
}

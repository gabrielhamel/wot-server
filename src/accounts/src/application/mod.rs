pub(super) mod crew;
pub(super) mod garage;
pub(super) mod grants;
pub(super) mod players;
pub(super) mod progression;
pub(super) mod queries;
pub use players::{
    CreatePlayerError, PlayerAccess, PlayerAccessRepository, PlayerProvision, PlayerRepository,
};

use super::contract::{AccountView, SettingsOutcome};
use super::domain::{
    AccountSnapshot, AmmoError, AmmunitionRules, ShellPurchase, ShellSelection, VehicleAmmunition,
    VehicleSaleRequest,
};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Debug, thiserror::Error)]
#[error("Account {0} was not found")]
pub struct AccountNotFound(pub i64);

#[async_trait::async_trait]
pub trait AccountRepository: Send + Sync + 'static {
    async fn credentials(&self, username: &str) -> anyhow::Result<Option<(i64, String)>>;
    async fn snapshot(&self, id: i64) -> anyhow::Result<AccountSnapshot>;
    async fn save_progression(&self, change: &ProgressionChange) -> anyhow::Result<bool>;
    async fn grant_receipt(
        &self,
        account_id: i64,
        operation: &crate::GrantOperationId,
        grant: crate::PlayerGrant,
    ) -> anyhow::Result<Option<grants::GrantReceipt>>;
    async fn save_grant(
        &self,
        change: &ProgressionChange,
        operation: &crate::GrantOperationId,
        grant: crate::PlayerGrant,
    ) -> anyhow::Result<grants::GrantWrite>;
    async fn save_ammunition(&self, change: &AmmunitionChange) -> anyhow::Result<bool>;
    async fn save_settings(
        &self,
        id: i64,
        settings: BTreeMap<i32, i32>,
    ) -> anyhow::Result<SettingsOutcome>;
}

/// The session-facing account operations. Garage mutations use GarageCommands.
#[derive(Clone)]
pub struct GameAccounts {
    accounts: Accounts,
}

impl GameAccounts {
    pub(crate) fn new(accounts: Accounts) -> Self {
        Self { accounts }
    }

    pub async fn authenticate(
        &self,
        login: &str,
        password: String,
    ) -> anyhow::Result<Option<AccountView>> {
        Ok(self
            .accounts
            .authenticate(login, password)
            .await?
            .map(AccountView))
    }

    /// Verify a game login before starting an account-scoped garage read.
    #[tracing::instrument(name = "accounts.authenticate", skip_all, fields(ddd.bounded_context.name = "accounts", input.username.bytes = login.len()), err)]
    pub async fn verify_credentials(
        &self,
        login: &str,
        password: String,
    ) -> anyhow::Result<Option<i64>> {
        self.accounts.verify_credentials(login, password).await
    }

    pub async fn snapshot(&self, id: i64) -> anyhow::Result<AccountView> {
        self.accounts.snapshot(id).await.map(AccountView)
    }

    pub async fn change_settings(
        &self,
        id: i64,
        changes: BTreeMap<i32, i32>,
    ) -> anyhow::Result<SettingsOutcome> {
        self.accounts.save_settings(id, changes).await
    }
}

#[derive(Clone)]
pub struct Accounts {
    repository: Arc<dyn AccountRepository>,
}

impl Accounts {
    pub fn new(repository: impl AccountRepository) -> Self {
        Self {
            repository: Arc::new(repository),
        }
    }

    #[tracing::instrument(name = "accounts.authenticate", skip_all, fields(ddd.bounded_context.name = "accounts", input.username.bytes = username.len()), err)]
    pub async fn authenticate(
        &self,
        username: &str,
        password: String,
    ) -> anyhow::Result<Option<AccountSnapshot>> {
        let Some(id) = self.verify_credentials(username, password).await? else {
            return Ok(None);
        };
        self.repository.snapshot(id).await.map(Some)
    }

    async fn verify_credentials(
        &self,
        username: &str,
        password: String,
    ) -> anyhow::Result<Option<i64>> {
        let Some((id, hash)) = self.repository.credentials(username).await? else {
            return Ok(None);
        };
        Ok(verify_password(password, hash).await?.then_some(id))
    }

    #[tracing::instrument(name = "accounts.snapshot", skip_all, fields(ddd.bounded_context.name = "accounts", input.id = id), err)]
    pub async fn snapshot(&self, id: i64) -> anyhow::Result<AccountSnapshot> {
        self.repository.snapshot(id).await
    }

    #[tracing::instrument(name = "accounts.save_progression", skip_all, fields(ddd.bounded_context.name = "accounts", user.id = change.snapshot.id, input.previous_revision = change.previous_revision), err)]
    pub async fn save_progression(&self, change: &ProgressionChange) -> anyhow::Result<bool> {
        self.repository.save_progression(change).await
    }

    #[tracing::instrument(name = "accounts.save_ammunition", skip_all, fields(ddd.bounded_context.name = "accounts", user.id = change.snapshot.id, input.previous_revision = change.previous_revision), err)]
    pub async fn save_ammunition(&self, change: &AmmunitionChange) -> anyhow::Result<bool> {
        self.repository.save_ammunition(change).await
    }

    #[tracing::instrument(name = "accounts.save_settings", skip_all, fields(ddd.bounded_context.name = "accounts", input.id = id, input.settings.count = settings.len()), err)]
    pub async fn save_settings(
        &self,
        id: i64,
        settings: BTreeMap<i32, i32>,
    ) -> anyhow::Result<SettingsOutcome> {
        self.repository.save_settings(id, settings).await
    }
}

/// A proposed account revision. It is committed only if the source revision still matches.
pub struct AmmunitionChange {
    pub snapshot: AccountSnapshot,
    pub inventory_id: i64,
    pub previous_revision: i64,
    pub purchases: Vec<ShellPurchase>,
}

impl AmmunitionChange {
    #[tracing::instrument(name = "accounts.plan", skip_all, fields(ddd.bounded_context.name = "accounts", user.id = snapshot.id, input.revision = snapshot.revision, input.inventory_id = inventory_id), err)]
    pub fn plan(
        mut snapshot: AccountSnapshot,
        inventory_id: i64,
        rules: &AmmunitionRules,
        requested: &[ShellSelection],
    ) -> Result<Self, AmmoError> {
        let vehicle = snapshot
            .vehicles
            .iter_mut()
            .find(|vehicle| vehicle.inventory_id == inventory_id)
            .ok_or(AmmoError::VehicleNotFound)?;
        let current = vehicle
            .ammunition
            .as_ref()
            .map_or(&rules.defaults, |ammo| &ammo.loaded);
        let (ammunition, purchases) = rules.apply(
            current,
            requested,
            &mut snapshot.depot_shells,
            &mut snapshot.balances,
        )?;
        let previous_revision = snapshot.revision;
        if &ammunition.loaded != current {
            vehicle.ammunition = Some(ammunition);
            snapshot.revision = previous_revision
                .checked_add(1)
                .ok_or(AmmoError::InvalidLayout)?;
        }
        Ok(Self {
            snapshot,
            inventory_id,
            previous_revision,
            purchases,
        })
    }

    pub fn ammunition(&self) -> Option<&VehicleAmmunition> {
        self.snapshot
            .vehicles
            .iter()
            .find(|vehicle| vehicle.inventory_id == self.inventory_id)?
            .ammunition
            .as_ref()
    }

    pub fn changed(&self) -> bool {
        self.snapshot.revision != self.previous_revision
    }
}

pub(crate) enum GarageMutation {
    Balance(super::GrantCurrency),
    DepotStock(super::GrantedDepotStock),
    PremiumAccount,
    Progression(OwnedVehicleChange),
}

#[derive(Clone, Copy)]
pub(crate) enum OwnedVehicleChange {
    None,
    Acquired(i64),
    Sold(i64),
    Ammunition(i64),
}

pub struct ProgressionChange {
    pub(crate) mutation: GarageMutation,
    pub consumable_purchases: Vec<super::ConsumablePurchase>,
    pub shell_purchases: Vec<ShellPurchase>,
    pub hired_crew_member: Option<i64>,
    pub snapshot: AccountSnapshot,
    pub previous_revision: i64,
}

impl ProgressionChange {
    pub fn acquired_vehicle(&self) -> Option<i64> {
        match self.mutation {
            GarageMutation::Progression(OwnedVehicleChange::Acquired(id)) => Some(id),
            _ => None,
        }
    }

    pub(crate) fn sold_vehicle(&self) -> Option<i64> {
        match self.mutation {
            GarageMutation::Progression(OwnedVehicleChange::Sold(id)) => Some(id),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum ProgressionCommand {
    Crew(super::domain::CrewCommand),
    BuyVehicleSlot,
    BuyPremium {
        days: i32,
    },
    Cosmetics {
        inventory_id: i64,
        change: super::CosmeticChange,
    },
    BuyVehicle {
        vehicle: i32,
        options: super::domain::VehiclePurchaseOptions,
        consumables: Vec<super::ConsumableSelection>,
    },
    SellVehicle(VehicleSaleRequest),
    Buy {
        item: i32,
        count: u32,
    },
    Sell(Vec<DepotSaleRequest>),
    Equipment {
        inventory_id: i64,
        change: super::domain::EquipmentChange,
    },
    UpgradeEquipment(super::EquipmentUpgradeSource),
    FillConsumables {
        inventory_id: i64,
        slots: Vec<super::ConsumableSelection>,
        shells: Vec<super::ShellSelection>,
    },
    ConsumableAutoResupply {
        inventory_id: i64,
        enabled: bool,
    },
    InstallDirective {
        inventory_id: i64,
        installed_consumables: Vec<i32>,
        item: Option<i32>,
    },
    DirectiveAutoResupply {
        inventory_id: i64,
        enabled: bool,
    },
    Research {
        vehicle: i32,
        index: usize,
    },
    Equip {
        inventory_id: i64,
        item: i32,
        gun: i32,
        buy: bool,
    },
}

impl ProgressionCommand {
    pub(crate) fn operation(&self) -> &'static str {
        match self {
            Self::Crew(_) => "crew",
            Self::BuyPremium { .. } => "buy_premium",
            Self::BuyVehicleSlot => "buy_vehicle_slot",
            Self::Cosmetics { .. } => "cosmetics",
            Self::BuyVehicle { .. } => "buy_vehicle",
            Self::SellVehicle(_) => "sell_vehicle",
            Self::Buy { .. } => "buy_item",
            Self::Sell(_) => "sell_items",
            Self::Equipment {
                change: super::EquipmentChange::Disassemble { .. },
                ..
            } => "disassemble_equipment",
            Self::Equipment { .. } => "change_equipment",
            Self::UpgradeEquipment(_) => "upgrade_equipment",
            Self::FillConsumables { .. } => "fill_consumables",
            Self::ConsumableAutoResupply { .. } => "consumable_auto_resupply",
            Self::InstallDirective { .. } => "install_directive",
            Self::DirectiveAutoResupply { .. } => "directive_auto_resupply",
            Self::Research { .. } => "research",
            Self::Equip { .. } => "equip_module",
        }
    }
}

#[derive(Debug, Clone)]
pub struct DepotSaleRequest {
    pub item_type: u8,
    pub item: i32,
    pub count: u32,
}

#[tracing::instrument(name = "accounts.verify_password", skip_all, fields(ddd.bounded_context.name = "accounts", input.algorithm = "argon2id"), err)]
async fn verify_password(password: String, hash: String) -> anyhow::Result<bool> {
    use argon2::{Argon2, PasswordHash, PasswordVerifier};
    tokio::task::spawn_blocking(wot_platform::observability::in_current_span(move || {
        let hash = PasswordHash::new(&hash)
            .map_err(|error| anyhow::anyhow!("Invalid stored password hash: {error}"))?;
        Ok(Argon2::default()
            .verify_password(password.as_bytes(), &hash)
            .is_ok())
    }))
    .await?
}

pub(super) mod inspection;

#[cfg(test)]
mod ammunition_tests;

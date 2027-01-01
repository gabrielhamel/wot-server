pub(crate) mod battle;

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use super::grants::{GrantReceipt, GrantWrite};
use crate::{
    Accounts, AmmoError, AmmunitionChange, GarageCatalog, GrantError, PlayerGrant, PreparedAccount,
    ProgressionChange, ProgressionCommand, ProgressionError, ShellSelection, StoreOrderError,
};
use crate::{GrantOperationId, contract::AccountView};
use wot_platform::{client_formats::pickle::Value, observability::in_current_span};

#[derive(Clone)]
pub struct GarageCommands {
    accounts: Accounts,
    catalog: Arc<GarageCatalog>,
}

pub struct CommittedGarageChange {
    pub previous_revision: i64,
    pub prepared: PreparedAccount,
    pub delta: GarageDelta,
}

pub enum GarageDelta {
    Currency {
        currency: crate::GrantCurrency,
        balance: i64,
    },
    DepotStock {
        item: DepotStockItem,
        total: u32,
        stats: Box<GarageProgressionStats>,
    },
    Native(Value),
}

pub enum DepotStockItem {
    Equipment(i32),
    CrewBook(i32),
    CrewSkin(u16),
}

/// The accompanying account statistics published with a native progression update.
pub struct GarageProgressionStats {
    pub(crate) balances: crate::Balances,
    pub(crate) remaining_crew_capacity: i64,
    pub(crate) unlocks: BTreeSet<i32>,
    pub(crate) max_researched_tiers: BTreeMap<u8, i64>,
    pub(crate) vehicle_xp: BTreeMap<i32, i64>,
}

impl GarageDelta {
    fn for_grant(
        catalog: &GarageCatalog,
        previous: &crate::AccountSnapshot,
        change: &ProgressionChange,
    ) -> anyhow::Result<Self> {
        match change.mutation {
            super::GarageMutation::Balance(currency) => Ok(Self::Currency {
                currency,
                balance: currency.balance(&change.snapshot.balances),
            }),
            super::GarageMutation::DepotStock(ref stock) => {
                catalog.depot_grant_delta(stock, &change.snapshot)
            }
            _ => catalog.progression_diff(previous, change).map(Self::Native),
        }
    }
}

/// Outcome of a Store purchase or player grant. Both require a new garage revision.
pub enum GarageCommit<E> {
    Committed(Box<CommittedGarageChange>),
    Stale,
    Rejected(E),
}

pub enum GrantCommit {
    Committed(Box<CommittedGarageChange>),
    Replayed {
        snapshot: Box<AccountView>,
        committed_revision: i64,
    },
    OperationConflict,
    Stale,
    Rejected(GrantError),
}

struct PlannedGrant {
    change: ProgressionChange,
    prepared: PreparedAccount,
    delta: GarageDelta,
}

impl PlannedGrant {
    fn committed(self) -> Box<CommittedGarageChange> {
        Box::new(CommittedGarageChange {
            previous_revision: self.change.previous_revision,
            prepared: self.prepared,
            delta: self.delta,
        })
    }
}

pub enum GarageWrite<E> {
    Committed {
        change: Box<CommittedGarageChange>,
        receipt: Value,
    },
    Unchanged,
    Rejected(E),
    Stale,
}

impl GarageCommands {
    pub(crate) fn new(accounts: Accounts, catalog: Arc<GarageCatalog>) -> Self {
        Self { accounts, catalog }
    }

    pub async fn purchase_offer(
        &self,
        id: i64,
        expected_revision: i64,
        offer: super::queries::PurchasableOffer,
    ) -> anyhow::Result<GarageCommit<StoreOrderError>> {
        let previous = self.accounts.snapshot(id).await?;
        let catalog = self.catalog.clone();
        let projection = tokio::task::spawn_blocking(in_current_span(move || {
            let change = match crate::offer_fulfillment::plan_store_purchase(
                catalog.as_ref(),
                previous.clone(),
                expected_revision,
                offer.offer(),
            ) {
                Ok(change) => change,
                Err(error) => return Ok(Err(error)),
            };
            let diff = catalog.progression_diff(&previous, &change)?;
            let prepared = catalog.prepare(change.snapshot.clone())?;
            Ok::<_, anyhow::Error>(Ok((change, prepared, diff)))
        }))
        .await??;
        let (change, prepared, diff) = match projection {
            Ok(projection) => projection,
            Err(StoreOrderError::Stale) => return Ok(GarageCommit::Stale),
            Err(error) => return Ok(GarageCommit::Rejected(error)),
        };
        self.commit_garage_change(change, prepared, diff).await
    }

    pub async fn grant(
        &self,
        id: i64,
        grant: PlayerGrant,
    ) -> anyhow::Result<GarageCommit<GrantError>> {
        let plan = match self.prepare_grant(id, grant).await? {
            Ok(plan) => plan,
            Err(error) => return Ok(GarageCommit::Rejected(error)),
        };
        if !self.commit_progression(&plan.change).await? {
            return Ok(GarageCommit::Stale);
        }
        Ok(GarageCommit::Committed(plan.committed()))
    }

    pub async fn grant_once(
        &self,
        id: i64,
        operation: GrantOperationId,
        grant: PlayerGrant,
    ) -> anyhow::Result<GrantCommit> {
        let repository = &self.accounts.repository;
        if let Some(receipt) = repository.grant_receipt(id, &operation, grant).await? {
            return self.replay_grant(id, receipt).await;
        }
        let plan = match self.prepare_grant(id, grant).await? {
            Ok(plan) => plan,
            Err(error) => {
                // A concurrent grant can make its own retry ineligible (for example, a vehicle is now owned).
                if let Some(receipt) = repository.grant_receipt(id, &operation, grant).await? {
                    return self.replay_grant(id, receipt).await;
                }
                return Ok(GrantCommit::Rejected(error));
            }
        };
        match repository
            .save_grant(&plan.change, &operation, grant)
            .await?
        {
            GrantWrite::Committed => Ok(GrantCommit::Committed(plan.committed())),
            GrantWrite::Existing(receipt) => self.replay_grant(id, receipt).await,
            GrantWrite::Stale => Ok(GrantCommit::Stale),
        }
    }

    async fn replay_grant(&self, id: i64, receipt: GrantReceipt) -> anyhow::Result<GrantCommit> {
        match receipt {
            GrantReceipt::OperationConflict => Ok(GrantCommit::OperationConflict),
            GrantReceipt::Applied { revision } => Ok(GrantCommit::Replayed {
                snapshot: Box::new(AccountView(self.accounts.snapshot(id).await?)),
                committed_revision: revision,
            }),
        }
    }

    async fn prepare_grant(
        &self,
        id: i64,
        grant: PlayerGrant,
    ) -> anyhow::Result<Result<PlannedGrant, GrantError>> {
        let previous = self.accounts.snapshot(id).await?;
        let catalog = self.catalog.clone();
        tokio::task::spawn_blocking(in_current_span(move || {
            let change = match super::grants::plan_grant(&catalog, previous.clone(), grant) {
                Ok(change) => change,
                Err(error) => return Ok(Err(error)),
            };
            let delta = GarageDelta::for_grant(&catalog, &previous, &change)?;
            let prepared = catalog.prepare(change.snapshot.clone())?;
            Ok(Ok(PlannedGrant {
                change,
                prepared,
                delta,
            }))
        }))
        .await?
    }

    async fn commit_garage_change<E>(
        &self,
        change: ProgressionChange,
        prepared: PreparedAccount,
        diff: Value,
    ) -> anyhow::Result<GarageCommit<E>> {
        if !self.commit_progression(&change).await? {
            return Ok(GarageCommit::Stale);
        }
        Ok(GarageCommit::Committed(Box::new(CommittedGarageChange {
            previous_revision: change.previous_revision,
            prepared,
            delta: GarageDelta::Native(diff),
        })))
    }

    pub async fn change_progression(
        &self,
        id: i64,
        expected_revision: i64,
        command: ProgressionCommand,
    ) -> anyhow::Result<GarageWrite<ProgressionError>> {
        let previous = self.accounts.snapshot(id).await?;
        if previous.revision != expected_revision {
            return Ok(GarageWrite::Stale);
        }
        let catalog = self.catalog.clone();
        let projection = tokio::task::spawn_blocking(in_current_span(move || {
            let change = match super::progression::plan_progression(
                &catalog,
                previous.clone(),
                command.clone(),
            ) {
                Ok(change) => change,
                Err(error) => return Ok(Err(error)),
            };
            if change.snapshot.revision == change.previous_revision {
                return Ok(Ok(None));
            }
            let diff = catalog.progression_diff(&previous, &change)?;
            let receipt = catalog.progression_response(&previous, &change, &command);
            let prepared = catalog.prepare(change.snapshot.clone())?;
            Ok::<_, anyhow::Error>(Ok(Some((change, prepared, diff, receipt))))
        }))
        .await??;
        let (change, prepared, diff, receipt) = match projection {
            Ok(Some(values)) => values,
            Ok(None) => return Ok(GarageWrite::Unchanged),
            Err(error) => return Ok(GarageWrite::Rejected(error)),
        };
        if !self.commit_progression(&change).await? {
            return Ok(GarageWrite::Stale);
        }
        Ok(GarageWrite::Committed {
            change: Box::new(CommittedGarageChange {
                previous_revision: change.previous_revision,
                prepared,
                delta: GarageDelta::Native(diff),
            }),
            receipt,
        })
    }

    pub async fn change_ammunition(
        &self,
        id: i64,
        expected_revision: i64,
        inventory_id: i64,
        shells: Vec<ShellSelection>,
    ) -> anyhow::Result<GarageWrite<AmmoError>> {
        let previous = self.accounts.snapshot(id).await?;
        if previous.revision != expected_revision {
            return Ok(GarageWrite::Stale);
        }
        let catalog = self.catalog.clone();
        let projection = tokio::task::spawn_blocking(in_current_span(move || {
            let change = match catalog.plan_ammunition(previous.clone(), inventory_id, &shells) {
                Ok(change) => change,
                Err(error) => return Ok(Err(error)),
            };
            if !change.changed() {
                return Ok(Ok(None));
            }
            let diff = catalog.ammunition_diff(&previous, &change)?;
            let prepared = catalog.prepare(change.snapshot.clone())?;
            let receipt = catalog.ammunition_response(&change);
            Ok::<_, anyhow::Error>(Ok(Some((change, prepared, diff, receipt))))
        }))
        .await??;
        let (change, prepared, diff, receipt) = match projection {
            Ok(Some(values)) => values,
            Ok(None) => return Ok(GarageWrite::Unchanged),
            Err(error) => return Ok(GarageWrite::Rejected(error)),
        };
        if !self.commit_ammunition(&change).await? {
            return Ok(GarageWrite::Stale);
        }
        Ok(GarageWrite::Committed {
            change: Box::new(CommittedGarageChange {
                previous_revision: change.previous_revision,
                prepared,
                delta: GarageDelta::Native(diff),
            }),
            receipt,
        })
    }
    #[tracing::instrument(name = "accounts.garage.commit_progression", skip_all, fields(ddd.bounded_context.name = "accounts", user.id = change.snapshot.id, input.previous_revision = change.previous_revision), err)]
    async fn commit_progression(&self, change: &ProgressionChange) -> anyhow::Result<bool> {
        self.accounts.save_progression(change).await
    }

    #[tracing::instrument(name = "accounts.garage.commit_ammunition", skip_all, fields(ddd.bounded_context.name = "accounts", user.id = change.snapshot.id, input.previous_revision = change.previous_revision), err)]
    async fn commit_ammunition(&self, change: &AmmunitionChange) -> anyhow::Result<bool> {
        self.accounts.save_ammunition(change).await
    }
}

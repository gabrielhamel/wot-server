use crate::domain::{Quote, QuoteRejection};
use std::sync::Arc;
use tokio::sync::Semaphore;
use wot_accounts::contract::{
    AccountView, GameAccounts, ProgressionError, StoreListing, StoreOrderError, StorePrice,
    StoreRestriction, garage::GarageQueries,
};
use wot_player_sessions::contract::{
    GarageStoreAccess, StoreCheckout, StoreCustomer as GarageCustomer, StoreError, StoreToken,
};

pub(crate) enum StoreCustomer<'a> {
    Garage(&'a str),
    Dashboard(i64),
}

#[derive(serde::Deserialize)]
#[serde(
    tag = "currency",
    content = "amount",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub(crate) enum CheckoutPrice {
    Credits(i64),
    Gold(i64),
    Bonds(i64),
}

#[derive(Debug)]
pub(crate) enum CheckoutError {
    Unauthorized,
    Busy,
    Unavailable,
    Stale,
    OfferUnavailable,
    Restricted(StoreRestriction),
    Rejected,
    Failed(Box<dyn std::error::Error + Send + Sync>),
}

impl From<StoreError> for CheckoutError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::Unauthorized => Self::Unauthorized,
            StoreError::Busy => Self::Busy,
            StoreError::Unavailable => Self::Unavailable,
            StoreError::Rejected(StoreOrderError::Stale) => Self::Stale,
            StoreError::Rejected(StoreOrderError::Unavailable) => Self::OfferUnavailable,
            StoreError::Rejected(StoreOrderError::Restricted(reason)) => Self::Restricted(reason),
            StoreError::Rejected(StoreOrderError::Purchase(ProgressionError::NotEnoughMoney)) => {
                Self::Restricted(StoreRestriction::InsufficientFunds)
            }
            StoreError::Rejected(StoreOrderError::Purchase(
                ProgressionError::CatalogUnavailable,
            ))
            | StoreError::Internal(_) => Self::Failed(Box::new(error)),
            StoreError::Rejected(_) => Self::Rejected,
        }
    }
}

pub(crate) struct StoreOrder {
    quote: Quote,
    revision: i64,
}

impl StoreOrder {
    pub fn new(item: i32, revision: i64, price: CheckoutPrice) -> Self {
        let (currency, amount) = match price {
            CheckoutPrice::Credits(amount) => ("credits", amount),
            CheckoutPrice::Gold(amount) => ("gold", amount),
            CheckoutPrice::Bonds(amount) => ("bonds", amount),
        };
        Self {
            quote: Quote {
                item,
                currency,
                amount,
            },
            revision,
        }
    }

    pub fn item(&self) -> i32 {
        self.quote.item
    }
}

fn quote_from_price(item: i32, price: StorePrice) -> Quote {
    Quote {
        item,
        currency: price.currency(),
        amount: price.amount(),
    }
}

#[derive(serde::Serialize)]
pub(crate) struct StoreCatalog {
    revision: String,
    premium_expires_at: Option<u32>,
    offers: Vec<StoreListing>,
}

#[derive(Clone)]
pub struct Store {
    accounts: GameAccounts,
    catalog: GarageQueries,
    garage: GarageStoreAccess,
    catalog_slots: Arc<Semaphore>,
}

impl Store {
    pub fn new(accounts: GameAccounts, catalog: GarageQueries, garage: GarageStoreAccess) -> Self {
        Self {
            accounts,
            catalog,
            garage,
            catalog_slots: Arc::new(Semaphore::new(16)),
        }
    }

    pub(crate) async fn request(
        &self,
        customer: StoreCustomer<'_>,
        order: Option<StoreOrder>,
    ) -> Result<StoreCatalog, CheckoutError> {
        let customer = match customer {
            StoreCustomer::Garage(token) => {
                GarageCustomer::Garage(StoreToken::parse(token).ok_or(CheckoutError::Unauthorized)?)
            }
            StoreCustomer::Dashboard(id) => GarageCustomer::Dashboard(id),
        };
        let permit = self
            .catalog_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| CheckoutError::Busy)?;
        let account = match (customer, order) {
            (customer, Some(order)) => {
                self.garage
                    .checkout(customer, self.resolve_quote(order))
                    .await?
            }
            (GarageCustomer::Garage(token), None) => self.garage.garage_account(token).await?,
            (GarageCustomer::Dashboard(id), None) => self.dashboard_account(id).await?,
        };
        tracing::Span::current().record("user.id", account.id());
        let catalog = self.catalog.clone();
        tokio::task::spawn_blocking(wot_platform::observability::in_current_span(move || {
            let _permit = permit;
            StoreCatalog {
                revision: account.revision().to_string(),
                premium_expires_at: account.active_premium_until(),
                offers: catalog.store_listings(&account),
            }
        }))
        .await
        .map_err(|error| CheckoutError::Failed(Box::new(error)))
    }

    #[tracing::instrument(name = "store.resolve_quote", skip_all, fields(
        ddd.bounded_context.name = "store", input.item = order.quote.item,
        input.revision = order.revision, input.price.currency = order.quote.currency,
        input.price.amount = order.quote.amount,
        output.outcome = tracing::field::Empty
    ))]
    fn resolve_quote(&self, order: StoreOrder) -> Result<StoreCheckout, StoreOrderError> {
        let offers = self
            .catalog
            .purchasable_offers()
            .map(|offer| (quote_from_price(offer.item(), offer.price()), offer));
        let result = order.quote.resolve(offers);
        tracing::Span::current().record(
            "output.outcome",
            match &result {
                Ok(_) => "quoted",
                Err(QuoteRejection::Unavailable) => "offer_unavailable",
                Err(QuoteRejection::Stale) => "stale",
            },
        );
        result
            .map(|offer| StoreCheckout {
                offer: offer.to_owned(),
                revision: order.revision,
            })
            .map_err(|error| match error {
                QuoteRejection::Unavailable => StoreOrderError::Unavailable,
                QuoteRejection::Stale => StoreOrderError::Stale,
            })
    }

    #[tracing::instrument(name = "store.dashboard_account", skip_all, fields(
        ddd.bounded_context.name = "store", user.id = id,
    ), err)]
    async fn dashboard_account(&self, id: i64) -> Result<AccountView, StoreError> {
        self.accounts.snapshot(id).await.map_err(StoreError::from)
    }
}

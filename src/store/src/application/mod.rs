use crate::domain::{Quote, QuoteRejection};
use std::sync::Arc;
use tokio::sync::Semaphore;
use wot_accounts::contract::{
    AccountView, GameAccounts, StoreListing, StoreOrderError, StorePrice, garage::GarageQueries,
};
use wot_player_sessions::contract::{GarageStoreAccess, StoreCheckout, StoreCustomer, StoreError};

pub(crate) struct StoreOrder {
    quote: Quote,
    revision: i64,
}

impl StoreOrder {
    pub fn new(item: i32, revision: i64, price: StorePrice) -> Self {
        Self {
            quote: quote_from_price(item, price),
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
        customer: StoreCustomer,
        order: Option<StoreOrder>,
    ) -> Result<StoreCatalog, StoreError> {
        let permit = self
            .catalog_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| StoreError::Busy)?;
        let account = match (customer, order) {
            (customer, Some(order)) => {
                self.garage
                    .checkout(customer, self.resolve_quote(order))
                    .await?
            }
            (StoreCustomer::Garage(token), None) => self.garage.garage_account(token).await?,
            (StoreCustomer::Dashboard(id), None) => self.dashboard_account(id).await?,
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
        .map_err(|error| StoreError::Internal(error.into()))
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

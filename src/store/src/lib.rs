#![forbid(unsafe_code)]

mod application;
mod domain;
mod presentation;

pub mod contract {
    pub use crate::application::Store;
    pub use crate::domain::bond_vehicles::BOND_VEHICLES;
    pub use crate::presentation::store::{DashboardStorePlayer, dashboard_router, router};
    use wot_accounts::contract::StoreCatalogTerms;

    pub const CATALOG_TERMS: StoreCatalogTerms = StoreCatalogTerms {
        bond_vehicles: BOND_VEHICLES,
        crew_skin_gold_price: crate::domain::crew_skin_gold_price,
        directive_category: crate::domain::directive_category,
    };
}

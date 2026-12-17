use wot_accounts::test_support::{AccountSnapshot, Balances, OwnedVehicle};
use wot_screenplay::Actor;

pub const STARTER_ID: i64 = 42;

pub fn driver_of(vehicle: &str, balances: Balances) -> Actor<AccountSnapshot> {
    Actor::named("Player").who_can(AccountSnapshot {
        crew: None,
        id: 1,
        display_name: "Player".into(),
        revision: 1,
        balances,
        vehicles: vec![OwnedVehicle {
            inventory_id: STARTER_ID,
            catalog_key: vehicle.into(),
            ammunition: None,
            has_crew: true,
        }],
        depot_shells: Default::default(),
        progression: Default::default(),
        settings: Default::default(),
    })
}

pub fn wallet(account: &AccountSnapshot) -> Balances {
    account.balances.clone()
}

use super::{
    AccountSnapshot, AmmunitionRules, Balances, OwnedVehicle, ShellCurrency, ShellPrice,
    ShellSelection,
};
use std::collections::BTreeMap;
use wot_screenplay::Actor;

pub const STARTER_ID: i64 = 42;

pub fn driver_of(vehicle: &str, balances: Balances) -> Actor<AccountSnapshot> {
    Actor::named("Player").who_can(AccountSnapshot {
        crew: Default::default(),
        id: 1,
        display_name: "Player".into(),
        revision: 1,
        balances,
        vehicles: vec![OwnedVehicle {
            inventory_id: STARTER_ID,
            catalog_key: vehicle.into(),
            ammunition: super::VehicleAmmunition {
                loaded: shell_rules().defaults,
            },
        }],
        depot_shells: Default::default(),
        progression: Default::default(),
        settings: Default::default(),
    })
}

pub fn wallet(account: &AccountSnapshot) -> Balances {
    account.balances.clone()
}

pub fn gunner() -> Actor<AccountSnapshot> {
    driver_of(
        "test:tank",
        Balances {
            credits: 100,
            gold: 10,
            ..Balances::default()
        },
    )
}

pub fn shell_rules() -> AmmunitionRules {
    AmmunitionRules {
        capacity: 10,
        defaults: vec![(10, 10), (20, 0), (30, 0)],
        prices: BTreeMap::from([
            (
                10,
                ShellPrice {
                    currency: ShellCurrency::Credits,
                    amount: 5,
                },
            ),
            (
                20,
                ShellPrice {
                    currency: ShellCurrency::Gold,
                    amount: 2,
                },
            ),
        ]),
        gold_to_credits: 400,
    }
}

pub fn selection(id: i32, count: u32) -> ShellSelection {
    ShellSelection {
        id,
        count,
        alternate_price: false,
    }
}

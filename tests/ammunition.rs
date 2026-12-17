#[path = "support/garage_account.rs"]
mod garage_account;

use garage_account::{STARTER_ID, driver_of, wallet};
use std::collections::BTreeMap;
use wot_accounts::test_support::{
    AccountSnapshot, AmmoError, AmmunitionChange, AmmunitionRules, Balances, ShellCurrency,
    ShellPrice, ShellSelection,
};
use wot_screenplay::Actor;

fn gunner() -> Actor<AccountSnapshot> {
    driver_of(
        "test:tank",
        Balances {
            credits: 100,
            gold: 10,
            ..Balances::default()
        },
    )
}

fn rules() -> AmmunitionRules {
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

fn selection(id: i32, count: u32) -> ShellSelection {
    ShellSelection {
        id,
        count,
        alternate_price: false,
    }
}

fn load_with(
    inventory_id: i64,
    prices: &AmmunitionRules,
    requested: &[ShellSelection],
) -> impl FnOnce(&mut AccountSnapshot) -> Result<AmmunitionChange, AmmoError> {
    move |account| {
        let change = AmmunitionChange::plan(account.clone(), inventory_id, prices, requested)?;
        *account = change.snapshot.clone();
        Ok(change)
    }
}

fn load(
    requested: &[ShellSelection],
) -> impl FnOnce(&mut AccountSnapshot) -> Result<AmmunitionChange, AmmoError> {
    move |account| load_with(STARTER_ID, &rules(), requested)(account)
}

fn stock(shell: i32, count: u32) -> impl FnOnce(&mut AccountSnapshot) {
    move |account| {
        account.depot_shells.insert(shell, count);
    }
}

fn depot(account: &AccountSnapshot) -> &BTreeMap<i32, u32> {
    &account.depot_shells
}

fn revision(account: &AccountSnapshot) -> i64 {
    account.revision
}

#[test]
fn unloading_and_reloading_preserve_shells_and_money() {
    let mut player = gunner();
    let before = player.asks(wallet);
    let unloaded = player.attempts_to(load(&[selection(10, 4)])).unwrap();
    assert_eq!(player.asks(depot), &BTreeMap::from([(10, 6)]));
    assert!(unloaded.purchases.is_empty());
    assert_eq!(player.asks(revision), 2);

    let reloaded = player.attempts_to(load(&[selection(10, 10)])).unwrap();
    assert!(player.asks(depot).is_empty());
    assert!(reloaded.purchases.is_empty());
    assert_eq!(player.asks(wallet), before);
    assert_eq!(reloaded.ammunition().unwrap().loaded, rules().defaults);

    let unchanged = player.attempts_to(load(&[selection(10, 10)])).unwrap();
    assert!(!unchanged.changed());
    assert!(unchanged.purchases.is_empty());
}

#[test]
fn purchase_uses_depot_before_charging_and_records_total_cost() {
    let mut player = gunner();
    player.attempts_to(stock(20, 2));
    let purchased = player.attempts_to(load(&[selection(20, 3)])).unwrap();

    assert_eq!(player.asks(wallet).gold, 8);
    assert_eq!(player.asks(wallet).credits, 100);
    assert_eq!(player.asks(depot), &BTreeMap::from([(10, 10)]));
    assert_eq!(purchased.purchases.len(), 1);
    assert_eq!(purchased.purchases[0].count, 1);
    assert_eq!(purchased.purchases[0].cost.amount, 2);
}

#[test]
fn alternate_price_converts_gold_shells_to_credits() {
    let mut player = gunner();
    player.attempts_to(|account| account.balances.credits = 10_000);
    let requested = [ShellSelection {
        alternate_price: true,
        ..selection(20, 3)
    }];
    let purchased = player.attempts_to(load(&requested)).unwrap();

    assert_eq!(player.asks(wallet).credits, 7600);
    assert_eq!(player.asks(wallet).gold, 10);
    assert_eq!(purchased.purchases[0].cost.currency, ShellCurrency::Credits);
    assert_eq!(purchased.purchases[0].cost.amount, 2400);
}

#[test]
fn rejected_changes_leave_source_snapshot_intact() {
    let mut player = gunner();
    for (requested, expected) in [
        (vec![selection(20, 10)], AmmoError::NotEnoughMoney),
        (vec![selection(30, 1)], AmmoError::NotForSale),
        (vec![selection(10, 11)], AmmoError::InvalidLayout),
        (vec![selection(10, u32::MAX)], AmmoError::InvalidLayout),
        (vec![selection(999, 0)], AmmoError::InvalidLayout),
        (
            vec![selection(10, 1), selection(10, 1)],
            AmmoError::InvalidLayout,
        ),
    ] {
        assert_eq!(player.attempts_to(load(&requested)).err(), Some(expected));
        assert_eq!(player.asks(revision), 1);
        assert_eq!(player.asks(wallet).credits, 100);
        assert!(player.asks(depot).is_empty());
        assert!(player.asks(|account| account.vehicles[0].ammunition.is_none()));
    }
    assert_eq!(
        player.attempts_to(load_with(1, &rules(), &[])).err(),
        Some(AmmoError::VehicleNotFound)
    );
}

#[test]
fn overflow_and_unavailable_prices_are_rejected() {
    let mut player = gunner();
    player.attempts_to(stock(10, u32::MAX));
    assert_eq!(
        player.attempts_to(load(&[])).err(),
        Some(AmmoError::InvalidLayout)
    );

    let mut expensive = rules();
    expensive.prices.get_mut(&20).unwrap().amount = i64::MAX;
    let double = [selection(20, 2)];
    assert_eq!(
        gunner()
            .attempts_to(load_with(STARTER_ID, &expensive, &double))
            .err(),
        Some(AmmoError::NotForSale)
    );
    let converted = [ShellSelection {
        alternate_price: true,
        ..selection(20, 1)
    }];
    assert_eq!(
        gunner()
            .attempts_to(load_with(STARTER_ID, &expensive, &converted))
            .err(),
        Some(AmmoError::NotForSale)
    );

    let mut player = gunner();
    player.attempts_to(|account| account.revision = i64::MAX);
    assert_eq!(
        player
            .attempts_to(load_with(STARTER_ID, &expensive, &[selection(10, 9)]))
            .err(),
        Some(AmmoError::InvalidLayout)
    );
}

#[test]
fn shell_order_is_preserved_and_omitted_types_are_unloaded() {
    let mut player = gunner();
    let requested = [selection(30, 0), selection(20, 0), selection(10, 10)];
    let change = player.attempts_to(load(&requested)).unwrap();

    assert_eq!(
        change.ammunition().unwrap().loaded,
        vec![(30, 0), (20, 0), (10, 10)]
    );
    assert!(change.purchases.is_empty());
}

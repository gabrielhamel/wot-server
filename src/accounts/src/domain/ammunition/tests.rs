use super::*;
use crate::domain::fixtures::{gunner, selection, shell_rules, wallet};

fn load_with(
    rules: &AmmunitionRules,
    requested: &[ShellSelection],
) -> impl FnOnce(&mut AccountSnapshot) -> Result<(VehicleAmmunition, Vec<ShellPurchase>), AmmoError>
{
    move |account| {
        rules.apply(
            &rules.defaults,
            requested,
            &mut account.depot_shells,
            &mut account.balances,
        )
    }
}

fn load(
    requested: &[ShellSelection],
) -> impl FnOnce(&mut AccountSnapshot) -> Result<(VehicleAmmunition, Vec<ShellPurchase>), AmmoError>
{
    move |account| load_with(&shell_rules(), requested)(account)
}

fn stock(shell: i32, count: u32) -> impl FnOnce(&mut AccountSnapshot) {
    move |account| {
        account.depot_shells.insert(shell, count);
    }
}

fn depot(account: &AccountSnapshot) -> &BTreeMap<i32, u32> {
    &account.depot_shells
}

#[test]
fn purchase_uses_depot_before_charging_and_records_total_cost() {
    let mut player = gunner();
    player.attempts_to(stock(20, 2));
    let (_, purchases) = player.attempts_to(load(&[selection(20, 3)])).unwrap();

    assert_eq!(player.asks(wallet).gold, 8);
    assert_eq!(player.asks(wallet).credits, 100);
    assert_eq!(player.asks(depot), &BTreeMap::from([(10, 10)]));
    assert_eq!(purchases.len(), 1);
    assert_eq!(purchases[0].count, 1);
    assert_eq!(purchases[0].cost.amount, 2);
}

#[test]
fn alternate_price_converts_gold_shells_to_credits() {
    let mut player = gunner();
    player.attempts_to(|account| account.balances.credits = 10_000);
    let requested = [ShellSelection {
        alternate_price: true,
        ..selection(20, 3)
    }];
    let (_, purchases) = player.attempts_to(load(&requested)).unwrap();

    assert_eq!(player.asks(wallet).credits, 7600);
    assert_eq!(player.asks(wallet).gold, 10);
    assert_eq!(purchases[0].cost.currency, ShellCurrency::Credits);
    assert_eq!(purchases[0].cost.amount, 2400);
}

#[test]
fn invalid_layouts_and_unavailable_or_unaffordable_shells_are_rejected() {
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
        assert_eq!(gunner().attempts_to(load(&requested)).err(), Some(expected));
    }
}

#[test]
fn overflow_and_unavailable_prices_are_rejected() {
    let mut player = gunner();
    player.attempts_to(stock(10, u32::MAX));
    assert_eq!(
        player.attempts_to(load(&[])).err(),
        Some(AmmoError::InvalidLayout)
    );

    let mut expensive = shell_rules();
    expensive.prices.get_mut(&20).unwrap().amount = i64::MAX;
    let double = [selection(20, 2)];
    assert_eq!(
        gunner().attempts_to(load_with(&expensive, &double)).err(),
        Some(AmmoError::NotForSale)
    );
    let converted = [ShellSelection {
        alternate_price: true,
        ..selection(20, 1)
    }];
    assert_eq!(
        gunner()
            .attempts_to(load_with(&expensive, &converted))
            .err(),
        Some(AmmoError::NotForSale)
    );
}

#[test]
fn shell_order_is_preserved_and_omitted_types_are_unloaded() {
    let mut player = gunner();
    let requested = [selection(30, 0), selection(20, 0)];
    let (ammo, purchases) = player.attempts_to(load(&requested)).unwrap();

    assert_eq!(ammo.loaded, vec![(30, 0), (20, 0), (10, 0)]);
    assert_eq!(player.asks(depot), &BTreeMap::from([(10, 10)]));
    assert!(purchases.is_empty());
}

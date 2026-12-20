use super::AmmunitionChange;
use crate::domain::{
    AccountSnapshot, AmmoError, ShellSelection,
    fixtures::{STARTER_ID, gunner, selection, shell_rules, wallet},
};
use std::collections::BTreeMap;

fn load(
    requested: &[ShellSelection],
) -> impl FnOnce(&mut AccountSnapshot) -> Result<AmmunitionChange, AmmoError> {
    move |account| {
        let change =
            AmmunitionChange::plan(account.clone(), STARTER_ID, &shell_rules(), requested)?;
        *account = change.snapshot.clone();
        Ok(change)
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
    assert_eq!(
        reloaded.ammunition().unwrap().loaded,
        shell_rules().defaults
    );

    let unchanged = player.attempts_to(load(&[selection(10, 10)])).unwrap();
    assert!(!unchanged.changed());
    assert_eq!(player.asks(revision), 3);
    assert!(unchanged.purchases.is_empty());
}

#[test]
fn missing_vehicles_and_revision_overflow_reject_the_proposal() {
    let mut player = gunner();
    assert_eq!(
        player
            .asks(|account| AmmunitionChange::plan(account.clone(), 1, &shell_rules(), &[]))
            .err(),
        Some(AmmoError::VehicleNotFound)
    );
    player.attempts_to(|account| account.revision = i64::MAX);
    assert_eq!(
        player.attempts_to(load(&[selection(10, 9)])).err(),
        Some(AmmoError::InvalidLayout)
    );
}

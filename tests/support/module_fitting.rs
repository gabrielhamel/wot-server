use std::collections::BTreeMap;
use wot_accounts::test_support::{
    AccountSnapshot, OutfitSeason, ProgressionCommand, StatTracker, VehicleAmmunition,
    VehicleOutfit,
};

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn fitting_a_gun_conserves_shells_and_only_revises_real_changes() {
    let catalog = super::catalog();
    let mut player = super::driver_of("germany:G12_Ltraktor");
    player.attempts_to(|account| account.progression.unlocks.insert(515604));
    let fit_gun = |account: &mut AccountSnapshot| {
        catalog
            .plan_progression(
                account.clone(),
                ProgressionCommand::Equip {
                    inventory_id: 42,
                    item: 515604,
                    gun: 0,
                    buy: true,
                },
            )
            .unwrap()
            .snapshot
    };

    let legacy = player.attempts_to(fit_gun);
    assert_eq!(legacy.revision, player.asks(|account| account.revision) + 1);
    assert!(!legacy.depot_shells.is_empty());
    let shell = *legacy.depot_shells.keys().next().unwrap();
    player.attempts_to(|account| {
        account.depot_shells.insert(shell, 2);
        account.vehicles[0].ammunition = Some(VehicleAmmunition {
            loaded: vec![(shell, 3)],
        });
    });
    let fitted = player.attempts_to(fit_gun);
    assert_eq!(fitted.depot_shells, BTreeMap::from([(shell, 5)]));
    let unloaded = &fitted.vehicles[0].ammunition.as_ref().unwrap().loaded;
    assert!(!unloaded.is_empty());
    assert!(unloaded.iter().all(|(_, count)| *count == 0));

    player.attempts_to(|account| *account = fitted.clone());
    let repeated = player.attempts_to(fit_gun);
    assert_eq!(repeated.revision, fitted.revision);
    assert_eq!(repeated.balances, fitted.balances);
    assert_eq!(repeated.vehicles, fitted.vehicles);
    assert_eq!(repeated.depot_shells, fitted.depot_shells);
    assert_eq!(repeated.progression, fitted.progression);

    let unsupported = VehicleOutfit {
        stat_tracker: Some(StatTracker {
            id: 1,
            slot_id: u16::MAX,
        }),
        ..Default::default()
    };
    player.attempts_to(|account| {
        account
            .progression
            .cosmetics
            .outfits
            .insert(42, BTreeMap::from([(OutfitSeason::Common, unsupported)]));
    });
    let cleaned = player.attempts_to(fit_gun);
    assert_eq!(cleaned.revision, repeated.revision + 1);
    assert_eq!(cleaned.progression, repeated.progression);
    assert_eq!(cleaned.vehicles, repeated.vehicles);
    assert_eq!(cleaned.depot_shells, repeated.depot_shells);
}

#[path = "support/garage_account.rs"]
mod garage_account;

use ModuleKind::{Chassis, Gun, Turret};
use garage_account::{STARTER_ID, driver_of, wallet};
use std::collections::{BTreeMap, BTreeSet};
use wot_accounts::test_support::*;
use wot_screenplay::Actor;

fn driver() -> Actor<AccountSnapshot> {
    driver_of(
        "test:tank",
        Balances {
            credits: 100,
            free_xp: 50,
            ..Balances::default()
        },
    )
}

fn rules() -> ModuleRules {
    ModuleRules {
        vehicle: 1,
        stock: BTreeMap::from([(Chassis, 20), (Turret, 30), (Gun, 40)]),
        modules: [
            (20, Chassis, 0),
            (21, Chassis, 10),
            (30, Turret, 0),
            (31, Turret, 20),
            (40, Gun, 0),
            (41, Gun, 30),
            (42, Gun, 50),
        ]
        .into_iter()
        .map(|(id, kind, price)| {
            (
                id,
                ModuleDefinition {
                    kind,
                    price: Some(price),
                    weight: 1.0,
                    max_weight: None,
                },
            )
        })
        .collect(),
        turret_guns: BTreeMap::from([
            (30, BTreeSet::from([40, 41])),
            (31, BTreeSet::from([41, 42])),
        ]),
        research: vec![
            ResearchStep {
                item: 41,
                xp: 35,
                prerequisites: vec![40],
            },
            ResearchStep {
                item: 42,
                xp: 10,
                prerequisites: vec![41, 31],
            },
        ],
        hull_weight: 10.0,
    }
}
fn defaults() -> BTreeSet<i32> {
    BTreeSet::from([1, 20, 30, 40])
}

fn progress(account: &AccountSnapshot) -> &ProgressionState {
    &account.progression
}

fn unlock(items: impl IntoIterator<Item = i32>) -> impl FnOnce(&mut AccountSnapshot) {
    move |account| account.progression.unlocks.extend(items)
}

fn research(
    rules: &ModuleRules,
    index: usize,
) -> impl FnOnce(&mut AccountSnapshot) -> Result<(), ProgressionError> {
    move |account| rules.research(account, index, &defaults())
}

fn equip(
    rules: &ModuleRules,
    item: i32,
    gun: i32,
    buy: bool,
) -> impl FnOnce(&mut AccountSnapshot) -> Result<ModuleInstallation, ProgressionError> {
    move |account| rules.equip(account, STARTER_ID, item, gun, buy, &defaults())
}

fn buy_and_fit(
    item: i32,
) -> impl FnOnce(&mut AccountSnapshot) -> Result<ModuleInstallation, ProgressionError> {
    move |account| equip(&rules(), item, 0, true)(account)
}

fn fit_from_depot(
    item: i32,
) -> impl FnOnce(&mut AccountSnapshot) -> Result<ModuleInstallation, ProgressionError> {
    move |account| equip(&rules(), item, 0, false)(account)
}

#[test]
fn research_uses_vehicle_xp_then_free_xp_and_checks_prerequisites() {
    let rules = rules();
    let mut player = driver();
    assert!(player.attempts_to(research(&rules, 1)).is_err());
    assert!(player.attempts_to(research(&rules, usize::MAX)).is_err());
    player.attempts_to(|account| {
        account.progression.vehicle_xp.insert(1, 10);
    });
    player.attempts_to(research(&rules, 0)).unwrap();
    assert_eq!(player.asks(wallet).free_xp, 25);
    assert_eq!(player.asks(progress).vehicle_xp[&1], 0);
    assert!(player.asks(progress).unlocks.contains(&41));
    assert!(player.attempts_to(research(&rules, 0)).is_err());
    player.attempts_to(unlock([31]));
    player.attempts_to(research(&rules, 1)).unwrap();
    assert_eq!(player.asks(wallet).free_xp, 15);
}

#[test]
fn purchase_install_and_depot_swap_conserve_modules_and_money() {
    let mut player = driver();
    player.attempts_to(unlock([41]));
    player.attempts_to(buy_and_fit(41)).unwrap();
    assert_eq!(player.asks(wallet).credits, 70);
    assert_eq!(player.asks(progress).depot, BTreeMap::from([(40, 1)]));
    player.attempts_to(fit_from_depot(40)).unwrap();
    assert_eq!(player.asks(wallet).credits, 70);
    assert_eq!(player.asks(progress).depot, BTreeMap::from([(41, 1)]));
    player.attempts_to(buy_and_fit(41)).unwrap();
    assert_eq!(player.asks(wallet).credits, 70);
    assert_eq!(player.asks(progress).depot, BTreeMap::from([(40, 1)]));
}

#[test]
fn equipping_the_current_module_preserves_both_implicit_stock_and_saved_loadouts() {
    let rules = rules();
    let mut player = driver();
    let original = player.asks(progress).clone();
    assert_eq!(
        player.attempts_to(fit_from_depot(40)),
        Ok(ModuleInstallation::Unchanged)
    );
    assert_eq!(player.asks(progress), &original);

    player.attempts_to(unlock([41]));
    assert_eq!(
        player.attempts_to(buy_and_fit(41)),
        Ok(ModuleInstallation::WeaponChanged {
            previous: rules.stock.clone()
        })
    );
    let saved = player.asks(progress).clone();
    let balances = player.asks(wallet);
    assert_eq!(
        player.attempts_to(fit_from_depot(41)),
        Ok(ModuleInstallation::Unchanged)
    );
    assert_eq!(player.asks(progress), &saved);
    assert_eq!(player.asks(wallet), balances);
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn fitting_a_gun_conserves_shells_and_only_revises_real_changes() {
    let directory = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
    let bundle = wot_resources::ResourceBundle::open(std::path::Path::new(&directory)).unwrap();
    let mut player = driver();
    let key = "germany:G12_Ltraktor".to_owned();
    let catalog = GarageCatalog::load(bundle, std::slice::from_ref(&key)).unwrap();
    player.attempts_to(|account| {
        account.vehicles[0].catalog_key = key;
        account.balances = Balances::default();
        account.progression.unlocks.insert(515604);
    });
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

#[test]
fn turret_and_gun_change_is_atomic_and_checks_both_unlocks() {
    let rules = rules();
    let mut player = driver();
    player.attempts_to(unlock([31]));
    let before = player.asks(progress).clone();
    assert!(player.attempts_to(equip(&rules, 31, 41, true)).is_err());
    assert_eq!(player.asks(progress), &before);
    assert_eq!(player.asks(wallet).credits, 100);
    player.attempts_to(unlock([41]));
    player.attempts_to(equip(&rules, 31, 41, true)).unwrap();
    assert_eq!(player.asks(wallet).credits, 50);
    assert_eq!(
        player.asks(progress).depot,
        BTreeMap::from([(30, 1), (40, 1)])
    );
    assert_eq!(player.asks(progress).installed[&42].get(&Gun), Some(&41));
}

#[test]
fn heavier_turret_requires_suspension_with_enough_capacity() {
    let mut rules = rules();
    // The remaining 180 kg is the hull in this compact fixture.
    rules.hull_weight = 180.0;
    for (id, weight) in [
        (20, 0.0),
        (21, 0.0),
        (30, 200.0),
        (31, 250.0),
        (40, 120.0),
        (41, 120.0),
    ] {
        rules.modules.get_mut(&id).unwrap().weight = weight;
    }
    rules.modules.get_mut(&20).unwrap().max_weight = Some(500.0);
    rules.modules.get_mut(&21).unwrap().max_weight = Some(600.0);
    let mut player = driver();
    player.attempts_to(unlock([21, 31, 41]));
    assert_eq!(
        player.attempts_to(equip(&rules, 31, 41, true)),
        Err(ProgressionError::InvalidRequest),
    );
    assert!(player.asks(progress).installed.is_empty());
    assert_eq!(player.asks(wallet).credits, 100);
    player.attempts_to(equip(&rules, 21, 0, true)).unwrap();
    player.attempts_to(equip(&rules, 31, 41, true)).unwrap();
    assert_eq!(
        player.asks(progress).installed[&42],
        BTreeMap::from([(Chassis, 21), (Turret, 31), (Gun, 41)])
    );
}

#[test]
fn invalid_and_unaffordable_changes_leave_money_and_inventory_unchanged() {
    for (item, gun, buy) in [
        (i32::MIN, 0, true),
        (42, 0, true),
        (31, 0, true),
        (41, 42, true),
        (41, 0, false),
    ] {
        let mut player = driver();
        let before = player.asks(progress).clone();
        assert!(player.attempts_to(equip(&rules(), item, gun, buy)).is_err());
        assert_eq!(player.asks(progress), &before);
        assert_eq!(player.asks(wallet).credits, 100);
    }
    let mut player = driver();
    player.attempts_to(unlock([41]));
    player.attempts_to(|account| {
        account.balances.credits = 0;
    });
    assert!(player.attempts_to(buy_and_fit(41)).is_err());
    assert!(player.asks(progress).installed.is_empty());
    let mut limited = rules();
    limited.modules.get_mut(&20).unwrap().max_weight = Some(12.0);
    assert!(player.attempts_to(equip(&limited, 41, 0, true)).is_err());
    let mut player = driver();
    player.attempts_to(|account| {
        account.balances.free_xp = 0;
    });
    assert!(player.attempts_to(research(&limited, 0)).is_err());
    assert!(player.asks(progress).unlocks.is_empty());
    player.attempts_to(|account| {
        account.balances.free_xp = 50;
    });
    player.attempts_to(research(&limited, 0)).unwrap();
}

#[test]
fn overflowing_depot_and_combined_prices_are_rejected_atomically() {
    let mut player = driver();
    player.attempts_to(unlock([31, 41]));
    player.attempts_to(|account| {
        account.progression.depot.insert(40, u32::MAX);
    });
    let before = player.asks(progress).clone();
    assert!(player.attempts_to(buy_and_fit(41)).is_err());
    assert_eq!(player.asks(progress), &before);
    assert_eq!(player.asks(wallet).credits, 100);
    let mut limited = rules();
    limited.modules.get_mut(&31).unwrap().price = Some(i64::MAX);
    player.attempts_to(|account| {
        account.progression.depot.clear();
    });
    assert!(player.attempts_to(equip(&limited, 31, 41, true)).is_err());
    assert!(player.asks(progress).installed.is_empty());
    assert!(player.asks(progress).depot.is_empty());
    assert_eq!(player.asks(wallet).credits, 100);
}

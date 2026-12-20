#[path = "support/module_fitting.rs"]
mod module_fitting;

use std::sync::LazyLock;
use wot_accounts::test_support::{
    AccountSnapshot, Balances, CrewCommand, CrewRecruitment, EquipmentUpgradeSource, GarageCatalog,
    GrantError, PlayerGrant, ProgressionCommand, ProgressionError, StoreCategory,
    plan_store_fulfillment,
};
use wot_screenplay::Actor;

const STARTER: &str = "usa:A01_T1_Cunningham";

fn catalog() -> &'static GarageCatalog {
    static CATALOG: LazyLock<GarageCatalog> = LazyLock::new(|| {
        let directory = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
        let bundle = wot_resources::ResourceBundle::open(std::path::Path::new(&directory)).unwrap();
        GarageCatalog::load(
            bundle,
            &[STARTER, "germany:G12_Ltraktor"].map(str::to_owned),
        )
        .unwrap()
    });
    &CATALOG
}

fn driver_of(vehicle: &str) -> Actor<AccountSnapshot> {
    let mut snapshot = AccountSnapshot {
        crew: Default::default(),
        id: 1,
        display_name: "Player".into(),
        revision: 1,
        balances: Balances {
            credits: 100_000_000,
            gold: 1_000_000,
            ..Default::default()
        },
        vehicles: vec![],
        depot_shells: Default::default(),
        progression: Default::default(),
        settings: Default::default(),
    };
    catalog()
        .add_stock_vehicle(&mut snapshot, 42, vehicle)
        .unwrap();
    Actor::named("Player").who_can(snapshot)
}

fn grant(
    request: PlayerGrant,
) -> impl FnOnce(&mut AccountSnapshot) -> Result<Option<i64>, GrantError> {
    move |account| {
        let change = catalog().plan_grant(account.clone(), request)?;
        *account = change.snapshot;
        Ok(change.hired_crew_member)
    }
}

fn progress(
    command: ProgressionCommand,
) -> impl FnOnce(&mut AccountSnapshot) -> Result<(), ProgressionError> {
    move |account| {
        *account = catalog()
            .plan_progression(account.clone(), command)?
            .snapshot;
        Ok(())
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn vehicle_grants_exclude_non_playable_vehicles_but_allow_hidden_store_variants() {
    let catalog = catalog();
    let mut player = driver_of(STARTER);
    for key in [
        "germany:G90_DW_II_MapsTraining_Dummy_HT_1",
        "france:F28_105_leFH18B2_IGR",
        "ussr:Observer",
    ] {
        let entry = catalog.vehicle_catalog_entry(key).unwrap();
        assert!(
            !catalog
                .grantable_vehicles()
                .any(|vehicle| vehicle.id == entry.id),
            "{key}"
        );
        assert!(
            matches!(
                player.attempts_to(grant(PlayerGrant::Vehicle { vehicle: entry.id })),
                Err(GrantError::Vehicle(ProgressionError::VehicleNotFound))
            ),
            "{key}"
        );
    }
    for key in [
        "germany:G98_WT_auf_E_100_Phonix",
        "germany:G195_HWK_40",
        "poland:Pl43_Kruk",
        "uk:GB132_Taurus_CAT",
    ] {
        assert!(
            catalog.grantable_vehicles().any(|tank| tank.key == key),
            "{key}"
        );
    }
    let test_tank = catalog
        .grantable_vehicles()
        .find(|tank| tank.key == "ussr:R165_Object_703_II_2")
        .expect("The hidden Store variant is offered in the admin vehicle picker");
    player
        .attempts_to(grant(PlayerGrant::Vehicle {
            vehicle: test_tank.id,
        }))
        .expect("The admin grant can add the hidden Store variant");
    assert!(player.asks(|account| {
        account
            .vehicles
            .iter()
            .any(|vehicle| vehicle.catalog_key == test_tank.key)
    }));
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn crew_book_grants_reject_a_full_depot() {
    let catalog = catalog();
    let books: Vec<_> = catalog.grantable_crew_books().collect();
    assert!(
        books
            .iter()
            .any(|(_, name)| name.contains("Training Booklet") && name.contains("U.S.S.R."))
    );
    let book = books
        .iter()
        .find(|(_, name)| name.contains("Personal Training Manual"))
        .unwrap()
        .0;
    let mut player = driver_of(STARTER);
    player.attempts_to(|account| account.progression.depot.insert(book, i32::MAX as u32));
    assert!(matches!(
        player.attempts_to(grant(PlayerGrant::CrewBook { id: book, count: 1 })),
        Err(GrantError::DepotLimit)
    ));
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn equipment_grants_distinguish_tiers_and_exclude_standard_store_items() {
    let catalog = catalog();
    let experimental: Vec<_> = catalog.grantable_experimental_equipment().collect();
    for tier in ["T1", "T2", "T3"] {
        assert!(experimental.iter().any(|(_, name)| name.ends_with(tier)));
    }
    let bounty: Vec<_> = catalog.grantable_bounty_equipment().collect();
    let (bounty_basic, bounty_upgraded) = (13049, 13305);
    for (id, level) in [(bounty_basic, " · Basic"), (bounty_upgraded, " · Upgraded")] {
        let (_, name) = bounty.iter().find(|(item, _)| *item == id).unwrap();
        assert!(name.starts_with("Bounty ") && name.ends_with(level));
        assert!(!catalog.store_offers().iter().any(|offer| offer.item == id));
    }
    let improved_item = (111 << 8) | 0xf9;
    assert!(
        catalog
            .grantable_improved_equipment()
            .any(|(id, name)| id == improved_item && !name.is_empty())
    );
    let regular_equipment = catalog
        .store_offers()
        .iter()
        .find(|offer| offer.category == StoreCategory::Equipment)
        .unwrap()
        .item;
    assert!(!experimental.iter().any(|(id, _)| *id == regular_equipment));
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn equipment_upgrades_require_enough_credits_or_components() {
    const BOUNTY_TURBO: i32 = (115 << 8) | 0xf9;
    const EXPERIMENTAL_ACCURACY_1: i32 = (159 << 8) | 0xf9;
    const EXPERIMENTAL_ACCURACY_2: i32 = (160 << 8) | 0xf9;
    let mut player = driver_of(STARTER);
    player.attempts_to(|account| {
        account.balances.credits = 2_999_999;
        account.balances.equipment_components = 399;
    });
    for item in [
        BOUNTY_TURBO,
        EXPERIMENTAL_ACCURACY_1,
        EXPERIMENTAL_ACCURACY_2,
    ] {
        player.attempts_to(|account| account.progression.depot.insert(item, 1));
        let command = ProgressionCommand::UpgradeEquipment(EquipmentUpgradeSource::Depot { item });
        assert!(matches!(
            player.attempts_to(progress(command)),
            Err(ProgressionError::NotEnoughMoney)
        ));
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn hiring_a_crew_member_requires_a_free_berth() {
    let mut player = driver_of("germany:G12_Ltraktor");
    player.attempts_to(|account| account.balances.berths = 0);
    let hire = CrewCommand::Hire {
        vehicle: 3089,
        role: 1,
        course: CrewRecruitment::Gold,
    };
    assert!(matches!(
        player.attempts_to(progress(ProgressionCommand::Crew(hire))),
        Err(ProgressionError::NoFreeBerth)
    ));
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn style_grants_separate_two_and_three_dimensional_styles_and_keep_ownership_limits() {
    let catalog = catalog();
    let style = catalog
        .grantable_styles_3d()
        .find(|style| style.id == 506)
        .expect("Proserpina is available as a grant");
    assert_eq!(style.max_owned, Some(1));
    let veteran = catalog
        .grantable_styles_2d()
        .find(|style| style.id == 644)
        .expect("The Carro's Veteran style is grantable")
        .id;
    assert!(
        catalog
            .grantable_styles_3d()
            .all(|style| style.id != veteran)
    );
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn a_crew_skin_purchase_charges_the_catalog_price_and_adds_one_to_the_depot() {
    let catalog = catalog();
    let skin = catalog
        .grantable_crew_skins()
        .find(|skin| skin.id == 197)
        .expect("Birthday Skill4ltu is available as a grant");
    let skin_offer = catalog
        .store_offers()
        .iter()
        .find(|offer| offer.name == skin.name && offer.category == StoreCategory::CrewSkins)
        .expect("The catalog credit price enables a Store purchase");
    let skin_item = skin_offer.item;
    assert_eq!(skin_offer.price.currency(), "credits");
    assert_eq!(skin_offer.price.amount(), 50_000);
    let mut player = driver_of(STARTER);
    let credits = player.asks(|account| account.balances.credits);
    let bought = player
        .attempts_to(|account| plan_store_fulfillment(catalog, account.clone(), skin_offer))
        .unwrap();
    assert_eq!(bought.snapshot.balances.credits, credits - 50_000);
    assert_eq!(bought.snapshot.progression.depot.get(&skin_item), Some(&1));
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn crew_skin_compatibility_depends_on_the_crew_member() {
    let catalog = catalog();
    let female = catalog
        .grantable_special_recruits()
        .into_iter()
        .find(|entry| entry.name == "Female recruit")
        .and_then(|entry| {
            entry
                .countries
                .into_iter()
                .find(|country| country.name == "France")
        })
        .expect("The generic premium female group is grantable in France")
        .id;
    let mut player = driver_of(STARTER);
    let recruit = player
        .attempts_to(grant(PlayerGrant::SpecialRecruit { id: female }))
        .unwrap()
        .unwrap();
    for id in [110, 197] {
        player
            .attempts_to(grant(PlayerGrant::CrewSkin { id, count: 1 }))
            .unwrap();
    }
    let apply_skin = |member, skin| {
        progress(ProgressionCommand::Crew(CrewCommand::EquipSkin {
            member,
            skin: Some(skin),
        }))
    };
    assert!(matches!(
        player.attempts_to(apply_skin(recruit, 197)),
        Err(ProgressionError::InvalidRequest)
    ));
    assert!(matches!(
        player.attempts_to(apply_skin(1, 110)),
        Err(ProgressionError::InvalidRequest)
    ));
    player.attempts_to(apply_skin(recruit, 110)).unwrap();
    assert_eq!(
        player.asks(|account| account.crew.members[&recruit].skin),
        Some(110)
    );
}

use crate::domain::fixtures::{driver_of, wallet};
use crate::domain::{
    AccountSnapshot, Balances, CrewRecruitment, OwnedVehicle, ProgressionError, VehicleCost,
    VehiclePurchaseOptions, VehiclePurchaseRules,
};
use wot_screenplay::Actor;

fn buyer() -> Actor<AccountSnapshot> {
    driver_of(
        "test:starter",
        Balances {
            credits: 10_000,
            gold: 1_000,
            slots: 2,
            ..Default::default()
        },
    )
}

fn standard_vehicle() -> VehiclePurchaseRules {
    VehiclePurchaseRules {
        catalog_key: "test:next".into(),
        price: Some(VehicleCost {
            credits: 3_000,
            gold: 0,
        }),
        requires_research: true,
        crew_size: 3,
        ammunition: vec![(100, 20), (200, 0)],
        ammunition_cost: Some(VehicleCost {
            credits: 60,
            gold: 0,
        }),
    }
}

fn with_crew_and_shells() -> VehiclePurchaseOptions {
    VehiclePurchaseOptions {
        crew: Some(CrewRecruitment::Free),
        ammunition: true,
    }
}

fn empty_vehicle() -> VehiclePurchaseOptions {
    VehiclePurchaseOptions {
        crew: None,
        ammunition: false,
    }
}

fn buy(
    vehicle: &VehiclePurchaseRules,
    options: VehiclePurchaseOptions,
    researched: bool,
) -> impl FnOnce(&mut AccountSnapshot) -> Result<i64, ProgressionError> {
    move |account| vehicle.buy(account, options, researched)
}

fn buy_standard(account: &mut AccountSnapshot) -> Result<i64, ProgressionError> {
    buy(&standard_vehicle(), with_crew_and_shells(), true)(account)
}

fn vehicles(account: &AccountSnapshot) -> &[OwnedVehicle] {
    &account.vehicles
}

#[test]
fn purchase_adds_stable_ownership_and_charges_requested_options() {
    let mut player = buyer();
    let id = player.attempts_to(buy_standard).unwrap();

    assert_eq!(id, 43);
    assert_eq!(player.asks(wallet).credits, 6_940);
    assert_eq!(player.asks(wallet).slots, 2);
    assert_eq!(player.asks(vehicles)[0].inventory_id, 42);
    let vehicle = &player.asks(vehicles)[1];
    assert!(vehicle.has_crew);
    assert_eq!(
        vehicle.ammunition.as_ref().unwrap().loaded,
        vec![(100, 20), (200, 0)]
    );

    assert_eq!(
        player.attempts_to(buy_standard),
        Err(ProgressionError::VehicleAlreadyOwned)
    );
    assert_eq!(player.asks(wallet).credits, 6_940);
}

#[test]
fn buying_without_crew_or_shells_grants_an_empty_loadout() {
    let mut player = buyer();
    player
        .attempts_to(buy(&standard_vehicle(), empty_vehicle(), true))
        .unwrap();

    assert_eq!(player.asks(wallet).credits, 7_000);
    let vehicle = &player.asks(vehicles)[1];
    assert!(!vehicle.has_crew);
    assert_eq!(
        vehicle.ammunition.as_ref().unwrap().loaded,
        vec![(100, 0), (200, 0)]
    );
}

#[test]
fn crew_and_premium_prices_use_the_correct_wallet_currency() {
    let mut player = buyer();
    player.attempts_to(|account| account.balances.credits = 100_000);
    let paid_crew = VehiclePurchaseOptions {
        crew: Some(CrewRecruitment::Credits),
        ammunition: false,
    };
    player
        .attempts_to(buy(&standard_vehicle(), paid_crew, true))
        .unwrap();
    assert_eq!(player.asks(wallet).credits, 37_000);
    assert_eq!(player.asks(wallet).gold, 1_000);

    let mut premium_buyer = buyer();
    let premium = VehiclePurchaseRules {
        requires_research: false,
        price: Some(VehicleCost {
            credits: 0,
            gold: 100,
        }),
        ..standard_vehicle()
    };
    let gold_crew = VehiclePurchaseOptions {
        crew: Some(CrewRecruitment::Gold),
        ammunition: false,
    };
    premium_buyer
        .attempts_to(buy(&premium, gold_crew, false))
        .unwrap();
    assert_eq!(premium_buyer.asks(wallet).gold, 300);
    assert_eq!(premium_buyer.asks(wallet).credits, 10_000);
}

#[test]
fn unavailable_research_slots_and_money_never_change_ownership_or_balances() {
    for (researched, slots, credits, expected) in [
        (false, 2, 10_000, ProgressionError::InvalidRequest),
        (true, 1, 10_000, ProgressionError::NoFreeSlot),
        (true, 0, 10_000, ProgressionError::NoFreeSlot),
        (true, 2, 3_000, ProgressionError::NotEnoughMoney),
    ] {
        let mut player = buyer();
        player.attempts_to(|account| {
            account.balances.slots = slots;
            account.balances.credits = credits;
        });
        let before = player.asks(wallet);
        let vehicle = standard_vehicle();
        let purchase = buy(&vehicle, with_crew_and_shells(), researched);
        assert_eq!(player.attempts_to(purchase), Err(expected));
        assert_eq!(player.asks(vehicles).len(), 1);
        assert_eq!(player.asks(wallet), before);
    }

    let mut player = buyer();
    let unavailable = VehiclePurchaseRules {
        price: None,
        ..standard_vehicle()
    };
    assert_eq!(
        player.attempts_to(buy(&unavailable, with_crew_and_shells(), true)),
        Err(ProgressionError::NotForSale)
    );
    assert_eq!(player.asks(vehicles).len(), 1);
}

#[test]
fn inventory_and_cost_overflow_are_rejected_before_charging() {
    let mut player = buyer();
    player.attempts_to(|account| account.vehicles[0].inventory_id = i64::MAX);
    assert!(player.attempts_to(buy_standard).is_err());
    assert_eq!(player.asks(wallet).credits, 10_000);

    let mut player = buyer();
    let expensive = VehiclePurchaseRules {
        price: Some(VehicleCost {
            credits: i64::MAX,
            gold: 0,
        }),
        ..standard_vehicle()
    };
    assert!(
        player
            .attempts_to(buy(&expensive, with_crew_and_shells(), true))
            .is_err()
    );
    assert_eq!(player.asks(wallet).credits, 10_000);
    assert_eq!(player.asks(vehicles).len(), 1);
}

#[test]
fn unavailable_shell_bundle_does_not_prevent_buying_an_empty_vehicle() {
    let mut player = buyer();
    let vehicle = VehiclePurchaseRules {
        ammunition_cost: None,
        ..standard_vehicle()
    };
    assert_eq!(
        player.attempts_to(buy(&vehicle, with_crew_and_shells(), true)),
        Err(ProgressionError::NotForSale)
    );
    assert_eq!(player.asks(vehicles).len(), 1);

    player
        .attempts_to(buy(&vehicle, empty_vehicle(), true))
        .unwrap();
    assert_eq!(player.asks(wallet).credits, 7_000);
}

#[test]
fn the_twelfth_slot_is_free_and_the_next_one_costs_credits() {
    let mut player = buyer();
    player.attempts_to(|account| {
        account.balances.slots = 11;
        account.balances.credits = 0;
    });
    player
        .attempts_to(AccountSnapshot::buy_vehicle_slot)
        .unwrap();
    assert_eq!(player.asks(wallet).slots, 12);
    assert_eq!(player.asks(wallet).credits, 0);
    let before = player.asks(wallet);
    assert_eq!(
        player.attempts_to(AccountSnapshot::buy_vehicle_slot),
        Err(ProgressionError::NotEnoughMoney)
    );
    assert_eq!(player.asks(wallet), before);

    player.attempts_to(|account| account.balances.credits = 250_000);
    player
        .attempts_to(AccountSnapshot::buy_vehicle_slot)
        .unwrap();
    assert_eq!(player.asks(wallet).slots, 13);
    assert_eq!(player.asks(wallet).credits, 0);
}

#[test]
fn full_or_overflowing_garages_cannot_buy_another_slot() {
    for slots in [1024, i64::MAX] {
        let mut player = buyer();
        player.attempts_to(|account| account.balances.slots = slots);
        let before = player.asks(wallet);
        assert_eq!(
            player.attempts_to(AccountSnapshot::buy_vehicle_slot),
            Err(ProgressionError::VehicleSlotLimit)
        );
        assert_eq!(player.asks(wallet), before);
    }
}

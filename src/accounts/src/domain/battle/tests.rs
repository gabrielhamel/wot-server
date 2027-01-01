use super::*;
use crate::{
    ConsumableDefinition, ConsumableRules, CrewMember, CrewPassport, DirectivePrice,
    DirectiveRules, DirectiveSlot, VehicleConsumables, VehicleCost,
    domain::fixtures::{STARTER_ID, gunner, shell_rules},
};
use std::collections::BTreeMap;

fn battle() -> BattleSettlement {
    BattleSettlement {
        arena_id: 1,
        started_at: 4 * SECONDS_PER_DAY,
        base_xp: 1_943,
        achievement_xp: 0,
        base_credits: 111_687,
        victory: false,
        health_lost: 0,
        module_hp_lost: Vec::new(),
        shells_fired: Vec::new(),
        consumables_used: Vec::new(),
        participation: Some(BattleParticipation {
            account_id: 1,
            inventory_id: STARTER_ID,
            vehicle_type_id: 100,
            economics: BattleEconomics {
                repair_per_hp: 9.0,
                module_repair_per_hp: BTreeMap::new(),
                crew_xp_factor: 1.5,
                premium_xp_percent: 10,
            },
            premium_expires_at: 5 * SECONDS_PER_DAY,
            accelerated_training: false,
            crew: vec![Some(1)],
            directive: None,
            consumables: [0; 3],
        }),
    }
}

fn settle(battle: &BattleSettlement) -> impl FnOnce(&mut AccountSnapshot) -> BattlePayout + '_ {
    move |account| {
        let rules = ConsumableRules {
            items: BTreeMap::from([(
                45,
                ConsumableDefinition {
                    price: Some(VehicleCost {
                        credits: 5,
                        gold: 0,
                    }),
                    tags: ["fuel".to_owned()].into_iter().collect(),
                    incompatible: Default::default(),
                    include: Vec::new(),
                    exclude: Vec::new(),
                },
            )]),
            gold_to_credits: 400,
        };
        let directives = DirectiveRules {
            items: BTreeMap::from([(22, Some(DirectivePrice::Bonds(8)))]),
        };
        let prices = ServicePrices {
            shells: &shell_rules().prices,
            consumables: &rules,
            directives: &directives,
        };
        account
            .apply_battle(battle, battle.participation.as_ref().unwrap(), prices)
            .unwrap()
    }
}

fn trained_driver() -> wot_screenplay::Actor<AccountSnapshot> {
    let mut driver = gunner();
    driver
        .attempts_to(|account| {
            account.crew.insert(CrewMember {
                nation: 0,
                specialization: 100,
                role: 5,
                passport: CrewPassport {
                    first_name: 0,
                    last_name: 0,
                    portrait: 0,
                },
                seat: None,
                training: Default::default(),
                dismissed_at: None,
                role_change_target: None,
                skin: None,
                special_recruit: None,
                female: false,
            })
        })
        .unwrap();
    driver
}

#[test]
fn resistance_awards_crew_and_free_xp_like_replays_1806_and_1544() {
    let mut driver = trained_driver();
    let mut result = battle();
    result.base_xp = 1478;
    result.achievement_xp = 523;
    let seat = result.participation.as_mut().unwrap();
    seat.accelerated_training = true;
    seat.economics.crew_xp_factor = 1.0;
    seat.economics.premium_xp_percent = 0;
    let payout = driver.attempts_to(settle(&result));
    assert_eq!((payout.original_crew_xp, payout.crew_xp), (955, 1433));
    assert_eq!((payout.xp, payout.free_xp), (2217, 111));
    assert_eq!(payout.xp_by_tmen, [(1, 3650)]);
    assert!(driver.ability().progression.vehicle_xp.is_empty());

    result.base_xp = 1103;
    result.achievement_xp = 413;
    let payout = driver.attempts_to(settle(&result));
    assert_eq!((payout.original_free_xp(), payout.free_xp), (56, 84));
}

#[test]
fn accelerated_combat_xp_also_receives_the_vehicle_crew_factor() {
    let mut driver = trained_driver();
    let mut result = battle();
    result.participation.as_mut().unwrap().accelerated_training = true;
    let payout = driver.attempts_to(settle(&result));
    assert_eq!((payout.xp, payout.crew_xp), (3207, 3207));
    assert_eq!(payout.xp_by_tmen, [(1, 9621)]);
}

#[test]
fn premium_rounding_matches_replay_1344_before_squad_bonus() {
    let mut driver = trained_driver();
    let payout = driver.attempts_to(settle(&battle()));
    assert_eq!(
        (payout.subtotal_xp(), payout.premium_vehicle_xp),
        (2915, 292)
    );
    assert_eq!((payout.original_free_xp(), payout.free_xp), (97, 146));
    assert_eq!((payout.xp, payout.credits), (3207, 167531));
    assert_eq!(payout.xp_by_tmen, [(1, 4810)]);
    let player = driver.ability();
    assert_eq!(player.crew.members[&1].training.skill_xp(), 4810);
    assert_eq!(player.progression.vehicle_xp[&100], i64::from(payout.xp));
    assert_eq!(player.balances.free_xp, 146);
    assert_eq!(player.balances.credits, 167631);
}

#[test]
fn daily_factor_is_per_vehicle_and_uses_the_battle_day_and_launch_entitlement() {
    let mut driver = gunner();
    let mut result = battle();
    result.base_xp = 1_505;
    result
        .participation
        .as_mut()
        .unwrap()
        .economics
        .premium_xp_percent = 5;
    result.victory = true;
    let first = driver.attempts_to(settle(&result));
    assert_eq!((first.xp, first.free_xp), (4629, 226));
    assert!(first.premium && first.first_victory);
    let subsequent = driver.attempts_to(settle(&result));
    assert_eq!((subsequent.xp, subsequent.free_xp), (2371, 113));
    assert!(!subsequent.first_victory);
    result.participation.as_mut().unwrap().vehicle_type_id = 200;
    assert!(driver.attempts_to(settle(&result)).first_victory);
    result.started_at += SECONDS_PER_DAY;
    let tomorrow = driver.attempts_to(settle(&result));
    assert!(tomorrow.first_victory && !tomorrow.premium);
    result.started_at -= SECONDS_PER_DAY;
    assert!(!driver.attempts_to(settle(&result)).first_victory);
}

#[test]
fn auto_service_uses_depot_before_money_and_consumes_only_one_kit_per_battle() {
    let mut driver = gunner();
    let mut result = battle();
    result.participation.as_mut().unwrap().consumables = [45, 55, 0];
    result.base_credits = 0;
    result.health_lost = 2;
    result.shells_fired = vec![(10, 4)];
    result.consumables_used = vec![55, 55];
    result.participation.as_mut().unwrap().directive = Some(22);
    driver.attempts_to(|account| {
        account.depot_shells.insert(10, 2);
        account.progression.depot.insert(55, 1);
        account.progression.set_vehicle_consumables(
            STARTER_ID,
            VehicleConsumables {
                layout: [45, 55, 0],
                auto_resupply: true,
            },
        );
        account.balances.bonds = 9;
        account.progression.set_directive_slot(
            STARTER_ID,
            DirectiveSlot {
                installed: Some(22),
                auto_resupply: true,
            },
        );
    });
    let receipt = driver.attempts_to(settle(&result));
    assert_eq!(
        (
            receipt.repair_cost,
            receipt.ammo_cost,
            receipt.consumables_cost,
            receipt.directive_bonds
        ),
        (18, 10, 5, 8)
    );
    let player = driver.ability();
    assert_eq!((player.balances.credits, player.balances.bonds), (67, 1));
    assert!(player.depot_shells.is_empty() && player.progression.depot.is_empty());
    assert_eq!(player.vehicles[0].ammunition.loaded, shell_rules().defaults);
    assert_eq!(
        player.progression.vehicle_consumables(STARTER_ID).layout,
        [45, 55, 0]
    );
    assert_eq!(
        player.progression.directive_slot(STARTER_ID).installed,
        Some(22)
    );
}

#[test]
fn unpaid_supplies_leave_empty_slots_without_spending_gold() {
    let mut driver = gunner();
    let mut result = battle();
    result.participation.as_mut().unwrap().consumables = [45, 55, 0];
    result.base_credits = 0;
    result.health_lost = 10;
    result.shells_fired = vec![(10, 5), (20, 1)];
    result.consumables_used = vec![45, 55];
    driver.attempts_to(|account| {
        account.vehicles[0].ammunition.loaded = vec![(10, 9), (20, 1)];
        account.progression.depot.insert(55, 1);
        account.progression.set_vehicle_consumables(
            STARTER_ID,
            VehicleConsumables {
                layout: [45, 55, 65],
                auto_resupply: false,
            },
        );
    });
    let receipt = driver.attempts_to(settle(&result));
    assert_eq!(
        (
            receipt.repair_cost,
            receipt.ammo_cost,
            receipt.consumables_cost
        ),
        (90, 10, 0)
    );
    let player = driver.ability();
    assert_eq!((player.balances.credits, player.balances.gold), (0, 10));
    assert_eq!(player.vehicles[0].ammunition.loaded, [(10, 6), (20, 0)]);
    assert_eq!(
        player.progression.vehicle_consumables(STARTER_ID).layout,
        [0, 0, 65]
    );
    assert_eq!(player.progression.depot[&55], 1);
}

#[test]
fn returning_early_and_refitting_still_consumes_unloaded_items() {
    let mut driver = gunner();
    let mut result = battle();
    result.participation.as_mut().unwrap().consumables = [45, 55, 0];
    result.base_credits = 0;
    result.shells_fired = vec![(10, 4)];
    result.consumables_used = vec![55, 55];
    result.participation.as_mut().unwrap().directive = Some(22);
    let new_supplies = VehicleConsumables {
        layout: [0, 65, 0],
        auto_resupply: false,
    };
    let new_directive = DirectiveSlot {
        installed: Some(23),
        auto_resupply: true,
    };
    driver.attempts_to(|account| {
        account.vehicles[0].ammunition.loaded = vec![(20, 10)];
        account.depot_shells.insert(10, 10);
        account
            .progression
            .depot
            .extend([(22, 1), (45, 1), (55, 2)]);
        account
            .progression
            .set_vehicle_consumables(STARTER_ID, new_supplies);
        account
            .progression
            .set_directive_slot(STARTER_ID, new_directive);
    });
    let receipt = driver.attempts_to(settle(&result));
    assert_eq!(
        (
            receipt.ammo_cost,
            receipt.consumables_cost,
            receipt.directive_bonds
        ),
        (0, 0, 0)
    );
    let player = driver.ability();
    assert_eq!(player.depot_shells, BTreeMap::from([(10, 6)]));
    assert_eq!(player.progression.depot, BTreeMap::from([(55, 1)]));
    assert_eq!(player.vehicles[0].ammunition.loaded, [(20, 10)]);
    assert_eq!(
        player.progression.vehicle_consumables(STARTER_ID),
        new_supplies
    );
    assert_eq!(player.progression.directive_slot(STARTER_ID), new_directive);
}

#[test]
fn selling_the_vehicle_and_its_supplies_settles_spent_items_without_reinstalling() {
    let mut driver = gunner();
    let mut result = battle();
    result.participation.as_mut().unwrap().consumables = [45, 55, 0];
    result.base_credits = 0;
    result.shells_fired = vec![(10, 4)];
    result.participation.as_mut().unwrap().directive = Some(22);
    driver.attempts_to(|account| {
        account.remove_sold_vehicle(STARTER_ID);
        account.balances.bonds = 9;
    });
    let receipt = driver.attempts_to(settle(&result));
    assert_eq!(
        (
            receipt.ammo_cost,
            receipt.consumables_cost,
            receipt.directive_bonds
        ),
        (20, 5, 8)
    );
    let player = driver.ability();
    assert_eq!((player.balances.credits, player.balances.bonds), (75, 1));
    assert!(player.vehicles.is_empty());
    assert_eq!(
        player.progression.vehicle_consumables(STARTER_ID),
        VehicleConsumables::default()
    );
    assert_eq!(
        player.progression.directive_slot(STARTER_ID),
        DirectiveSlot::default()
    );
}

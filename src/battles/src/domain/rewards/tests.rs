use super::*;
use crate::domain::{parameters::BattleParameters, score::TargetScore};
use wot_screenplay::Actor;

fn combatant(id: u32, team: u8) -> PlayerScore {
    PlayerScore {
        vehicle_id: id,
        team,
        max_health: 1500,
        health: 1500,
        death_reason: -1,
        tier: 10,
        has_entered: true,
        ..Default::default()
    }
}

fn results(players: Vec<PlayerScore>) -> BattleResults {
    BattleResults {
        battle_id: 1,
        arena_unique_id: 1 << 35,
        arena_type: 1,
        arena_create_time: 1,
        mode: BattleMode::Random { battle_level: 10 },
        parameters: BattleParameters::default(),
        battle_started: true,
        duration: 540,
        winner_team: 1,
        finish_reason: 1,
        players,
    }
}

#[test]
fn shared_damage_and_spg_detection_are_counted_once() {
    let mut driver = combatant(1, 2);
    driver.damage_dealt = 800;
    driver.ally_spotted_damage = 400;
    let mut scout = combatant(2, 2);
    scout.spotted = 1;
    scout.spotted_artillery = 1;
    scout.damage_assisted_radio = 400;
    let referee = Actor::named("Referee").who_can(results(vec![driver.clone(), scout.clone()]));
    assert_eq!(referee.asks(|r| r.base_rewards(&driver)), (168, 10_500));
    assert_eq!(referee.asks(|r| r.base_rewards(&scout)), (156, 8_200));
}

#[test]
fn unplayed_rounds_training_observers_and_live_abandonment_never_earn() {
    let player = combatant(1, 1);
    let mut referee = Actor::named("Referee").who_can(results(vec![player.clone()]));
    assert_eq!(referee.asks(|r| r.base_rewards(&player)), (300, 11_000));
    for ineligible in [
        PlayerScore {
            has_entered: false,
            ..player.clone()
        },
        PlayerScore {
            observer: true,
            ..player.clone()
        },
        PlayerScore {
            left_early: true,
            ..player.clone()
        },
    ] {
        assert_eq!(referee.asks(|r| r.base_rewards(&ineligible)), (0, 0));
    }
    referee.attempts_to(|r| r.battle_started = false);
    assert_eq!(referee.asks(|r| r.base_rewards(&player)), (0, 0));
    referee.attempts_to(|r| {
        r.battle_started = true;
        r.mode = BattleMode::Training;
    });
    assert_eq!(referee.asks(|r| r.base_rewards(&player)), (0, 0));
    assert!(referee.asks(|r| r.achievements(&player)).is_empty());
}

#[test]
fn a_defeated_high_caliber_earns_a_separate_bonus_but_no_victory() {
    let mut player = combatant(11, 2);
    player.damage_dealt = 3891;
    player.kills = 3;
    player.spotted = 1;
    player.tier = 7;
    player.death_reason = 0;
    player.damage_assisted_radio = 252;
    player.damage_assisted_track = 42;
    let referee = Actor::named("Referee").who_can(results(vec![player.clone(), combatant(20, 1)]));
    assert_eq!(referee.asks(|r| r.achievements(&player)), [228, 521]);
    let (xp, credits) = referee.asks(|r| r.base_rewards(&player));
    let (bonus, extra) = referee.asks(|r| r.achievement_bonus(&player));
    assert_eq!(extra, 3500);
    assert!(bonus > 0 && bonus < xp && extra < credits);
    assert_eq!(referee.asks(|r| r.winner_team), 1);
}

#[test]
fn a_scout_can_earn_both_detection_medals_and_ties_are_stable() {
    let mut player = combatant(1, 1);
    player.spotted = 15;
    player.kills = 4;
    player.damage_dealt = 3513;
    player.critical_hits = 5;
    player.damage_assisted_radio = 6547;
    player.damage_assisted_track = 86;
    player.details = (3..=9)
        .map(|id| {
            (
                id,
                TargetScore {
                    damage_assisted_radio: 900,
                    ..Default::default()
                },
            )
        })
        .collect();
    let mut peer = player.clone();
    peer.vehicle_id = 2;
    let mut roster: Vec<_> = (3..=17).map(|id| combatant(id, 2)).collect();
    roster.extend([peer.clone(), player.clone()]);
    let referee = Actor::named("Referee").who_can(results(roster));
    assert_eq!(
        referee.asks(|r| r.achievements(&player)),
        [40, 72, 521, 522, 526]
    );
    assert_eq!(referee.asks(|r| r.achievements(&peer)), [521, 522, 526]);
}

#[test]
fn reward_overrides_saturate_and_reject_invalid_spotting_shares() {
    let mut admin = Actor::named("Admin").who_can(results(vec![]));
    assert!(
        BattleParameters::from_overrides(&[("reward_shared_fraction".into(), 1.01)].into())
            .is_err()
    );
    admin.attempts_to(|r| r.parameters.reward_win_xp_factor = f32::MAX);
    assert_eq!(admin.asks(|r| r.base_rewards(&combatant(1, 1))).0, u32::MAX);
}

#[test]
fn sniper_uses_damaging_hits_and_steel_wall_uses_potential_damage() {
    let mut driver = combatant(1, 1);
    driver.shots = 10;
    driver.direct_enemy_hits = 9;
    driver.damaging_direct_hits = 8;
    driver.sniper_damage_dealt = 1500;
    driver.direct_hits_received = 11;
    driver.potential_damage_received = 1000;
    let referee = Actor::named("Referee").who_can(results(vec![driver.clone(), combatant(2, 2)]));
    assert_eq!(referee.asks(|r| r.achievements(&driver)), [227, 38]);
    driver.damaging_direct_hits = 7;
    driver.potential_damage_received -= 1;
    assert!(referee.asks(|r| r.achievements(&driver)).is_empty());
}

use super::*;
use crate::domain::score::{Contact, Hit};

#[test]
fn results_retain_the_outcome_span_and_precede_roster_return() {
    let analyst = telemetry_analyst("scores");
    let (id, mut battle) = test_arena::active(&[1, 2]);
    let limit = battle.started_at + Duration::from_secs(30);
    battle.round.deadline = limit;
    let mut host = Actor::named("Arena host").who_can(BattleSimulation {
        active: [(id, battle)].into(),
        engagements: [(SHOOTER, id), (VICTIM, id)].into(),
        wire: None,
    });
    let (outbox, mut outputs) = tokio::sync::mpsc::channel(20);
    let mut delivery = QueuedDelivery::new("127.0.0.1:20010".parse().unwrap(), outbox);
    tracing::info_span!("test.finish").in_scope(|| {
        host.attempts_to(|simulation| {
            assert!(
                simulation
                    .tick_with_delivery(&mut delivery, limit)
                    .is_empty()
            );
            let deadline = simulation.active[&id].round.deadline;
            assert_eq!(simulation.tick_with_delivery(&mut delivery, deadline), [id]);
            simulation.return_round(&mut delivery, id);
        });
    });
    let mut report_count = 0;
    let mut round_return = false;
    while let Ok(output) = outputs.try_recv() {
        match output {
            BattleOutput::Results { results, parent } => {
                assert!(!round_return);
                report_count += 1;
                assert_eq!(
                    (results.duration, results.finish_reason, results.winner_team),
                    (30, 3, 0)
                );
                assert!(results.battle_started);
                assert_eq!(results.players.len(), 2);
                for player in &results.players {
                    assert!(player.has_entered && player.watched_to_end && !player.left_early);
                    assert_eq!((player.life_time, player.death_reason), (30, -1));
                }
                parent.in_scope(|| tracing::info_span!("test.deliver_results").in_scope(|| {}));
            }
            BattleOutput::RoundReturn { .. } => round_return = true,
            _ => {}
        }
    }
    assert!(round_return);
    assert_eq!(report_count, 1);
    let spans = analyst.asks(finished_spans);
    let period = spans.iter().find(|s| s.name == "battles.period").unwrap();
    let scores = spans
        .iter()
        .find(|s| s.name == "battles.publish_results")
        .unwrap();
    let delivery = spans
        .iter()
        .find(|s| s.name == "test.deliver_results")
        .unwrap();
    assert_eq!(scores.parent_span_id, period.span_context.span_id());
    assert_eq!(delivery.parent_span_id, scores.span_context.span_id());
    for (name, value) in [
        ("output.outcome", "queued"),
        ("output.battle.duration_seconds", "30"),
        ("output.battle.finish_reason", "3"),
        ("output.battle.kills", "0"),
    ] {
        assert!(
            scores
                .attributes
                .iter()
                .any(|a| a.key.as_str() == name && a.value.to_string() == value)
        );
    }
}

#[test]
fn a_closed_results_queue_records_the_failure_under_the_finished_period() {
    let analyst = telemetry_analyst("scores-disconnected");
    let (id, battle) = test_arena::active(&[1, 2]);
    let mut referee = Actor::named("Battle referee").who_can(battle);
    let (outbox, outputs) = tokio::sync::mpsc::channel(1);
    drop(outputs);
    let mut delivery = QueuedDelivery::new("127.0.0.1:20010".parse().unwrap(), outbox);
    referee.attempts_to(|battle| {
        let now = battle.round.deadline;
        assert!(battle.round.advance(now, false));
        battle.publish_period(&mut delivery, id, now, RoundPhase::Battle);
    });
    drop(referee);
    let spans = analyst.asks(finished_spans);
    let period = spans.iter().find(|s| s.name == "battles.period").unwrap();
    let scores = spans
        .iter()
        .find(|s| s.name == "battles.publish_results")
        .unwrap();
    assert_eq!(scores.parent_span_id, period.span_context.span_id());
    assert!(matches!(
        scores.status,
        opentelemetry::trace::Status::Error { .. }
    ));
    assert!(!scores.events.is_empty());
    assert!(scores.attributes.iter().any(|a| a.key.as_str() == "output.outcome" && a.value.to_string() == "delivery_failed"));
}

#[test]
fn only_active_enemy_disables_credit_support_and_a_shooter_never_assists_itself() {
    let (_, battle) = test_arena::active(&[1, 2, 1, 1]);
    let mut referee = Actor::named("Battle referee").who_can(battle);
    referee.attempts_to(|battle| {
        let player = battle.players.get_mut(&VICTIM).unwrap();
        let now = battle.started_at;
        let strike = break_device(wot_shared_kernel::Device::TrackLeft, 5.0);
        player.apply_projectile_criticals(&[Some(strike)], false, 32, now, &tracing::Span::none());
        player.stunned_by = Some(42);
        player.pending_stun = Some((now + Duration::from_secs(6), tracing::Span::none()));
        let hit = Hit {
            contact: Contact::Direct {
                pierced: true,
                nominal_damage: 100,
                blocked: false,
                ricochet: false,
            },
            hp: 7,
            crits: 0,
            ignited: false,
            stun_seconds: 0.0,
        };
        for (attacker, delay) in [(12, 1), (32, 2), (42, 3), (12, 7)] {
            let support = battle.players[&VICTIM].support(now + Duration::from_secs(delay));
            battle.score_hit(attacker, VICTIM, hit, support);
        }
    });
    let tracker = &referee.ability_mut().players[&NEARBY_VICTIM].score;
    assert_eq!(tracker.damage_assisted_track, 14);
    assert_eq!(tracker.details[&22].damage_assisted_track, 14);
    let artillery = &referee.ability_mut().players[&ParticipantId(4)].score;
    assert_eq!(artillery.damage_assisted_stun, 14);
    assert_eq!(artillery.details[&22].damage_assisted_stun, 14);
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn lethal_blind_shot_scores_only_the_hp_left_and_no_private_hit_feedback() {
    let (id, mut battle, wire) = flight::flight_battle(0.0);
    battle.players.get_mut(&VICTIM).unwrap().tank.health = 7;
    battle
        .players
        .get_mut(&SHOOTER)
        .unwrap()
        .visible_vehicles
        .remove(&22);
    let mut delivery = ImpactDelivery::default();
    let now = battle.started_at;
    let mut official = referee(id, &wire, &mut battle, &mut delivery);
    assert_eq!(
        official.attempts_to(fire_as(SHOOTER, now)).unwrap(),
        "launched"
    );
    assert_ne!(
        official.attempts_to(fire_as(SHOOTER, now)).unwrap(),
        "launched"
    );
    official.attempts_to(advance_shells_to(now + Duration::from_secs(1)));
    assert!(delivery.shot_results.is_empty());
    let [results] = delivery.results.as_slice() else {
        panic!("expected one result");
    };
    let [shooter, victim] = results.players.as_slice() else {
        panic!("expected both seats");
    };
    assert_eq!((results.winner_team, results.finish_reason), (1, 1));
    assert_eq!(
        (shooter.shots, shooter.direct_hits, shooter.piercings),
        (1, 1, 1)
    );
    assert_eq!(
        (
            shooter.damage_dealt,
            shooter.kills,
            shooter.close_range_damage
        ),
        (7, 1, 7)
    );
    assert!(shooter.first_blood);
    assert_eq!(shooter.damaging_direct_hits, 1);
    assert!(victim.potential_damage_received > victim.damage_received);
    assert_eq!(shooter.spent_shells, [(10, 1)]);
    assert_eq!(shooter.details[&22].damage_dealt, 7);
    assert_eq!(shooter.details[&22].target_kills, 1);
    assert_eq!(
        (
            victim.damage_received,
            victim.killer_id,
            victim.death_reason
        ),
        (7, 12, 0)
    );
    assert_eq!(victim.details[&12].damage_received, 7);
}

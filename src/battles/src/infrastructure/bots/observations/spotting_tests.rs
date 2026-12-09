use super::*;
use crate::infrastructure::projectile_tests::{
    prepare_projectile_battle, prepare_spotting_vehicle,
};
use opentelemetry::trace::TracerProvider;
use opentelemetry_sdk::trace::{InMemorySpanExporter, SdkTracerProvider};
use tracing_subscriber::prelude::*;

async fn target_ribbons(session: &mut BotSession, target: u32) -> Vec<BotCombatEvent> {
    assert!(matches!(session.recv().await, Some(BotEvent::Snapshot(_))));
    let mut ribbons = Vec::new();
    while let Some(message) = session.recv().await {
        let BotEvent::Combat { event, .. } = message else {
            continue;
        };
        match event {
            BotCombatEvent::FirstSpot { vehicle }
            | BotCombatEvent::SpottingAssist { vehicle, .. }
                if vehicle == target =>
            {
                ribbons.push(event)
            }
            _ => {}
        }
    }
    ribbons
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn native_spotting_ribbons_follow_the_credited_seat_and_its_attachment() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("spotting_ribbons")));
    let _subscriber = tracing::subscriber::set_default(subscriber);
    let (worker, _) = mpsc::channel(1);
    let (commands, _) = mpsc::channel(1);
    let control = BotControl(worker.downgrade(), commands.downgrade());
    let bot = BotId(42);
    let seat = ParticipantId::bot(42);
    for (team, credited) in [(1, true), (1, false), (2, false)] {
        let (id, mut battle, wire) = prepare_projectile_battle(
            &[1, 2, 1, team],
            BattleParameters {
                spotting_retention_ticks: 0,
                ..Default::default()
            },
            Some(crate::contract::BotBehavior::Stationary),
        );
        let now = battle.started_at;
        let target = 22;
        for player in battle.players.values_mut() {
            let x = match player.vehicle.entity_id {
                12 => 0.0,
                22 => 145.0,
                32 if !credited => 150.0,
                42 if credited || team == 2 => 150.0,
                _ => 0.0,
            };
            prepare_spotting_vehicle(player, x, 50.0, 0.0);
        }
        let mut simulation = BattleSimulation {
            active: [(id, battle)].into(),
            engagements: HashMap::new(),
            wire: Some(wire.clone()),
        };
        let (outbox, _native) = mpsc::channel(512);
        let mut delivery = delivery::QueuedDelivery::new("127.0.0.1:0".parse().unwrap(), outbox);
        let connection = simulation.attach_bot(&mut delivery, id, bot, now).unwrap();
        let mut session = control.session(id, bot, connection);
        let battle = simulation.active.get_mut(&id).unwrap();
        battle.advance_spotting(&mut delivery, &wire, id, now, &[]);
        battle.publish_spotting_assist(&mut delivery, 12, target, 317, avatar::SHOT_ATTACK_REASON);
        delivery.close_bot(seat);
        let observed = runtime.block_on(target_ribbons(&mut session, target));
        if credited {
            assert_eq!(
                observed,
                [
                    BotCombatEvent::FirstSpot { vehicle: target },
                    BotCombatEvent::SpottingAssist {
                        vehicle: target,
                        damage: 317
                    }
                ]
            );
        } else {
            assert!(observed.is_empty());
        }

        let connection = simulation
            .attach_bot(&mut delivery, id, bot, now + TICK)
            .unwrap();
        let mut replacement = control.session(id, bot, connection);
        let battle = simulation.active.get_mut(&id).unwrap();
        let enemy = battle.players.get_mut(&ParticipantId(2)).unwrap();
        enemy.tank.position.x = 800.0;
        enemy.vehicle.position = enemy.tank.position;
        battle.advance_spotting(&mut delivery, &wire, id, now + TICK, &[]);
        let enemy = battle.players.get_mut(&ParticipantId(2)).unwrap();
        enemy.tank.position.x = 145.0;
        enemy.vehicle.position = enemy.tank.position;
        battle.parameters.spotting_retention_ticks = 10;
        battle.advance_spotting(&mut delivery, &wire, id, now + TICK * 2, &[]);
        battle.publish_spotting_assist(&mut delivery, 12, target, 23, avatar::SHOT_ATTACK_REASON);
        battle.players.get_mut(&seat).unwrap().tank.health = 0;
        battle.parameters.spotting_draw_metres = 1.0;
        battle.advance_spotting(&mut delivery, &wire, id, now + TICK * 3, &[]);
        let wreck = &battle.players[&seat];
        assert!(!wreck.visible_vehicles.contains(&target));
        if team == 1 {
            assert_eq!(wreck.minimap_positions.contains_key(&target), credited);
        }
        battle.publish_spotting_assist(&mut delivery, 12, target, 29, avatar::SHOT_ATTACK_REASON);
        if team == 1 {
            assert_eq!(
                battle.spectate(&mut delivery, &wire, seat, 12, "requested"),
                "spectating"
            );
            battle.publish_spotting_assist(
                &mut delivery,
                12,
                target,
                31,
                avatar::SHOT_ATTACK_REASON,
            );
            assert_eq!(
                battle.spectate(&mut delivery, &wire, seat, 0, "requested"),
                "spectating"
            );
        }
        battle.advance_spotting(&mut delivery, &wire, id, now + TICK * 14, &[]);
        if team == 1 {
            assert!(
                !battle.players[&seat]
                    .minimap_positions
                    .contains_key(&target)
            );
        }
        battle.publish_spotting_assist(&mut delivery, 12, target, 37, avatar::SHOT_ATTACK_REASON);
        delivery.close_bot(seat);
        let observed = runtime.block_on(target_ribbons(&mut replacement, target));
        if credited {
            assert_eq!(
                observed,
                [
                    BotCombatEvent::SpottingAssist {
                        vehicle: target,
                        damage: 23
                    },
                    BotCombatEvent::SpottingAssist {
                        vehicle: target,
                        damage: 29
                    },
                ]
            );
        } else {
            assert!(observed.is_empty());
        }
    }
    let spans = exporter.get_finished_spans().unwrap();
    let target_feedback = spans
        .iter()
        .filter(|s| {
            s.name == "battles.bot.delivery"
                && s.attributes.iter().any(|a| {
                    a.key.as_str() == "input.feedback.other_vehicle" && a.value.to_string() == "22"
                })
        })
        .collect::<Vec<_>>();
    assert_eq!(target_feedback.len(), 4);
    for delivery in target_feedback {
        let parent = spans
            .iter()
            .find(|s| s.span_context.span_id() == delivery.parent_span_id)
            .unwrap();
        assert_eq!(
            parent.name,
            if delivery
                .attributes
                .iter()
                .any(|a| a.key.as_str() == "input.feedback.assisted_damage_hp")
            {
                "battles.spotting_assist"
            } else {
                "battles.spotting"
            }
        );
        assert!(
            delivery
                .attributes
                .iter()
                .any(|a| a.key.as_str() == "output.outcome" && a.value.to_string() == "delivered")
        );
    }
}

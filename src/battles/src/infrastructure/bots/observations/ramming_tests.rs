use super::*;
use crate::infrastructure::{physics::VehicleImpact, projectile_tests::prepare_projectile_battle};
use opentelemetry::trace::TracerProvider;
use opentelemetry_sdk::trace::{InMemorySpanExporter, SdkTracerProvider};
use tracing_subscriber::prelude::*;

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn ramming_criticals_follow_the_native_seat_and_visibility_through_bot_delivery() {
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("ramming_criticals")));
    let _untraced = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let _subscriber = tracing::subscriber::set_default(subscriber);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let (worker, _) = mpsc::channel(1);
    let (commands, _) = mpsc::channel(1);
    let control = BotControl(worker.downgrade(), commands.downgrade());
    for (involved, visible_at_contact, known_to_bot) in [
        (true, true, true),
        (true, false, true),
        (true, true, false),
        (false, true, true),
    ] {
        let (id, mut battle, wire) = prepare_projectile_battle(
            &[1, 2, 2],
            Default::default(),
            Some(crate::contract::BotBehavior::Stationary),
        );
        let seat = ParticipantId::bot(32);
        let other = ParticipantId(1);
        let now = battle.started_at;
        let (outbox, _native) = mpsc::channel(128);
        let mut delivery = delivery::QueuedDelivery::new("127.0.0.1:0".parse().unwrap(), outbox);
        let (mut peer, connection) = BotPeer::new(id, BotId(32), now);
        let mut session = control.session(id, BotId(32), connection);
        let viewer = battle.players.get_mut(&seat).unwrap();
        viewer.entered = true;
        if !known_to_bot {
            viewer.visible_vehicles.remove(&12);
        }
        peer.state = Some(battle.bot_state(&battle.players[&seat], None));
        delivery.bots.insert(seat, peer);
        let viewer = battle.players.get_mut(&seat).unwrap();
        if visible_at_contact {
            viewer.visible_vehicles.insert(12);
        } else {
            viewer.visible_vehicles.remove(&12);
        }
        let participants = [other, if involved { seat } else { ParticipantId(2) }];
        for id in participants {
            let tank = &mut battle.players.get_mut(&id).unwrap().tank;
            tank.performance.as_mut().unwrap().device_health.insert(
                wot_shared_kernel::Device::TrackRight,
                wot_shared_kernel::DeviceHealth {
                    maximum: 4,
                    repaired: 2,
                    repair_seconds: 30.0,
                    fire_chance: 0.0,
                },
            );
        }
        let mut motions = battle.advance_world(0.1, 0.1);
        let motion = motions.iter_mut().find(|m| m.client == other).unwrap();
        motion.impacts = vec![VehicleImpact {
            participants,
            pressure_impulse_kns: Some(12.0),
            closing_speed_mps: 0.0,
            approach_mps: [0.0; 2],
            world_point: Vec3::ZERO,
            local_points: [Vec3::ZERO; 2],
            local_normals: [Vec3::Y, -Vec3::Y],
            turret_contacts: [false; 2],
            turret_yaw: [0.0; 2],
            substep: 0,
        }];
        battle.resolve_ramming(&mut delivery, &wire, id, now, std::slice::from_ref(motion));
        delivery.close_bot(seat);
        let mut delivered = Vec::new();
        while let Some(event) = runtime.block_on(session.recv()) {
            if let BotEvent::Combat {
                event:
                    BotCombatEvent::CriticalHit {
                        vehicle,
                        criticals,
                        received,
                        reason,
                    },
                ..
            } = event
            {
                assert_eq!((criticals, reason), (1, 2));
                delivered.push((vehicle, received));
            }
        }
        let expected = if !involved {
            vec![]
        } else if visible_at_contact && known_to_bot {
            vec![(12, false), (12, true)]
        } else {
            vec![(0, true)]
        };
        assert_eq!(delivered, expected);
    }
    let spans = exporter.get_finished_spans().unwrap();
    let criticals: Vec<_> = spans
        .iter()
        .filter(|s| {
            s.name == "battles.bot.delivery"
                && s.attributes.iter().any(|a| {
                    a.key.as_str() == "input.feedback.criticals" && a.value.to_string() == "1"
                })
        })
        .collect();
    assert_eq!(criticals.len(), 4);
    assert!(criticals.iter().all(|s| {
        s.attributes
            .iter()
            .any(|a| a.key.as_str() == "output.outcome" && a.value.to_string() == "delivered")
    }));
    assert!(criticals.iter().all(
        |delivery| spans.iter().any(|ram| ram.name == "battles.ramming"
            && delivery.parent_span_id == ram.span_context.span_id())
    ));
    assert_eq!(
        criticals
            .iter()
            .filter(|s| s
                .attributes
                .iter()
                .any(|a| a.key.as_str() == "input.feedback.other_vehicle"
                    && a.value.to_string() == "0"))
            .count(),
        2
    );
}

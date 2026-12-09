use super::*;
use crate::{
    application::bots::BotDestroyedFragment,
    infrastructure::{
        delivery::QueuedDelivery, projectile_tests::prepare_projectile_battle,
        scenery::BreakageCause,
    },
};
use opentelemetry::trace::TracerProvider;
use opentelemetry_sdk::trace::{InMemorySpanExporter, SdkTracerProvider};
use tracing_subscriber::prelude::*;
use wot_resources::maps::collision::{Fragment, Object};
use wot_shared_kernel::VehicleSpotting;

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn publishes_only_native_destruction_visible_to_the_seat_and_rediscovers_it_on_approach() {
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("scenery-test")));
    // Other arena tests enter the same delivery callsite without a subscriber.
    let _untraced = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let _subscriber = tracing::subscriber::set_default(subscriber);
    let (id, mut battle, wire) = prepare_projectile_battle(
        &[1, 2],
        Default::default(),
        Some(crate::contract::BotBehavior::Stationary),
    );
    let seat = ParticipantId::bot(22);
    let native = 0x7f7f_0003;
    let face = |x: f32, z: f32| {
        [
            Vec3::new(x - 1.0, 0.1, z),
            Vec3::new(x + 1.0, 0.1, z),
            Vec3::new(x, 3.0, z),
        ]
    };
    let wall = [[-20.0, 0.0, 6.0], [20.0, 0.0, 6.0], [0.0, 25.0, 6.0]].map(Vec3::from_array);
    battle.obstacles = obstacles::Scenery::test_numbered_mesh(
        Some(native),
        vec![
            (face(0.0, 4.0), Some((73, 100))),
            (face(0.0, 10.0), Some((74, 100))),
            (face(0.0, 400.0), Some((75, 100))),
            (wall, None),
        ],
    );
    battle.areas.assign(&battle.obstacles, || 888);
    battle.parameters.spotting_draw_metres = 40.;
    let viewer = battle.players.get_mut(&seat).unwrap();
    viewer.tank.position = Vec3::ZERO;
    viewer.tank.performance.as_mut().unwrap().spotting = Some(VehicleSpotting {
        modifiers: Default::default(),
        view_range: 400.,
        radio_range: 400.,
        still_concealment: 0.,
        moving_concealment: 0.,
        firing_multiplier: 1.,
        hull_bounds: [-Vec3::ONE, Vec3::ONE],
        hull_offset: Vec3::ZERO,
        turret_offset: Vec3::Y,
        turret_top: 1.,
        gun_mount: Vec3::ZERO,
    });
    let started = battle.started_at;
    let mut simulation = BattleSimulation {
        active: BTreeMap::from([(id, battle)]),
        engagements: Default::default(),
        wire: Some(wire.clone()),
    };
    let (out, mut rx) = tokio::sync::mpsc::channel(128);
    let mut delivery = QueuedDelivery::new("127.0.0.1:0".parse().unwrap(), out);
    let mut stream = simulation
        .attach_bot(&mut delivery, id, BotId(22), started)
        .unwrap();
    let BotEvent::Snapshot(initial) = stream.reliable.try_recv().unwrap().event else {
        panic!("missing initial snapshot")
    };
    assert!(initial.destroyed_fragments.is_empty());
    {
        let battle = simulation.active.get_mut(&id).unwrap();
        let fragment = Fragment {
            object: Object::Native(native),
            part: 73,
            health: 100,
            cascade: 0,
        };
        let damage =
            |battle: &mut Battle, part: Fragment, amount, delivery: &mut QueuedDelivery| {
                let breaks =
                    battle
                        .obstacles
                        .damage(part, amount, BreakageCause::Shot { yaw: 0.0 });
                battle.publish_breakages(delivery, &wire, &breaks);
            };
        damage(battle, fragment, 99, &mut delivery);
        damage(
            battle,
            Fragment {
                object: Object::Placement(native),
                ..fragment
            },
            100,
            &mut delivery,
        );
        damage(
            battle,
            Fragment {
                part: 0,
                ..fragment
            },
            100,
            &mut delivery,
        );
        damage(
            battle,
            Fragment {
                part: 74,
                ..fragment
            },
            100,
            &mut delivery,
        );
        damage(
            battle,
            Fragment {
                part: 75,
                ..fragment
            },
            100,
            &mut delivery,
        );
        assert!(stream.reliable.try_recv().is_err());
        tracing::info_span!("test.shell").in_scope(|| damage(battle, fragment, 1, &mut delivery));
        let BotEvent::SceneryChanged { fragments, .. } = stream.reliable.try_recv().unwrap().event
        else {
            panic!("missing visible break")
        };
        assert_eq!(fragments, [BotDestroyedFragment { native, part: 73 }]);
    }
    while rx.try_recv().is_ok() {}
    let spans = exporter.get_finished_spans().unwrap();
    let shot = spans.iter().find(|span| span.name == "test.shell").unwrap();
    let native_event = spans
        .iter()
        .find(|span| {
            span.name == "battles.scenery" && span.parent_span_id == shot.span_context.span_id()
        })
        .unwrap();
    let event = spans
        .iter()
        .find(|span| {
            span.name == "battles.bot.scenery"
                && span.parent_span_id == native_event.span_context.span_id()
        })
        .unwrap();
    assert!(spans.iter().any(|span| span.name == "battles.bot.delivery"
        && span.parent_span_id == event.span_context.span_id()));
    delivery.close_bot(seat);
    let mut late = simulation
        .attach_bot(&mut delivery, id, BotId(22), started)
        .unwrap();
    let BotEvent::Snapshot(snapshot) = late.reliable.try_recv().unwrap().event else {
        panic!("missing attachment snapshot")
    };
    assert_eq!(
        snapshot.destroyed_fragments,
        [BotDestroyedFragment { native, part: 73 }]
    );
    let battle = simulation.active.get_mut(&id).unwrap();
    battle.players.get_mut(&seat).unwrap().tank.position.z = 8.0;
    battle.publish_bot_observations(&mut delivery, Some(&wire), started + TICK, &[]);
    let BotEvent::SceneryChanged { fragments, .. } = late.reliable.try_recv().unwrap().event else {
        panic!("missing newly visible break")
    };
    assert_eq!(fragments, [BotDestroyedFragment { native, part: 74 }]);
    battle.parameters.spotting_draw_metres = 565.0;
    battle.players.get_mut(&seat).unwrap().tank.position.z = 930.0;
    battle.publish_bot_observations(&mut delivery, Some(&wire), started + 2 * TICK, &[]);
    let BotEvent::SceneryChanged { fragments, .. } = late.reliable.try_recv().unwrap().event else {
        panic!("missing break inside draw range")
    };
    assert_eq!(fragments, [BotDestroyedFragment { native, part: 75 }]);
}

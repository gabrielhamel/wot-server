use super::*;
use crate::{contract::BotBehavior, domain::parameters::SpottingSystem};
use glam::Vec3Swizzles;
use std::f32::consts::FRAC_PI_2;

fn scene(
    teams: &[u8],
    behavior: BotBehavior,
    placements: &[(ParticipantId, Vec3, f32)],
    obstacles: obstacles::Scenery,
    spotting_system: SpottingSystem,
) -> (u32, BattleSimulation) {
    let parameters = BattleParameters {
        combat_rng: false,
        spotting_proximity_metres: 0.0,
        spotting_system,
        ..BattleParameters::default()
    };
    let (id, mut battle, wire) = prepare_projectile_battle(teams, parameters, Some(behavior));
    battle.obstacles = obstacles;
    battle.map.bounds = [Vec2::splat(-60.0), Vec2::splat(60.0)];
    battle.map.spawns = [Vec2::new(0.0, 30.0), Vec2::new(0.0, -10.0)];
    battle.physics = physics::ArenaPhysics::new(
        &battle.ground,
        &battle.obstacles,
        battle.map.bounds,
        parameters,
    )
    .unwrap();
    battle.round.deadline = battle.started_at + Duration::from_secs(60);
    for &(id, position, yaw) in placements {
        let player = battle.players.get_mut(&id).unwrap();
        player.tank.position = position;
        player.tank.yaw = yaw;
        player.vehicle.position = position;
        player.vehicle.direction = Vec3::Z * yaw;
        player.visible_vehicles.clear();
        player
            .tank
            .performance
            .as_mut()
            .unwrap()
            .gun
            .shell_ballistics
            .insert(
                10,
                ShellBallistics {
                    kind: ShellKind::ArmorPiercing,
                    caliber_mm: 90.0,
                    penetration_mm: [100.0; 2],
                    far_damage: 100.0,
                    device_damage: [0.0; 2],
                    speed: 100.0,
                    penetration_randomization: 0.0,
                    damage_randomization: 0.0,
                    uniform_penetration: true,
                    uniform_damage: true,
                    damage_limited_range: f32::INFINITY,
                    explosive: None,
                    gravity: 0.0,
                    normalization: 0.0,
                    ricochet_cos: 0.0,
                    trace_ricochet: false,
                    obstacle_damage: None,
                    obstacle_penetration_loss: 0.0,
                },
            );
    }
    (
        id,
        BattleSimulation {
            active: [(id, battle)].into(),
            engagements: HashMap::new(),
            wire: Some(wire),
        },
    )
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn autonomous_bot_searches_around_a_wall_and_stationary_bot_stays_parked() {
    let bot = ParticipantId::bot(22);
    let spawn = Vec3::new(0.0, 0.0, -8.0);
    let placements = [(SHOOTER, Vec3::Z * 30.0, 0.0), (bot, spawn, 0.0)];
    for behavior in [BotBehavior::Stationary, BotBehavior::QuickyBaby] {
        let wall = obstacles::Scenery::test_mesh(obstacles::test_wall_faces(
            [-4.0, 4.0],
            [0.0, 1.0],
            4.0,
            None,
        ));
        let spotting = match behavior {
            BotBehavior::Stationary => SpottingSystem::EveryoneVisible,
            BotBehavior::QuickyBaby => SpottingSystem::Arcade,
        };
        let (id, mut simulation) = scene(&[1, 2], behavior, &placements, wall, spotting);
        let start = simulation.active[&id].started_at;
        let mut delivery = ImpactDelivery::default();
        let mut went_around = false;
        for tick in 1..=180 {
            simulation.tick_with_delivery(&mut delivery, start + TICK * tick);
            let position = simulation.active[&id].players[&bot].tank.position;
            if position.z > 2.0 && position.x.abs() > 4.0 {
                went_around = true;
            }
        }
        let battle = &simulation.active[&id];
        let tank = &battle.players[&bot].tank;
        assert_eq!(
            battle.shot_sequence, 0,
            "A searching or stationary bot must not fire"
        );
        match behavior {
            BotBehavior::Stationary => assert!(tank.position.xz().distance(spawn.xz()) < 0.1),
            BotBehavior::QuickyBaby => {
                assert!(
                    went_around,
                    "Bot stopped at {:?} instead of passing the wall",
                    tank.position
                );
                assert!(tank.position.z > 10.0, "{:?}", tank.position);
            }
        }
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn autonomous_bot_stops_fires_and_finishes_each_target_with_a_causal_trace() {
    let bot = ParticipantId::bot(32);
    let (id, mut simulation) = scene(
        &[1, 1, 2],
        BotBehavior::QuickyBaby,
        &[
            (SHOOTER, Vec3::X * 14.0, 0.0),
            (VICTIM, Vec3::new(20.0, 0.0, 6.0), 0.0),
            (bot, Vec3::ZERO, FRAC_PI_2),
        ],
        obstacles::Scenery::default(),
        SpottingSystem::EveryoneVisible,
    );
    // Require two shots at the initial target so the focus persists through reload.
    simulation
        .active
        .get_mut(&id)
        .unwrap()
        .players
        .get_mut(&SHOOTER)
        .unwrap()
        .tank
        .health = 150;
    let start = simulation.active[&id].started_at;
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("autonomous-bot")));
    let mut delivery = ImpactDelivery::default();
    tracing::subscriber::with_default(subscriber, || {
        for tick in 1..=100 {
            simulation.tick_with_delivery(&mut delivery, start + TICK * tick);
            if simulation.active[&id].result.is_some() {
                break;
            }
        }
    });
    let battle = &simulation.active[&id];
    assert_eq!(battle.players[&SHOOTER].tank.health, 0);
    assert_eq!(battle.players[&VICTIM].tank.health, 0);
    assert_eq!(battle.result.map(|(winner, _)| winner), Some(2));
    assert!(battle.players[&bot].tank.position.xz().length() < 0.1);
    drop(simulation);

    let spans = exporter.get_finished_spans().unwrap();
    let parent = |child: &opentelemetry_sdk::trace::SpanData| {
        spans
            .iter()
            .find(|span| span.span_context.span_id() == child.parent_span_id)
            .unwrap()
    };
    let attr = |span: &opentelemetry_sdk::trace::SpanData, key: &str| {
        span.attributes
            .iter()
            .rfind(|field| field.key.as_str() == key)
            .unwrap()
            .value
            .to_string()
    };
    let mut shots: Vec<_> = spans
        .iter()
        .filter(|span| span.name == "battles.shot")
        .collect();
    shots.sort_by_key(|span| attr(span, "output.shot.id"));
    let targets: Vec<_> = shots
        .into_iter()
        .map(|shot| {
            let control = parent(shot);
            assert_eq!(control.name, "battles.control");
            let decision = parent(control);
            assert_eq!(decision.name, "battles.bot.decide");
            assert_eq!(attr(decision, "input.bot.behavior"), "quickybaby");
            assert!(spans.iter().any(|span| span.name == "test.health_delivery"
                && span.parent_span_id == shot.span_context.span_id()));
            attr(decision, "output.target.entity_id")
        })
        .collect();
    assert_eq!(targets, ["12", "12", "22"]);
}

use super::*;
use crate::domain::{ShellFamily, ShellRange};
use wot_resources::maps::{
    ArenaMode,
    collision::{Bounds, Instance, Mesh, ObstacleGeometry, Triangle},
};

const GATE: u32 = 77;
const TARGET_BEHIND_WALL: u32 = 11;
const TARGET_BEHIND_GATE: u32 = 13;
const SHELL: i32 = 10;
const RANGE: i32 = 1;

fn cover_map() -> MapGeometry {
    let mut meshes = Vec::new();
    let mut instances = Vec::new();
    // Both lanes cross the same gate. Only the first lane has a solid wall behind it.
    for (native, width, z) in [(Some(GATE), 70.0, 14.0), (None, 25.0, 24.0)] {
        let bounds = Bounds {
            min: Vec3::new(0.0, 0.0, z),
            max: Vec3::new(width, 4.0, z),
        };
        let a = bounds.min;
        let b = Vec3::new(0.0, 4.0, z);
        let c = bounds.max;
        let d = Vec3::new(width, 0.0, z);
        instances.push(Instance {
            id: instances.len() as u32,
            native,
            health_scale: 1.0,
            shells_pass: false,
            world_to_model: glam::Affine3A::IDENTITY,
            bounds,
            mesh: meshes.len(),
        });
        meshes.push(Mesh {
            has_fragments: native.is_some(),
            bounds,
            triangles: [[a, b, c], [c, d, a]]
                .map(|vertices| Triangle {
                    vertices,
                    material: 19,
                    impact_material: 19,
                    pass_flags: 0,
                    fragment: native.map(|_| (1, 15, 0)),
                })
                .into(),
        });
    }
    MapGeometry::flat_with_obstacles(ObstacleGeometry::with_meshes(meshes, instances))
}

fn range_driver(arena: &mut Arena<'_>) -> (RangeSeat, api::BattleStarted) {
    let equipment = api::Loadout {
        vehicle_type_id: Some(1),
        fittings: Some(api::InstalledFittings {
            chassis: Some(2),
            turret: Some(3),
            gun: Some(4),
        }),
    };
    let loadout = Loadout {
        gun_pivot: Some(Vec3::Y),
        shot_position: Some(Vec3::ZERO),
        track_half_width: 1.0,
        shell_ranges: vec![ShellRange {
            shell: SHELL,
            family: ShellFamily::Ap,
            metres: 100.0,
            speed_mps: 200.0,
            obstacle_damage_hp: 20,
            penetration_mm: [100.0; 2],
            ..Default::default()
        }],
        ..Default::default()
    };
    arena.loadouts.insert(
        EquippedVehicle::from_loadout(&equipment).unwrap(),
        Some(loadout),
    );
    arena.layouts.insert(
        RANGE,
        ArenaLayout {
            geometry: "range".into(),
            name: "Firing range".into(),
            localized_name: None,
            mode: ArenaMode::Standard,
            standard_battle: None,
            camouflage_kind: None,
            bounds: [Vec2::ZERO, Vec2::splat(100.0)],
            spawns: [Vec2::new(10.0, 4.0), Vec2::new(10.0, 34.0)],
            base_ids: Vec::new(),
        },
    );
    arena.maps.insert(RANGE, Some(Box::new(cover_map())));
    let state = api::State {
        phase: api::RoundPhase::Active,
        roster: [(10, 1), (TARGET_BEHIND_WALL, 2), (TARGET_BEHIND_GATE, 2)]
            .map(|(vehicle, team)| api::RosterEntry {
                vehicle,
                team,
                ready: true,
                ..Default::default()
            })
            .into(),
        own: Some(api::OwnVehicle {
            health: 600,
            selected_shell: SHELL,
            shells: vec![api::Shells {
                shell: SHELL,
                remaining: 3,
                loaded: 1,
            }],
            ..Default::default()
        }),
        visible: vec![api::VehicleContact {
            vehicle: TARGET_BEHIND_WALL,
            health: 40,
            ..Default::default()
        }],
        ..Default::default()
    };
    let driver = RangeSeat::with_state(10, state, lane(TARGET_BEHIND_WALL, 10.0));
    let started = api::BattleStarted {
        map_id: RANGE,
        state: Some(driver.state.clone()),
        poses: Some(driver.poses.clone()),
        loadout: Some(equipment),
        ..Default::default()
    };
    (driver, started)
}

fn lane(target: u32, x: f32) -> api::Poses {
    let start = Vec3 { x, y: 1.0, z: 4.0 };
    let enemy = Vec3 { z: 34.0, ..start };
    api::Poses {
        own: Some(api::Pose {
            vehicle: 10,
            position: Some(start),
            ..Default::default()
        }),
        visible: vec![api::Pose {
            vehicle: target,
            position: Some(enemy),
            ..Default::default()
        }],
        ..Default::default()
    }
}

async fn wait_for_shot(driver: &mut RangeSeat, arena: &mut Arena<'_>) {
    for _ in 0..10 {
        driver.pose(arena).await;
        while let Ok((_, action)) = driver.actions.try_recv() {
            match action {
                Action::AimWorld(_) | Action::Drive(_) => {}
                Action::Fire => {
                    driver.emit(arena, Message::Fired).await;
                    return;
                }
                _ => panic!("unexpected instruction {action:?}"),
            }
        }
    }
    panic!("expected the driver to fire");
}

#[tokio::test]
async fn clears_a_gate_and_resumes_fire_only_on_a_lane_without_solid_cover() {
    let (_provider, exporter, _guard) = trace_capture();
    let metrics = Metrics::new(&opentelemetry::global::meter("test"));
    let directory = tempfile::tempdir().unwrap();
    ResourceBundle::write_manifest(directory.path(), Default::default(), "fixture".into()).unwrap();
    let definitions = directory.path().join("res/scripts/arena_defs");
    std::fs::create_dir_all(&definitions).unwrap();
    for file in ["_list_.xml", "_default_.xml"] {
        wot_resources::pxml::to_writer(
            std::fs::File::create(definitions.join(file)).unwrap(),
            &wot_resources::pxml::Element::new(),
        )
        .unwrap();
    }
    let resources = ResourceBundle::open(directory.path()).unwrap();
    let mut arena = Arena::load(resources, settings(), &metrics).await.unwrap();
    let (mut driver, started) = range_driver(&mut arena);
    let mut range = Actor::named("Range operator").who_can(arena);

    range
        .attempts_to_async(async |arena| {
            driver.emit(arena, Message::BattleStarted(started)).await;
            for _ in 0..3 {
                driver.pose(arena).await;
                while let Ok((_, action)) = driver.actions.try_recv() {
                    assert!(!matches!(action, Action::Fire));
                }
            }
        })
        .await;

    range
        .attempts_to_async(async |arena| {
            driver.state.visible[0].health = 0;
            driver.state.visible.push(api::VehicleContact {
                vehicle: TARGET_BEHIND_GATE,
                health: 40,
                ..Default::default()
            });
            driver.update(arena).await;
            driver.poses = lane(TARGET_BEHIND_GATE, 50.0);
            wait_for_shot(&mut driver, arena).await;
        })
        .await;

    range
        .attempts_to_async(async |arena| {
            driver
                .emit(
                    arena,
                    Message::SceneryChanged(api::SceneryChanged {
                        tick: driver.poses.tick,
                        fragments: vec![api::DestroyedFragment {
                            native: GATE,
                            part: 1,
                        }],
                    }),
                )
                .await;
            wait_for_shot(&mut driver, arena).await;
        })
        .await;

    let spans = exporter.get_finished_spans().unwrap();
    assert!(spans.iter().any(|span| span.name == "bot.observe_scenery"
        && attribute(span, "input.scenery.fragments.count").as_deref() == Some("1")
        && attribute(span, "output.scenery.fragments.count").as_deref() == Some("1")));
    assert!(spans.iter().any(|span| span.name == "bot.decide"
        && attribute(span, "output.target.entity_id") == Some(TARGET_BEHIND_WALL.to_string())
        && attribute(span, "output.bot.shot_intent").is_none()));
    for (intent, covers) in [("clear_cover", "1"), ("area", "0")] {
        assert!(
            spans.iter().any(|span| span.name == "bot.decide"
                && attribute(span, "output.target.entity_id")
                    == Some(TARGET_BEHIND_GATE.to_string())
                && attribute(span, "output.shell.compact_descr") == Some(SHELL.to_string())
                && attribute(span, "output.bot.shot_intent").as_deref() == Some(intent)
                && attribute(span, "output.bot.cover_fragments").as_deref() == Some(covers)),
            "missing {intent}"
        );
    }
}

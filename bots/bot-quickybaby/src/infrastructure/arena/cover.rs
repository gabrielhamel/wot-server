use super::*;
use std::{fs, path::Path};

const GATE: u32 = 77;
const TARGET_BEHIND_WALL: u32 = 11;
const TARGET_BEHIND_GATE: u32 = 13;
const BATTLE_GEOMETRY: &str = "spaces/07_lakeville";

fn cover_bundle() -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    let bundle = directory.path();
    wot_resources::ResourceBundle::write_manifest(bundle, Default::default()).unwrap();
    let map = bundle.join("res").join(BATTLE_GEOMETRY);
    let models = bundle.join("res/collision-models");
    fs::create_dir_all(map.join("terrain")).unwrap();
    fs::create_dir_all(&models).unwrap();
    let source = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
    fs::copy(
        Path::new(&source)
            .join("res")
            .join(BATTLE_GEOMETRY)
            .join("terrain/00000000.hmp"),
        map.join("terrain/00000000.hmp"),
    )
    .unwrap();
    wot_resources::pxml::to_writer(
        fs::File::create(map.join("space.settings")).unwrap(),
        &wot_resources::pxml::Element::new(),
    )
    .unwrap();

    // Both lanes cross the same gate. Only the first lane has a solid wall behind it.
    let mut placements = b"WCP2".to_vec();
    let mode_mask = 1_u32 << (LAKEVILLE >> 16);
    for (model, native, part, health, width, z) in [
        (1_u32, GATE, 1, 15, 70.0, 14.0),
        (2, u32::MAX, 0, 0, 25.0, 24.0),
    ] {
        for field in [model, mode_mask, native] {
            placements.extend(field.to_le_bytes());
        }
        for value in
            glam::Affine3A::from_translation(glam::Vec3::new(0.0, 1000.0, z)).to_cols_array()
        {
            placements.extend(value.to_le_bytes());
        }
        let mut mesh = b"WCM5".to_vec();
        let a = [0.0, -2.0, 0.0];
        let b = [0.0, 2.0, 0.0];
        let c = [width, 2.0, 0.0];
        let d = [width, -2.0, 0.0];
        for triangle in [[a, b, c], [c, d, a]] {
            for field in [19_u32, 0, part, health, 0] {
                mesh.extend(field.to_le_bytes());
            }
            for value in triangle.into_iter().flatten() {
                mesh.extend(f32::to_le_bytes(value));
            }
        }
        fs::write(models.join(format!("{model:08x}.mesh")), mesh).unwrap();
    }
    fs::write(map.join("collision.bin"), placements).unwrap();
    directory
}

fn lane(target: u32, x: f32) -> api::Poses {
    let start = Vec3 {
        x,
        y: 1000.0,
        z: 4.0,
    };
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
                Action::AimWorld(point) => follow_aim(driver.poses.own.as_mut().unwrap(), point),
                Action::Fire => {
                    driver.emit(arena, Message::Fired).await;
                    return;
                }
                Action::Drive(_) => {}
                _ => panic!("unexpected instruction {action:?}"),
            }
        }
    }
    panic!("expected the driver to fire");
}

#[tokio::test]
#[ignore = "Requires WOT_RESOURCE_DIR with a Lakeville elevation tile"]
async fn clears_a_gate_and_resumes_fire_only_on_a_lane_without_solid_cover() {
    let (_provider, exporter, _guard) = trace_capture();
    let metrics = Metrics::new(&opentelemetry::global::meter("test"));
    let mut arena = Arena::load(full_bundle(), settings(), &metrics)
        .await
        .unwrap();
    let custom = cover_bundle();
    let source = ResourceBundle::open(custom.path()).unwrap();
    let geometry = MapGeometry::load(&source, BATTLE_GEOMETRY, LAKEVILLE).unwrap();
    arena.maps.insert(LAKEVILLE, Some(Box::new(geometry)));
    let mut range = Actor::named("Range operator").who_can(arena);
    let mut driver = RangeSeat::new(10);
    driver.poses = lane(TARGET_BEHIND_WALL, 10.0);
    driver
        .state
        .roster
        .retain(|row| !matches!(row.vehicle, 12 | 14));
    driver
        .state
        .visible
        .retain(|row| row.vehicle == TARGET_BEHIND_WALL);
    let ap = &mut driver.state.own.as_mut().unwrap().shells[0];
    ap.loaded = 1;
    let shell_id = ap.shell;
    driver.state.visible[0].appearance = None;
    let started = api::BattleStarted {
        state: Some(driver.state.clone()),
        poses: Some(driver.poses.clone()),
        ..assignment(10)
    };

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
                && attribute(span, "output.shell.compact_descr") == Some(shell_id.to_string())
                && attribute(span, "output.bot.shot_intent").as_deref() == Some(intent)
                && attribute(span, "output.bot.cover_fragments").as_deref() == Some(covers)),
            "missing {intent}"
        );
    }
}

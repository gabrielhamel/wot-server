use super::*;
use crate::{
    Options,
    domain::{MinimapContact, OwnVehicle, Pose, RosterEntry, ShellRange},
};
use clap::Parser;
use glam::Vec2;

struct FlatMap;

impl Geometry for FlatMap {
    fn height_at(&self, _: Vec2) -> Option<f32> {
        Some(-1.0)
    }
    fn vehicle_path(&self, _: Vec2, _: Vec2, _: f32, _: f32) -> wot_resources::maps::VehiclePath {
        wot_resources::maps::VehiclePath::Clear
    }
    fn shot_path(&self, _: Vec3, _: Vec3) -> crate::domain::ShotPath {
        crate::domain::ShotPath::Clear
    }
}

fn assignment() -> Assignment {
    Assignment {
        map: (1, "test".into()),
        layout: Layout {
            bounds: [Vec2::splat(-100.0), Vec2::splat(100.0)],
            spawns: [Vec2::ZERO; 2],
        },
        state: State {
            active: true,
            own: Some(OwnVehicle {
                overturn_active: false,
                health: 1,
                selected_shell: 1,
                available_shells: vec![1],
                loaded_shells: vec![],
                reload_ends_at_ms: None,
            }),
            minimap: vec![MinimapContact {
                vehicle: 11,
                health: 1,
                position: Vec2::Y * 20.0,
            }],
            roster: [(10, 1), (11, 2)]
                .into_iter()
                .map(|(vehicle, team)| RosterEntry {
                    vehicle,
                    team,
                    observer: false,
                    ready: true,
                })
                .collect(),
            ..Default::default()
        },
        loadout: Loadout {
            artillery: true,
            gun_pivot: Some(Vec3::ZERO),
            shot_position: Some(Vec3::ZERO),
            shell_ranges: vec![ShellRange {
                shell: 1,
                metres: 100.0,
                speed_mps: 50.0,
                ..Default::default()
            }],
            ..Default::default()
        },
    }
}

#[test]
fn rejected_held_commands_retry_only_the_latest_matching_input_and_recovery_reissues_aim() {
    let settings = Options::parse_from(["bot-quickybaby"]).settings.into();
    let metrics = Metrics::new(&opentelemetry::global::meter("test"));
    let frame = |bot: &mut Bot, tipped| {
        let poses = Poses {
            own: Some(Pose {
                vehicle: 10,
                position: Some(Vec3::ZERO),
                roll: if tipped { std::f32::consts::PI } else { 0.0 },
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut sent = Vec::new();
        bot.update((1, 10), &FlatMap, poses, &settings, &metrics, |command| {
            sent.push((command.request, command.action.name()));
            true
        });
        sent
    };
    let mut bot = Bot::new(assignment());
    assert_eq!(frame(&mut bot, false), [(1, "drive"), (2, "aim_strategic")]);
    bot.assignment.state.minimap[0].position.y += 1.0;
    assert_eq!(frame(&mut bot, false), [(3, "aim_strategic")]);
    bot.command_result(2, "vehicle_overturned");
    assert!(frame(&mut bot, false).is_empty());
    bot.command_result(1, "busy");
    assert_eq!(frame(&mut bot, false), [(4, "drive")]);
    bot.command_result(3, "vehicle_overturned");
    assert_eq!(frame(&mut bot, false), [(5, "aim_strategic")]);
    bot.command_result(4, "accepted");
    bot.command_result(5, "accepted");
    assert!(frame(&mut bot, false).is_empty());
    assert!(frame(&mut bot, true).is_empty());
    assert_eq!(frame(&mut bot, false), [(6, "aim_strategic")]);
}

#[test]
fn own_motion_needs_two_observations_and_uses_elapsed_ticks_and_wrapped_hull_angles() {
    let mut bot = Bot::new(assignment());
    let mut frame = |tick, x, yaw| {
        let mut poses = Poses {
            tick,
            own: Some(Pose {
                vehicle: 10,
                position: Some(Vec3::X * x),
                yaw,
                ..Default::default()
            }),
            ..Default::default()
        };
        bot.observe_hull(10, &mut poses);
        poses.motion
    };
    let pi = std::f32::consts::PI;
    assert!(frame(3, 0.0, pi - 0.05).is_none());
    let moving = frame(5, 2.0, -pi + 0.05).unwrap();
    assert!((moving.speed_mps - 10.0).abs() < 0.001);
    assert!((moving.turn_radians_per_second - 0.5).abs() < 0.001);
    assert!(frame(4, 100.0, 0.0).is_none());
    assert!(frame(5, 100.0, 0.0).is_none());
    let stopped = frame(6, 2.0, -pi + 0.05).unwrap();
    assert!(stopped.speed_mps < 0.001 && stopped.turn_radians_per_second < 0.001);
}

#[test]
fn observed_hull_orientation_and_native_overturn_recovery_gate_aiming() {
    let pose = Pose::default();
    let mut own = assignment().state.own.unwrap();
    assert!(!pose.overturned(&own));
    own.overturn_active = true;
    assert!(pose.overturned(&own));
    own.overturn_active = false;
    assert!(
        Pose {
            roll: std::f32::consts::FRAC_PI_2,
            ..Default::default()
        }
        .overturned(&own)
    );
}

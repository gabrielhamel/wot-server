use super::*;
use crate::{
    Options,
    domain::{MinimapContact, OwnVehicle, Pose, RosterEntry, ShellRange},
};
use clap::Parser;
use glam::Vec2;
use wot_screenplay::Actor;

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
        map_id: 1,
        layout: Layout {
            bounds: [Vec2::splat(-100.0), Vec2::splat(100.0)],
            spawns: [Vec2::ZERO; 2],
        },
        state: State {
            active: true,
            own: Some(OwnVehicle {
                gun_locked: false,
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
                    destroyed: false,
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

fn command_result(request: u64, outcome: &str) -> impl FnOnce(&mut Bot) + '_ {
    move |bot| bot.command_result(request, outcome)
}

#[test]
fn rejected_held_commands_retry_only_the_latest_matching_input_and_recovery_reissues_aim() {
    let settings = Options::parse_from(["bot-quickybaby"]).settings.into();
    let metrics = Metrics::new(&opentelemetry::global::meter("test"));
    let frame = |bot: &mut Bot, tipped| {
        let poses = Poses {
            aim_fixed: tipped,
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
    let upright_frame = |bot: &mut Bot| frame(bot, false);
    let overturned_frame = |bot: &mut Bot| frame(bot, true);

    let mut commander = Actor::named("Commander").who_can(Bot::new(assignment()));
    assert_eq!(
        commander.attempts_to(upright_frame),
        [(1, "drive"), (2, "aim_strategic")]
    );
    commander.attempts_to(|bot| bot.assignment.state.minimap[0].position.y += 1.0);
    assert_eq!(commander.attempts_to(upright_frame), [(3, "aim_strategic")]);

    commander.attempts_to(command_result(2, "vehicle_overturned"));
    assert!(commander.attempts_to(upright_frame).is_empty());
    commander.attempts_to(command_result(1, "busy"));
    assert_eq!(commander.attempts_to(upright_frame), [(4, "drive")]);
    commander.attempts_to(command_result(3, "vehicle_overturned"));
    assert_eq!(commander.attempts_to(upright_frame), [(5, "aim_strategic")]);

    commander.attempts_to(command_result(4, "accepted"));
    commander.attempts_to(command_result(5, "accepted"));
    assert!(commander.attempts_to(upright_frame).is_empty());
    assert!(commander.attempts_to(overturned_frame).is_empty());
    assert_eq!(commander.attempts_to(upright_frame), [(6, "aim_strategic")]);
}

#[test]
fn own_motion_needs_two_observations_and_uses_elapsed_ticks_and_wrapped_hull_angles() {
    let mut commander = Actor::named("Commander").who_can(Bot::new(assignment()));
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
        commander.attempts_to(|bot| bot.observe_hull(10, &mut poses));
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

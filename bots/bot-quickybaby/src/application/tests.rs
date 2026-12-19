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

#[test]
fn shell_change_and_firing_wait_for_their_own_native_feedback() {
    let mut driver = Actor::named("Driver").who_can(Bot::new(assignment()));
    let waiting = |driver: &Bot| driver.pending_gun.is_some();
    let selecting = |driver: &mut Bot| {
        driver.pending_gun = Some(PendingGunCommand {
            sent: Instant::now(),
            waiting_for: GunFeedback::Shell(2),
        });
    };
    let shooting = |driver: &mut Bot| {
        driver.pending_gun = Some(PendingGunCommand {
            sent: Instant::now(),
            waiting_for: GunFeedback::Shot {
                track_target: Some(11),
            },
        });
    };
    let observed = |shell| {
        move |driver: &mut Bot| {
            let mut state = assignment().state;
            state.own.as_mut().unwrap().selected_shell = shell;
            driver.observe_state(state);
        }
    };
    driver.attempts_to(selecting);
    driver.attempts_to(observed(1));
    driver.attempts_to(Bot::observe_shot);
    assert!(driver.asks(waiting));
    driver.attempts_to(observed(2));
    assert!(!driver.asks(waiting));
    driver.attempts_to(shooting);
    driver.attempts_to(observed(2));
    assert!(driver.asks(waiting));
    driver.attempts_to(Bot::observe_shot);
    assert!(!driver.asks(waiting));
}

#[test]
fn unchanged_held_commands_send_once_and_recovery_reissues_aim() {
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
        [
            (1, "drive"),
            (2, "bind_camera"),
            (3, "move_camera"),
            (4, "aim_strategic")
        ]
    );
    commander.attempts_to(|bot| bot.assignment.state.minimap[0].position.y += 1.0);
    assert_eq!(
        commander.attempts_to(upright_frame),
        [(5, "move_camera"), (6, "aim_strategic")]
    );

    assert!(commander.attempts_to(upright_frame).is_empty());
    assert!(commander.attempts_to(overturned_frame).is_empty());
    assert_eq!(
        commander.attempts_to(upright_frame),
        [(7, "move_camera"), (8, "aim_strategic")]
    );
    commander.attempts_to(|bot| bot.assignment.state.minimap.clear());
    assert_eq!(commander.attempts_to(upright_frame), [(9, "bind_camera")]);
    assert!(commander.attempts_to(upright_frame).is_empty());
}

#[test]
fn observers_get_the_current_gun_view_after_leaving_strategic_aim() {
    let settings = Options::parse_from(["bot-quickybaby"]).settings.into();
    let metrics = Metrics::new(&opentelemetry::global::meter("test"));
    let mut setup = assignment();
    setup.state.roster.push(RosterEntry {
        vehicle: 12,
        team: 1,
        ready: true,
        observer: true,
        destroyed: false,
    });
    let mut driver = Actor::named("Artillery").who_can(Bot::new(setup));
    let frame = |bot: &mut Bot| {
        let poses = Poses {
            own: Some(Pose {
                vehicle: 10,
                position: Some(Vec3::ZERO),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut sent = Vec::new();
        bot.update((1, 10), &FlatMap, poses, &settings, &metrics, |command| {
            sent.push(command.action);
            true
        });
        sent
    };
    assert!(matches!(
        driver.attempts_to(frame).last(),
        Some(Action::AimStrategic {
            relay_camera: true,
            ..
        })
    ));
    driver.attempts_to(|bot| bot.assignment.state.minimap.clear());
    assert!(matches!(driver.attempts_to(frame).as_slice(),
        [Action::BindCamera(Some(10)), Action::ArcadeCamera(point)] if *point == Vec3::Z * 100.0));
    assert!(driver.attempts_to(frame).is_empty());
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

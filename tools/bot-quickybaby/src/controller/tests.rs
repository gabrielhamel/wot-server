use super::*;
use crate::Options;
use clap::Parser;
use wot_bot_protocol::{RosterEntry, ShellRange, Shells, VehicleContact};

struct GeometryFixture {
    wall: bool,
}

impl Geometry for GeometryFixture {
    fn path_clear(&self, start: Vec2, end: Vec2, _: f32, _: f32) -> bool {
        !self.wall || end.y <= start.y || (end.x - start.x).abs() >= 4.0
    }

    fn shot_clear(&self, _: Vec3, _: Vec3) -> bool {
        !self.wall
    }
}

fn battlefield() -> (State, Poses, Layout, Loadout) {
    let origin = Vector3::default();
    let state = State {
        phase: RoundPhase::Active.into(),
        roster: vec![
            RosterEntry {
                vehicle: 10,
                team: 1,
                ready: true,
                ..Default::default()
            },
            RosterEntry {
                vehicle: 11,
                team: 2,
                ready: true,
                ..Default::default()
            },
        ],
        own: Some(OwnVehicle {
            health: 600,
            selected_shell: 20,
            shells: vec![Shells {
                shell: 20,
                remaining: 5,
                loaded: 1,
            }],
            ..Default::default()
        }),
        ..Default::default()
    };
    let poses = Poses {
        tick: 10,
        own: Some(Pose {
            vehicle: 10,
            position: Some(origin),
            ..Default::default()
        }),
        own_shot_origin: Some(origin),
        ..Default::default()
    };
    let layout = Layout {
        bounds: [Vec2::splat(-100.0), Vec2::splat(100.0)],
        spawns: [Vec2::ZERO, Vec2::new(0.0, 50.0)],
    };
    let loadout = Loadout {
        gun_pivot: Some(origin),
        shot_position: Some(origin),
        track_half_width: 1.0,
        shell_ranges: vec![ShellRange {
            shell: 20,
            metres: 400.0,
            speed_mps: 200.0,
            gravity_mps2: 0.0,
        }],
        ..Default::default()
    };
    (state, poses, layout, loadout)
}

#[test]
fn patrol_turns_when_the_direct_route_is_blocked() {
    let (state, poses, layout, loadout) = battlefield();
    let settings = Options::parse_from(["bot-quickybaby"]).settings;
    let make_environment = |map| Environment {
        settings: &settings,
        layout: &layout,
        map,
        loadout: &loadout,
    };
    let open = GeometryFixture { wall: false };
    let blocked = GeometryFixture { wall: true };
    let mut bot = Controller::default();
    let straight = bot
        .decide(&make_environment(&open), &state, &poses)
        .unwrap();
    assert_eq!(straight.outcome, "searching");
    assert_eq!(straight.drive.throttle, Throttle::Forward as i32);
    assert_eq!(straight.drive.steering, Steering::Straight as i32);
    let detour = bot
        .decide(&make_environment(&blocked), &state, &poses)
        .unwrap();
    assert_eq!(detour.drive.steering, Steering::Right as i32);
}

#[test]
fn aims_and_fires_only_after_the_vehicle_settles() {
    let (mut state, mut poses, layout, loadout) = battlefield();
    let settings = Options::parse_from(["bot-quickybaby"]).settings;
    let environment = Environment {
        settings: &settings,
        layout: &layout,
        loadout: &loadout,
        map: &GeometryFixture { wall: false },
    };
    let target = Vector3 {
        x: 0.0,
        y: 0.0,
        z: 30.0,
    };
    state.visible.push(VehicleContact {
        vehicle: 11,
        health: 600,
        ..Default::default()
    });
    poses.visible.push(Pose {
        vehicle: 11,
        position: Some(target),
        aim_points: vec![target],
        ..Default::default()
    });
    poses.own_speed_mps = 3.0;
    let mut bot = Controller::default();
    let moving = bot.decide(&environment, &state, &poses).unwrap();
    assert_eq!(moving.target, Some(11));
    assert_eq!(moving.aim, Some(target));
    assert!(moving.drive.brake);
    assert!(!moving.fire);
    poses.own_speed_mps = 0.0;
    assert!(bot.decide(&environment, &state, &poses).unwrap().fire);
    state.own.as_mut().unwrap().shells[0].loaded = 0;
    assert!(!bot.decide(&environment, &state, &poses).unwrap().fire);
    assert_eq!(bot.focus.unwrap().entity, 11);
}

#[test]
fn connector_waypoint_override_advances_patrol_at_the_configured_distance() {
    let (state, poses, layout, loadout) = battlefield();
    let default = Options::parse_from(["bot-quickybaby"]);
    let custom = Options::parse_from(["bot-quickybaby", "--waypoint-metres", "50"]);
    let map = GeometryFixture { wall: false };
    let patrol_step = |options: Options| {
        let environment = Environment {
            settings: &options.settings,
            layout: &layout,
            loadout: &loadout,
            map: &map,
        };
        let mut bot = Controller::default();
        assert_eq!(
            bot.decide(&environment, &state, &poses).unwrap().outcome,
            "searching"
        );
        bot.patrol
    };

    assert_eq!(patrol_step(default), 0);
    assert_eq!(patrol_step(custom), 1);
    assert!(Options::try_parse_from(["bot-quickybaby", "--waypoint-metres", "NaN"]).is_err());
    assert!(Options::try_parse_from(["bot-quickybaby", "--stuck-ticks", "0"]).is_err());
}

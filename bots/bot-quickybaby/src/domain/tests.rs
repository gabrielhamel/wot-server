use super::*;
use crate::Options;
use clap::Parser;
use wot_screenplay::Actor;

fn commander() -> Actor<Controller> {
    Actor::named("QuickyBaby").who_can(Controller::default())
}

fn respond_to(
    environment: &Environment<'_>,
    state: &State,
    poses: &Poses,
) -> impl FnOnce(&mut Controller) -> Option<Decision> {
    move |controller| controller.decide(environment, state, poses)
}

struct GeometryFixture {
    wall: bool,
}

impl Geometry for GeometryFixture {
    fn height_at(&self, _: Vec2) -> Option<f32> {
        Some(0.0)
    }

    fn vehicle_path(&self, start: Vec2, end: Vec2, _: f32, _: f32) -> VehiclePath {
        if !self.wall || end.y <= start.y || (end.x - start.x).abs() >= 4.0 {
            VehiclePath::Clear
        } else {
            VehiclePath::Blocked
        }
    }

    fn shot_path(&self, _: Vec3, _: Vec3) -> ShotPath {
        if self.wall {
            ShotPath::Blocked
        } else {
            ShotPath::Clear
        }
    }
}

fn battlefield() -> (State, Poses, Layout, Loadout) {
    let origin = Vec3::ZERO;
    let state = State {
        active: true,
        roster: vec![
            RosterEntry {
                vehicle: 10,
                team: 1,
                ready: true,
                observer: false,
                destroyed: false,
            },
            RosterEntry {
                vehicle: 11,
                team: 2,
                ready: true,
                observer: false,
                destroyed: false,
            },
        ],
        own: Some(OwnVehicle {
            gun_locked: false,
            health: 600,
            selected_shell: 20,
            available_shells: vec![20],
            loaded_shells: vec![20],
            reload_ends_at_ms: None,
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
        motion: Some(ObservedMotion::default()),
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
            ..Default::default()
        }],
        ..Default::default()
    };
    (state, poses, layout, loadout)
}

#[test]
fn patrol_turns_when_the_direct_route_is_blocked() {
    let (state, poses, layout, loadout) = battlefield();
    let settings = Options::parse_from(["bot-quickybaby"]).settings.into();
    let make_environment = |map| Environment {
        settings: &settings,
        layout: &layout,
        map,
        loadout: &loadout,
    };
    let open = GeometryFixture { wall: false };
    let blocked = GeometryFixture { wall: true };
    let mut driver = commander();
    let straight = driver
        .attempts_to(respond_to(&make_environment(&open), &state, &poses))
        .unwrap();
    assert_eq!(straight.outcome, "searching");
    assert_eq!(straight.drive.throttle, Throttle::Forward);
    assert_eq!(straight.drive.steering, Steering::Straight);
    let detour = driver
        .attempts_to(respond_to(&make_environment(&blocked), &state, &poses))
        .unwrap();
    assert_eq!(detour.drive.steering, Steering::Right);
}

#[test]
fn aims_and_fires_only_after_the_vehicle_settles() {
    let (mut state, mut poses, layout, loadout) = battlefield();
    let settings = Options::parse_from(["bot-quickybaby"]).settings.into();
    let environment = Environment {
        settings: &settings,
        layout: &layout,
        loadout: &loadout,
        map: &GeometryFixture { wall: false },
    };
    let target = Vec3::new(0.0, 0.0, 30.0);
    state.visible.push(Contact {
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
    poses.motion.as_mut().unwrap().speed_mps = 3.0;
    let mut driver = commander();
    let moving = driver
        .attempts_to(respond_to(&environment, &state, &poses))
        .unwrap();
    assert_eq!(moving.target, Some(11));
    assert_eq!(moving.aim, Some(target));
    assert!(moving.drive.brake);
    assert!(!moving.fire);
    poses.motion.as_mut().unwrap().speed_mps = 0.0;
    assert!(
        driver
            .attempts_to(respond_to(&environment, &state, &poses))
            .unwrap()
            .fire
    );
    state.own.as_mut().unwrap().loaded_shells.clear();
    assert!(
        !driver
            .attempts_to(respond_to(&environment, &state, &poses))
            .unwrap()
            .fire
    );
    assert_eq!(driver.asks(|bot| bot.focus.as_ref().unwrap().entity), 11);
}

#[test]
fn connector_waypoint_override_advances_patrol_at_the_configured_distance() {
    let (state, poses, layout, loadout) = battlefield();
    let default = Options::parse_from(["bot-quickybaby"]);
    let custom = Options::parse_from(["bot-quickybaby", "--waypoint-metres", "50"]);
    let map = GeometryFixture { wall: false };
    let patrol_step = |options: Options| {
        let settings = options.settings.into();
        let environment = Environment {
            settings: &settings,
            layout: &layout,
            loadout: &loadout,
            map: &map,
        };
        let mut driver = commander();
        assert_eq!(
            driver
                .attempts_to(respond_to(&environment, &state, &poses))
                .unwrap()
                .outcome,
            "searching"
        );
        driver.asks(|bot| bot.patrol)
    };

    assert_eq!(patrol_step(default), 0);
    assert_eq!(patrol_step(custom), 1);
    assert!(Options::try_parse_from(["bot-quickybaby", "--waypoint-metres", "NaN"]).is_err());
    assert!(Options::try_parse_from(["bot-quickybaby", "--stuck-ticks", "0"]).is_err());
}

mod teamwork;

mod firing;

mod steering;

#[test]
fn observed_muzzle_uses_the_rendered_hull_turret_and_own_gun_mount() {
    let gunner = Actor::named("Gunner").who_can(Pose {
        position: Some(Vec3::new(4.0, 1.0, 2.0)),
        yaw: std::f32::consts::FRAC_PI_2,
        gun_yaw: std::f32::consts::FRAC_PI_2,
        ..Default::default()
    });
    let pivot = Vec3::new(0.0, 2.0, 1.0);
    let offset = Vec3::Z * 3.0;
    assert!(
        gunner
            .asks(|own| own.muzzle(pivot, offset, own.gun_yaw))
            .unwrap()
            .abs_diff_eq(Vec3::new(5.0, 3.0, -1.0), 0.0001)
    );
    assert!(
        gunner
            .asks(|own| own.muzzle(pivot, offset, 0.0))
            .unwrap()
            .abs_diff_eq(Vec3::new(8.0, 3.0, 2.0), 0.0001)
    );
}

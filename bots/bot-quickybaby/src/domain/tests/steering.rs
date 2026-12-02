use super::*;
use std::cell::Cell;
use wot_resources::maps::{FragmentHit, collision::Object};

struct BreakableAhead {
    remaining: Cell<u32>,
    part: Cell<u32>,
}

impl BreakableAhead {
    fn new() -> Self {
        Self {
            remaining: Cell::new(100),
            part: Cell::new(3),
        }
    }
}

impl Geometry for BreakableAhead {
    fn height_at(&self, _: Vec2) -> Option<f32> {
        Some(0.0)
    }

    fn vehicle_path(&self, from: Vec2, to: Vec2, _: f32, _: f32) -> VehiclePath {
        if self.remaining.get() == 0 || to.y <= from.y || (to.x - from.x).abs() > 2.0 {
            return VehiclePath::Clear;
        }
        VehiclePath::Breakable(FragmentHit {
            distance: 4.0,
            fragment: Fragment {
                object: Object::Native(12),
                part: self.part.get(),
                health: self.remaining.get(),
                cascade: 0,
            },
        })
    }

    fn shot_path(&self, _: Vec3, _: Vec3) -> ShotPath {
        ShotPath::Clear
    }
}

#[test]
fn drives_through_breakable_scenery_but_steers_around_a_vehicle_in_the_same_path() {
    let (state, mut poses, layout, loadout) = battlefield();
    let map = BreakableAhead::new();
    let settings = Options::parse_from(["bot-quickybaby"]).settings.into();
    let env = Environment {
        map: &map,
        settings: &settings,
        layout: &layout,
        loadout: &loadout,
    };
    let mut bot = Controller::default();

    let push = bot.decide(&env, &state, &poses).unwrap().drive;
    assert!(bot.crushing_scenery());
    assert_eq!(
        (push.throttle, push.steering, push.speed),
        (Throttle::Forward, Steering::Straight, DriveSpeed::Full)
    );
    poses.visible.push(Pose {
        vehicle: 11,
        position: Some(Vec3::Z * 5.0),
        track_half_width: 1.5,
        ..Default::default()
    });
    let detour = bot.decide(&env, &state, &poses).unwrap().drive;
    assert!(!bot.crushing_scenery());
    assert_ne!(detour.steering, Steering::Straight);
    poses.visible.clear();
    map.remaining.set(0);
    let open = bot.decide(&env, &state, &poses).unwrap().drive;
    assert!(!bot.crushing_scenery());
    assert_eq!(
        (open.throttle, open.steering, open.speed),
        (Throttle::Forward, Steering::Straight, DriveSpeed::Half)
    );
}

#[test]
fn a_failed_push_avoids_that_fragment_and_allows_others_after_reversing() {
    let (state, mut poses, layout, loadout) = battlefield();
    let map = BreakableAhead::new();
    let settings = Options::parse_from([
        "bot-quickybaby",
        "--stuck-ticks",
        "3",
        "--reverse-ticks",
        "2",
    ])
    .settings
    .into();
    let env = Environment {
        map: &map,
        settings: &settings,
        layout: &layout,
        loadout: &loadout,
    };
    let mut bot = Controller::default();
    let mut step = |tick| {
        poses.tick = tick;
        bot.decide(&env, &state, &poses).unwrap().drive
    };
    assert_eq!(step(10).speed, DriveSpeed::Full);
    assert_eq!(step(13).throttle, Throttle::Reverse);
    assert_eq!(step(14).throttle, Throttle::Reverse);
    assert_ne!(step(15).steering, Steering::Straight);
    map.part.set(4);
    assert_eq!(step(16).speed, DriveSpeed::Full);
    map.part.set(3);
    assert_ne!(step(17).steering, Steering::Straight);
    map.remaining.set(0);
    assert_eq!(step(18).steering, Steering::Straight);
}

#[test]
fn live_damage_can_extend_a_stationary_push_for_one_more_stuck_window() {
    let (state, mut poses, layout, loadout) = battlefield();
    let map = BreakableAhead::new();
    let settings = Options::parse_from([
        "bot-quickybaby",
        "--stuck-ticks",
        "3",
        "--reverse-ticks",
        "2",
    ])
    .settings
    .into();
    let env = Environment {
        map: &map,
        settings: &settings,
        layout: &layout,
        loadout: &loadout,
    };
    let mut bot = Controller::default();
    assert_eq!(
        bot.decide(&env, &state, &poses).unwrap().drive.speed,
        DriveSpeed::Full
    );
    map.remaining.set(40);
    poses.tick += 3;
    assert_eq!(
        bot.decide(&env, &state, &poses).unwrap().drive.speed,
        DriveSpeed::Full
    );
    poses.tick += 3;
    assert_eq!(
        bot.decide(&env, &state, &poses).unwrap().drive.throttle,
        Throttle::Reverse
    );
}

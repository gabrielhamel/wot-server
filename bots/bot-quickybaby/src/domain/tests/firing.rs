use super::*;

struct Range {
    settings: Settings,
    state: State,
    poses: Poses,
    layout: Layout,
    loadout: Loadout,
}

const STRONG_AP: i32 = 20;
const WEAK_AP: i32 = 21;
const HE: i32 = 22;
const HULL: Vec3 = Vec3::new(0.0, 0.0, 30.0);
const SUSPENSION: Vec3 = Vec3::new(1.0, 0.0, 30.0);

fn option(shell: i32, point: Vec3, chance: f32, track: bool, hull: bool) -> ShotOption {
    ShotOption {
        shell,
        point,
        penetration_chance: Some(chance),
        effective_armor_mm: 0.0,
        covered_penetration_chance: Vec::new(),
        track,
        hull,
    }
}

impl armor::EstimateArmor for Vec<ShotOption> {
    fn estimate(&self, _: &Pose, _: Vec3, _: &[ShellRange], _: &[i32]) -> Vec<ShotOption> {
        self.clone()
    }
}

impl Range {
    fn new() -> Self {
        let (mut state, mut poses, layout, mut loadout) = battlefield();
        let own = state.own.as_mut().unwrap();
        own.available_shells = vec![STRONG_AP, WEAK_AP, HE];
        state.visible.push(Contact {
            vehicle: 11,
            health: 600,
            ..Default::default()
        });
        loadout.shell_ranges = [
            (STRONG_AP, ShellFamily::Ap, 200.0),
            (WEAK_AP, ShellFamily::Ap, 135.0),
            (HE, ShellFamily::He, 40.0),
        ]
        .into_iter()
        .map(|(shell, family, penetration)| ShellRange {
            shell,
            family,
            penetration_mm: [penetration; 2],
            speed_mps: 200.0,
            metres: 400.0,
            gravity_mps2: 0.0,
            ..Default::default()
        })
        .collect();
        poses.visible.push(Pose {
            vehicle: 11,
            position: Some(HULL),
            aim_points: vec![HULL],
            ..Default::default()
        });
        Self {
            settings: Options::parse_from(["bot-quickybaby"]).settings.into(),
            state,
            poses,
            layout,
            loadout,
        }
    }

    fn take_aim(&self) -> impl FnOnce(&mut Controller) -> Decision {
        self.take_aim_on(&GeometryFixture { wall: false })
    }

    fn take_aim_on(&self, map: &dyn Geometry) -> impl FnOnce(&mut Controller) -> Decision {
        move |controller| {
            controller
                .decide(
                    &Environment {
                        settings: &self.settings,
                        layout: &self.layout,
                        loadout: &self.loadout,
                        map,
                    },
                    &self.state,
                    &self.poses,
                )
                .unwrap()
        }
    }
}

#[test]
fn the_side_hud_allows_an_aligned_shot_and_the_roof_lock_blocks_it() {
    let mut gunner = commander();
    let mut battle = Range::new();
    for roll in [-PI / 2.0, PI / 2.0] {
        battle.poses.own.as_mut().unwrap().roll = roll;
        let decision = gunner.attempts_to(battle.take_aim());
        assert_eq!(decision.aim, Some(HULL));
        assert!(decision.fire);
    }
    battle.poses.own.as_mut().unwrap().roll = PI;
    battle.poses.aim_fixed = true;
    battle.state.own.as_mut().unwrap().gun_locked = true;
    let roof = gunner.attempts_to(battle.take_aim());
    assert!(roof.aim.is_none());
    assert!(!roof.fire);
    battle.poses.aim_fixed = false;
    battle.state.own.as_mut().unwrap().gun_locked = false;
    let airborne = gunner.attempts_to(battle.take_aim());
    assert_eq!(airborne.aim, Some(HULL));
    assert!(airborne.fire);
}

#[test]
fn a_drowned_vehicle_with_remaining_hitpoints_is_out_of_the_fight() {
    let mut gunner = commander();
    let mut battle = Range::new();
    battle.state.roster[1].destroyed = true;
    let decision = gunner.attempts_to(battle.take_aim());
    assert_eq!(decision.outcome, "no_enemies");
    assert!(!decision.fire);
    battle.state.roster[1].destroyed = false;
    battle.state.roster[0].destroyed = true;
    let env = Environment {
        settings: &battle.settings,
        layout: &battle.layout,
        loadout: &battle.loadout,
        map: &GeometryFixture { wall: false },
    };
    assert!(
        gunner
            .attempts_to(respond_to(&env, &battle.state, &battle.poses))
            .is_none()
    );
}

#[test]
fn clear_shots_stop_at_the_stocked_shells_maximum_range() {
    let mut gunner = commander();
    let mut battle = Range::new();
    battle.state.own.as_mut().unwrap().available_shells = vec![STRONG_AP];
    battle.loadout.shell_ranges[0].metres = 40.0;
    for (distance, within_range) in [(39.9, true), (40.0, true), (40.1, false)] {
        let target = Vec3::Z * distance;
        let pose = &mut battle.poses.visible[0];
        pose.position = Some(target);
        pose.aim_points = vec![target];
        let decision = gunner.attempts_to(battle.take_aim());
        assert_eq!(decision.fire, within_range, "distance {distance}");
        assert_eq!(decision.aim, within_range.then_some(target));
    }
}

#[test]
fn native_gun_angle_rounding_allows_a_settled_shot_within_the_physical_arc() {
    let mut gunner = commander();
    let mut battle = Range::new();
    let limits = |extreme, local| {
        [(0.0, extreme), (0.25, local), (0.75, local), (1.0, extreme)]
            .map(|(yaw_fraction, radians)| PitchLimit {
                yaw_fraction,
                radians,
            })
            .into()
    };
    battle.loadout.gun_min_pitch = limits(-1.0, -0.05);
    battle.loadout.gun_max_pitch = limits(1.0, 0.05);
    let yaw_bin = TAU / 1024.0;
    let yaw = PI - yaw_bin * 0.5;
    let target_at =
        |pitch: f32| Quat::from_rotation_y(yaw) * Vec3::new(0.0, -30.0 * pitch.tan(), 30.0);
    let aim_at = |battle: &mut Range, pitch| {
        let target = target_at(pitch);
        battle.poses.visible[0].position = Some(target);
        battle.poses.visible[0].aim_points = vec![target];
    };
    aim_at(&mut battle, 0.0);
    let own = battle.poses.own.as_mut().unwrap();
    own.gun_yaw = -PI;
    own.gun_pitch = -1.0 + 32.0 / 63.0 * 2.0;
    assert!(gunner.attempts_to(battle.take_aim()).fire);

    battle.settings.alignment = 0.0;
    assert!(gunner.attempts_to(battle.take_aim()).fire);
    battle.poses.own.as_mut().unwrap().gun_yaw += yaw_bin;
    assert!(!gunner.attempts_to(battle.take_aim()).fire);
    let own = battle.poses.own.as_mut().unwrap();
    own.gun_yaw = -PI;
    own.gun_pitch = -1.0 + 33.0 / 63.0 * 2.0;
    assert!(!gunner.attempts_to(battle.take_aim()).fire);

    aim_at(&mut battle, 0.06);
    assert!(!gunner.attempts_to(battle.take_aim()).fire);
}

#[test]
fn he_requires_strictly_more_than_the_threshold_and_available_stock() {
    let mut gunner = commander();
    let mut battle = Range::new();
    for (p, expected) in [(0.8, STRONG_AP), (0.7999, STRONG_AP), (0.8001, HE)] {
        battle.poses.visible[0].armor = Some(std::sync::Arc::new(vec![
            option(WEAK_AP, HULL, 1.0, false, true),
            option(HE, HULL, p, false, true),
            option(STRONG_AP, HULL, 1.0, false, true),
        ]));
        let decision = gunner.attempts_to(battle.take_aim());
        assert_eq!(decision.shot.unwrap().shell, expected);
        assert_eq!(
            decision.select_shell,
            (expected != STRONG_AP).then_some(expected)
        );
        assert_eq!(decision.fire, expected == STRONG_AP);
    }

    let own = battle.state.own.as_mut().unwrap();
    own.selected_shell = HE;
    own.loaded_shells.clear();
    assert!(!gunner.attempts_to(battle.take_aim()).fire);
    battle.state.own.as_mut().unwrap().loaded_shells.push(HE);
    assert!(gunner.attempts_to(battle.take_aim()).fire);
    battle.state.own.as_mut().unwrap().available_shells = vec![WEAK_AP];
    let depleted = gunner.attempts_to(battle.take_aim());
    assert_eq!(depleted.select_shell, Some(WEAK_AP));
    assert!(!depleted.fire);
}

#[test]
fn selects_the_highest_penetrating_ap_then_its_weakest_exposed_plate() {
    let mut gunner = commander();
    let mut battle = Range::new();
    let mut weak_spot = option(STRONG_AP, SUSPENSION, 0.7, false, true);
    weak_spot.effective_armor_mm = 35.0;
    let mut thick_spot = option(STRONG_AP, HULL, 0.7, false, true);
    thick_spot.effective_armor_mm = 130.0;
    battle.poses.visible[0].armor = Some(std::sync::Arc::new(vec![
        option(WEAK_AP, HULL, 0.9, false, true),
        thick_spot,
        weak_spot,
    ]));
    let decision = gunner.attempts_to(battle.take_aim());
    assert_eq!(decision.shot.unwrap().shell, STRONG_AP);
    assert_eq!(decision.aim, Some(SUSPENSION));
}

#[test]
fn hits_suspension_and_hull_together_then_aims_for_the_best_damage_point_when_immobilized() {
    let mut gunner = commander();
    let mut battle = Range::new();
    battle.poses.visible[0].armor = Some(std::sync::Arc::new(vec![
        option(STRONG_AP, HULL, 1.0, false, true),
        option(STRONG_AP, SUSPENSION, 0.7, true, true),
    ]));
    let moving_target = gunner.attempts_to(battle.take_aim());
    assert_eq!(moving_target.aim, Some(SUSPENSION));
    assert_eq!(
        moving_target.shot.unwrap().intent,
        ShotIntent::TrackAndDamage
    );
    battle.state.visible[0].immobilized = true;
    let immobilized = gunner.attempts_to(battle.take_aim());
    assert_eq!(immobilized.aim, Some(HULL));
    assert_eq!(immobilized.shot.unwrap().intent, ShotIntent::Damage);
}

#[test]
fn he_only_vehicle_recognizes_combined_hp_and_track_damage_without_penetration() {
    let mut gunner = commander();
    let mut battle = Range::new();
    battle.state.own.as_mut().unwrap().available_shells = vec![HE];
    battle.poses.visible[0].armor = Some(std::sync::Arc::new(vec![option(
        HE, SUSPENSION, 0.0, true, true,
    )]));
    let shot = gunner.attempts_to(battle.take_aim()).shot.unwrap();
    assert_eq!(shot.intent, ShotIntent::TrackAndDamage);
    assert_eq!(shot.penetration_chance, Some(0.0));
}

#[test]
fn expends_only_one_confirmed_track_only_round_per_target() {
    let mut gunner = commander();
    let mut battle = Range::new();
    battle.poses.visible[0].armor = Some(std::sync::Arc::new(vec![
        option(STRONG_AP, HULL, 1.0, false, true),
        option(STRONG_AP, SUSPENSION, 0.0, true, false),
    ]));
    let first = gunner.attempts_to(battle.take_aim());
    assert_eq!(first.shot.unwrap().intent, ShotIntent::Track);
    assert!(!first.fire);
    assert_eq!(gunner.attempts_to(battle.take_aim()).aim, Some(SUSPENSION));
    gunner.attempts_to(|bot| bot.track_shot_fired(11));
    let next = gunner.attempts_to(battle.take_aim());
    assert_eq!(next.aim, Some(HULL));
    assert_eq!(next.shot.unwrap().intent, ShotIntent::Damage);
}

#[test]
fn absent_model_uses_the_strongest_stocked_ap_or_splash_immediately() {
    let mut gunner = commander();
    let mut battle = Range::new();
    let fallback = gunner.attempts_to(battle.take_aim());
    assert_eq!(fallback.shot.unwrap().shell, STRONG_AP);
    assert!(fallback.fire);
    battle.state.own.as_mut().unwrap().available_shells = vec![HE];
    let only_he = gunner.attempts_to(battle.take_aim());
    assert_eq!(only_he.select_shell, Some(HE));
    assert_eq!(only_he.shot.unwrap().penetration_chance, None);
}

#[test]
fn holds_fire_when_a_teammate_crosses_the_shot_and_resumes_when_clear() {
    let mut gunner = commander();
    let mut battle = Range::new();
    battle.poses.visible[0].armor = Some(std::sync::Arc::new(vec![option(
        STRONG_AP, HULL, 1.0, false, true,
    )]));
    battle.state.roster.push(RosterEntry {
        vehicle: 12,
        team: 1,
        ready: true,
        observer: false,
        destroyed: false,
    });
    let ally_center = HULL * 0.5;
    battle.poses.visible.push(Pose {
        vehicle: 12,
        position: Some(ally_center - Vec3::Y),
        aim_points: vec![ally_center],
        track_half_width: 1.0,
        ..Default::default()
    });
    assert!(!gunner.attempts_to(battle.take_aim()).fire);
    let ally = &mut battle.poses.visible[1];
    ally.position = Some(ally_center + Vec3::X * 5.0);
    ally.aim_points = vec![ally_center + Vec3::X * 5.0];
    assert!(gunner.attempts_to(battle.take_aim()).fire);
}

struct Fences {
    count: u32,
    health: u32,
    solid_after: Option<f32>,
}

impl Geometry for Fences {
    fn height_at(&self, _: Vec2) -> Option<f32> {
        Some(0.0)
    }

    fn vehicle_path(&self, _: Vec2, _: Vec2, _: f32, _: f32) -> VehiclePath {
        VehiclePath::Clear
    }

    fn shot_path(&self, start: Vec3, end: Vec3) -> ShotPath {
        use wot_resources::maps::{FragmentHit, collision::Object};
        let crosses = |z| start.z < z && end.z >= z;
        if self.solid_after.is_some_and(crosses) {
            return ShotPath::Blocked;
        }
        let hits: Vec<_> = (1..=self.count)
            .filter_map(|id| {
                let z = 2.0 * id as f32;
                crosses(z).then(|| FragmentHit {
                    distance: start.distance(end) * ((z - start.z) / (end.z - start.z)),
                    fragment: Fragment {
                        object: Object::Native(id),
                        part: 0,
                        health: self.health,
                        cascade: 0,
                    },
                })
            })
            .collect();
        if hits.is_empty() {
            ShotPath::Clear
        } else {
            ShotPath::Breakable(hits)
        }
    }
}

fn against_cover() -> Range {
    let mut battle = Range::new();
    for round in &mut battle.loadout.shell_ranges {
        round.obstacle_damage_hp = 60;
        round.max_obstacle_health_hp = 60.0;
        if round.family == ShellFamily::He {
            round.obstacle_penetration = true;
            round.obstacle_penetration_loss_mm = 5.0;
        }
    }
    let mut he = option(HE, HULL, 1.0, false, true);
    he.covered_penetration_chance = vec![Some(0.9), Some(0.81), Some(0.8)];
    battle.poses.visible[0].armor = Some(std::sync::Arc::new(vec![
        he,
        option(STRONG_AP, HULL, 1.0, false, true),
    ]));
    battle
}

#[test]
fn uses_he_only_above_the_post_cover_threshold_otherwise_clears_with_loaded_ap() {
    let mut gunner = commander();
    let battle = against_cover();
    let mut map = Fences {
        count: 2,
        health: 60,
        solid_after: None,
    };
    let through = gunner.attempts_to(battle.take_aim_on(&map));
    assert_eq!(through.select_shell, Some(HE));
    assert!(!through.fire);
    let shot = through.shot.unwrap();
    assert_eq!(shot.cover_count, 2);
    assert_eq!(shot.penetration_chance, Some(0.81));
    assert_eq!(shot.intent, ShotIntent::Damage);
    map.count = 3;
    let clearing = gunner.attempts_to(battle.take_aim_on(&map));
    assert_eq!(clearing.aim, Some(HULL));
    assert!(clearing.fire);
    let shot = clearing.shot.unwrap();
    assert_eq!(shot.shell, STRONG_AP);
    assert_eq!(shot.intent, ShotIntent::ClearCover);
    assert_eq!(shot.penetration_chance, None);
    map.count = 0;
    let exposed = gunner.attempts_to(battle.take_aim_on(&map)).shot.unwrap();
    assert_eq!(exposed.intent, ShotIntent::Damage);
    assert_eq!(exposed.cover_count, 0);
    assert_eq!(exposed.penetration_chance, Some(1.0));
}

#[test]
fn continuation_requires_enough_damage_penetration_and_remaining_game_passes() {
    let mut gunner = commander();
    let mut battle = against_cover();
    let mut map = Fences {
        count: 1,
        health: 61,
        solid_after: None,
    };
    assert_eq!(
        gunner
            .attempts_to(battle.take_aim_on(&map))
            .shot
            .unwrap()
            .intent,
        ShotIntent::ClearCover
    );
    map.health = 60;
    let he = battle
        .loadout
        .shell_ranges
        .iter_mut()
        .find(|r| r.shell == HE)
        .unwrap();
    he.obstacle_penetration_loss_mm = 40.0;
    assert_eq!(
        gunner
            .attempts_to(battle.take_aim_on(&map))
            .shot
            .unwrap()
            .intent,
        ShotIntent::ClearCover
    );
    battle
        .loadout
        .shell_ranges
        .iter_mut()
        .find(|r| r.shell == HE)
        .unwrap()
        .obstacle_penetration_loss_mm = 0.0;
    map.count = u32::from(wot_shared_kernel::MAX_OBSTACLES_PIERCED);
    assert_eq!(
        gunner
            .attempts_to(battle.take_aim_on(&map))
            .shot
            .unwrap()
            .intent,
        ShotIntent::Damage
    );
    map.count += 1;
    assert_eq!(
        gunner
            .attempts_to(battle.take_aim_on(&map))
            .shot
            .unwrap()
            .intent,
        ShotIntent::ClearCover
    );
}

#[test]
fn artillery_declines_to_clear_a_fence_when_a_later_arc_segment_hits_solid_cover() {
    let mut gunner = commander();
    let mut battle = against_cover();
    battle.loadout.artillery = true;
    for shell in &mut battle.loadout.shell_ranges {
        shell.speed_mps = 35.0;
        shell.gravity_mps2 = 20.0;
    }
    let map = Fences {
        count: 1,
        health: 120,
        solid_after: Some(26.0),
    };
    let decision = gunner.attempts_to(battle.take_aim_on(&map));
    assert!(decision.shot.is_none());
    assert!(!decision.fire);
}

#[test]
fn uses_low_chance_he_to_clear_when_the_other_rounds_cannot_damage_the_cover() {
    let mut gunner = commander();
    let mut battle = against_cover();
    for round in &mut battle.loadout.shell_ranges {
        if round.family == ShellFamily::Ap {
            round.obstacle_damage_hp = 0;
        }
    }
    let map = Fences {
        count: 3,
        health: 60,
        solid_after: None,
    };
    let decision = gunner.attempts_to(battle.take_aim_on(&map));
    assert_eq!(decision.select_shell, Some(HE));
    assert_eq!(decision.shot.unwrap().intent, ShotIntent::ClearCover);
}

#[test]
fn the_best_unobstructed_option_requires_only_one_trajectory_check() {
    struct CountRays(std::cell::Cell<usize>);
    impl Geometry for CountRays {
        fn vehicle_path(&self, _: Vec2, _: Vec2, _: f32, _: f32) -> VehiclePath {
            VehiclePath::Clear
        }
        fn height_at(&self, _: Vec2) -> Option<f32> {
            Some(0.0)
        }
        fn shot_path(&self, _: Vec3, _: Vec3) -> ShotPath {
            self.0.set(self.0.get() + 1);
            ShotPath::Clear
        }
    }
    let mut gunner = commander();
    let battle = against_cover();
    let map = CountRays(std::cell::Cell::new(0));
    assert_eq!(
        gunner
            .attempts_to(battle.take_aim_on(&map))
            .shot
            .unwrap()
            .shell,
        HE
    );
    assert_eq!(map.0.get(), 1);
}

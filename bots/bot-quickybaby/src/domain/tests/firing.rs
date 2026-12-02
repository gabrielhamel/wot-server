use super::*;

struct Range {
    settings: Settings,
    state: State,
    poses: Poses,
    layout: Layout,
    loadout: Loadout,
    controller: Controller,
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
        penetration_chance: chance,
        track,
        hull,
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
            immobilized: false,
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
        })
        .collect();
        poses.visible.push(Pose {
            vehicle: 11,
            position: Some(HULL),
            aim_points: vec![HULL],
            shot_options_evaluated: true,
            ..Default::default()
        });
        Self {
            settings: Options::parse_from(["bot-quickybaby"]).settings.into(),
            state,
            poses,
            layout,
            loadout,
            controller: Controller::default(),
        }
    }

    fn decide(&mut self) -> Decision {
        self.controller
            .decide(
                &Environment {
                    settings: &self.settings,
                    layout: &self.layout,
                    loadout: &self.loadout,
                    map: &GeometryFixture { wall: false },
                },
                &self.state,
                &self.poses,
            )
            .unwrap()
    }
}

#[test]
fn he_requires_strictly_more_than_the_threshold_and_available_stock() {
    let mut battle = Range::new();
    for (p, expected) in [(0.8, STRONG_AP), (0.7999, STRONG_AP), (0.8001, HE)] {
        battle.poses.visible[0].shot_options = vec![
            option(WEAK_AP, HULL, 1.0, false, true),
            option(HE, HULL, p, false, true),
            option(STRONG_AP, HULL, 1.0, false, true),
        ];
        let decision = battle.decide();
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
    assert!(!battle.decide().fire);
    battle.state.own.as_mut().unwrap().loaded_shells.push(HE);
    assert!(battle.decide().fire);
    battle.state.own.as_mut().unwrap().available_shells = vec![WEAK_AP];
    let depleted = battle.decide();
    assert_eq!(depleted.select_shell, Some(WEAK_AP));
    assert!(!depleted.fire);
}

#[test]
fn hits_suspension_and_hull_together_then_aims_for_the_best_damage_point_when_immobilized() {
    let mut battle = Range::new();
    battle.poses.visible[0].shot_options = vec![
        option(STRONG_AP, HULL, 1.0, false, true),
        option(STRONG_AP, SUSPENSION, 0.7, true, true),
    ];
    let moving_target = battle.decide();
    assert_eq!(moving_target.aim, Some(SUSPENSION));
    assert_eq!(
        moving_target.shot.unwrap().intent,
        ShotIntent::TrackAndDamage
    );
    battle.state.visible[0].immobilized = true;
    let immobilized = battle.decide();
    assert_eq!(immobilized.aim, Some(HULL));
    assert_eq!(immobilized.shot.unwrap().intent, ShotIntent::Damage);
}

#[test]
fn he_only_vehicle_recognizes_combined_hp_and_track_damage_without_penetration() {
    let mut battle = Range::new();
    battle.state.own.as_mut().unwrap().available_shells = vec![HE];
    battle.poses.visible[0].shot_options = vec![option(HE, SUSPENSION, 0.0, true, true)];
    let shot = battle.decide().shot.unwrap();
    assert_eq!(shot.intent, ShotIntent::TrackAndDamage);
    assert_eq!(shot.penetration_chance, Some(0.0));
}

#[test]
fn expends_only_one_confirmed_track_only_round_per_target() {
    let mut battle = Range::new();
    battle.poses.visible[0].shot_options = vec![
        option(STRONG_AP, HULL, 1.0, false, true),
        option(STRONG_AP, SUSPENSION, 0.0, true, false),
    ];
    let first = battle.decide();
    assert_eq!(first.shot.unwrap().intent, ShotIntent::Track);
    assert!(!first.fire);
    assert_eq!(battle.decide().aim, Some(SUSPENSION));
    battle.controller.track_shot_fired(11);
    let next = battle.decide();
    assert_eq!(next.aim, Some(HULL));
    assert_eq!(next.shot.unwrap().intent, ShotIntent::Damage);
}

#[test]
fn waits_for_a_visible_targets_assessment_and_uses_a_stocked_fallback_if_it_is_empty() {
    let mut battle = Range::new();
    battle.poses.visible[0].shot_options_evaluated = false;
    let waiting = battle.decide();
    assert_eq!(waiting.target, Some(11));
    assert!(!waiting.fire);
    assert!(waiting.select_shell.is_none());
    battle.poses.visible[0].shot_options_evaluated = true;
    let fallback = battle.decide();
    assert_eq!(fallback.shot.unwrap().shell, STRONG_AP);
    assert!(fallback.fire);
    battle.state.own.as_mut().unwrap().available_shells = vec![HE];
    let only_he = battle.decide();
    assert_eq!(only_he.select_shell, Some(HE));
    assert_eq!(only_he.shot.unwrap().penetration_chance, None);
}

#[test]
fn holds_fire_when_a_teammate_crosses_the_shot_and_resumes_when_clear() {
    let mut battle = Range::new();
    battle.poses.visible[0].shot_options = vec![option(STRONG_AP, HULL, 1.0, false, true)];
    battle.state.roster.push(RosterEntry {
        vehicle: 12,
        team: 1,
        ready: true,
        observer: false,
    });
    let ally_center = HULL * 0.5;
    battle.poses.visible.push(Pose {
        vehicle: 12,
        position: Some(ally_center - Vec3::Y),
        aim_points: vec![ally_center],
        track_half_width: 1.0,
        ..Default::default()
    });
    assert!(!battle.decide().fire);
    let ally = &mut battle.poses.visible[1];
    ally.position = Some(ally_center + Vec3::X * 5.0);
    ally.aim_points = vec![ally_center + Vec3::X * 5.0];
    assert!(battle.decide().fire);
}

use super::*;

fn entry(vehicle: u32, team: u32) -> RosterEntry {
    RosterEntry {
        vehicle,
        team,
        observer: false,
        destroyed: false,
        ready: true,
    }
}

fn minimap(vehicle: u32, health: i32, distance: f32) -> MinimapContact {
    MinimapContact {
        vehicle,
        health,
        position: Vec2::new(0.0, distance),
    }
}

#[test]
fn lower_hp_preempts_current_pursuit_within_configured_distance() {
    let (mut state, poses, layout, loadout) = battlefield();
    let settings = Options::parse_from(["bot-quickybaby", "--pursuit-metres", "80"])
        .settings
        .into();
    let env = Environment {
        settings: &settings,
        layout: &layout,
        loadout: &loadout,
        map: &GeometryFixture { wall: false },
    };
    let mut leader = commander();

    state.roster.push(entry(12, 2));
    state.minimap = vec![minimap(11, 350, 20.0), minimap(12, 40, 85.0)];
    assert_eq!(
        leader
            .attempts_to(respond_to(&env, &state, &poses))
            .unwrap()
            .target,
        Some(11)
    );
    state.minimap[1].position.y = 70.0;
    let choice = leader
        .attempts_to(respond_to(&env, &state, &poses))
        .unwrap();
    assert_eq!((choice.target, choice.outcome), (Some(12), "pursuing"));
    assert!(!choice.fire);
    state.minimap[1].health = 0;
    assert_eq!(
        leader
            .attempts_to(respond_to(&env, &state, &poses))
            .unwrap()
            .target,
        Some(11)
    );
}

#[test]
fn ground_bots_ignore_unseen_targets_and_converge_on_joint_sightings_at_equal_hp() {
    let (mut state, mut poses, layout, loadout) = battlefield();
    let settings = Options::parse_from(["bot-quickybaby"]).settings.into();
    let env = Environment {
        settings: &settings,
        layout: &layout,
        loadout: &loadout,
        map: &GeometryFixture { wall: false },
    };
    let mut leader = commander();
    state.roster.extend([entry(12, 2), entry(13, 2)]);
    state.minimap = vec![minimap(11, 300, 10.0), minimap(12, 300, 40.0)];

    assert_eq!(
        leader
            .attempts_to(respond_to(&env, &state, &poses))
            .unwrap()
            .target,
        Some(11)
    );
    poses.teammates.sightings.extend([(12, 1), (13, 3)]);
    let focus = leader
        .attempts_to(respond_to(&env, &state, &poses))
        .unwrap();
    assert_eq!(focus.target, Some(12));
    assert!(focus.aim.is_none() && !focus.fire);
    state.minimap[0].health -= 1;
    assert_eq!(
        leader
            .attempts_to(respond_to(&env, &state, &poses))
            .unwrap()
            .target,
        Some(11)
    );
}

#[test]
fn isolated_mobile_bot_regroups_with_living_allies_including_humans() {
    let (mut state, poses, layout, loadout) = battlefield();
    let settings = Options::parse_from(["bot-quickybaby", "--ally-distance-metres", "30"])
        .settings
        .into();
    let env = Environment {
        settings: &settings,
        layout: &layout,
        loadout: &loadout,
        map: &GeometryFixture { wall: false },
    };
    let mut leader = commander();
    state.roster.extend([entry(20, 1), entry(21, 1)]);
    state.minimap = vec![minimap(11, 100, 20.0), minimap(20, 500, 60.0)];
    state.minimap.push(MinimapContact {
        vehicle: 21,
        health: 500,
        position: Vec2::new(-95.0, 0.0),
    });

    let regroup = leader
        .attempts_to(respond_to(&env, &state, &poses))
        .unwrap();
    assert_eq!(regroup.outcome, "regrouping");
    assert_eq!(regroup.drive.throttle, Throttle::Forward);
    state.minimap[1].health = 0;
    let regroup = leader
        .attempts_to(respond_to(&env, &state, &poses))
        .unwrap();
    assert_eq!(regroup.outcome, "regrouping");
    assert_eq!(regroup.drive.steering, Steering::Left);
    state.minimap[2].position.x = -25.0;
    assert_eq!(
        leader
            .attempts_to(respond_to(&env, &state, &poses))
            .unwrap()
            .outcome,
        "regrouping"
    );
    state.minimap[2].position.x = -15.0;
    assert_eq!(
        leader
            .attempts_to(respond_to(&env, &state, &poses))
            .unwrap()
            .target,
        Some(11)
    );
}

#[test]
fn artillery_holds_position_when_isolated_and_when_no_target_can_be_engaged() {
    let (mut state, poses, layout, mut loadout) = battlefield();
    loadout.artillery = true;
    let settings = Options::parse_from(["bot-quickybaby"]).settings.into();
    let env = Environment {
        settings: &settings,
        layout: &layout,
        loadout: &loadout,
        map: &GeometryFixture { wall: false },
    };
    let mut leader = commander();
    state.roster.push(entry(20, 1));
    state.minimap.push(minimap(20, 500, 75.0));
    let idle = leader
        .attempts_to(respond_to(&env, &state, &poses))
        .unwrap();
    assert_eq!(idle.outcome, "holding_artillery");
    assert_eq!(idle.drive, stop());
    state.minimap.push(minimap(11, 1, 1500.0));
    let unreachable = leader
        .attempts_to(respond_to(&env, &state, &poses))
        .unwrap();
    assert_eq!(unreachable.drive, stop());
    assert!(unreachable.aim.is_none() && !unreachable.fire);
}

#[test]
fn connector_rejects_nonfinite_or_out_of_range_teamwork_and_he_settings() {
    let operator = Actor::named("Operator").who_can(Options::try_parse_from);
    for (flag, value) in [
        ("--ally-distance-metres", "-1"),
        ("--pursuit-metres", "NaN"),
        ("--he-penetration-chance", "1.1"),
        ("--he-penetration-chance", "NaN"),
    ] {
        assert!(operator.reads(["bot-quickybaby", flag, value]).is_err());
    }
}

#[test]
fn artillery_fires_on_current_minimap_contacts_then_holds_on_contact_loss() {
    let (mut state, mut poses, layout, mut loadout) = battlefield();
    let ground = Vec3::Y;
    poses.own.as_mut().unwrap().position = Some(ground);
    state.minimap.push(minimap(11, 100, 30.0));
    loadout.artillery = true;
    loadout.shell_ranges[0].speed_mps = 40.0;
    loadout.shell_ranges[0].gravity_mps2 = 10.0;
    loadout.gun_min_pitch.push(PitchLimit {
        yaw_fraction: 0.0,
        radians: -0.5,
    });
    poses.own.as_mut().unwrap().gun_pitch =
        -wot_shared_kernel::ballistics::projectile_elevation(30.0, 0.0, 40.0, 10.0);
    let settings = Options::parse_from(["bot-quickybaby"]).settings.into();
    let env = Environment {
        settings: &settings,
        layout: &layout,
        loadout: &loadout,
        map: &GeometryFixture { wall: false },
    };
    let mut leader = commander();
    let shot = leader
        .attempts_to(respond_to(&env, &state, &poses))
        .unwrap();
    assert_eq!(shot.aim, Some(Vec3::new(0.0, 1.0, 30.0)));
    assert!(shot.drive.brake && shot.fire);
    state.minimap.clear();
    let holding = leader
        .attempts_to(respond_to(&env, &state, &poses))
        .unwrap();
    assert_eq!(holding.outcome, "holding_artillery");
    assert!(holding.drive.brake && !holding.fire && holding.aim.is_none());
}

#[test]
fn artillery_holds_when_no_visible_target_can_be_reached() {
    let (mut state, mut poses, layout, mut loadout) = battlefield();
    loadout.artillery = true;
    let settings = Options::parse_from(["bot-quickybaby"]).settings.into();
    let env = Environment {
        settings: &settings,
        layout: &layout,
        loadout: &loadout,
        map: &GeometryFixture { wall: true },
    };
    let mut leader = commander();
    state.roster.push(entry(12, 2));
    for (vehicle, health) in [(11, 1), (12, 30)] {
        state.visible.push(Contact {
            vehicle,
            health,
            ..Default::default()
        });
        poses.visible.push(Pose {
            vehicle,
            position: Some(Vec3::Z * 20.0),
            ..Default::default()
        });
    }
    assert_eq!(
        leader
            .attempts_to(respond_to(&env, &state, &poses))
            .unwrap()
            .outcome,
        "holding_artillery"
    );
}

#[test]
fn joins_team_target_on_equal_hp_and_visibility_without_retaining_a_healthier_target() {
    let (mut state, mut poses, layout, loadout) = battlefield();
    let settings = Options::parse_from(["bot-quickybaby"]).settings.into();
    let env = Environment {
        settings: &settings,
        layout: &layout,
        loadout: &loadout,
        map: &GeometryFixture { wall: false },
    };
    let mut leader = commander();
    state.roster.push(entry(12, 2));
    state.minimap = vec![minimap(11, 300, 10.0), minimap(12, 300, 40.0)];
    poses.teammates.targets.insert(12, 1);
    assert_eq!(
        leader
            .attempts_to(respond_to(&env, &state, &poses))
            .unwrap()
            .target,
        Some(12)
    );
    state.minimap[0].health -= 1;
    assert_eq!(
        leader
            .attempts_to(respond_to(&env, &state, &poses))
            .unwrap()
            .target,
        Some(11)
    );
}

#[test]
fn two_connector_seats_converge_on_the_same_known_enemy() {
    use crate::application::{Assignment, Bot, Metrics, team_view};
    use std::collections::HashMap;

    let mut bots = HashMap::new();
    let mut observations = Vec::new();
    let settings = Options::parse_from(["bot-quickybaby"]).settings.into();
    let metrics = Metrics::new(&opentelemetry::global::meter("test"));
    for seat in [10, 20] {
        let (mut state, mut poses, layout, loadout) = battlefield();
        state.roster.extend([entry(20, 1), entry(12, 2)]);
        state.minimap.push(minimap(12, 100, 30.0));
        state
            .minimap
            .push(minimap(if seat == 10 { 20 } else { 10 }, 500, 5.0));
        if seat == 20 {
            state.minimap.push(minimap(11, 100, 20.0));
        }
        poses.own.as_mut().unwrap().vehicle = seat;
        let key = (1, seat);
        bots.insert(
            key,
            Bot::new(Assignment {
                map_id: 1,
                layout,
                loadout,
                state,
            }),
        );
        observations.push((key, poses));
    }
    let mut squad = Actor::named("Allied bots").who_can(bots);
    for (key, mut poses) in observations {
        poses.teammates = squad.asks(|bots| team_view(bots, key, poses.tick));
        squad.attempts_to(|bots| {
            bots.get_mut(&key).unwrap().update(
                key,
                &GeometryFixture { wall: false },
                poses,
                &settings,
                &metrics,
                |_| true,
            )
        });
    }
    for seat in [10, 20] {
        let peers = squad.asks(|bots| team_view(bots, (1, seat), 10));
        assert_eq!(peers.targets, HashMap::from([(12, 1)]));
    }
}

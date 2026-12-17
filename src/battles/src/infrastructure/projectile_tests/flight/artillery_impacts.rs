use super::*;
use crate::domain::vehicle::Aim;

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn enemy_artillery_impact_marker_is_independent_of_camera_and_tracer_visibility() {
    let ally = ParticipantId(4);
    let far = ParticipantId(5);
    let loading = ParticipantId(6);
    let far_ally = ParticipantId(7);
    for (artillery, vehicle_hit, explosive) in [
        (true, false, false),
        (true, true, false),
        (true, false, true),
        (true, true, true),
        (false, true, true),
    ] {
        let spans = record_flight(|| {
            let (id, mut battle, wire) = flight_battle_with_teams(0.0, &[1, 2, 2, 1, 2, 2, 1]);
            let shooter = &mut battle.players.get_mut(&SHOOTER).unwrap().tank;
            let profile = shooter.performance.as_mut().unwrap();
            profile.artillery = artillery;
            if explosive {
                let shell = profile.gun.shell_ballistics.get_mut(&10).unwrap();
                shell.kind = ShellKind::HighExplosive {
                    shield_penetration: false,
                    obstacle_penetration: false,
                };
                shell.explosive = Some(ExplosiveShell {
                    explosion_radius: 2.0,
                    artillery_radius: 2.0,
                    ..Default::default()
                });
            }
            if !vehicle_hit {
                shooter.aim_at(Aim::HullAngles {
                    yaw: 0.0,
                    pitch: 0.4,
                });
                shooter.advance_gun(1.0);
            }
            let hidden = battle.players.get_mut(&far).unwrap();
            let position = Vec3::new(1000.0, 0.0, 50.0);
            hidden
                .tank
                .sync_physics(position, Vec3::ZERO, 0.0, 0.0, true);
            hidden.vehicle.position = position;
            hidden.visible_vehicles.clear();
            hidden.tank.health = 0;
            let allied = battle.players.get_mut(&far_ally).unwrap();
            allied
                .tank
                .sync_physics(position + Vec3::X * 5.0, Vec3::ZERO, 0.0, 0.0, true);
            allied.vehicle.position = allied.tank.position;
            battle.players.get_mut(&loading).unwrap().entered = false;
            let mut delivery = ImpactDelivery::default();
            let mut official = referee(id, &wire, &mut battle, &mut delivery);
            official.attempts_to(launch_from_control);
            assert!(official.asks(feedback).enemy_artillery_impacts.is_empty());
            official.attempts_to(advance_shells_to(
                official.asks(battle_start) + Duration::from_secs(1),
            ));
            if artillery {
                let recipients: HashSet<_> = delivery
                    .enemy_artillery_impacts
                    .iter()
                    .map(|(peer, _)| *peer)
                    .collect();
                assert_eq!(recipients, [VICTIM, NEARBY_VICTIM, far].into());
                assert_eq!(delivery.enemy_artillery_impacts.len(), recipients.len());
                let expected = if vehicle_hit {
                    delivery.stop_endpoints[0]
                } else {
                    delivery.ground_impacts[0]
                };
                assert!(
                    delivery
                        .enemy_artillery_impacts
                        .iter()
                        .all(|(_, point)| point.abs_diff_eq(expected, 0.001))
                );
                assert!(!delivery.tracer_recipients.contains(&far));
                assert!(!delivery.scene_impact_recipients.contains(&far));
                assert!(!delivery.tracer_recipients.contains(&far_ally));
                assert!(!delivery.scene_impact_recipients.contains(&far_ally));
                if !vehicle_hit {
                    assert!(delivery.scene_impact_recipients.contains(&ally));
                    assert!(delivery.scene_impact_recipients.contains(&VICTIM));
                }
            } else {
                assert!(delivery.enemy_artillery_impacts.is_empty());
            }
        });
        let shot = spans.iter().find(|s| s.name == "battles.shot").unwrap();
        let marker_spans: Vec<_> = spans
            .iter()
            .filter(|s| s.name == "test.artillery_marker_delivery")
            .collect();
        if artillery {
            assert_eq!(field(shot, "output.artillery_marker.recipients"), "3");
            assert_eq!(marker_spans.len(), 3);
            assert!(
                marker_spans
                    .iter()
                    .all(|span| span.parent_span_id == shot.span_context.span_id())
            );
        } else {
            assert!(marker_spans.is_empty());
        }
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with Himmelsdorf scenery"]
fn himmelsdorf_ap_replay_reproduces_the_vehicle_and_scene_minimap_markers() {
    for (start, velocity, endpoint, vehicle) in [
        (
            Vec3::new(37.959846, 9.035915, -271.80255),
            Vec3::new(231.61932, 85.57263, 341.1766),
            Vec3::new(268.2496, 46.6481, 67.4156),
            true,
        ),
        (
            Vec3::new(38.42163, 8.885659, -275.16364),
            Vec3::new(262.46924, 92.095055, 316.27368),
            Vec3::new(279.765, 52.94832, 15.653563),
            false,
        ),
    ] {
        let (id, mut battle, wire) = replay_shots::replay_battle(
            ("spaces/04_himmelsdorf", 4),
            start,
            velocity,
            96.0,
            203.0,
            2,
        );
        battle
            .players
            .get_mut(&SHOOTER)
            .unwrap()
            .tank
            .performance
            .as_mut()
            .unwrap()
            .artillery = true;
        if vehicle {
            battle.players.get_mut(&VICTIM).unwrap().tank.position = endpoint;
            mount_test_plate(
                &mut battle,
                VICTIM,
                1,
                endpoint,
                -velocity.normalize(),
                false,
            );
        }
        let mut delivery = ImpactDelivery::default();
        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        official.attempts_to(launch_from_control);
        let launch = official.asks(battle_start);
        for tick in 1..=15 {
            official.attempts_to(advance_shells_to(launch + TICK * tick));
        }
        let [(VICTIM, marker)] = delivery.enemy_artillery_impacts.as_slice() else {
            panic!("expected one enemy minimap marker")
        };
        assert!(
            marker.distance(endpoint) < 0.1,
            "recorded {endpoint}, computed {marker}"
        );
        if vehicle {
            assert_eq!(delivery.stop_endpoints, [*marker]);
        } else {
            assert_eq!(delivery.ground_impacts, [*marker]);
        }
    }
}

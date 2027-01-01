use super::*;

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn protected_ap_ricochet_and_zero_damage_he_have_distinct_feedback() {
    for (ally, screen) in [(true, false), (false, false), (false, true)] {
        let spans = record_flight(|| {
            let team = if ally { 1 } else { 2 };
            let (id, mut battle, wire) = flight_battle_with_teams(0.0, &[1, team, 2]);
            let shooter = &mut battle.players.get_mut(&SHOOTER).unwrap().tank;
            let ray = shooter.gun_ray();
            let gun = &mut shooter.performance.as_mut().unwrap().gun;
            let shell = gun.shell_ballistics.get_mut(&10).unwrap();
            shell.penetration_mm = [1.0; 2];
            shell.ricochet_cos = 0.99;
            shell.trace_ricochet = true;
            if !ally {
                shell.kind = ShellKind::HighExplosive {
                    shield_penetration: true,
                    obstacle_penetration: true,
                };
                shell.explosive = Some(ExplosiveShell::default());
                gun.shell_effects.insert(
                    10,
                    ShellEffects {
                        kind: 1,
                        ..Default::default()
                    },
                );
            }
            mount_test_plate(
                &mut battle,
                VICTIM,
                1,
                ray.origin + Vec3::Z * 30.0,
                Vec3::new(0.8, 0.0, -0.6),
                true,
            );
            if ally {
                use wot_shared_kernel::{ArmorDevice, Device};
                mount_test_plate(
                    &mut battle,
                    VICTIM,
                    0,
                    ray.origin + Vec3::Z * 29.99,
                    Vec3::NEG_Z,
                    false,
                );
                let chassis = battle
                    .players
                    .get_mut(&VICTIM)
                    .unwrap()
                    .tank
                    .performance
                    .as_mut()
                    .unwrap()
                    .armor[0]
                    .as_mut()
                    .unwrap();
                for triangle in &mut Arc::get_mut(&mut chassis.mesh).unwrap().triangles {
                    triangle.plate.damage_factor = 0.0;
                    triangle.plate.thickness_mm = 0.1;
                    triangle.plate.once = true;
                    triangle.plate.device = Some(ArmorDevice {
                        device: Device::TrackLeft,
                        projectile_chance: 1.0,
                        explosion_chance: 1.0,
                        can_ignite_engine: false,
                        health: None,
                    });
                }
            } else if screen {
                let mesh = &mut battle
                    .players
                    .get_mut(&VICTIM)
                    .unwrap()
                    .tank
                    .performance
                    .as_mut()
                    .unwrap()
                    .armor[1]
                    .as_mut()
                    .unwrap()
                    .mesh;
                for triangle in &mut Arc::get_mut(mesh).unwrap().triangles {
                    triangle.plate.damage_factor = 0.0;
                }
            }
            let mut delivery = ImpactDelivery::default();
            let mut official = referee(id, &wire, &mut battle, &mut delivery);
            official.attempts_to(launch_from_control);
            official.attempts_to(advance_shells_to(
                official.asks(battle_start) + Duration::from_secs(1),
            ));
            assert_eq!(official.asks(health_of(VICTIM)), 100);
            assert!(official.asks(feedback).health_changes.is_empty());
            assert!(official.asks(feedback).feedback_events.is_empty());
            assert_eq!(delivery.damage_logs, 0);
            assert_eq!(delivery.stops.len(), 1);
            assert!(delivery.tracers.iter().all(|(_, reflected, _)| !reflected));
            let [(SHOOTER, result)] = delivery.shot_results.as_slice() else {
                panic!("expected one shooter result");
            };
            assert_eq!(result.vehicleID, 22);
            let flags = match (ally, screen) {
                (true, _) => 0x0010_0160,
                (false, true) => 0x0010_0080,
                _ => 0x0010_0020,
            };
            assert_eq!(result.hitFlags, flags);
            let (_, args) = delivery
                .impacts
                .iter()
                .find(|(peer, _)| *peer == VICTIM)
                .unwrap();
            assert_eq!(args[4], ScriptValue::Int32(0));
            assert_eq!(args[6], ScriptValue::UInt8(u8::from(screen)));
            let ScriptValue::Seq(points) = &args[1] else {
                panic!("expected impact points")
            };
            let effects: Vec<_> = points
                .iter()
                .map(|point| {
                    let ScriptValue::Dict(point) = point else {
                        panic!("expected an impact point")
                    };
                    let ScriptValue::UInt64(segment) = point["segment"] else {
                        panic!("expected hit segment")
                    };
                    let ScriptValue::UInt32(params) = point["params"] else {
                        panic!("expected hit parameters")
                    };
                    (segment as u8, params & 0xf)
                })
                .collect();
            if ally {
                assert_eq!(effects, [(0, 0), (1, 2)]);
            } else {
                assert_eq!(effects, [(3, 3)]);
            }
            if ally {
                assert!(matches!(
                    delivery.indicators.as_slice(),
                    [(
                        VICTIM,
                        AvatarUpdate::HitDirection {
                            damage: 10,
                            blocked: true,
                            explosive: false,
                            ..
                        }
                    )]
                ));
            } else {
                assert!(delivery.indicators.is_empty());
            }
        });
        let shot = spans
            .iter()
            .find(|span| span.name == "battles.shot")
            .unwrap();
        let armor = spans
            .iter()
            .find(|span| span.name == "battles.resolve_armor")
            .unwrap();
        assert_eq!(armor.parent_span_id, shot.span_context.span_id());
        assert_eq!(
            field(armor, "output.outcome"),
            if ally {
                "ricochet"
            } else if screen {
                "screen_blocked"
            } else {
                "armor_blocked"
            }
        );
        assert_eq!(field(shot, "output.damage"), "0");
        assert!(
            spans
                .iter()
                .any(|span| span.name == "test.shot_result_delivery"
                    && span.parent_span_id == shot.span_context.span_id())
        );
        if ally {
            assert_eq!(field(shot, "output.outcome"), "friendly_fire_disabled");
            assert_eq!(field(shot, "output.hit_direction.blocked"), "true");
        }
    }
}

fn artillery_stun() -> ShellStun {
    ShellStun {
        radius: 6.0,
        duration: 8.0,
        guaranteed: 0.5,
        damage_coefficient: 0.5,
        minimum: 1.0,
        turret_traverse: 0.6,
        view_range: 0.75,
        guaranteed_effect: 0.75,
        damage_effect_coefficient: 0.25,
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn damaging_he_nonpenetration_sends_one_direct_result_with_resisted_and_damaged_points() {
    for (artillery, stun, existing_stun, damage, outcome) in [
        (false, false, false, 6, "spall"),
        (true, false, false, 5, "direct_blast"),
        (true, true, false, 5, "direct_blast"),
        (true, true, true, 5, "direct_blast"),
    ] {
        let flags = 0x0010_2020 | (u32::from(stun && !existing_stun) << 22);
        let spans = record_flight(|| {
            let (id, mut battle, wire) = flight_battle(0.0);
            let tank = &mut battle.players.get_mut(&SHOOTER).unwrap().tank;
            let gun = &mut tank.performance.as_mut().unwrap().gun;
            gun.shell_effects.insert(
                10,
                ShellEffects {
                    kind: 1,
                    caliber_mm: 105.0,
                    ..Default::default()
                },
            );
            let shell = gun.shell_ballistics.get_mut(&10).unwrap();
            shell.kind = ShellKind::HighExplosive {
                shield_penetration: !artillery,
                obstacle_penetration: !artillery,
            };
            shell.penetration_mm = [1.0; 2];
            shell.explosive = Some(ExplosiveShell {
                artillery_radius: if artillery { 6.0 } else { 0.0 },
                splash_factor: 0.5,
                spall_damage: if artillery { [0.0; 2] } else { [66.0; 2] },
                stun: stun.then(artillery_stun),
                ..Default::default()
            });
            if existing_stun {
                battle.players.get_mut(&VICTIM).unwrap().pending_stun = Some((
                    battle.started_at + Duration::from_secs(30),
                    tracing::Span::current(),
                ));
            }

            let mut delivery = ImpactDelivery::default();
            let mut official = referee(id, &wire, &mut battle, &mut delivery);
            official.attempts_to(launch_from_control);
            official.attempts_to(advance_shells_to(
                official.asks(battle_start) + Duration::from_secs(1),
            ));
            let victim = &battle.players[&VICTIM];
            assert_eq!(victim.tank.health, 100 - damage);
            let [(SHOOTER, result)] = delivery.shot_results.as_slice() else {
                panic!("expected one direct HE result")
            };
            assert_eq!(result.vehicleID, victim.vehicle.entity_id);
            assert_eq!(result.hitFlags, flags);
            assert_eq!(delivery.damage_logs, 2);
            assert_eq!(delivery.health_changes, [victim.vehicle.entity_id; 2]);
            assert!(
                matches!(delivery.indicators.as_slice(), [(VICTIM, AvatarUpdate::HitDirection {
                damage: amount, blocked: false, explosive: true, criticals: 0, ..
            })] if *amount == damage as u16)
            );
            assert_eq!(delivery.impacts.len(), 2);
            for (_, args) in &delivery.impacts {
                assert_eq!(args[4], ScriptValue::Int32(i32::from(damage)));
                let ScriptValue::Seq(points) = &args[1] else {
                    panic!("expected HE hit points")
                };
                let [ScriptValue::Dict(resisted), ScriptValue::Dict(damaged)] = points.as_slice()
                else {
                    panic!("expected resisted and damaged points")
                };
                let (ScriptValue::UInt64(first), ScriptValue::UInt64(second)) =
                    (&resisted["segment"], &damaged["segment"])
                else {
                    panic!("expected packed segments")
                };
                assert_eq!((*first as u8, *second as u8), (3, 4));
                assert_eq!(first >> 8, second >> 8);
                assert_eq!(resisted["params"], ScriptValue::UInt32(0x0004_1a13));
                assert_eq!(damaged["params"], resisted["params"]);
            }
        });
        let shot = spans.iter().find(|s| s.name == "battles.shot").unwrap();
        assert_eq!(field(shot, "output.outcome"), outcome);
        assert_eq!(
            field(shot, "output.shot.direct_hit_flags"),
            flags.to_string()
        );
        assert_eq!(field(shot, "output.damage"), damage.to_string());
        assert_eq!(field(shot, "output.hit_direction.blocked"), "false");
        assert!(
            spans.iter().any(|s| s.name == "test.impact_delivery"
                && s.parent_span_id == shot.span_context.span_id())
        );
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn direct_artillery_stun_follows_a_protected_teammate_through_a_swept_hit() {
    for (stuns, mesh, visible) in [
        (true, true, true),
        (false, true, true),
        (true, false, true),
        (true, true, false),
    ] {
        let spans = record_flight(|| {
            let (id, mut battle, wire) = flight_battle_with_teams(-30.0, &[1, 1, 2]);
            let start = battle.started_at;
            let nearby = battle.players.get_mut(&NEARBY_VICTIM).unwrap();
            nearby.tank.position = Vec3::new(2.0, 0.0, 29.5);
            nearby.vehicle.position = nearby.tank.position;
            let victim = battle.players.get_mut(&VICTIM).unwrap();
            victim.visible_vehicles = [victim.vehicle.entity_id].into();
            if !mesh {
                victim.tank.performance.as_mut().unwrap().armor = Default::default();
            }
            let entity = victim.vehicle.entity_id;
            let shooter = battle.players.get_mut(&SHOOTER).unwrap();
            if !visible {
                shooter.visible_vehicles.remove(&entity);
            }
            let shooter = &mut shooter.tank;
            let shell = shooter
                .performance
                .as_mut()
                .unwrap()
                .gun
                .shell_ballistics
                .get_mut(&10)
                .unwrap();
            shell.kind = ShellKind::HighExplosive {
                shield_penetration: false,
                obstacle_penetration: false,
            };
            shell.explosive = Some(ExplosiveShell {
                artillery_radius: 6.0,
                splash_factor: 1.0,
                edge_factor: 1.0,
                stun: stuns.then(artillery_stun),
                ..Default::default()
            });

            let mut delivery = ImpactDelivery::default();
            let mut official = referee(id, &wire, &mut battle, &mut delivery);
            official.attempts_to(launch_from_control);
            official.attempts_to(advance_shells_to(start + Duration::from_millis(245)));
            official.attempts_to(move_target_to(30.0));
            official.attempts_to(advance_shells_to(start + Duration::from_millis(345)));
            let ally = &battle.players[&VICTIM];
            assert_eq!(ally.tank.health, 100);
            let ally_id = ally.vehicle.entity_id;
            let enemy = &battle.players[&NEARBY_VICTIM];
            assert!(enemy.tank.health < 100);
            assert_eq!(enemy.pending_stun.is_some(), stuns);
            assert_eq!(ally.pending_stun.is_some(), stuns);
            let score = &battle.players[&SHOOTER].score;
            assert_eq!(
                (
                    score.direct_hits,
                    score.direct_team_hits,
                    score.explosion_hits
                ),
                (1, 1, 1)
            );
            assert_eq!(
                (score.stun_num, score.stunned),
                (u32::from(stuns), u32::from(stuns))
            );
            assert_eq!(score.damage_dealt, (100 - enemy.tank.health) as u32);
            assert_eq!(score.stun_duration > 0.0, stuns);
            assert!(!delivery.health_changes.contains(&ally_id));
            assert!(matches!(delivery.indicators.as_slice(),
                [(NEARBY_VICTIM, AvatarUpdate::HitDirection { damage, explosive: true, blocked: false, attacker: 12, victim: 32, yaw, .. })]
                if *damage == (100 - enemy.tank.health) as u16 && yaw.abs() < 0.0001));
            let mut expected = vec!["stopTracer", "showShotResults"];
            if visible {
                expected.push("showDamageFromShot");
            }
            expected.push("showDamageFromExplosion");
            assert_eq!(delivery.shooter_impact_order, expected);
            let shot_results = |entity| {
                delivery
                    .shot_results
                    .iter()
                    .filter_map(|(peer, result)| {
                        assert_eq!(*peer, SHOOTER);
                        (result.vehicleID == entity).then_some(result.hitFlags)
                    })
                    .collect::<Vec<_>>()
            };
            let stun_flag = u32::from(stuns) << 22;
            let ally_results = shot_results(ally_id);
            if visible {
                let [flags] = ally_results.as_slice() else {
                    panic!("expected one direct ally result")
                };
                assert_eq!(flags & 0x0070_2010, 0x0010_0000 | stun_flag);
            } else {
                assert!(ally_results.is_empty());
            }
            assert_eq!(
                shot_results(enemy.vehicle.entity_id),
                [0x0020_2000 | stun_flag]
            );

            let (_, schema) = wire.dispatch.entity_from_name("Vehicle").unwrap();
            let index = schema
                .properties
                .iter()
                .position(|p| p.name.as_ref() == "stunInfo")
                .unwrap() as u8;
            let wire_deadlines = |delivery: &ImpactDelivery| {
                delivery
                    .track_updates
                    .iter()
                    .filter(|(peer, kind, bytes)| {
                        *peer == VICTIM
                            && *kind == ArenaEntityProperties::ID
                            && bytes.starts_with(&[1, index])
                    })
                    .map(|(_, _, bytes)| f64::from_le_bytes(bytes[2..].try_into().unwrap()))
                    .collect::<Vec<_>>()
            };
            if let Some((deadline, _)) = &ally.pending_stun {
                let seconds = deadline.duration_since(start).as_secs_f64();
                if mesh {
                    assert!((seconds - 4.295).abs() < 0.001);
                } else {
                    assert!((4.245..=4.345).contains(&seconds));
                }
                assert_eq!(wire_deadlines(&delivery), [seconds]);
                battle.expire_stuns(&mut delivery, &wire, start + Duration::from_secs(10));
                assert_eq!(wire_deadlines(&delivery), [seconds, 0.0]);
            } else {
                assert!(wire_deadlines(&delivery).is_empty());
            }
        });
        let explosion = spans
            .iter()
            .find(|s| s.name == "battles.explosion")
            .unwrap();
        let shot = spans.iter().find(|s| s.name == "battles.shot").unwrap();
        assert_eq!(explosion.parent_span_id, shot.span_context.span_id());
        assert!(spans.iter().any(|s| s.name == "test.hit_direction_delivery"
            && s.parent_span_id == explosion.span_context.span_id()));
        let deliveries = spans
            .iter()
            .filter(|s| s.name == "test.shot_result_delivery")
            .collect::<Vec<_>>();
        let [result] = deliveries.as_slice() else {
            panic!("expected one shot-results callback for this explosion")
        };
        assert_eq!(result.parent_span_id, shot.span_context.span_id());
        let visible_targets = if visible { "2" } else { "1" };
        assert_eq!(field(result, "targets"), visible_targets);
        assert_eq!(
            field(explosion, "output.explosion.shooter_results"),
            visible_targets
        );
        assert_eq!(
            field(explosion, "input.explosion.direct_target_entity_id"),
            "22"
        );
        assert_eq!(
            field(explosion, "input.explosion.has_stun"),
            stuns.to_string()
        );
        assert_eq!(field(explosion, "input.battle.friendly_fire"), "false");
        assert_eq!(
            field(explosion, "output.explosion.stunned"),
            if stuns { "2" } else { "0" }
        );
        assert_eq!(
            field(explosion, "output.explosion.targets"),
            if stuns { "2" } else { "1" }
        );
        if stuns {
            assert!(spans.iter().any(|s| s.name == "test.track_delivery"
                && s.parent_span_id == explosion.span_context.span_id()));
        }
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn he_passes_through_only_a_living_protected_teammates_gun() {
    for (friendly_fire, wreck, target, outcome) in [
        (false, false, "32", "penetrated"),
        (true, false, "22", "screen_blocked"),
        (false, true, "22", "wreck_impact"),
    ] {
        let spans = record_flight(|| {
            let (id, mut battle, wire) = flight_battle_with_teams(-4.0, &[1, 1, 2]);
            battle.parameters.friendly_fire = friendly_fire;
            let shooter = &mut battle.players.get_mut(&SHOOTER).unwrap().tank;
            let ray = shooter.gun_ray();
            let shell = shooter
                .performance
                .as_mut()
                .unwrap()
                .gun
                .shell_ballistics
                .get_mut(&10)
                .unwrap();
            shell.kind = ShellKind::HighExplosive {
                shield_penetration: false,
                obstacle_penetration: false,
            };
            shell.explosive = Some(ExplosiveShell::default());
            mount_test_plate(
                &mut battle,
                VICTIM,
                3,
                ray.origin + Vec3::Z * 30.0,
                Vec3::NEG_Z,
                false,
            );
            let ally = &mut battle.players.get_mut(&VICTIM).unwrap().tank;
            let gun = ally.performance.as_mut().unwrap().armor[3]
                .as_mut()
                .unwrap();
            for triangle in &mut Arc::get_mut(&mut gun.mesh).unwrap().triangles {
                triangle.plate.damage_factor = 0.0;
            }
            if wreck {
                ally.health = 0;
            }
            mount_test_plate(
                &mut battle,
                NEARBY_VICTIM,
                1,
                ray.origin + Vec3::Z * 40.0,
                Vec3::NEG_Z,
                false,
            );
            let mut delivery = ImpactDelivery::default();
            let mut official = referee(id, &wire, &mut battle, &mut delivery);
            official.attempts_to(launch_from_control);
            let start = official.asks(battle_start);
            official.attempts_to(advance_shells_to(start + Duration::from_millis(350)));
            let bypasses_gun = !friendly_fire && !wreck;
            assert_eq!(official.asks(feedback).stops.is_empty(), bypasses_gun);
            assert_eq!(official.asks(feedback).impacts.is_empty(), bypasses_gun);
            official.attempts_to(advance_shells_to(start + Duration::from_millis(450)));
            assert_eq!(official.asks(feedback).stops.len(), 1);
            assert_eq!(
                official.asks(health_of(VICTIM)),
                if wreck { 0 } else { 100 }
            );
            assert_eq!(
                official.asks(health_of(NEARBY_VICTIM)),
                if bypasses_gun { 90 } else { 100 }
            );
        });
        let shot = spans
            .iter()
            .find(|span| span.name == "battles.shot")
            .unwrap();
        assert_eq!(field(shot, "output.target.entity_id"), target);
        assert_eq!(field(shot, "output.outcome"), outcome);
        assert!(spans.iter().any(|span| span.name == "test.impact_delivery"
            && span.parent_span_id == shot.span_context.span_id()));
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn a_shell_piercing_a_gun_and_turret_reports_both_contacts_to_visible_witnesses() {
    use wot_shared_kernel::{ArmorDevice, Device};
    let hidden_witness = ParticipantId(4);
    for device_damaged in [false, true] {
        let expected_flags = if device_damaged {
            0x0010_0550
        } else {
            0x0010_0150
        };
        let spans = record_flight(|| {
            let (id, mut battle, wire) = flight_battle_with_teams(0.0, &[1, 2, 1, 2]);
            battle
                .players
                .get_mut(&hidden_witness)
                .unwrap()
                .visible_vehicles
                .remove(&22);
            let ray = battle.players[&SHOOTER].tank.gun_ray();
            battle
                .players
                .get_mut(&VICTIM)
                .unwrap()
                .tank
                .performance
                .as_mut()
                .unwrap()
                .armor = Default::default();
            for (part, distance) in [(3, 29.99), (2, 30.0)] {
                mount_test_plate(
                    &mut battle,
                    VICTIM,
                    part,
                    ray.origin + ray.direction * distance,
                    -ray.direction,
                    false,
                );
            }
            let gun = battle
                .players
                .get_mut(&VICTIM)
                .unwrap()
                .tank
                .performance
                .as_mut()
                .unwrap()
                .armor[3]
                .as_mut()
                .unwrap();
            for triangle in &mut Arc::get_mut(&mut gun.mesh).unwrap().triangles {
                triangle.plate.damage_factor = 0.0;
                triangle.plate.once = true;
                triangle.plate.thickness_mm = 1.0;
                triangle.plate.device = Some(ArmorDevice {
                    device: Device::Gun,
                    projectile_chance: 0.0,
                    explosion_chance: 0.0,
                    can_ignite_engine: false,
                    health: None,
                });
            }
            if device_damaged {
                let turret = battle
                    .players
                    .get_mut(&VICTIM)
                    .unwrap()
                    .tank
                    .performance
                    .as_mut()
                    .unwrap()
                    .armor[2]
                    .as_mut()
                    .unwrap();
                for triangle in &mut Arc::get_mut(&mut turret.mesh).unwrap().triangles {
                    triangle.plate.device = Some(ArmorDevice {
                        device: Device::Optics,
                        projectile_chance: 1.0,
                        explosion_chance: 0.0,
                        can_ignite_engine: false,
                        health: Some(wot_shared_kernel::DeviceHealth {
                            maximum: 100,
                            repaired: 50,
                            fire_chance: 0.0,
                            repair_seconds: 10.0,
                        }),
                    });
                }
                battle
                    .players
                    .get_mut(&SHOOTER)
                    .unwrap()
                    .tank
                    .performance
                    .as_mut()
                    .unwrap()
                    .gun
                    .shell_ballistics
                    .get_mut(&10)
                    .unwrap()
                    .device_damage = [55.0; 2];
            }
            let mut delivery = ImpactDelivery::default();
            let mut official = referee(id, &wire, &mut battle, &mut delivery);
            official.attempts_to(launch_from_control);
            official.attempts_to(advance_shells_to(
                official.asks(battle_start) + Duration::from_secs(1),
            ));
            let [(SHOOTER, result)] = delivery.shot_results.as_slice() else {
                panic!("expected one shooter result")
            };
            assert_eq!((result.vehicleID, result.hitFlags), (22, expected_flags));
            assert_eq!(battle.players[&VICTIM].tank.health, 90);
            let recipients: std::collections::HashSet<_> =
                delivery.impacts.iter().map(|(peer, _)| *peer).collect();
            assert_eq!(recipients, [SHOOTER, VICTIM, NEARBY_VICTIM].into());
            for (_, args) in &delivery.impacts {
                let ScriptValue::Seq(points) = &args[1] else {
                    panic!("expected gun and turret points")
                };
                let effects = points
                    .iter()
                    .map(|point| {
                        let ScriptValue::Dict(fields) = point else {
                            panic!("missing fields")
                        };
                        let ScriptValue::UInt64(segment) = fields["segment"] else {
                            panic!("missing segment")
                        };
                        let ScriptValue::UInt32(params) = fields["params"] else {
                            panic!("missing params")
                        };
                        ((segment >> 8) as u8, segment as u8, params & 0xf)
                    })
                    .collect::<Vec<_>>();
                assert_eq!(
                    effects,
                    [(3, 0, 0), (2, if device_damaged { 6 } else { 4 }, 4)]
                );
            }
            assert!(matches!(
                delivery.indicators.as_slice(),
                [(VICTIM, AvatarUpdate::HitDirection { damage: 10, .. })]
            ));
            assert_eq!(delivery.damage_logs, 2);
        });
        let shot = spans.iter().find(|s| s.name == "battles.shot").unwrap();
        assert_eq!(
            field(shot, "output.shot.direct_hit_flags"),
            expected_flags.to_string()
        );
        assert_eq!(
            spans
                .iter()
                .filter(|s| s.name == "test.impact_delivery"
                    && s.parent_span_id == shot.span_context.span_id())
                .count(),
            3
        );
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn the_drivers_critical_indicator_names_the_module_or_injured_crew_role() {
    use wot_shared_kernel::{Device, DeviceHealth};
    for (device, flag) in [
        (Some(Device::Gun), 1 << 17),
        (Some(Device::Radio), 1 << 3),
        (None, 1 << 28),
    ] {
        let spans = record_flight(|| {
            let (id, mut battle, wire) = engine_fire_battle();
            let device = device.unwrap_or_else(|| {
                let (&loader, _) = wire
                    .crew_extras
                    .iter()
                    .find(|(_, extra)| extra.injury_flag == 1 << 28)
                    .expect("loader collision material");
                Device::Crew(loader)
            });
            let profile = battle
                .players
                .get_mut(&VICTIM)
                .unwrap()
                .tank
                .performance
                .as_mut()
                .unwrap();
            let mesh = Arc::get_mut(&mut profile.armor[1].as_mut().unwrap().mesh).unwrap();
            let compartment = mesh.engine_compartment.as_mut().unwrap();
            compartment.device.device = device;
            compartment.device.can_ignite_engine = false;
            profile.device_health.insert(
                device,
                DeviceHealth {
                    maximum: if device == Device::Radio { 80 } else { 40 },
                    repaired: 35,
                    fire_chance: 0.0,
                    repair_seconds: 10.0,
                },
            );
            let mut delivery = ImpactDelivery::default();
            let mut official = referee(id, &wire, &mut battle, &mut delivery);
            official.attempts_to(launch_from_control);
            official.attempts_to(advance_shells_to(
                official.asks(battle_start) + Duration::from_secs(1),
            ));
            let [(SHOOTER, result)] = delivery.shot_results.as_slice() else {
                panic!("expected direct shot result")
            };
            let expected = 0x0010_0510 | if device == Device::Gun { 1 << 12 } else { 0 };
            assert_eq!(result.hitFlags, expected);
            let expected_effect = if device == Device::Radio { 6 } else { 5 };
            for (_, args) in &delivery.impacts {
                let ScriptValue::Seq(points) = &args[1] else {
                    panic!("missing hit points")
                };
                let Some(ScriptValue::Dict(point)) = points.last() else {
                    panic!("missing final hit point")
                };
                let ScriptValue::UInt64(segment) = point["segment"] else {
                    panic!("missing segment")
                };
                assert_eq!(segment as u8, expected_effect);
                assert_eq!(point["params"].as_i64().unwrap() & 0xf, 4);
            }

            assert!(
                matches!(delivery.indicators.as_slice(), [(VICTIM, AvatarUpdate::HitDirection { criticals, .. })] if *criticals == flag)
            );
        });
        let shot = spans.iter().find(|s| s.name == "battles.shot").unwrap();
        assert_eq!(
            field(shot, "output.hit_direction.critical_flags"),
            flag.to_string()
        );
        assert!(spans.iter().any(|s| s.name == "test.hit_direction_delivery"
            && s.parent_span_id == shot.span_context.span_id()));
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn a_blocked_device_sets_its_own_shooter_flag_after_screen_or_hull_penetration() {
    use wot_shared_kernel::{ArmorDevice, Device, DeviceHealth};
    for internal in [false, true] {
        let expected_flags = if internal { 0x0010_0710 } else { 0x0010_0240 };
        let spans = record_flight(|| {
            let (id, mut battle, wire) = flight_battle(0.0);
            let shooter = &mut battle.players.get_mut(&SHOOTER).unwrap().tank;
            let ray = shooter.gun_ray();
            let gun = &mut shooter.performance.as_mut().unwrap().gun;
            gun.shell_damage.insert(10, 432);
            let shell = gun.shell_ballistics.get_mut(&10).unwrap();
            shell.far_damage = 432.0;
            shell.device_damage = [100.0; 2];
            let victim = &mut battle.players.get_mut(&VICTIM).unwrap().tank;
            victim.health = 1400;
            victim.max_health = 1400;
            victim.performance.as_mut().unwrap().armor = Default::default();
            let struck_part = if internal { 2 } else { 1 };
            for (part, distance) in [(struck_part, 29.99), (0, 30.0)] {
                mount_test_plate(
                    &mut battle,
                    VICTIM,
                    part,
                    ray.origin + ray.direction * distance,
                    -ray.direction,
                    false,
                );
            }
            let armor = &mut battle
                .players
                .get_mut(&VICTIM)
                .unwrap()
                .tank
                .performance
                .as_mut()
                .unwrap()
                .armor;
            for (part, device, thickness, damage_factor) in [
                (
                    struck_part,
                    internal.then_some(Device::Optics),
                    10.0,
                    f32::from(internal),
                ),
                (
                    0,
                    Some(if internal {
                        Device::Radio
                    } else {
                        Device::TrackLeft
                    }),
                    150.0,
                    0.0,
                ),
            ] {
                let mesh = Arc::get_mut(&mut armor[part].as_mut().unwrap().mesh).unwrap();
                for face in &mut mesh.triangles {
                    face.plate.damage_factor = damage_factor;
                    face.plate.thickness_mm = thickness;
                    face.plate.once = true;
                    face.plate.device = device.map(|device| ArmorDevice {
                        device,
                        projectile_chance: 1.0,
                        explosion_chance: 1.0,
                        can_ignite_engine: false,
                        health: Some(DeviceHealth {
                            maximum: 100,
                            repaired: 50,
                            repair_seconds: 10.0,
                            fire_chance: 0.0,
                        }),
                    });
                }
            }
            let mut delivery = ImpactDelivery::default();
            let mut official = referee(id, &wire, &mut battle, &mut delivery);
            official.attempts_to(launch_from_control);
            official.attempts_to(advance_shells_to(
                official.asks(battle_start) + Duration::from_secs(1),
            ));
            let [(SHOOTER, result)] = delivery.shot_results.as_slice() else {
                panic!("expected one private result")
            };
            assert_eq!(result.hitFlags, expected_flags);
            let (_, args) = delivery
                .impacts
                .iter()
                .find(|(peer, _)| *peer == VICTIM)
                .unwrap();
            let ScriptValue::Seq(points) = &args[1] else {
                panic!("expected native hit points")
            };
            let contact_points: Vec<_> = points
                .iter()
                .map(|point| {
                    let ScriptValue::Dict(fields) = point else {
                        panic!("expected hit fields")
                    };
                    let ScriptValue::UInt64(segment) = fields["segment"] else {
                        panic!("expected packed hit")
                    };
                    ((segment >> 8) as u8, segment as u8)
                })
                .collect();
            let expected_points: &[(u8, u8)] = if internal {
                &[(2, 5)]
            } else {
                &[(1, 0), (0, 3)]
            };
            assert_eq!(contact_points, expected_points);
            assert_eq!(args[4], ScriptValue::Int32(if internal { 432 } else { 0 }));
        });
        let shot = spans.iter().find(|s| s.name == "battles.shot").unwrap();
        assert_eq!(
            field(shot, "output.shot.direct_hit_flags"),
            expected_flags.to_string()
        );
        assert!(spans.iter().any(|s| s.name == "test.shot_result_delivery"
            && s.parent_span_id == shot.span_context.span_id()));
    }
}

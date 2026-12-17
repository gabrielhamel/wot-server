use super::*;
use crate::domain::{armor::ImpactArmor, devices::DeviceDamage, vehicle::Aim};
use wot_shared_kernel::{ArmorDevice, Device, DeviceHealth};

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn nonpenetrating_explosions_limit_new_crew_injuries_per_hit() {
    use crate::domain::{armor::ImpactSegment, devices::DeviceStrike};

    let (_, mut battle, _) = flight_battle(0.0);
    let now = battle.started_at;
    let victim = battle.players.get_mut(&VICTIM).unwrap();
    victim.crew_size = 3;
    let crew_hit = |role, explosive| {
        Some(DeviceStrike {
            explosion: explosive,
            device: Device::Crew(role),
            can_ignite_engine: false,
            health: None,
            damage: 1,
            impact: ImpactSegment {
                part: 1,
                start: [0; 3],
                end: [0; 3],
            },
        })
    };
    let strikes = [crew_hit(1, true), crew_hit(2, true), crew_hit(3, true)];
    let cause = tracing::Span::current();
    let mut crew = Actor::named("Crew under splash damage").who_can(victim);
    let first = crew
        .attempts_to(|victim| victim.apply_projectile_criticals(&strikes, true, 12, now, &cause));
    assert_eq!(first.injured_crew, [1, 2]);
    let second = crew
        .attempts_to(|victim| victim.apply_projectile_criticals(&strikes, true, 12, now, &cause));
    assert_eq!(second.injured_crew, [3]);
    let shooter = battle.players.get_mut(&SHOOTER).unwrap();
    shooter.crew_size = 3;
    let strikes = [crew_hit(1, true), crew_hit(2, true), crew_hit(3, true)];
    let mut crew = Actor::named("Crew under direct fire").who_can(shooter);
    let penetrating = crew.attempts_to(|shooter| {
        shooter.apply_projectile_criticals(&strikes, false, 22, now, &cause)
    });
    assert_eq!(penetrating.injured_crew, [1, 2, 3]);
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn ground_blast_can_critical_a_track_without_removing_hull_hp() {
    let spans = record_flight(|| {
        let (id, mut battle, wire) = flight_battle(0.0);
        let shooter = &mut battle.players.get_mut(&SHOOTER).unwrap().tank;
        let gun = &mut shooter.performance.as_mut().unwrap().gun;
        gun.shell_effects.insert(
            10,
            ShellEffects {
                kind: 1,
                caliber_mm: 155.0,
                ..Default::default()
            },
        );
        let shell = gun.shell_ballistics.get_mut(&10).unwrap();
        shell.caliber_mm = 155.0;
        shell.kind = ShellKind::HighExplosive {
            shield_penetration: false,
            obstacle_penetration: false,
        };
        shell.gravity = 20.0;
        shell.device_damage = [150.0; 2];
        shell.explosive = Some(ExplosiveShell {
            artillery_radius: 6.0,
            splash_factor: 0.5,
            edge_factor: 1.0,
            armor_absorption: 1.0,
            ..Default::default()
        });
        shooter.aim_at(Aim::HullAngles {
            yaw: 0.0,
            pitch: 0.4,
        });
        shooter.advance_gun(1.0);
        let victim = battle.players.get_mut(&VICTIM).unwrap();
        victim
            .tank
            .sync_physics(Vec3::new(2.0, 0.0, 3.0), Vec3::ZERO, 0.0, 0.0, true);
        let performance = victim.tank.performance.as_mut().unwrap();
        let hull = Arc::get_mut(&mut performance.armor[1].as_mut().unwrap().mesh).unwrap();
        let track_faces = hull.triangles.clone().into_iter().map(|mut face| {
            for point in &mut face.vertices {
                point.x -= 0.2;
            }
            face.material = 23;
            face.plate.damage_factor = 0.0;
            face.plate.thickness_mm = 10.0;
            face.plate.once = true;
            face.plate.device = Some(ArmorDevice {
                device: Device::TrackLeft,
                projectile_chance: 0.0,
                explosion_chance: 1.0,
                can_ignite_engine: false,
                health: None,
            });
            face
        });
        hull.bounds[0].x -= 0.2;
        hull.triangles.extend(track_faces);
        performance.device_health.insert(
            Device::TrackLeft,
            DeviceHealth {
                maximum: 100,
                repaired: 50,
                repair_seconds: 2.0,
                fire_chance: 0.0,
            },
        );
        victim.impact_armor = ImpactArmor::prepare(Some(performance));
        let mut delivery = ImpactDelivery::default();
        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        official.attempts_to(launch_from_control);
        official.attempts_to(advance_shells_to(
            official.asks(battle_start) + Duration::from_secs(1),
        ));
        let tank = &battle.players[&VICTIM].tank;
        assert_eq!(tank.health, 100);
        assert!(matches!(
            tank.condition.damage_state(Device::TrackLeft),
            Some(DeviceDamage::Critical)
        ));
        assert!(
            delivery
                .indicators
                .iter()
                .any(|(peer, event)| *peer == VICTIM
                    && matches!(
                        event,
                        AvatarUpdate::HitDirection {
                            damage: 0,
                            criticals: 0x10,
                            blocked: false,
                            explosive: true,
                            ..
                        }
                    ))
        );
        assert!(
            delivery
                .feedback_events
                .iter()
                .any(|(peer, event)| *peer == VICTIM && event.eventType == 9)
        );
        assert!(
            !delivery
                .feedback_events
                .iter()
                .any(|(peer, event)| *peer == VICTIM && event.eventType == 5)
        );
        assert!(!delivery.health_changes.contains(&22));
        assert_eq!(
            delivery.shooter_impact_order,
            [
                "showShotResults",
                "explodeProjectile",
                "showDamageFromExplosion"
            ]
        );
        assert!(
            delivery
                .shot_results
                .iter()
                .any(|(peer, hit)| *peer == SHOOTER
                    && hit.vehicleID == 22
                    && hit.hitFlags & (1 << 21) != 0)
        );
    });
    let command = spans
        .iter()
        .find(|span| span.name == "test.shoot_command")
        .unwrap();
    let shot = spans
        .iter()
        .find(|span| span.name == "battles.shot")
        .unwrap();
    let blast = spans
        .iter()
        .find(|span| span.name == "battles.explosion")
        .unwrap();
    assert_eq!(
        shot.span_context.trace_id(),
        command.span_context.trace_id()
    );
    assert_eq!(blast.parent_span_id, shot.span_context.span_id());
    assert_eq!(field(blast, "output.explosion.critical_hits"), "1");
    assert!(
        spans
            .iter()
            .any(|span| span.name == "test.hit_direction_delivery"
                && span.parent_span_id == blast.span_context.span_id())
    );
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn hesh_detonation_and_spall_reach_off_axis_devices_and_use_the_correct_protection() {
    for (penetrates, protected_direct, protected_indirect, reached) in [
        (true, false, true, true),
        (true, true, false, false),
        (false, true, false, true),
        (false, false, true, false),
    ] {
        let spans = record_flight(|| {
            let (id, mut battle, wire) = flight_battle(0.0);
            let shooter = &mut battle.players.get_mut(&SHOOTER).unwrap().tank;
            let ray = shooter.gun_ray();
            let gun = &mut shooter.performance.as_mut().unwrap().gun;
            gun.shell_damage.insert(10, 1771);
            gun.shell_effects.insert(
                10,
                ShellEffects {
                    kind: 1,
                    caliber_mm: 182.9,
                    ..Default::default()
                },
            );
            let shell = gun.shell_ballistics.get_mut(&10).unwrap();
            shell.caliber_mm = 182.9;
            shell.kind = ShellKind::HighExplosive {
                shield_penetration: true,
                obstacle_penetration: true,
            };
            shell.penetration_mm = [if penetrates { 200.0 } else { 20.0 }; 2];
            shell.far_damage = 1771.0;
            shell.device_damage = [244.0; 2];
            if protected_direct {
                shell.device_protection.direct.insert(23);
            }
            if protected_indirect {
                shell.device_protection.indirect.insert(23);
            }
            shell.explosive = Some(ExplosiveShell {
                explosion_radius: 5.05,
                edge_factor: 1.0,
                spall_radius: 5.05,
                spall_cone_cos: 0.9,
                spall_damage: [875.0; 2],
                spall_device_damage: [120.0; 2],
                piercing_spalls: true,
                ..Default::default()
            });

            let victim = battle.players.get_mut(&VICTIM).unwrap();
            victim.tank.max_health = 2300;
            victim.tank.health = 2300;
            victim.tank.performance.as_mut().unwrap().armor = Default::default();
            let contact = ray.origin + ray.direction * 30.0;
            let off_axis = ray.direction * 0.6 + Vec3::X * 0.5;
            mount_test_plate(
                &mut battle,
                VICTIM,
                1,
                contact,
                -off_axis.normalize(),
                false,
            );
            mount_test_plate(
                &mut battle,
                VICTIM,
                2,
                contact + off_axis,
                -ray.direction,
                false,
            );
            let victim = battle.players.get_mut(&VICTIM).unwrap();
            let performance = victim.tank.performance.as_mut().unwrap();
            let device_mesh =
                Arc::get_mut(&mut performance.armor[2].as_mut().unwrap().mesh).unwrap();
            for surface in &mut device_mesh.triangles {
                surface.material = 23;
                surface.plate.damage_factor = 0.0;
                surface.plate.thickness_mm = 0.0;
                surface.plate.once = true;
                surface.plate.device = Some(ArmorDevice {
                    device: Device::Optics,
                    projectile_chance: 0.0,
                    explosion_chance: 0.0,
                    can_ignite_engine: false,
                    health: None,
                });
            }
            victim.impact_armor = ImpactArmor::prepare(Some(performance));
            let mut delivery = ImpactDelivery::default();
            let mut official = referee(id, &wire, &mut battle, &mut delivery);
            official.attempts_to(launch_from_control);
            official.attempts_to(advance_shells_to(
                official.asks(battle_start) + Duration::from_secs(1),
            ));
            let [(SHOOTER, result)] = delivery.shot_results.as_slice() else {
                panic!("expected direct shooter result")
            };
            let flags = (if penetrates { 0x0010_2010 } else { 0x0010_2020 })
                | if reached { 0x8000 } else { 0 };
            assert_eq!(result.hitFlags, flags);
            let expected_loss = if penetrates { 1771 } else { 250 };
            assert_eq!(battle.players[&VICTIM].tank.health, 2300 - expected_loss);
            assert!(!delivery.impacts.is_empty());
            for (_, args) in &delivery.impacts {
                let ScriptValue::Seq(points) = &args[1] else {
                    panic!("missing public hit points")
                };
                if penetrates {
                    let [ScriptValue::Dict(fields)] = points.as_slice() else {
                        panic!("expected one penetrating effect")
                    };
                    let ScriptValue::UInt64(segment) = fields["segment"] else {
                        panic!("missing effect segment")
                    };
                    assert_eq!(((segment >> 8) as u8, segment as u8), (1, 4));
                } else {
                    assert_eq!(points.len(), 2);
                }
            }
        });
        let shot = spans.iter().find(|s| s.name == "battles.shot").unwrap();
        let armor = spans
            .iter()
            .find(|s| s.name == "battles.resolve_armor")
            .unwrap();
        assert_eq!(armor.parent_span_id, shot.span_context.span_id());
        assert_eq!(
            field(armor, "output.explosion.device_reached"),
            reached.to_string()
        );
        assert_eq!(
            field(armor, "output.explosion.internal_detonation"),
            penetrates.to_string()
        );
    }
}

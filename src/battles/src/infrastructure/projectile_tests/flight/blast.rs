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
    let first = victim.apply_projectile_criticals(&strikes, now, &cause);
    assert_eq!(first.injured_crew, [1, 2]);
    let second = victim.apply_projectile_criticals(&strikes, now, &cause);
    assert_eq!(second.injured_crew, [3]);
    let shooter = battle.players.get_mut(&SHOOTER).unwrap();
    shooter.crew_size = 3;
    let strikes = [crew_hit(1, false), crew_hit(2, false), crew_hit(3, false)];
    let penetrating = shooter.apply_projectile_criticals(&strikes, now, &cause);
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
        launch_from_control(&mut battle, &wire, id, &mut delivery);
        battle.advance_projectiles(
            &mut delivery,
            &wire,
            id,
            battle.started_at + Duration::from_secs(1),
        );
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

use super::*;
use wot_resources::catalog::{
    CombatModels, VehicleSection, module_vector, shell_damage, shell_range,
};

struct RecordedLaunch {
    muzzle: Vec3,
    velocity: Vec3,
    gravity: f32,
}

impl RecordedLaunch {
    fn load(
        &self,
        resources: &ResourceBundle,
        battle: &mut Battle,
        nation: &str,
        vehicle: &str,
        shell_name: &str,
    ) -> i32 {
        let catalog = resources.vehicle_catalog_by_name(nation, vehicle).unwrap();
        let definition = catalog.vehicle(vehicle).unwrap();
        let stock = resources.stock_vehicle(nation, vehicle).unwrap();
        let modules = catalog.module_index().unwrap();
        let turret = modules
            .mounted_modules(VehicleSection::Turrets, &definition)
            .map(Result::unwrap)
            .find(|module| module.id == stock.turret)
            .unwrap();
        let gun = modules
            .turret_guns(&turret)
            .unwrap()
            .map(Result::unwrap)
            .find(|module| module.id == stock.gun)
            .unwrap();
        let [local, shared] = [gun.local, gun.shared].map(|entry| {
            entry
                .and_then(|gun| gun.get_child_element("shots"))
                .and_then(|shots| shots.get_child_element(shell_name))
        });
        assert!(
            local.is_some() || shared.is_some(),
            "gun {} cannot fire {shell_name}",
            gun.name
        );
        let (shell_id, shell) = modules.shell(shell_name).unwrap();
        let compact = (i32::from(shell_id) << 8) | (i32::from(stock.nation) << 4) | 10;
        let mut ballistics = CombatModels::load(resources)
            .unwrap()
            .shell_ballistics(local, shared, shell, false)
            .unwrap();
        assert!(matches!(
            ballistics.kind,
            ShellKind::HighExplosive {
                obstacle_penetration: true,
                shield_penetration: true
            }
        ));
        ballistics.speed = self.velocity.length();
        ballistics.gravity = self.gravity;
        let damage = shell_damage(local, shared, shell).unwrap();
        let range = shell_range(local, shared).unwrap();
        let tank = &mut battle.players.get_mut(&SHOOTER).unwrap().tank;
        let mut performance = tank.performance.take().unwrap();
        let effects = ShellEffects {
            kind: 1,
            damage_log_type: Some(5),
            premium: shell.get_child_boolean("improved") == Some(true),
            caliber_mm: ballistics.caliber_mm,
            ..Default::default()
        };
        performance.gun.shell_ballistics = [(compact, ballistics)].into();
        performance.gun.shell_damage = [(compact, damage)].into();
        performance.gun.shell_ranges = [(compact, range)].into();
        performance.gun.shell_effects = [(compact, effects)].into();
        let direction = self.velocity.normalize();
        let angles = Vec3::new(0.0, -direction.y.asin(), direction.x.atan2(direction.z));
        *tank = Tank::new(
            tank.parameters,
            Vec3::ZERO,
            angles,
            100,
            vec![(compact, 12)],
            Some(performance),
        );
        tank.position += self.muzzle - tank.gun_ray().origin;
        compact
    }
}

fn mount_hull(
    resources: &ResourceBundle,
    battle: &mut Battle,
    nation: &str,
    name: &str,
    position: Vec3,
    roll_pitch_yaw: Vec3,
    health: i16,
) {
    let source = resources.vehicle_catalog_by_name(nation, name).unwrap();
    let definition = source.vehicle(name).unwrap();
    let stock = resources.stock_vehicle(nation, name).unwrap();
    let modules = source.module_index().unwrap();
    let chassis = modules
        .mounted_modules(VehicleSection::Chassis, &definition)
        .map(Result::unwrap)
        .find(|module| module.id == stock.chassis)
        .unwrap();
    let offset = module_vector(chassis.local, chassis.base, "hullPosition").unwrap();
    let mesh = CombatModels::load(resources)
        .unwrap()
        .mesh(
            resources,
            None,
            definition.get_child_element("hull").unwrap(),
        )
        .unwrap()
        .unwrap();
    let target = battle.players.get_mut(&VICTIM).unwrap();
    target.tank.performance.as_mut().unwrap().armor[1] = Some(MountedArmor { offset, mesh });
    target.impact_armor =
        crate::domain::armor::ImpactArmor::prepare(target.tank.performance.as_ref());
    target
        .tank
        .sync_physics(position, roll_pitch_yaw, 0.0, 0.0, true);
    target.vehicle.position = position;
    target.vehicle.direction = roll_pitch_yaw;
    target.tank.health = health;
    target.tank.max_health = health;
}

fn fire_and_check_hull(
    id: u32,
    battle: &mut Battle,
    wire: &ArenaWire,
    endpoint: Vec3,
    tolerance: f32,
    expected_effects: &[u8],
    projectile_flag: u32,
) -> u16 {
    let before = battle.players[&VICTIM].tank.health;
    let mut delivery = ImpactDelivery::default();
    let mut official = referee(id, wire, battle, &mut delivery);
    official.attempts_to(launch_from_control);
    official.attempts_to(advance_shells_to(
        official.asks(battle_start) + Duration::from_secs(2),
    ));
    assert!(matches!(delivery.tracers.as_slice(), [(_, false, _)]));
    assert_eq!(delivery.stops, [delivery.tracers[0].0]);
    assert!(delivery.ground_impacts.is_empty());
    let [impact] = delivery.stop_endpoints.as_slice() else {
        panic!("expected one tracer stop");
    };
    assert!(
        impact.distance(endpoint) < tolerance,
        "expected {endpoint:?}, got {impact:?}"
    );
    let damage = before - battle.players[&VICTIM].tank.health;
    assert!(damage > 0);
    let [(SHOOTER, result)] = delivery.shot_results.as_slice() else {
        panic!("expected a private result for the shooter");
    };
    assert_eq!(result.vehicleID, battle.players[&VICTIM].vehicle.entity_id);
    assert_eq!(result.hitFlags & 0x0010_2030, 0x0010_2000 | projectile_flag);
    assert!(matches!(
        delivery.indicators.as_slice(),
        [(
            VICTIM,
            AvatarUpdate::HitDirection {
                victim: 22,
                blocked: false,
                explosive: true,
                ..
            }
        )]
    ));
    assert_eq!(delivery.impacts.len(), 2);
    for &(recipient, ref args) in &delivery.impacts {
        assert!(matches!(recipient, SHOOTER | VICTIM));
        assert_eq!(args[4], ScriptValue::Int32(i32::from(damage)));
        let ScriptValue::Seq(points) = &args[1] else {
            panic!("expected packed hull points");
        };
        let effects = points
            .iter()
            .map(|point| {
                let ScriptValue::Dict(hit) = point else {
                    panic!("expected a hit point");
                };
                let ScriptValue::UInt64(segment) = hit["segment"] else {
                    panic!("expected a packed segment");
                };
                assert_eq!((segment >> 8) as u8, 1);
                segment as u8
            })
            .collect::<Vec<_>>();
        assert_eq!(effects, expected_effects);
    }
    damage as u16
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with Himmelsdorf scenery and the EU vehicle armor catalog"]
fn himmelsdorf_he_breaks_metal_and_spalls_the_t100_lt_hull_behind_it() {
    let mut gunner = Actor::named("Replay gunner").who_can(RecordedLaunch {
        muzzle: Vec3::new(-185.22615, 3.0157237, -268.93893),
        velocity: Vec3::new(-25.524948, -5.2543163, 676.202),
        gravity: 7.7774873,
    });
    let (id, mut battle, wire, resources) = replay_scene(("spaces/04_himmelsdorf", 4));
    let compact = gunner.attempts_to(|launch| {
        launch.load(
            &resources,
            &mut battle,
            "ussr",
            "R88_Object268",
            "_152mm_53_OF_551M_268",
        )
    });
    assert_eq!(compact, 0x1a00a);
    mount_hull(
        &resources,
        &mut battle,
        "ussr",
        "R132_VNII_100LT",
        Vec3::new(-189.53622, 1.1210938, -171.4191),
        Vec3::new(0.012271847, 0.0, -2.9176316),
        461,
    );
    let cover = Vec3::new(-187.65944, 2.4792097, -204.47643);
    let direction = gunner.ability().velocity.normalize();
    let hit = battle
        .obstacles
        .intersect(cover - direction, direction, 2.0)
        .unwrap();
    let fragment = hit.fragment.unwrap();
    assert_eq!(
        fragment.object,
        wot_resources::maps::collision::Object::Native(0x7d7c00b7)
    );
    assert_eq!(battle.obstacles.remaining_health(fragment), 10);
    let damage = fire_and_check_hull(
        id,
        &mut battle,
        &wire,
        Vec3::new(-188.89804, 2.1687312, -171.664),
        1.2,
        &[3, 4],
        0x20,
    );
    assert!(damage < 461);
    assert_eq!(battle.obstacles.remaining_health(fragment), 0);
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with Cliff scenery and the EU vehicle armor catalog"]
fn cliff_fv215b_hesh_pierces_where_its_standard_he_spalls_the_same_wz113g_ft_hull() {
    let mut gunner = Actor::named("Replay gunner").who_can(RecordedLaunch {
        muzzle: Vec3::new(-445.91534, -11.811888, -309.6431),
        velocity: Vec3::new(586.9023, 21.270483, 309.82138),
        gravity: 6.2784,
    });
    for (shell, compact, effects, flag) in [
        ("_183mm_HESH", 0x525a, &[4][..], 0x10),
        ("_183mm_HE_Mk1", 0x535a, &[3, 4][..], 0x20),
    ] {
        let (id, mut battle, wire, resources) = replay_scene(("spaces/18_cliff", 18));
        assert_eq!(
            gunner.attempts_to(|launch| launch.load(
                &resources,
                &mut battle,
                "uk",
                "GB48_FV215b_183",
                shell
            )),
            compact
        );
        mount_hull(
            &resources,
            &mut battle,
            "china",
            "Ch38_WZ113G_FT",
            Vec3::new(-78.736664, -0.75, -116.80344),
            Vec3::new(-0.012271847, -0.007677402, -2.000311),
            1860,
        );
        let damage = fire_and_check_hull(
            id,
            &mut battle,
            &wire,
            Vec3::new(-82.220795, 0.15866578, -117.65142),
            0.1,
            effects,
            flag,
        );
        if flag == 0x10 {
            assert_eq!(damage, 1750);
        } else {
            assert!(damage < 875);
        }
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with Nebelburg scenery and the FV4005 gun and shell"]
fn nebelburg_fv4005_ground_burst_replica_breaks_the_recorded_fences_and_column() {
    let launch = RecordedLaunch {
        muzzle: Vec3::new(29.21677, 20.879126, -92.30532),
        velocity: Vec3::new(355.953, -19.431622, 560.23486),
        gravity: 6.2784,
    };
    let (id, mut battle, wire, resources) = replay_scene(("spaces/212_epic_random_valley", 212));
    launch.load(
        &resources,
        &mut battle,
        "uk",
        "GB83_FV4005",
        "_183mm_HESH_Mk_1_4005",
    );
    let mut delivery = ImpactDelivery::default();
    let spans = record_flight(|| {
        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        official.attempts_to(launch_from_control);
        let end = official.asks(battle_start) + Duration::from_secs(2);
        official.attempts_to(advance_shells_to(end));
        assert_eq!(official.asks(health_of(VICTIM)), 100);
        drop(battle);
    });
    let [(shot, _, objects)] = delivery.scene_impact_details.as_slice() else {
        panic!("expected one terminal scene burst");
    };
    let center = Vec3::new(245.89546, 7.882252, 248.7255);
    assert!(
        delivery.ground_impacts[0].distance(center) < 0.15,
        "expected {center:?}, got {:?}",
        delivery.ground_impacts
    );
    let mut observed = objects.clone();
    observed.sort_unstable();
    assert_eq!(
        observed,
        [
            0x81810e49, 0x81812149, 0x81812349, 0x81812449, 0x81815449, 0x81815549, 0x81815649,
            0x81815749, 0x81815f49
        ]
    );
    assert_eq!(*shot, delivery.tracers[0].0);
    let columns = wire
        .dispatch
        .entity_from_name("AreaDestructibles")
        .unwrap()
        .1
        .properties
        .iter()
        .position(|p| p.name.as_ref() == "fallenColumns")
        .unwrap() as u8;
    for recipient in [SHOOTER, VICTIM] {
        assert!(
            delivery.track_updates.iter().any(|(peer, kind, payload)| {
                *peer == recipient
                    && *kind == ArenaEntityProperties::ID
                    && payload
                        .windows(5)
                        .any(|bytes| bytes == [columns, 1, 0, 0x0e, 0x14])
            }),
            "column 14 should fall away from the burst as in replay 1746"
        );
    }
    delivery.scene_impact_recipients.sort_by_key(|peer| peer.0);
    assert_eq!(delivery.scene_impact_recipients, [SHOOTER, VICTIM]);
    assert!(delivery.shot_results.is_empty());
    let explosion = spans
        .iter()
        .find(|span| span.name == "battles.explosion")
        .unwrap();
    assert_eq!(field(explosion, "output.explosion.fragments"), "9");
    let shot_span = spans
        .iter()
        .find(|span| span.name == "battles.shot")
        .unwrap();
    assert_eq!(explosion.parent_span_id, shot_span.span_context.span_id());
    let scenery = spans
        .iter()
        .find(|span| {
            span.name == "battles.scenery"
                && span.parent_span_id == explosion.span_context.span_id()
        })
        .unwrap();
    assert_eq!(field(scenery, "output.scenery.explosion_refs.count"), "9");
    assert_eq!(field(scenery, "output.scenery.columns.count"), "1");
    assert_eq!(field(scenery, "output.scenery.deliveries.count"), "2");
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with Mines and the FV4005 gun and shell"]
fn mines_he_resists_at_a_gun_screen_and_a_pierced_screen_without_hull_costs_no_hp() {
    let launch = RecordedLaunch {
        muzzle: Vec3::new(-112.5695, 16.55306, 186.79373),
        velocity: Vec3::new(592.1871, 59.187622, -372.02414),
        gravity: 7.014536,
    };
    let endpoint = Vec3::new(20.966732, 29.71467, 102.90351);
    for (screen_mm, segment_effect, flags) in [(300.0, 3, 0x0010_0080), (10.0, 0, 0x0010_0040)] {
        let (id, mut battle, wire, resources) = replay_scene(("spaces/10_hills", 10));
        launch.load(
            &resources,
            &mut battle,
            "uk",
            "GB83_FV4005",
            "_183mm_HESH_Mk_1_4005",
        );
        battle.players.get_mut(&VICTIM).unwrap().tank.position = endpoint;
        mount_test_plate(
            &mut battle,
            VICTIM,
            3,
            endpoint,
            -launch.velocity.normalize(),
            false,
        );
        let target = battle.players.get_mut(&VICTIM).unwrap();
        let gun = target.tank.performance.as_mut().unwrap().armor[3]
            .as_mut()
            .unwrap();
        for triangle in &mut Arc::get_mut(&mut gun.mesh).unwrap().triangles {
            triangle.plate.damage_factor = 0.0;
            triangle.plate.thickness_mm = screen_mm;
            triangle.plate.once = true;
        }
        let mut delivery = ImpactDelivery::default();
        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        official.attempts_to(launch_from_control);
        let end = official.asks(battle_start) + Duration::from_secs(2);
        official.attempts_to(advance_shells_to(end));
        let [(SHOOTER, result)] = delivery.shot_results.as_slice() else {
            panic!("expected one private screen result")
        };
        assert_eq!((result.vehicleID, result.hitFlags), (22, flags));
        assert_eq!(battle.players[&VICTIM].tank.health, 100);
        assert!(delivery.indicators.is_empty());
        assert!(delivery.health_changes.is_empty());
        assert_eq!(delivery.impacts.len(), 2);
        for (_, args) in &delivery.impacts {
            assert_eq!(args[4], ScriptValue::Int32(0));
            assert_eq!(args[6], ScriptValue::UInt8(1));
            let ScriptValue::Seq(points) = &args[1] else {
                panic!("expected hit points");
            };
            let [ScriptValue::Dict(hit)] = points.as_slice() else {
                panic!("expected one gun impact");
            };
            let ScriptValue::UInt64(segment) = hit["segment"] else {
                panic!("expected a packed segment");
            };
            assert_eq!(segment as u16, 0x0300 | segment_effect);
        }
        if segment_effect == 3 {
            assert!(
                matches!(delivery.stop_endpoints.as_slice(), [stop] if stop.distance(endpoint) < 0.2)
            );
        } else {
            assert!(
                delivery
                    .stop_endpoints
                    .iter()
                    .all(|stop| stop.distance(endpoint) > 1.0)
            );
        }
    }
}

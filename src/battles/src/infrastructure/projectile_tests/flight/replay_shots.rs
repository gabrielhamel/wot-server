mod high_explosive;

use super::*;

pub(super) fn replay_scene(map: (&str, i32)) -> (u32, Battle, Arc<ArenaWire>, ResourceBundle) {
    let parameters =
        BattleParameters::from_overrides(&[("combat_rng".into(), 0.0)].into()).unwrap();
    let (id, mut battle, wire) = flight_battle_with_parameters(0.0, &[1, 2], parameters);
    let bundle = std::env::var_os("WOT_RESOURCE_DIR").unwrap();
    let resources = ResourceBundle::open(std::path::Path::new(&bundle)).unwrap();
    let (geometry, map_id) = map;
    battle.ground = Arc::new(terrain::Terrain::load(&resources, geometry).unwrap());
    battle.obstacles = obstacles::Scenery::new(Arc::new(
        obstacles::Obstacles::load(&resources, geometry, map_id).unwrap(),
    ));

    battle
        .players
        .get_mut(&VICTIM)
        .unwrap()
        .tank
        .performance
        .as_mut()
        .unwrap()
        .armor = Default::default();
    let mut ids = 100..;
    battle
        .areas
        .assign(&battle.obstacles, || ids.next().unwrap());
    (id, battle, wire, resources)
}

pub(super) fn replay_battle(
    map: (&str, i32),
    muzzle: Vec3,
    velocity: Vec3,
    gravity: f32,
    caliber: f32,
    kind: u8,
) -> (u32, Battle, Arc<ArenaWire>) {
    let (id, mut battle, wire, _) = replay_scene(map);
    let shooter = &mut battle.players.get_mut(&SHOOTER).unwrap().tank;
    let direction = velocity.normalize();
    shooter.yaw = direction.x.atan2(direction.z);
    shooter.set_hull_tilt(Vec3::Y * -direction.y.asin());
    shooter.position += muzzle - shooter.gun_ray().origin;
    let gun = &mut shooter.performance.as_mut().unwrap().gun;
    gun.shell_ranges.insert(10, 720.0);
    let effects = gun.shell_effects.entry(10).or_default();
    effects.kind = kind;
    effects.caliber_mm = caliber;
    let shell = gun.shell_ballistics.get_mut(&10).unwrap();
    shell.caliber_mm = caliber;
    shell.speed = velocity.length();
    shell.gravity = gravity;
    shell.normalization = match kind {
        2 => 5_f32.to_radians(),
        4 => 2_f32.to_radians(),
        _ => panic!("expected an AP or APCR recording"),
    };
    shell.ricochet_cos = 70_f32.to_radians().cos();
    shell.trace_ricochet = true;

    (id, battle, wire)
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with Ruinberg scenery"]
fn ruinberg_apcr_replay_bounces_off_a_turret_and_hits_stone() {
    let muzzle = Vec3::new(277.6419, 13.390996, 80.55745);
    let velocity = Vec3::new(-863.1484, -31.824072, -93.899574);
    let gravity = 7.5554833;
    let contact = Vec3::new(25.626053, 3.7743988, 53.141327);
    let reflected_velocity = Vec3::new(-819.21045, 129.31241, 259.18506);
    let stone = Vec3::new(5.2843037, 6.976159, 59.577557);

    let (id, mut battle, wire) = replay_battle(
        ("spaces/08_ruinberg", 8),
        muzzle,
        velocity,
        gravity,
        76.0,
        4,
    );
    let target = &mut battle.players.get_mut(&VICTIM).unwrap().tank;
    target.position = contact;
    let flight_seconds = (contact.x - muzzle.x) / velocity.x;
    let incident = (velocity - Vec3::Y * gravity * flight_seconds).normalize();
    let normal = (reflected_velocity.normalize() - incident).normalize();
    mount_test_plate(&mut battle, VICTIM, 2, contact, normal, true);

    let mut delivery = ImpactDelivery::default();
    let mut official = referee(id, &wire, &mut battle, &mut delivery);
    official.attempts_to(launch_from_control);
    let end = official.asks(battle_start) + Duration::from_secs(1);
    official.attempts_to(advance_shells_to(end));

    let [(id, false, _), (reflected_id, true, remaining)] = delivery.tracers.as_slice() else {
        panic!(
            "expected both tracer legs, got {:?}, scene contacts {:?}",
            delivery.tracers, delivery.ground_impacts
        );
    };
    assert_eq!(id, reflected_id);
    assert!(
        (remaining - 466.315).abs() < 0.1,
        "reflected range {remaining}"
    );
    assert_eq!(delivery.stops, [*id]);
    assert_eq!(battle.players[&VICTIM].tank.health, 100);
    let [(impact_id, material, destroyed)] = delivery.scene_impact_details.as_slice() else {
        panic!(
            "expected one scene impact, got {:?}",
            delivery.scene_impact_details
        );
    };
    assert_eq!((*impact_id, *material), (*id, 2));
    assert!(destroyed.is_empty());
    let [impact] = delivery.ground_impacts.as_slice() else {
        panic!("expected stone endpoint");
    };
    assert!(
        impact.distance(stone) < 0.1,
        "recorded {stone:?}, simulated {impact:?}"
    );
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with Ruinberg and Overlord scenery"]
fn ap_replays_break_cover_and_strike_the_hull_behind_it() {
    struct CoverShot {
        map: (&'static str, i32),
        muzzle: Vec3,
        velocity: Vec3,
        cover: Vec3,
        object: u32,
        hull: Vec3,
        penetration: f32,
        damage: u16,
    }
    for shot in [
        CoverShot {
            map: ("spaces/08_ruinberg", 8),
            muzzle: Vec3::new(-178.1111, 3.6029646, -149.47792),
            velocity: Vec3::new(41.138515, -1.8882629, 626.64825),
            cover: Vec3::new(-169.83202, 3.09574, -23.365772),
            object: 0x7d7e0039,
            hull: Vec3::new(-166.37257, 2.805881, 29.330872),
            penetration: 68.0,
            damage: 0,
        },
        CoverShot {
            map: ("spaces/101_dday", 101),
            muzzle: Vec3::new(62.459595, 81.12673, 349.26898),
            velocity: Vec3::new(697.81085, 14.550557, 290.48972),
            cover: Vec3::new(166.50706, 83.2262, 392.5826),
            object: 0x80820024,
            hull: Vec3::new(185.67761, 83.59612, 400.56305),
            penetration: 100.0,
            damage: 128,
        },
    ] {
        let (id, mut battle, wire) =
            replay_battle(shot.map, shot.muzzle, shot.velocity, 6.2784, 75.0, 2);
        let gun = &mut battle
            .players
            .get_mut(&SHOOTER)
            .unwrap()
            .tank
            .performance
            .as_mut()
            .unwrap()
            .gun;
        let shell = gun.shell_ballistics.get_mut(&10).unwrap();
        // The replay exposes the impact outcome. Fix the two private rolls for a 50 mm test plate.
        shell.penetration_mm = [shot.penetration; 2];
        shell.obstacle_damage = Some(10.0);
        shell.obstacle_penetration_loss = None;
        gun.shell_damage.insert(10, 128);
        shell.far_damage = 128.0;
        let target = &mut battle.players.get_mut(&VICTIM).unwrap().tank;
        target.position = shot.hull;
        target.health = 274;
        target.max_health = 274;
        let direction = shot.velocity.normalize();
        mount_test_plate(&mut battle, VICTIM, 1, shot.hull, -direction, false);
        let hit = battle
            .obstacles
            .intersect(shot.cover - direction, direction, 2.0)
            .unwrap();
        let fragment = hit.fragment.unwrap();
        assert_eq!(
            fragment.object,
            wot_resources::maps::collision::Object::Native(shot.object)
        );
        assert_eq!(battle.obstacles.remaining_health(fragment), 10);

        let mut delivery = ImpactDelivery::default();
        let mut official = referee(id, &wire, &mut battle, &mut delivery);
        official.attempts_to(launch_from_control);
        let end = official.asks(battle_start) + Duration::from_secs(1);
        official.attempts_to(advance_shells_to(end));

        let shooter = &battle.players[&SHOOTER].score;
        let victim = &battle.players[&VICTIM].score;
        assert_eq!((shooter.shots, shooter.direct_hits), (1, 1));
        assert_eq!(shooter.piercings, u32::from(shot.damage > 0));
        assert_eq!(shooter.details[&22].damage_dealt, u32::from(shot.damage));
        assert_eq!(victim.damage_received, u32::from(shot.damage));
        assert_eq!(
            victim.damage_blocked_by_armor,
            if shot.damage == 0 { 128 } else { 0 }
        );
        assert_eq!(battle.obstacles.remaining_health(fragment), 0);
        assert_eq!(
            battle.players[&VICTIM].tank.health,
            274 - shot.damage as i16
        );
        let [(shot_id, false, _)] = delivery.tracers.as_slice() else {
            panic!("expected a single tracer");
        };
        assert_eq!(delivery.stops, [*shot_id]);
        assert!(
            matches!(delivery.indicators.as_slice(), [(VICTIM, AvatarUpdate::HitDirection { victim: 22, blocked, .. })] if *blocked == (shot.damage == 0))
        );
        assert!(delivery.ground_impacts.is_empty());
        let [(SHOOTER, result)] = delivery.shot_results.as_slice() else {
            panic!("expected a private result for the shooter");
        };
        assert_eq!(result.vehicleID, battle.players[&VICTIM].vehicle.entity_id);
        assert_eq!(
            result.hitFlags,
            if shot.damage == 0 {
                0x0010_0020
            } else {
                0x0010_0010
            }
        );
        assert_eq!(delivery.impacts.len(), 2);
        for (recipient, args) in &delivery.impacts {
            assert!(matches!(*recipient, SHOOTER | VICTIM));
            assert_eq!(args[4], ScriptValue::Int32(i32::from(shot.damage)));
            let ScriptValue::Seq(points) = &args[1] else {
                panic!("expected the hull contact");
            };
            let [ScriptValue::Dict(hit)] = points.as_slice() else {
                panic!("expected one hit point");
            };
            let ScriptValue::UInt64(segment) = hit["segment"] else {
                panic!("expected a packed segment");
            };
            assert_eq!((segment >> 8) as u8, 1);
            assert_eq!(segment as u8, if shot.damage == 0 { 3 } else { 4 });
        }
    }
}

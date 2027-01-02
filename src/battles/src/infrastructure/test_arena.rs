//! In-memory arena for simulation and delivery tests that never encode native entry packets.
use super::*;

pub(super) fn empty() -> Battle {
    arena(terrain::Terrain::empty(), obstacles::Scenery::default())
}

fn arena(ground: terrain::Terrain, obstacles: obstacles::Scenery) -> Battle {
    let now = Instant::now();
    let bounds = [Vec2::splat(-500.0), Vec2::splat(500.0)];
    let parameters = BattleParameters::default();
    let ground = Arc::new(ground);
    let physics = physics::ArenaPhysics::new(&ground, &obstacles, bounds, parameters).unwrap();
    Battle {
        mode: BattleMode::Training,
        arena_unique_id: (1 << 32) | 1,
        arena_create_time: 0,
        combat_started: None,
        scenery_shot_rules: Default::default(),
        parameters,
        map: ArenaMap {
            season: Default::default(),
            name: "Test Map".into(),
            random_duration: None,
            geometry: String::new(),
            spawns: [Vec2::ZERO; 2],
            bounds,
            base_ids: Vec::new(),
        },
        ground,
        obstacles,
        physics,
        areas: Default::default(),
        spotting: Default::default(),
        pending_spotting_alerts: Default::default(),
        ramming_feedback: Default::default(),
        arena_type: 1,
        players: Default::default(),
        started_at: now,
        last_snapshot_tick: None,
        round: Round::new(now, Duration::from_secs(300), &parameters),
        launch: None,
        pings: Default::default(),
        prebattle_markers: Vec::new(),
        shot_sequence: 0,
        projectiles: Default::default(),
        finish_span: None,
        roster_count: 0,
    }
}

pub(super) fn active(teams: &[u8]) -> (u32, Battle) {
    (
        1,
        with_scene(
            teams,
            terrain::Terrain::flat(),
            obstacles::Scenery::default(),
        ),
    )
}

pub(super) fn with_scene(
    teams: &[u8],
    ground: terrain::Terrain,
    obstacles: obstacles::Scenery,
) -> Battle {
    let mut battle = arena(ground, obstacles);
    for (index, &team) in teams.iter().enumerate() {
        let seat = index as u32 + 1;
        battle
            .players
            .insert(ParticipantId(u64::from(seat)), participant(seat, team));
    }
    battle.roster_count = teams.len();
    activate(&mut battle);
    battle
}

pub(super) fn activate(battle: &mut Battle) {
    battle.round.phase = RoundPhase::Battle;
    battle.combat_started = Some(battle.started_at);
    let visible = battle
        .players
        .values()
        .map(|participant| participant.vehicle.entity_id)
        .collect::<HashSet<_>>();
    for (&id, participant) in &mut battle.players {
        participant.visible_vehicles = visible.clone();
        participant.ready = true;
        participant.entered = true;
        participant.tank.position = if id == ParticipantId(1) {
            Vec3::ZERO
        } else {
            Vec3::new(2.0, 0.0, 3.0)
        };
        participant.tank.yaw = 0.0;
        participant.tank.set_hull_tilt(Vec3::ZERO);
    }
}

pub(super) fn participant(seat: u32, team: u8) -> Participant {
    let mut player = Entrant::sample();
    player.vehicle.performance = Some(projectile_tests::profile());
    let tank = player.tank();
    let avatar_id = seat * 10 + 1;
    let vehicle = CreateArenaEntity {
        entity_id: avatar_id + 1,
        type_id: 0,
        position: Vec3::ZERO,
        direction: Vec3::ZERO,
        properties: Vec::new(),
    };
    Participant {
        score: Default::default(),
        mileage_metres: 0.0,
        destroyed_at: None,
        stunned_by: None,
        crew_size: player.vehicle.crew_size,
        visible_vehicles: HashSet::new(),
        minimap_positions: HashMap::new(),
        last_spotting_pose: None,
        last_view_range: None,
        avatar_id,
        account_id: i64::from(seat),
        tactical_unit: player.tactical_unit,
        chat: Default::default(),
        name: format!("Player {seat}"),
        roster_row: seat as usize - 1,
        team,
        entry: Arc::new(ArenaEntry::empty_for_test(avatar_id, &vehicle)),
        vehicle,
        entry_pending: false,
        departed: false,
        death: None,
        drowning: None,
        tracked_by: [None; 2],
        entered: true,
        ready: true,
        last_targeting: tank.targeting_modifiers(),
        targeting_parent: None,
        observer: player.observer,
        spectating: None,
        parked_hud: None,
        observer_fpv: false,
        detached_camera: None,
        remote_camera: None,
        customization_display_type: player.customization_display_type,
        last_overturn_status: OverturnStatus::Safe,
        overturn_parent: None,
        pending_recovery_completion: false,
        last_engine_gear: 0,
        last_engine_mode: [0; 2],
        last_wheels: Default::default(),
        last_gun_angles: tank.packed_gun_angles(),
        last_fixed_aim: None,
        last_gun_locked: false,
        last_gun_marker: None,
        server_marker: false,
        send_kill_cam_simulation_data: false,
        auto_aim: None,
        pending_marker: None,
        pending_drive: None,
        spotting_shot: None,
        spotting_parent: None,
        siege_parent: None,
        held_drive: None,
        pending_aim: None,
        pending_reload: None,
        pending_stun: None,
        consumable_activations: HashMap::new(),
        active_fire: None,
        regeneration_span: None,
        device_repair_parent: None,
        cancelled_repairs: [false; 4],
        fire_roots: HashSet::new(),
        device_hud_repair_parents: Default::default(),
        impact_armor: crate::domain::armor::ImpactArmor::prepare(
            player.vehicle.performance.as_ref(),
        ),
        impact_death_reason: None,
        fall_parent: None,
        damage_stickers: DamageStickers::default(),
        tank,
    }
}

pub(super) fn break_left_track(
    victim: &mut Participant,
    now: Instant,
    repair_seconds: f32,
    attacker: u32,
) {
    use crate::domain::{armor::ImpactSegment, devices::DeviceStrike};
    use wot_shared_kernel::{Device, DeviceHealth};
    victim.apply_projectile_criticals(
        &[Some(DeviceStrike {
            explosion: false,
            device: Device::TrackLeft,
            can_ignite_engine: false,
            health: Some(DeviceHealth {
                maximum: 10,
                repaired: 5,
                repair_seconds,
                fire_chance: 0.0,
            }),
            damage: u16::MAX,
            impact: ImpactSegment {
                part: 0,
                start: [0; 3],
                end: [0; 3],
            },
        })],
        false,
        attacker,
        now,
        &tracing::Span::none(),
    );
    assert!(victim.tank.condition.disabled(Device::TrackLeft));
}

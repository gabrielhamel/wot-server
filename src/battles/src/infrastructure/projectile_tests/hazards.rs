use super::*;

fn hazard_node(wire: &ArenaWire, observed: bool, property: &str) -> [u8; 2] {
    let own = wire.dispatch.entity_from_name("OwnVehicle").unwrap().1;
    let index = own
        .properties
        .iter()
        .position(|p| &*p.name == property)
        .unwrap();
    let root = if observed { 3072 } else { 1024 };
    (root + 2 + index as u16).to_be_bytes()
}

fn hazard_levels(
    delivery: &ImpactDelivery,
    wire: &ArenaWire,
    observed: bool,
    property: &str,
) -> Vec<(ParticipantId, u8)> {
    let node = hazard_node(wire, observed, property);
    let own = wire.dispatch.entity_from_name("OwnVehicle").unwrap().1;
    let ty = &own
        .properties
        .iter()
        .find(|p| &*p.name == property)
        .unwrap()
        .ty;
    delivery
        .track_updates
        .iter()
        .filter_map(|(peer, kind, packet)| {
            if *kind != NrlData::ID || !packet.starts_with(&node) {
                return None;
            }
            let ScriptValue::Dict(value) = ScriptValue::read(&mut &packet[4..], ty).unwrap() else {
                panic!("expected countdown")
            };
            let ScriptValue::UInt8(level) = value["level"] else {
                panic!("expected level")
            };
            Some((*peer, level))
        })
        .collect()
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn lethal_fire_tick_clears_active_hazards_for_visible_clients_and_retries_overturn() {
    let (id, mut battle, wire) = engine_fire_battle();
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("death-hazards")));
    let _subscriber = tracing::subscriber::set_default(subscriber);
    battle
        .players
        .get_mut(&NEARBY_VICTIM)
        .unwrap()
        .visible_vehicles
        .remove(&22);
    let mut delivery = ImpactDelivery::default();
    let now = battle.started_at;
    assert_eq!(
        battle.fire(&mut delivery, &wire, id, SHOOTER, now).unwrap(),
        "launched"
    );
    battle.advance_projectiles(&mut delivery, &wire, id, now + Duration::from_millis(100));
    let target = battle.players.get_mut(&VICTIM).unwrap();
    assert!(target.active_fire.is_some());
    target.tank.health = 1;
    target.drowning = Some(drowning::Drowning {
        pusher: None,
        warning: DrownWarning::Danger {
            deadline: Duration::from_secs(8),
        },
        span: tracing::Span::none(),
    });
    target.tank.recovery.status = OverturnStatus::Countdown {
        start: 0.0,
        deadline: 8.0,
    };
    target.last_overturn_status = target.tank.recovery.status;
    target.pending_stun = Some((now + Duration::from_secs(8), tracing::Span::none()));
    target.tank.set_stun_traverse(Some(0.25));
    delivery.track_updates.clear();
    delivery.reject_nrl_node = Some(hazard_node(&wire, false, "overturnLevel"));
    battle.advance_damage(&mut delivery, &wire, id, now + Duration::from_secs(1));
    let target = battle.players.get_mut(&VICTIM).unwrap();
    assert_eq!(target.tank.health, 0);
    assert_eq!(target.tank.recovery.status, OverturnStatus::Safe);
    assert_ne!(target.last_overturn_status, OverturnStatus::Safe);
    assert!(target.drowning.is_none());
    assert!(target.active_fire.is_none());
    assert!(target.pending_stun.is_none());
    assert!(!target.tank.condition.burning());
    assert!(!target.pending_recovery_completion);
    assert_eq!(
        hazard_levels(&delivery, &wire, false, "drownLevel"),
        [(VICTIM, 0)]
    );
    assert!(hazard_levels(&delivery, &wire, false, "overturnLevel").is_empty());
    let vehicle = wire.dispatch.entity_from_name("Vehicle").unwrap().1;
    let stun = vehicle
        .properties
        .iter()
        .position(|p| &*p.name == "stunInfo")
        .unwrap() as u8;
    let mut stun_resets = Vec::new();
    let mut stopped_fires = Vec::new();
    for (peer, kind, payload) in &delivery.track_updates {
        if *kind == ArenaEntityProperties::ID && payload.starts_with(&[1, stun]) {
            assert_eq!(payload[2..], 0.0f64.to_le_bytes());
            stun_resets.push(*peer);
        }
        if *kind == NrlData::ID && payload == &4101u16.to_be_bytes() {
            stopped_fires.push(*peer);
        }
    }
    for mut recipients in [stun_resets, stopped_fires] {
        recipients.sort_by_key(|peer| peer.0);
        assert_eq!(recipients, [SHOOTER, VICTIM]);
    }
    delivery.reject_nrl_node = None;
    battle.advance_vehicles(&mut delivery, &wire, id, now + Duration::from_millis(1100));
    assert_eq!(
        battle.players[&VICTIM].last_overturn_status,
        OverturnStatus::Safe
    );
    assert_eq!(
        hazard_levels(&delivery, &wire, false, "overturnLevel"),
        [(VICTIM, 0)]
    );
    delivery.track_updates.clear();
    battle.expire_stuns(&mut delivery, &wire, now + Duration::from_secs(30));
    battle.publish_death(&mut delivery, &wire, VICTIM, 12, 1, 1);
    assert!(delivery.track_updates.is_empty());
    drop(battle);
    let spans = exporter.get_finished_spans().unwrap();
    let death = spans
        .iter()
        .find(|s| s.name == "battles.vehicle_death")
        .unwrap();
    let cleanup = spans
        .iter()
        .find(|s| s.name == "battles.clear_vehicle_hazards")
        .unwrap();
    assert_eq!(cleanup.parent_span_id, death.span_context.span_id());
    for (field, value) in [
        ("input.drowning.active", "true"),
        ("input.fire.active", "true"),
        ("input.recovery.state", "countdown"),
        ("input.stun.active", "true"),
        ("output.recipients.count", "2"),
        ("output.delivered.count", "1"),
    ] {
        assert!(
            cleanup
                .attributes
                .iter()
                .any(|a| a.key.as_str() == field && a.value.to_string() == value),
            "{field}"
        );
    }
    assert!(matches!(
        cleanup.status,
        opentelemetry::trace::Status::Error { .. }
    ));
    let transitions: Vec<_> = spans
        .iter()
        .filter(|s| {
            s.name == "battles.overturn_recovery"
                && s.parent_span_id == cleanup.span_context.span_id()
        })
        .collect();
    assert_eq!(transitions.len(), 2);
    assert!(transitions.iter().any(|s| {
        s.attributes
            .iter()
            .any(|a| a.key.as_str() == "output.outcome" && a.value.to_string() == "cancelled")
    }));
    assert!(
        spans.iter().any(|s| s.name == "test.track_delivery"
            && s.parent_span_id == cleanup.span_context.span_id())
    );
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn spectator_of_a_bot_receives_countdown_cancellation_before_refocus() {
    let (id, mut battle, wire) = prepare_projectile_battle(
        &[1, 2, 1],
        BattleParameters::default(),
        Some(crate::contract::BotBehavior::Stationary),
    );
    battle.players.get_mut(&SHOOTER).unwrap().tank.health = 0;
    let bot = ParticipantId::bot(32);
    let target = battle.players.get_mut(&bot).unwrap();
    assert!(!target.entered);
    target.tank.recovery.status = OverturnStatus::Blocked;
    target.drowning = Some(drowning::Drowning {
        pusher: None,
        warning: DrownWarning::Danger {
            deadline: Duration::from_secs(1),
        },
        span: tracing::Span::none(),
    });
    battle.ground = Arc::new(
        terrain::Terrain::flat().with_water(Vec3::new(1.0, 10.0, 1.0), Vec3::new(6.0, 10.0, 8.0)),
    );
    let mut delivery = ImpactDelivery::default();
    assert_eq!(
        battle.spectate(&mut delivery, &wire, SHOOTER, 32, "requested"),
        "spectating"
    );
    delivery.track_updates.clear();
    let now = battle.started_at + Duration::from_secs(1);
    battle.advance_vehicle_hazards(&mut delivery, &wire, id, now, &[]);
    assert_eq!(battle.players[&bot].tank.health, 0);
    assert_eq!(
        hazard_levels(&delivery, &wire, true, "drownLevel"),
        [(SHOOTER, 0)]
    );
    assert_eq!(
        hazard_levels(&delivery, &wire, true, "overturnLevel"),
        [(SHOOTER, 0)]
    );
    assert!(hazard_levels(&delivery, &wire, false, "overturnLevel").is_empty());
    let unlink = delivery
        .track_updates
        .iter()
        .position(|(peer, kind, packet)| {
            *peer == SHOOTER && *kind == NrlData::ID && packet == &3072u16.to_be_bytes()
        })
        .unwrap();
    for property in ["drownLevel", "overturnLevel"] {
        let node = hazard_node(&wire, true, property);
        assert!(
            delivery.track_updates[..unlink]
                .iter()
                .any(|(peer, kind, packet)| *peer == SHOOTER
                    && *kind == NrlData::ID
                    && packet.starts_with(&node))
        );
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with Abbey water and the Leo vehicle definition"]
fn abbey_drowning_replay_warns_the_driver_and_follower_until_the_leo_surfaces() {
    use wot_resources::catalog::{VehicleSection, module_vector, turret_position};

    let (id, mut battle, wire) = projectile_battle(&[1, 2, 2]);
    let resources = ResourceBundle::open(std::path::Path::new(
        &std::env::var_os("WOT_RESOURCE_DIR").unwrap(),
    ))
    .unwrap();
    battle.ground = Arc::new(terrain::Terrain::load(&resources, "spaces/19_monastery").unwrap());
    let catalog = resources
        .vehicle_catalog_by_name("sweden", "S13_Leo")
        .unwrap();
    let vehicle = catalog.vehicle("S13_Leo").unwrap();
    let modules = catalog.module_index().unwrap();
    let stock = resources.stock_vehicle("sweden", "S13_Leo").unwrap();
    let chassis = modules
        .mounted_modules(VehicleSection::Chassis, &vehicle)
        .map(Result::unwrap)
        .find(|module| module.id == stock.chassis)
        .unwrap();
    let hull_position = module_vector(chassis.local, chassis.base, "hullPosition").unwrap();
    let turret = turret_position(vehicle.get_child_element("hull").unwrap()).unwrap();
    battle
        .players
        .get_mut(&VICTIM)
        .unwrap()
        .tank
        .performance
        .as_mut()
        .unwrap()
        .turret_pivot = Some(hull_position + turret);
    battle.players.get_mut(&NEARBY_VICTIM).unwrap().tank.health = 0;
    let mut delivery = ImpactDelivery::default();
    assert_eq!(
        battle.spectate(&mut delivery, &wire, NEARBY_VICTIM, 22, "requested"),
        "spectating"
    );
    delivery.track_updates.clear();
    for (ms, position, angles) in [
        (
            369_275,
            [-287.0439, -6.4571953, -37.17829],
            [-0.059943385, 0.034335192, 1.5075324],
        ),
        (
            369_375,
            [-286.28458, -6.507298, -37.14739],
            [-0.04906443, 0.028204137, 1.5466989],
        ),
        (
            371_975,
            [-268.61948, -7.0838814, -37.883724],
            [-0.24948269, -0.021576446, 1.4994751],
        ),
        (
            372_075,
            [-267.95984, -7.133508, -37.828197],
            [-0.27982107, -0.020200394, 1.5090414],
        ),
        (
            374_675,
            [-269.1566, -7.0395107, -37.48147],
            [-0.3423285, 0.10226043, 1.5277283],
        ),
        (
            374_775,
            [-269.5779, -6.995806, -37.498447],
            [-0.34106234, 0.08173033, 1.5380893],
        ),
        (
            378_175,
            [-287.79453, -6.420274, -37.573055],
            [-0.06707885, 0.06563007, 1.5745035],
        ),
        (
            378_275,
            [-288.33685, -6.3791456, -37.575436],
            [-0.0631226, 0.06236618, 1.5589519],
        ),
        (
            390_275,
            [-287.48868, -6.494104, -38.167953],
            [-0.10110017, 0.039259873, 1.3534595],
        ),
        (
            390_375,
            [-287.02118, -6.522765, -38.05614],
            [-0.10101036, 0.03045385, 1.3153737],
        ),
        (
            406_275,
            [-289.33215, -6.4197536, -39.006084],
            [-0.13414064, 0.07452198, 1.4041421],
        ),
        (
            406_375,
            [-289.83002, -6.3799167, -39.074997],
            [-0.14495021, 0.09191622, 1.4411497],
        ),
    ] {
        let now = battle.started_at + Duration::from_millis(ms);
        battle.players.get_mut(&VICTIM).unwrap().tank.sync_physics(
            Vec3::from_array(position),
            Vec3::from_array(angles),
            0.0,
            0.0,
            true,
        );
        battle.advance_vehicle_hazards(&mut delivery, &wire, id, now, &[]);
    }
    let updates = owner_hud_updates(&delivery, &wire, VICTIM, "drownLevel");
    assert_eq!(updates.len(), 6);
    for (value, (level, start, end)) in updates.iter().zip([
        (1, 369.375, 0.),
        (2, 372.075, 382.075),
        (1, 374.775, 0.),
        (0, 378.275, 0.),
        (1, 390.375, 0.),
        (0, 406.375, 0.),
    ]) {
        let ScriptValue::Dict(row) = value else {
            panic!("expected a drowning update")
        };
        assert_eq!(row["level"], ScriptValue::UInt8(level));
        assert_eq!(
            row["times"],
            ScriptValue::Seq(vec![ScriptValue::Float64(start), ScriptValue::Float64(end)])
        );
    }
    assert_eq!(
        hazard_levels(&delivery, &wire, true, "drownLevel"),
        [1, 2, 1, 0, 1, 0].map(|level| (NEARBY_VICTIM, level))
    );
    assert!(battle.players[&VICTIM].death.is_none());
    let now = battle.started_at + Duration::from_secs(410);
    battle.players.get_mut(&VICTIM).unwrap().tank.position = Vec3::new(-268., -9., -37.8);
    battle.advance_vehicle_hazards(&mut delivery, &wire, id, now, &[]);
    assert!(matches!(
        battle.players[&VICTIM].drown_warning(),
        Some(DrownWarning::Danger { .. })
    ));
    delivery.track_updates.clear();
    battle.end_round_damage(&mut delivery, &wire, id, now + Duration::from_secs(1));
    battle.end_round_damage(&mut delivery, &wire, id, now + Duration::from_secs(2));
    assert_eq!(
        hazard_levels(&delivery, &wire, false, "drownLevel"),
        [(VICTIM, 0)]
    );
    assert_eq!(
        hazard_levels(&delivery, &wire, true, "drownLevel"),
        [(NEARBY_VICTIM, 0)]
    );
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn drowning_credits_the_shooter_only_while_the_shot_keeps_the_track_broken() {
    use crate::domain::{armor::ImpactSegment, devices::DeviceStrike};
    use wot_shared_kernel::{Device, DeviceHealth};

    for (repair_seconds, attacker) in [(0.5, 22), (2., 12)] {
        let (id, mut battle, wire) = projectile_battle(&[1, 2]);
        let now = battle.started_at;
        let victim = battle.players.get_mut(&VICTIM).unwrap();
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
            12,
            now,
            &tracing::Span::none(),
        );
        assert!(victim.tank.condition.disabled(Device::TrackLeft));
        battle.parameters.drowning_seconds = 1.;
        battle.ground = Arc::new(
            terrain::Terrain::flat().with_water(Vec3::new(1., 10., -10.), Vec3::new(10., 10., 10.)),
        );
        let mut delivery = ImpactDelivery::default();
        battle.advance_vehicle_hazards(&mut delivery, &wire, id, now, &[]);
        battle.advance_vehicle_hazards(&mut delivery, &wire, id, now + Duration::from_secs(1), &[]);
        assert_eq!(battle.players[&VICTIM].death.unwrap().attacker, attacker);
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn drowning_entry_restores_the_original_deadline_after_time_underwater() {
    let (id, mut battle, wire) = projectile_battle(&[1, 2]);
    let start = Instant::now() - Duration::from_secs(8);
    battle.started_at = start;
    battle.ground = Arc::new(
        terrain::Terrain::flat().with_water(Vec3::new(1., 10., -10.), Vec3::new(10., 10., 10.)),
    );
    let player = battle.players.get_mut(&VICTIM).unwrap();
    player.entered = false;
    player.entry_pending = true;
    let bootstrap = player.entry.as_ref().unwrap().encode(
        &wire.dispatch,
        battle.map.geometry.clone(),
        std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, 0),
    );
    let mut delivery = ImpactDelivery::default();
    battle.advance_vehicle_hazards(
        &mut delivery,
        &wire,
        id,
        start + Duration::from_secs(3),
        &[],
    );
    assert!(delivery.track_updates.is_empty());
    let mut simulation = BattleSimulation {
        active: [(id, battle)].into(),
        engagements: [(VICTIM, id)].into(),
        wire: Some(wire.clone()),
    };
    simulation
        .complete_entry(&mut delivery, VICTIM, id, bootstrap)
        .unwrap();
    let rows = owner_hud_updates(&delivery, &wire, VICTIM, "drownLevel");
    let [ScriptValue::Dict(row)] = rows.as_slice() else {
        panic!("expected one restored countdown")
    };
    assert_eq!(row["level"], ScriptValue::UInt8(2));
    let ScriptValue::Seq(times) = &row["times"] else {
        panic!("expected countdown times")
    };
    let [
        ScriptValue::Float64(synchronized),
        ScriptValue::Float64(deadline),
    ] = times.as_slice()
    else {
        panic!("expected start and deadline")
    };
    assert!((8.0..=start.elapsed().as_secs_f64()).contains(synchronized));
    assert_eq!(*deadline, 13.0);
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn simultaneous_fire_deaths_reach_both_rosters_before_the_draw() {
    let (id, mut battle, wire) = projectile_battle(&[1, 2]);
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("simultaneous-fire")));
    let _subscriber = tracing::subscriber::set_default(subscriber);
    let mut delivery = ImpactDelivery::default();
    let now = battle.started_at;
    for (peer, attacker) in [(SHOOTER, 22), (VICTIM, 12)] {
        let player = battle.players.get_mut(&peer).unwrap();
        let cause = tracing::info_span!("test.fuel_hit", attacker);
        let hit = player.apply_projectile_criticals(
            &[Some(break_device(wot_shared_kernel::Device::Fuel, 10.0))],
            false,
            attacker,
            now,
            &cause,
        );
        player.active_fire = Some(vehicle_damage::ActiveFire {
            attacker,
            origin: hit.fire_started.unwrap(),
            started_at: 0.0,
            span: cause,
        });
        player.tank.health = 1;
    }
    let due = now + Duration::from_secs_f32(battle.parameters.fire_tick_seconds);
    battle.advance_damage(&mut delivery, &wire, id, due);
    assert_eq!(
        battle.round.outcome(),
        Some(RoundOutcome::Elimination(RoundWinner::Draw))
    );
    assert_eq!(delivery.round_results.len(), 2);
    for peer in [SHOOTER, VICTIM] {
        let &(_, winner, reason, before_result) = delivery
            .round_results
            .iter()
            .find(|(recipient, ..)| *recipient == peer)
            .unwrap();
        assert_eq!((winner, reason), (0, 1));
        for player in battle.players.values() {
            let death = player.death.unwrap();
            assert_eq!(death.reason, avatar::FIRE_ATTACK_REASON);
            let mut expected = ImpactDelivery::default();
            wire.roster_death(
                &mut expected,
                peer,
                battle.roster_count,
                player.roster_row,
                death,
            )
            .unwrap();
            let death_info = &expected.track_updates[0];
            assert!(delivery.track_updates[..before_result].contains(death_info));
        }
    }

    drop(battle);
    let spans = exporter.get_finished_spans().unwrap();
    let finish = spans.iter().find(|s| s.name == "battles.period").unwrap();
    let ticks: Vec<_> = spans
        .iter()
        .filter(|s| s.name == "battles.vehicle_damage_tick")
        .collect();
    assert_eq!(ticks.len(), 2);
    for tick in ticks {
        assert!(
            tick.attributes
                .iter()
                .any(|a| a.key.as_str() == "output.damage" && a.value.to_string() == "1")
        );
        assert!(spans.iter().any(|s| {
            s.name == "test.fuel_hit" && s.span_context.span_id() == tick.parent_span_id
        }));
        assert!(spans.iter().any(|s| {
            s.name == "battles.vehicle_death" && s.parent_span_id == tick.span_context.span_id()
        }));
        assert!(
            finish.parent_span_id == tick.span_context.span_id()
                || finish
                    .links
                    .iter()
                    .any(|link| link.span_context == tick.span_context)
        );
    }
}

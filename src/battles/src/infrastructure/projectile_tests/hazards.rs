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
        deadline: Duration::from_secs(8),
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
        deadline: Duration::from_secs(1),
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
    battle.advance_drowning(&mut delivery, &wire, id, now, &[]);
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

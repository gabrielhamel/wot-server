use super::*;
use wot_platform::mercury::app::client::element::arena::{AvatarPosition, SetVehicle};

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn postmortem_attachment_and_hud_follow_only_the_selected_tank() {
    let (_, mut battle, wire) = projectile_battle(&[1, 1, 1, 2]);
    battle.players.get_mut(&SHOOTER).unwrap().tank.health = 0;
    let mut delivery = ImpactDelivery::default();
    let follow = |battle: &mut Battle, delivery: &mut ImpactDelivery, vehicle| {
        assert_eq!(
            battle.spectate(delivery, &wire, SHOOTER, vehicle, "requested"),
            "spectating"
        );
    };
    follow(&mut battle, &mut delivery, 22);
    let by_kind = |kind| {
        delivery
            .track_updates
            .iter()
            .filter(move |(recipient, id, _)| *recipient == SHOOTER && *id == kind)
            .map(|(_, _, bytes)| bytes.as_slice())
    };
    let parents: Vec<_> = by_kind(SetVehicle::ID)
        .map(|p| <SetVehicle as Codec<()>>::read(&mut &p[..], &()).unwrap())
        .collect();
    assert_eq!(
        parents
            .iter()
            .map(|p| (p.passenger_id, p.vehicle_id))
            .collect::<Vec<_>>(),
        [(11, 0), (11, 22)]
    );
    let poses: Vec<_> = by_kind(AvatarPosition::ID)
        .map(|p| <AvatarPosition as Codec<()>>::read(&mut &p[..], &()).unwrap())
        .collect();
    assert_eq!(poses[0].position, battle.players[&VICTIM].vehicle.position);
    assert_eq!(poses[1].position, Vec3::ZERO);
    let hud = by_kind(NrlCreateNode::ID)
        .find(|bytes| bytes.get(5..9) == Some(22u32.to_le_bytes().as_slice()))
        .unwrap();
    let observed_root = u16::from_be_bytes(hud[0..2].try_into().unwrap());
    assert_eq!(delivery.observer_huds.following(VICTIM), [SHOOTER]);

    delivery.track_updates.clear();
    wire.publish_own_health(&mut delivery, VICTIM, 22, 65, 0)
        .unwrap();
    let records: Vec<_> = delivery
        .track_updates
        .iter()
        .filter(|(_, id, _)| *id == NrlData::ID)
        .collect();
    assert_eq!(records.len(), 2);
    assert_eq!((records[0].0, records[1].0), (VICTIM, SHOOTER));
    assert_ne!(records[0].2[..2], records[1].2[..2]);
    assert_eq!(records[0].2[2..], records[1].2[2..]);

    delivery.track_updates.clear();
    follow(&mut battle, &mut delivery, 32);
    assert!(
        delivery
            .track_updates
            .iter()
            .any(|(peer, kind, data)| *peer == SHOOTER
                && *kind == NrlData::ID
                && data == &observed_root.to_be_bytes())
    );
    assert!(delivery.observer_huds.following(VICTIM).is_empty());
    assert_eq!(delivery.observer_huds.following(NEARBY_VICTIM), [SHOOTER]);
    follow(&mut battle, &mut delivery, 32);
    assert_eq!(delivery.observer_huds.following(NEARBY_VICTIM), [SHOOTER]);
    follow(&mut battle, &mut delivery, 0);
    assert!(delivery.observer_huds.following(NEARBY_VICTIM).is_empty());
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn parked_tank_hud_tracks_health_device_and_crew_changes_in_its_own_arena() {
    use crate::domain::{armor::ImpactSegment, devices::DeviceStrike};
    use wot_shared_kernel::{Device, DeviceHealth};

    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("parked-hud")));
    let _subscriber = tracing::subscriber::set_default(subscriber);
    let (id, mut battle, wire) = projectile_battle(&[1, 1, 1, 2]);
    battle.players.get_mut(&SHOOTER).unwrap().tank.health = 0;
    let mut delivery = ImpactDelivery::default();
    assert_eq!(
        battle.spectate(&mut delivery, &wire, SHOOTER, 22, "requested"),
        "spectating"
    );
    let hud = delivery
        .track_updates
        .iter()
        .find(|(peer, kind, data)| {
            *peer == SHOOTER
                && *kind == NrlCreateNode::ID
                && data.get(5..9) == Some(&22u32.to_le_bytes())
        })
        .unwrap();
    let root = u16::from_be_bytes(hud.2[..2].try_into().unwrap());
    let component = wire.dispatch.entity_from_name("OwnVehicle").unwrap().1;
    let observed = |delivery: &ImpactDelivery, name: &str| {
        let (index, property) = component
            .properties
            .iter()
            .enumerate()
            .find(|(_, p)| p.name.as_ref() == name)
            .unwrap();
        let node = (root + 2 + index as u16).to_be_bytes();
        delivery
            .track_updates
            .iter()
            .filter(|(peer, kind, data)| {
                *peer == SHOOTER && *kind == NrlData::ID && data.starts_with(&node)
            })
            .map(|(_, _, data)| {
                let start = if property.volatile { 2 } else { 4 };
                ScriptValue::read(&mut &data[start..], &property.ty).unwrap()
            })
            .collect::<Vec<_>>()
    };
    let damage_codes = |delivery: &ImpactDelivery| {
        let mut codes = Vec::new();
        for update in observed(delivery, "vehicleDamageInfoList") {
            let ScriptValue::Seq(events) = update else {
                panic!("expected device rows")
            };
            for row in events {
                let ScriptValue::Dict(row) = row else {
                    panic!("expected device row")
                };
                let ScriptValue::UInt8(code) = row["damageIndex"] else {
                    panic!("expected damage code")
                };
                codes.push(code);
            }
        }
        codes
    };
    let mut simulation = BattleSimulation {
        active: [(id, battle)].into(),
        engagements: [(VICTIM, id)].into(),
        wire: Some(wire.clone()),
    };
    simulation.remove_participant_with_delivery(&mut delivery, VICTIM);
    assert!(delivery.observer_huds.following(VICTIM).is_empty());
    let battle = simulation.active.get_mut(&id).unwrap();
    let now = battle.started_at;
    let tick = |battle: &mut Battle, delivery: &mut ImpactDelivery, elapsed| {
        battle.advance_spotting(delivery, &wire, id, now + Duration::from_secs(elapsed), &[]);
    };
    delivery.track_updates.clear();
    wire.publish_own_health(&mut delivery, VICTIM, 999, 55, 0)
        .unwrap();
    assert!(observed(&delivery, "vehicleHealthInfo").is_empty());

    let parked = battle.players.get_mut(&VICTIM).unwrap();
    parked.apply_damage(30, now, &tracing::Span::none());
    let strike = |device| {
        Some(DeviceStrike {
            device,
            can_ignite_engine: false,
            damage: 10,
            health: Some(DeviceHealth {
                maximum: 10,
                repaired: 5,
                repair_seconds: 4.0,
                fire_chance: 0.0,
            }),
            impact: ImpactSegment {
                part: 0,
                start: [0; 3],
                end: [0; 3],
            },
        })
    };
    let crew = *wire.crew_extras.keys().next().unwrap();
    parked.apply_impact_criticals(
        &[strike(Device::TrackLeft), strike(Device::Crew(crew))],
        1.0,
        now,
        &tracing::Span::none(),
    );
    assert_eq!(
        battle.spectate(&mut delivery, &wire, SHOOTER, 22, "requested"),
        "spectating"
    );
    tick(battle, &mut delivery, 1);
    let health = observed(&delivery, "vehicleHealthInfo");
    let [ScriptValue::Dict(state)] = health.as_slice() else {
        panic!("expected single observed health change")
    };
    assert_eq!(state["health"], ScriptValue::Int16(70));
    assert_eq!(damage_codes(&delivery), [4, 7]);

    delivery.track_updates.clear();
    tick(battle, &mut delivery, 2);
    assert!(observed(&delivery, "vehicleHealthInfo").is_empty());
    assert!(observed(&delivery, "destroyedDevicesIsRepairing").is_empty());
    battle
        .players
        .get_mut(&VICTIM)
        .unwrap()
        .tank
        .condition
        .restore(true);
    battle.advance_damage(&mut delivery, &wire, id, now + Duration::from_secs(5));
    tick(battle, &mut delivery, 5);
    assert_eq!(damage_codes(&delivery), [15, 19]);
    assert!(
        matches!(observed(&delivery, "destroyedDevicesIsRepairing").as_slice(), [ScriptValue::Seq(rows)] if rows.is_empty())
    );
    assert_eq!(
        battle.spectate(&mut delivery, &wire, SHOOTER, 32, "requested"),
        "spectating"
    );
    delivery.track_updates.clear();
    battle
        .players
        .get_mut(&VICTIM)
        .unwrap()
        .apply_damage(10, now, &tracing::Span::none());
    tick(battle, &mut delivery, 6);
    assert!(observed(&delivery, "vehicleHealthInfo").is_empty());
    let spans = exporter.get_finished_spans().unwrap();
    let updates: Vec<_> = spans
        .iter()
        .filter(|span| span.name == "battles.parked_vehicle_hud")
        .collect();
    assert_eq!(updates.len(), 2);
    for update in updates {
        assert!(spans.iter().any(|span| span.name == "battles.spotting"
            && update.parent_span_id == span.span_context.span_id()));
        for (key, value) in [("input.entity_id", "22"), ("input.participant.id", "1")] {
            assert!(
                update
                    .attributes
                    .iter()
                    .any(|field| field.key.as_str() == key && field.value.to_string() == value)
            );
        }
    }
}

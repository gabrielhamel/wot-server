use super::*;
use crate::domain::devices::DeviceEvent;
use wot_platform::mercury::app::client::element::arena::{AvatarPosition, SetVehicle};

fn follow(vehicle: u32) -> impl FnOnce(&mut Arena) {
    move |arena| {
        assert_eq!(
            arena
                .battle
                .spectate(arena.delivery, arena.wire, SHOOTER, vehicle, "requested"),
            "spectating"
        );
    }
}

fn observed_values(
    wire: &ArenaWire,
    delivery: &ImpactDelivery,
    root: u16,
    name: &str,
) -> Vec<ScriptValue> {
    let component = wire.dispatch.entity_from_name("OwnVehicle").unwrap().1;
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
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn postmortem_attachment_and_hud_follow_only_the_selected_tank() {
    let (id, mut battle, wire) = projectile_battle(&[1, 1, 1, 2]);
    battle.players.get_mut(&SHOOTER).unwrap().tank.health = 0;
    let mut delivery = ImpactDelivery::default();
    referee(id, &wire, &mut battle, &mut delivery).attempts_to(follow(22));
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

    for (source, codes) in [
        (wire::DamageInfoSource::Ramming(32), [5, 6]),
        (wire::DamageInfoSource::WorldCollision(22), [11, 12]),
    ] {
        delivery.track_updates.clear();
        wire.publish_device_damage(
            &mut delivery,
            VICTIM,
            &battle.players[&VICTIM].tank,
            [
                Some(DeviceEvent::Damaged),
                Some(DeviceEvent::Broken),
                None,
                None,
            ],
            source,
            (battle.started_at, 0.0),
        )
        .unwrap();
        let followed = observed_values(&wire, &delivery, observed_root, "vehicleDamageInfoList");
        let owner = owner_hud_updates(&delivery, &wire, VICTIM, "vehicleDamageInfoList");
        assert_eq!(owner, followed);
        let [ScriptValue::Seq(rows)] = followed.as_slice() else {
            panic!("missing followed device rows")
        };
        let observed_codes: Vec<_> = rows
            .iter()
            .map(|row| {
                let ScriptValue::Dict(row) = row else {
                    panic!("invalid device row")
                };
                row["damageIndex"].clone()
            })
            .collect();
        assert_eq!(observed_codes, codes.map(ScriptValue::UInt8));
    }

    delivery.track_updates.clear();
    let mut official = referee(id, &wire, &mut battle, &mut delivery);
    official.attempts_to(follow(32));
    assert!(
        official
            .asks(feedback)
            .track_updates
            .iter()
            .any(|(peer, kind, data)| *peer == SHOOTER
                && *kind == NrlData::ID
                && data == &observed_root.to_be_bytes())
    );
    assert!(
        official
            .asks(feedback)
            .observer_huds
            .following(VICTIM)
            .is_empty()
    );
    assert_eq!(
        official
            .asks(feedback)
            .observer_huds
            .following(NEARBY_VICTIM),
        [SHOOTER]
    );
    official.attempts_to(follow(32));
    assert_eq!(
        official
            .asks(feedback)
            .observer_huds
            .following(NEARBY_VICTIM),
        [SHOOTER]
    );
    official.attempts_to(follow(0));
    assert!(
        official
            .asks(feedback)
            .observer_huds
            .following(NEARBY_VICTIM)
            .is_empty()
    );
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn parked_tank_hud_tracks_health_device_and_crew_changes_in_its_own_arena() {
    use crate::domain::{armor::ImpactSegment, devices::DeviceStrike};
    use wot_shared_kernel::{Device, DeviceHealth};

    let mut analyst = telemetry_analyst();
    let subscriber = analyst.attempts_to(listen_for("parked-hud"));
    let _subscriber = tracing::dispatcher::set_default(&subscriber);
    let (id, mut battle, wire) = projectile_battle(&[1, 1, 1, 2]);
    battle.players.get_mut(&SHOOTER).unwrap().tank.health = 0;
    let mut delivery = ImpactDelivery::default();
    referee(id, &wire, &mut battle, &mut delivery).attempts_to(follow(22));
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
    let observed =
        |delivery: &ImpactDelivery, name: &str| observed_values(&wire, delivery, root, name);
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
            explosion: false,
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
    referee(id, &wire, battle, &mut delivery).attempts_to(follow(22));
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
    let mut official = referee(id, &wire, battle, &mut delivery);
    official.attempts_to(resolve_damage_at(now + Duration::from_secs(5)));
    tick(battle, &mut delivery, 5);
    assert_eq!(damage_codes(&delivery), [15, 19]);
    assert!(
        matches!(observed(&delivery, "destroyedDevicesIsRepairing").as_slice(), [ScriptValue::Seq(rows)] if rows.is_empty())
    );
    delivery.track_updates.clear();
    let at = now + Duration::from_secs(6);
    let criticals = battle
        .players
        .get_mut(&VICTIM)
        .unwrap()
        .apply_impact_criticals(
            &[strike(Device::TrackLeft), strike(Device::Crew(crew))],
            1.0,
            at,
            &tracing::Span::none(),
        );
    tracing::info_span!("test.parked_ram").in_scope(|| {
        battle.publish_parked_collision_damage(
            &mut delivery,
            &wire,
            VICTIM,
            &criticals,
            wire::DamageInfoSource::Ramming(32),
            (at, 6.0),
        )
    });
    assert_eq!(damage_codes(&delivery), [6, 2]);
    assert!(
        delivery
            .track_updates
            .iter()
            .all(|(peer, _, _)| *peer == SHOOTER)
    );
    delivery.track_updates.clear();
    tick(battle, &mut delivery, 6);
    assert!(observed(&delivery, "vehicleDamageInfoList").is_empty());
    referee(id, &wire, battle, &mut delivery).attempts_to(follow(32));
    delivery.track_updates.clear();
    battle
        .players
        .get_mut(&VICTIM)
        .unwrap()
        .apply_damage(10, now, &tracing::Span::none());
    tick(battle, &mut delivery, 6);
    assert!(observed(&delivery, "vehicleHealthInfo").is_empty());
    let spans = analyst.asks(finished_spans);
    let updates: Vec<_> = spans
        .iter()
        .filter(|span| span.name == "battles.parked_vehicle_hud")
        .collect();
    assert_eq!(updates.len(), 4);
    for update in updates {
        assert!(spans.iter().any(|span| matches!(
            span.name.as_ref(),
            "battles.spotting" | "test.parked_ram"
        ) && update.parent_span_id == span.span_context.span_id()));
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

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn parked_vehicle_death_cancels_the_watched_repair_before_switching_to_a_living_ally() {
    use wot_shared_kernel::Device;

    let (id, mut battle, wire) = projectile_battle(&[1, 1, 1, 2]);
    let now = battle.started_at;
    battle.players.get_mut(&SHOOTER).unwrap().tank.health = 0;
    for (peer, device) in [
        (VICTIM, Device::TrackLeft),
        (NEARBY_VICTIM, Device::TrackRight),
    ] {
        battle
            .players
            .get_mut(&peer)
            .unwrap()
            .apply_impact_criticals(
                &[Some(break_device(device, 10.0))],
                1.0,
                now,
                &tracing::Span::none(),
            );
    }
    let mut delivery = ImpactDelivery::default();
    let mut simulation = BattleSimulation {
        active: [(id, battle)].into(),
        engagements: [(VICTIM, id)].into(),
        wire: Some(wire.clone()),
    };
    simulation.remove_participant_with_delivery(&mut delivery, VICTIM);
    let battle = simulation.active.get_mut(&id).unwrap();
    referee(id, &wire, battle, &mut delivery).attempts_to(follow(22));
    assert!(battle.players[&SHOOTER].parked_hud.is_some());
    let root = delivery
        .track_updates
        .iter()
        .find_map(|(peer, kind, data)| {
            (*peer == SHOOTER
                && *kind == NrlCreateNode::ID
                && data.get(5..9) == Some(&22u32.to_le_bytes()))
            .then(|| u16::from_be_bytes(data[..2].try_into().unwrap()))
        })
        .unwrap();
    let round_deadline = battle.round.deadline;
    delivery.track_updates.clear();

    let (previous, health) =
        battle
            .players
            .get_mut(&VICTIM)
            .unwrap()
            .apply_damage(100, now, &tracing::Span::none());
    assert_eq!(health, 0);
    battle.publish_death(
        &mut delivery,
        &wire,
        VICTIM,
        22,
        previous,
        avatar::DROWNING_ATTACK_REASON,
    );
    assert_eq!(battle.players[&SHOOTER].spectating, Some(32));
    let switch = delivery
        .track_updates
        .iter()
        .position(|(peer, kind, data)| {
            *peer == SHOOTER && *kind == NrlData::ID && data == &root.to_be_bytes()
        })
        .unwrap();
    delivery.track_updates.truncate(switch);
    let rows = observed_values(&wire, &delivery, root, "destroyedDevicesIsRepairing");
    let [ScriptValue::Seq(rows)] = rows.as_slice() else {
        panic!("expected repair cancellation")
    };
    let [ScriptValue::Dict(row)] = rows.as_slice() else {
        panic!("expected one device")
    };
    assert_eq!(row["extraIndex"], ScriptValue::UInt8(wire.track_extras[0]));
    assert_eq!(row["timeLeft"], ScriptValue::Float32(0.0));
    let health = observed_values(&wire, &delivery, root, "vehicleHealthInfo");
    let [ScriptValue::Dict(state)] = health.as_slice() else {
        panic!("expected fatal health")
    };
    assert_eq!(
        state["deathReasonID"],
        ScriptValue::Int8(avatar::DROWNING_ATTACK_REASON as i8)
    );
    assert!(
        battle.players[&NEARBY_VICTIM]
            .tank
            .condition
            .repair(Device::TrackRight)
            .is_some()
    );
    assert_eq!(battle.round.deadline, round_deadline);
    delivery.track_updates.clear();
    battle.publish_death(
        &mut delivery,
        &wire,
        VICTIM,
        22,
        previous,
        avatar::DROWNING_ATTACK_REASON,
    );
    assert!(delivery.track_updates.is_empty());
    let mut official = referee(id, &wire, battle, &mut delivery);
    official.attempts_to(resolve_damage_at(now + Duration::from_secs(11)));
    assert!(
        battle.players[&NEARBY_VICTIM]
            .tank
            .condition
            .repair(Device::TrackRight)
            .is_none()
    );
}

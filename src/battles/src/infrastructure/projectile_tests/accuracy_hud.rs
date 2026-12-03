use super::*;
use crate::application::{VehicleCommand, VehicleControl};

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn owner_receives_settling_dispersion_on_a_stationary_marker_and_retries_delivery() {
    let (id, mut battle, wire) = flight::flight_battle(10.0);
    let tank = &mut battle.players.get_mut(&SHOOTER).unwrap().tank;
    let gun = &mut tank.performance.as_mut().unwrap().gun;
    gun.base_dispersion_angle = Some(0.005);
    gun.dispersion_after_shot = 4.0;
    gun.aiming_time = 1.0;
    let now = battle.started_at;
    let component = wire
        .dispatch
        .entity_from_name("GunMarkerComponent")
        .unwrap()
        .1;
    let (i, prop) = component
        .properties
        .iter()
        .enumerate()
        .find(|(_, p)| &*p.name == "gunMarker")
        .unwrap();
    let node = (2049 + i as u16).to_be_bytes();
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let mut delivery = ImpactDelivery::default();
    tracing::subscriber::with_default(
        tracing_subscriber::registry()
            .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("accuracy"))),
        || {
            let request = tracing::info_span!("test.server_marker_request");
            let control = |battle: &mut Battle, delivery: &mut ImpactDelivery, enabled| {
                assert_eq!(
                    battle.control(
                        delivery,
                        &wire,
                        id,
                        VehicleControl {
                            participant: SHOOTER,
                            entity_id: 11,
                            method: "setServerMarker".into(),
                            argument_count: 1,
                            command: VehicleCommand::SetServerMarker(enabled),
                        },
                        now,
                        &request
                    ),
                    "accepted"
                );
            };
            request.in_scope(|| control(&mut battle, &mut delivery, true));
            let publish = |battle: &mut Battle, delivery: &mut ImpactDelivery| {
                battle
                    .players
                    .get_mut(&SHOOTER)
                    .unwrap()
                    .publish_gun_marker_if_changed(delivery, &wire, SHOOTER, None);
            };
            delivery.reject_nrl_node = Some(node);
            publish(&mut battle, &mut delivery);
            assert!(battle.players[&SHOOTER].last_gun_marker.is_none());
            delivery.reject_nrl_node = None;
            publish(&mut battle, &mut delivery);
            assert_eq!(
                battle.fire(&mut delivery, &wire, id, SHOOTER, now).unwrap(),
                "launched"
            );
            publish(&mut battle, &mut delivery);
            battle
                .players
                .get_mut(&SHOOTER)
                .unwrap()
                .tank
                .advance_gun(0.25);
            publish(&mut battle, &mut delivery);
            publish(&mut battle, &mut delivery);
            control(&mut battle, &mut delivery, false);
            publish(&mut battle, &mut delivery);
        },
    );
    let markers: Vec<_> = delivery
        .track_updates
        .iter()
        .filter(|(_, kind, bytes)| *kind == NrlData::ID && bytes.starts_with(&node))
        .map(|(peer, _, bytes)| {
            assert_eq!(*peer, SHOOTER);
            let ScriptValue::Dict(row) = ScriptValue::read(&mut &bytes[2..], &prop.ty).unwrap()
            else {
                panic!("expected gun marker")
            };
            let ScriptValue::Float32(dispersion) = row["dispersion"] else {
                panic!("expected marker dispersion")
            };
            (
                row["gunPosition"].clone(),
                row["shotVector"].clone(),
                dispersion,
            )
        })
        .collect();
    let [base, fired, settling] = markers.as_slice() else {
        panic!("expected three changes, got {markers:?}")
    };
    assert_eq!(base.0, settling.0);
    assert_eq!(base.1, settling.1);
    assert_eq!(base.2, 0.005);
    assert!(settling.2 > base.2 && settling.2 < fired.2);
    drop(battle);
    let spans = exporter.get_finished_spans().unwrap();
    let fired_span = spans
        .iter()
        .find(|span| span.name == "battles.shot")
        .unwrap();
    let under_shot = spans
        .iter()
        .filter(|span| {
            span.parent_span_id == fired_span.span_context.span_id()
                && span
                    .attributes
                    .iter()
                    .any(|a| a.key.as_str() == "input.gun.dispersion_radians")
        })
        .count();
    assert_eq!(under_shot, 2);
    let failure = spans
        .iter()
        .find(|span| {
            span.name == "battles.replication"
                && matches!(span.status, opentelemetry::trace::Status::Error { .. })
        })
        .unwrap();
    assert!(!failure.events.is_empty());
    assert!(spans.iter().any(|span| span.name == "battles.control"
        && span.span_context.span_id() == failure.parent_span_id));
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn native_targeting_info_uses_resource_coefficients_and_zero_multiplier_for_disabled_rng() {
    let (id, mut battle, wire) = projectile_battle(&[1, 2]);
    let mut delivery = ImpactDelivery::default();
    let tank = &mut battle.players.get_mut(&SHOOTER).unwrap().tank;
    let profile = tank.performance.as_mut().unwrap();
    profile.gun.aiming_time = 2.0;
    profile.gun.dispersion_multiplier = 0.8;
    profile.gun.dispersion_additive_multiplier = 0.75;
    profile.gun.dispersion_turret_rotation = 2.0;
    profile.mobility.dispersion_movement = 0.3;
    profile.mobility.dispersion_rotation = 4.0;
    profile.gun.dispersion_after_shot = 3.0;
    profile.gunner_materials = vec![45];
    let aid = wire
        .consumables
        .values()
        .find(|item| item.kind == crate::domain::consumables::ConsumableKind::Medical)
        .unwrap()
        .id;
    tank.consumables = wire.installed_consumables(&[(i32::from(aid) << 8) | 11]);
    for enabled in [true, false] {
        tank.parameters.combat_rng = enabled;
        wire.publish_targeting_info(&mut delivery, SHOOTER, tank, true)
            .unwrap();
    }
    let states = owner_hud_updates(&delivery, &wire, SHOOTER, "targetingInfo");
    let [ScriptValue::Dict(value), ScriptValue::Dict(disabled)] = states.as_slice() else {
        panic!("expected targeting info for both settings");
    };
    for (name, expected) in [
        ("shotDispMultiplierFactor", 0.8),
        ("gunShotDispersionFactorsTurretRotation", 2.0),
        ("chassisShotDispersionFactorsMovement", 0.3),
        ("chassisShotDispersionFactorsRotation", 4.0),
        ("gunShotDispersionFactorsAfterShot", 3.0),
        ("aimingTime", 2.0),
    ] {
        assert_eq!(value[name], ScriptValue::Float32(expected));
    }
    assert_eq!(
        disabled["shotDispMultiplierFactor"],
        ScriptValue::Float32(0.0)
    );

    tank.parameters.combat_rng = true;
    let start = battle.started_at;
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("gunner")));
    tracing::subscriber::with_default(subscriber, || {
        let injury = tracing::info_span!("test.gunner_injury");
        battle
            .players
            .get_mut(&SHOOTER)
            .unwrap()
            .apply_impact_criticals(
                &[Some(break_device(wot_shared_kernel::Device::Crew(45), 0.0))],
                0.75,
                start,
                &injury,
            );
        delivery.track_updates.clear();
        battle.advance_vehicles(&mut delivery, &wire, id, start + TICK);
        let stun = tracing::info_span!("test.stun");
        let player = battle.players.get_mut(&SHOOTER).unwrap();
        player.pending_stun = Some((start + 3 * TICK, stun.clone()));
        player.track_targeting_change(Some(&stun), |tank| tank.set_stun_traverse(Some(0.5)));
        battle.advance_vehicles(&mut delivery, &wire, id, start + 2 * TICK);
        battle.expire_stuns(&mut delivery, &wire, start + 3 * TICK);
        battle.advance_vehicles(&mut delivery, &wire, id, start + 3 * TICK);
        assert_eq!(
            battle.activate_consumable(&mut delivery, &wire, SHOOTER, aid, start + 4 * TICK, false),
            "consumable_activated"
        );
        battle.advance_vehicles(&mut delivery, &wire, id, start + 4 * TICK);
    });
    drop(battle);
    let spans = exporter.get_finished_spans().unwrap();
    for cause in [
        "test.gunner_injury",
        "test.stun",
        "battles.activate_consumable",
    ] {
        let parent = spans.iter().find(|span| span.name == cause).unwrap();
        assert!(spans.iter().any(|span| {
            span.name == "battles.replication"
                && span.parent_span_id == parent.span_context.span_id()
                && span.attributes.iter().any(|a| {
                    a.key.as_str() == "input.replication.kind"
                        && a.value.to_string() == "targeting_info"
                })
        }));
    }
    let states = owner_hud_updates(&delivery, &wire, SHOOTER, "targetingInfo");
    let [
        ScriptValue::Dict(injured),
        ScriptValue::Dict(stunned),
        ScriptValue::Dict(expired),
        ScriptValue::Dict(treated),
    ] = states.as_slice()
    else {
        panic!("expected injury, stun, expiry and treatment updates");
    };
    for key in ["maxTurretRotationSpeed", "maxGunRotationSpeed"] {
        let injury_rate = 0.57 * 0.75;
        assert_eq!(injured[key], ScriptValue::Float32(injury_rate));
        assert_eq!(stunned[key], ScriptValue::Float32(injury_rate * 0.5));
        assert_eq!(expired[key], injured[key]);
        assert_eq!(treated[key], value[key]);
    }
    assert_eq!(
        injured["shotDispMultiplierFactor"],
        ScriptValue::Float32(0.8 / 0.57)
    );
    assert_eq!(injured["aimingTime"], ScriptValue::Float32(2.0 / 0.57));
    assert_eq!(
        treated["shotDispMultiplierFactor"],
        value["shotDispMultiplierFactor"]
    );
    assert_eq!(treated["aimingTime"], value["aimingTime"]);
}

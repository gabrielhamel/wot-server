use super::*;
use std::f32::consts::{FRAC_PI_2, PI};

fn decoded_overturn(delivery: &ImpactDelivery, wire: &ArenaWire) -> Vec<(u8, f64, f64)> {
    let component = wire.dispatch.entity_from_name("OwnVehicle").unwrap().1;
    let (index, property) = component
        .properties
        .iter()
        .enumerate()
        .find(|(_, p)| p.name.as_ref() == "overturnLevel")
        .unwrap();
    let node = (1026 + index as u16).to_be_bytes();
    delivery
        .track_updates
        .iter()
        .filter_map(|(client, id, payload)| {
            if *id != NrlData::ID || !payload.starts_with(&node) {
                return None;
            }
            assert_eq!(*client, VICTIM);
            let mut body = &payload[4..];
            assert_eq!(usize::from(payload[3]), body.len());
            let ScriptValue::Dict(fields) = ScriptValue::read(&mut body, &property.ty).unwrap()
            else {
                panic!("expected overturn dictionary")
            };
            let ScriptValue::UInt8(level) = fields["level"] else {
                panic!("expected level")
            };
            let ScriptValue::Seq(times) = &fields["times"] else {
                panic!("expected times")
            };
            let [ScriptValue::Float64(start), ScriptValue::Float64(deadline)] = times.as_slice()
            else {
                panic!("expected start and deadline")
            };
            assert!(body.is_empty());
            Some((level, *start, *deadline))
        })
        .collect()
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn side_and_roof_recovery_reach_only_the_owner_and_publish_the_upright_pose() {
    for roll in [-FRAC_PI_2, FRAC_PI_2, PI] {
        let (id, mut battle, wire) = projectile_battle(&[1, 2]);
        battle.parameters.spotting_system =
            crate::domain::parameters::SpottingSystem::EveryoneVisible;
        battle.physics = physics::ArenaPhysics::new(
            &battle.ground,
            &battle.obstacles,
            [Vec2::splat(-50.0), Vec2::splat(50.0)],
            battle.parameters,
        )
        .unwrap();
        let player = battle.players.get_mut(&VICTIM).unwrap();
        let position = Vec3::new(10.0, 4.0, 0.0);
        let direction = Vec3::X * roll;
        player.vehicle.position = position;
        player.vehicle.direction = direction;
        player
            .tank
            .sync_physics(position, direction, 0.0, 0.0, false);
        player.tank.parameters.settle_time_seconds = 1.0;
        player.tank.parameters.recovery_time_seconds = 1.0;
        let exporter = InMemorySpanExporter::default();
        let provider = SdkTracerProvider::builder()
            .with_simple_exporter(exporter.clone())
            .build();
        let sub = tracing_subscriber::registry()
            .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("overturn")));
        let mut delivery = ImpactDelivery::default();
        let start = battle.started_at;
        battle.round.deadline = start + Duration::from_secs(90);
        tracing::subscriber::with_default(sub, || {
            battle.players.get_mut(&VICTIM).unwrap().pending_drive =
                Some(tracing::info_span!("test.overturn_command"));
            let mut simulation = BattleSimulation {
                active: [(id, battle)].into(),
                engagements: Default::default(),
                wire: Some(wire.clone()),
            };
            for tick in 1..=100 {
                // A parked overturned hull can creep, repeatedly waking the solver.
                if tick >= 11 {
                    let battle = simulation.active.get_mut(&id).unwrap();
                    battle.physics.seed_vehicle_velocity(
                        &mut battle.players,
                        VICTIM,
                        Vec3::Z * 0.65,
                        0.0,
                    );
                }
                simulation.tick_with_delivery(&mut delivery, start + TICK * tick);
                let status = decoded_overturn(&delivery, &wire);
                if tick <= 10 {
                    assert!(status.is_empty());
                }
                if let [(_, _, _)] = status.as_slice() {
                    let owner = &simulation.active[&id].players[&VICTIM];
                    assert!(owner.tank.is_tipped());
                    assert!((owner.vehicle.direction.x.abs() - roll.abs()).abs() < 0.2);
                }
                if let [(_, _, deadline), (0, _, _)] = status.as_slice() {
                    let now = f64::from(tick) * TICK.as_secs_f64();
                    assert!(now >= *deadline && now < deadline + TICK.as_secs_f64() + 0.001);
                    let owner = &simulation.active[&id].players[&VICTIM];
                    let poses = delivery.positions.take().unwrap();
                    assert!(
                        poses
                            .vehicles
                            .iter()
                            .any(|pose| pose.entity_id == owner.vehicle.entity_id
                                && pose.position == owner.vehicle.position
                                && pose.direction == owner.vehicle.direction)
                    );
                    assert!(
                        poses
                            .recipients
                            .iter()
                            .any(|(peer, visible)| *peer == SHOOTER
                                && visible.contains(&owner.vehicle.entity_id))
                    );
                    assert!(!owner.tank.is_tipped());
                    return;
                }
            }
            panic!(
                "recovery did not finish for roll {roll}: {:?}",
                decoded_overturn(&delivery, &wire)
            );
        });
        let updates = decoded_overturn(&delivery, &wire);
        assert_eq!(updates.len(), 2);
        assert_eq!(updates[0].0, 2);
        assert!(updates[0].2 > updates[0].1 && updates[0].2 - updates[0].1 <= 1.0);
        let spans = exporter.get_finished_spans().unwrap();
        let command = spans
            .iter()
            .find(|s| s.name == "test.overturn_command")
            .unwrap();
        let placement = spans
            .iter()
            .find(|s| {
                s.name == "battles.world_motion"
                    && s.attributes.iter().any(|a| {
                        a.key.as_str() == "output.outcome" && a.value.to_string() == "recovered"
                    })
            })
            .unwrap();
        assert_eq!(
            placement.span_context.trace_id(),
            command.span_context.trace_id()
        );
        assert!(spans.iter().any(|s| {
            s.name == "battles.replication"
                && s.parent_span_id == placement.span_context.span_id()
                && s.attributes.iter().any(|a| {
                    a.key.as_str() == "input.replication.kind" && a.value.to_string() == "position"
                })
        }));
        assert!(spans.iter().any(|span| {
            span.name == "battles.world_motion"
                && span.attributes.iter().any(|field| {
                    field.key.as_str() == "output.world.recovery_eligible"
                        && field.value.to_string() == "true"
                })
        }));
        for outcome in ["started", "recovered"] {
            let transition = spans
                .iter()
                .find(|s| {
                    s.name == "battles.overturn_recovery"
                        && s.attributes.iter().any(|a| {
                            a.key.as_str() == "output.outcome" && a.value.to_string() == outcome
                        })
                })
                .unwrap();
            assert_eq!(
                command.span_context.trace_id(),
                transition.span_context.trace_id()
            );
            assert!(spans.iter().any(|s| s.name == "test.track_delivery"
                && s.parent_span_id == transition.span_context.span_id()));
        }
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn recovery_entry_keeps_deadline_and_training_capability_and_clears_after_delivery_retry() {
    let (id, mut battle, wire) = projectile_battle(&[1, 2]);
    let player = battle.players.get_mut(&VICTIM).unwrap();
    player.entered = false;
    let ScriptValue::Dict(avatar) = &player.entry.as_ref().unwrap().base_properties else {
        panic!("expected Avatar")
    };
    assert_eq!(
        avatar["arenaExtraData"],
        ScriptValue::Python(wot_platform::mercury::script::PythonValue::Decoded(
            wot_platform::pickle!({"bonusCapsOverrides": {2: {"add": {"LIFT_OVER"}}}, "battleLevel": 1})
        ))
    );
    player.tank.recovery.status = OverturnStatus::Countdown {
        start: 3.0,
        deadline: 18.0,
    };
    battle.started_at = Instant::now() - Duration::from_secs(8);
    let start = battle.started_at;
    let mut simulation = BattleSimulation {
        active: [(id, battle)].into(),
        engagements: [(VICTIM, id)].into(),
        wire: Some(wire.clone()),
    };
    let mut delivery = ImpactDelivery::default();
    simulation
        .enter_with_delivery(&mut delivery, VICTIM)
        .unwrap();
    let first = decoded_overturn(&delivery, &wire);
    assert_eq!(first.len(), 1);
    assert_eq!((first[0].0, first[0].2), (2, 18.0));
    assert!((8.0..=start.elapsed().as_secs_f64()).contains(&first[0].1));
    assert!(first[0].1 < first[0].2);
    let player = simulation
        .active
        .get_mut(&id)
        .unwrap()
        .players
        .get_mut(&VICTIM)
        .unwrap();
    let component = wire.dispatch.entity_from_name("OwnVehicle").unwrap().1;
    let index = component
        .properties
        .iter()
        .position(|p| p.name.as_ref() == "overturnLevel")
        .unwrap();
    delivery.reject_nrl_node = Some((1026 + index as u16).to_be_bytes());
    player.tank.recovery.status = OverturnStatus::Blocked;
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let sub = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("overturn-retry")));
    tracing::subscriber::with_default(sub, || {
        let parent = tracing::info_span!("test.overturn_retry");
        player
            .tank
            .sync_physics(Vec3::Y, Vec3::X * PI, 0.0, 0.0, false);
        player.publish_overturn_if_changed(
            &mut delivery,
            &wire,
            VICTIM,
            18.0,
            false,
            Some(&parent),
        );
        assert_eq!(decoded_overturn(&delivery, &wire), first);
        delivery.reject_nrl_node = None;
        player.publish_overturn_if_changed(&mut delivery, &wire, VICTIM, 18.1, false, None);
        player.tank.recovery.placement_result(true, 18.2);
        player
            .tank
            .sync_physics(Vec3::ZERO, Vec3::ZERO, 0.0, 0.0, true);
        delivery.reject_nrl_node = Some((1026 + index as u16).to_be_bytes());
        player.publish_overturn_if_changed(&mut delivery, &wire, VICTIM, 18.2, true, None);
        delivery.reject_nrl_node = None;
        player.publish_overturn_if_changed(&mut delivery, &wire, VICTIM, 18.3, false, None);
        player.publish_overturn_if_changed(&mut delivery, &wire, VICTIM, 18.4, false, None);
    });
    let spans = exporter.get_finished_spans().unwrap();
    let parent = spans
        .iter()
        .find(|s| s.name == "test.overturn_retry")
        .unwrap();
    let failed = spans
        .iter()
        .find(|s| s.name == "battles.overturn_recovery")
        .unwrap();
    assert_eq!(failed.parent_span_id, parent.span_context.span_id());
    for (key, value) in [
        ("input.recovery.state", "blocked"),
        ("output.outcome", "delivery_failed"),
        ("output.delivered.count", "0"),
    ] {
        assert!(
            failed
                .attributes
                .iter()
                .any(|a| a.key.as_str() == key && a.value.to_string() == value)
        );
    }

    let completed = spans
        .iter()
        .find(|span| {
            span.name == "battles.overturn_recovery"
                && span.attributes.iter().any(|attr| {
                    attr.key.as_str() == "output.outcome" && attr.value.to_string() == "recovered"
                })
        })
        .unwrap();
    assert_eq!(completed.parent_span_id, parent.span_context.span_id());
    let updates = decoded_overturn(&delivery, &wire);
    assert_eq!(&updates[1..], &[(3, 18.1, 18.1), (0, 18.3, 18.3)]);
}

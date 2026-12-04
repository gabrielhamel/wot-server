use super::*;
use crate::{
    application::{VehicleCommand, VehicleControl},
    domain::vehicle::Aim,
};
use std::f32::consts::{FRAC_PI_2, PI};

fn own_property_updates(
    delivery: &ImpactDelivery,
    wire: &ArenaWire,
    name: &str,
) -> Vec<ScriptValue> {
    let component = wire.dispatch.entity_from_name("OwnVehicle").unwrap().1;
    let (index, property) = component
        .properties
        .iter()
        .enumerate()
        .find(|(_, p)| p.name.as_ref() == name)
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
            let value = ScriptValue::read(&mut body, &property.ty).unwrap();
            assert!(body.is_empty());
            Some(value)
        })
        .collect()
}

fn decoded_overturn(delivery: &ImpactDelivery, wire: &ArenaWire) -> Vec<(u8, f64, f64)> {
    own_property_updates(delivery, wire, "overturnLevel")
        .into_iter()
        .map(|value| {
            let ScriptValue::Dict(fields) = value else {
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
            (level, *start, *deadline)
        })
        .collect()
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn side_and_roof_recovery_reach_only_the_owner_and_publish_the_upright_pose() {
    let _untraced = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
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
        if roll != PI {
            let profile = player.tank.performance.as_mut().unwrap();
            profile.turret_bounds = Some([Vec3::new(-0.6, 0.0, -0.6), Vec3::splat(0.6)]);
        }
        let position = Vec3::new(10.0, 4.0, 0.0);
        let direction = Vec3::X * roll;
        player.tank.aim_at(Aim::HullAngles {
            yaw: 0.7,
            pitch: -0.1,
        });
        player.tank.advance_gun(1.0);
        player.vehicle.position = position;
        player.vehicle.direction = direction;
        player
            .tank
            .sync_physics(position, direction, 0.0, 0.0, false);
        player.tank.parameters.settle_time_seconds = 1.0;
        player.tank.parameters.recovery_time_seconds = 1.0;
        let roof_down = roll == PI;
        let initial_lock = player.tank.fixed_aim();
        assert_eq!(initial_lock.is_some(), roof_down);
        let frozen_angles = player.tank.packed_gun_angles();
        let avatar_id = player.avatar_id;
        let exporter = InMemorySpanExporter::default();
        let provider = SdkTracerProvider::builder()
            .with_simple_exporter(exporter.clone())
            .build();
        let sub = tracing_subscriber::registry()
            .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("overturn")));
        let mut delivery = ImpactDelivery::default();
        let own = wire.dispatch.entity_from_name("OwnVehicle").unwrap().1;
        let fixed_aim_index = own
            .properties
            .iter()
            .position(|prop| prop.name.as_ref() == "fixAngles")
            .unwrap();
        delivery.reject_nrl_node = roof_down.then(|| (1026 + fixed_aim_index as u16).to_be_bytes());
        let start = battle.started_at;
        battle.round.deadline = start + Duration::from_secs(90);
        tracing::subscriber::with_default(sub, || {
            battle.players.get_mut(&VICTIM).unwrap().pending_drive =
                Some(tracing::info_span!("test.overturn_command"));
            let mut simulation = BattleSimulation {
                active: [(id, battle)].into(),
                engagements: [(VICTIM, id)].into(),
                wire: Some(wire.clone()),
            };
            for tick in 1..=100 {
                simulation.vehicle_control_with_delivery(
                    &mut delivery,
                    VehicleControl {
                        participant: VICTIM,
                        entity_id: avatar_id,
                        method: "vehicle_stopTrackingWithGun".into(),
                        argument_count: 2,
                        command: VehicleCommand::AimAngles {
                            yaw: -1.0,
                            pitch: 0.2,
                        },
                    },
                );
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
                if tick == 1 {
                    assert!(own_property_updates(&delivery, &wire, "fixAngles").is_empty());
                    delivery.reject_nrl_node = None;
                }
                let owner = &simulation.active[&id].players[&VICTIM];
                if roof_down {
                    assert_eq!(owner.tank.packed_gun_angles(), frozen_angles);
                }
                let status = decoded_overturn(&delivery, &wire);
                if tick <= 10 {
                    assert!(status.is_empty());
                }
                if let [(_, _, _)] = status.as_slice() {
                    let owner = &simulation.active[&id].players[&VICTIM];
                    assert!(owner.tank.is_tipped());
                    assert!((owner.vehicle.direction.x.abs() - roll.abs()).abs() < 0.2);
                    if !roof_down {
                        assert_ne!(owner.tank.packed_gun_angles(), frozen_angles);
                    }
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
                            .any(|(peer, visible, _)| *peer == SHOOTER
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
        let fixed_aim = own_property_updates(&delivery, &wire, "fixAngles");
        if let Some([yaw, pitch]) = initial_lock {
            let [ScriptValue::Dict(angles), ScriptValue::None] = fixed_aim.as_slice() else {
                panic!("expected a single native aim lock and release: {fixed_aim:?}");
            };
            assert_eq!(angles["turretYaw"], ScriptValue::Float32(yaw));
            assert_eq!(angles["gunPitch"], ScriptValue::Float32(pitch));
        } else {
            assert!(fixed_aim.is_empty());
        }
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
        let aim_outcome = if roof_down {
            "vehicle_overturned"
        } else {
            "accepted"
        };
        assert!(spans.iter().any(|span| {
            span.name == "battles.control"
                && span.attributes.iter().any(|a| {
                    a.key.as_str() == "output.outcome" && a.value.to_string() == aim_outcome
                })
        }));
        if roof_down {
            for locked in ["true", "false"] {
                let transition = spans
                    .iter()
                    .find(|span| {
                        span.name == "battles.fixed_aim"
                            && span.attributes.iter().any(|a| {
                                a.key.as_str() == "input.aim.locked"
                                    && a.value.to_string() == locked
                            })
                            && span.attributes.iter().any(|a| {
                                a.key.as_str() == "output.delivered.count"
                                    && a.value.to_string() == "1"
                            })
                    })
                    .unwrap();
                assert_eq!(
                    transition.span_context.trace_id(),
                    command.span_context.trace_id()
                );
                assert!(spans.iter().any(|span| span.name == "test.track_delivery"
                    && span.parent_span_id == transition.span_context.span_id()));
            }
            let failed_lock = spans
                .iter()
                .find(|span| {
                    span.name == "battles.fixed_aim"
                        && span.attributes.iter().any(|a| {
                            a.key.as_str() == "output.outcome"
                                && a.value.to_string() == "delivery_failed"
                        })
                })
                .unwrap();
            assert_eq!(
                failed_lock.span_context.trace_id(),
                command.span_context.trace_id()
            );
            assert!(matches!(
                failed_lock.status,
                opentelemetry::trace::Status::Error { .. }
            ));
        } else {
            assert!(!spans.iter().any(|span| span.name == "battles.fixed_aim"));
        }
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
    player.entry_pending = true;
    let ScriptValue::Dict(avatar) = &player.entry.as_ref().unwrap().base_properties else {
        panic!("expected Avatar")
    };
    assert_eq!(
        avatar["arenaExtraData"],
        ScriptValue::Python(wot_platform::mercury::script::PythonValue::Decoded(
            wot_platform::pickle!({"bonusCapsOverrides": {2: {"add": {"LIFT_OVER", "NO_ALLY_DAMAGE", "CUSTOM_ALLY_DAMAGE_EFFECT"}}}, "battleLevel": 1})
        ))
    );
    player.tank.recovery.status = OverturnStatus::Countdown {
        start: 3.0,
        deadline: 18.0,
    };
    player
        .tank
        .sync_physics(Vec3::Y, Vec3::X * PI, 0.0, 0.0, false);
    battle.started_at = Instant::now() - Duration::from_secs(8);
    let start = battle.started_at;
    let bootstrap = player.entry.as_ref().unwrap().encode(
        &wire.dispatch,
        battle.map.geometry.clone(),
        std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, 0),
    );
    let mut simulation = BattleSimulation {
        active: [(id, battle)].into(),
        engagements: [(VICTIM, id)].into(),
        wire: Some(wire.clone()),
    };
    let mut delivery = ImpactDelivery::default();
    simulation
        .complete_entry(&mut delivery, VICTIM, id, bootstrap)
        .unwrap();
    assert!(matches!(
        own_property_updates(&delivery, &wire, "fixAngles").as_slice(),
        [ScriptValue::Dict(_)]
    ));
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

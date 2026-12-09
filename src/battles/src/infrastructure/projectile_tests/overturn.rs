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
        assert_eq!(player.tank.fixed_aim(), None);
        let airborne_angles = player.tank.packed_gun_angles();
        let mut landed_aim = None;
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
                }
                let owner = &simulation.active[&id].players[&VICTIM];
                if tick == 1 {
                    assert_ne!(owner.tank.packed_gun_angles(), airborne_angles);
                }
                if let Some(angles) = owner.tank.fixed_aim() {
                    assert_eq!(*landed_aim.get_or_insert(angles), angles);
                    delivery.reject_nrl_node = None;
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
                        assert_ne!(owner.tank.packed_gun_angles(), airborne_angles);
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
        assert_eq!(updates[0].0, if roof_down { 2 } else { 1 });
        assert!(updates[0].2 > updates[0].1 && updates[0].2 - updates[0].1 <= 1.0);
        let fixed_aim = own_property_updates(&delivery, &wire, "fixAngles");
        assert_eq!(landed_aim.is_some(), roof_down);
        if let Some([yaw, pitch]) = landed_aim {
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
        let gun_lock_element = ArenaWire::bind_fixed_property(
            &wire.dispatch,
            wire.dispatch.entity_from_name("Avatar").unwrap().0,
            "isGunLocked",
            &ScriptValue::UInt8(0),
            1,
        )
        .unwrap();
        let locks: Vec<_> = delivery
            .avatar_properties
            .iter()
            .filter(|(_, element, _)| *element == gun_lock_element)
            .map(|(peer, _, bytes)| (*peer, bytes.as_slice()))
            .collect();
        if roof_down {
            assert_eq!(locks, [(VICTIM, &[1][..]), (VICTIM, &[0][..])]);
            let lock = spans
                .iter()
                .find(|span| {
                    span.name == "battles.gun_lock"
                        && span.attributes.iter().any(|a| {
                            a.key.as_str() == "input.aim.locked" && a.value.to_string() == "true"
                        })
                })
                .unwrap();
            assert_eq!(
                lock.span_context.trace_id(),
                command.span_context.trace_id()
            );
            assert!(
                spans
                    .iter()
                    .any(|span| span.name == "test.avatar_property_delivery"
                        && span.parent_span_id == lock.span_context.span_id())
            );
        } else {
            assert!(locks.is_empty());
        }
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
            wot_platform::pickle!({"bonusCapsOverrides": {2: {"add": {"COMMON_CHAT", "LIFT_OVER", "NO_ALLY_DAMAGE", "CUSTOM_ALLY_DAMAGE_EFFECT"}}}, "battleLevel": 1})
        ))
    );
    player.tank.recovery.status = OverturnStatus::Countdown {
        start: 3.0,
        deadline: 18.0,
    };
    player
        .tank
        .sync_physics(Vec3::Y, Vec3::X * PI, 0.0, 0.0, false);
    player.tank.set_body_support(true);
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

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn disabling_auto_flip_warns_on_either_side_and_only_destroys_a_supported_roof() {
    let _untraced = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    for roll in [-FRAC_PI_2, FRAC_PI_2, PI] {
        let parameters = BattleParameters {
            auto_flip_enabled: false,
            overturn_destruction_time_seconds: 1.0,
            ..Default::default()
        };
        let (id, mut battle, wire) = prepare_projectile_battle(&[1, 2], parameters, None);
        battle.physics = physics::ArenaPhysics::new(
            &battle.ground,
            &battle.obstacles,
            [Vec2::splat(-100.0), Vec2::splat(100.0)],
            parameters,
        )
        .unwrap();
        let victim = battle.players.get_mut(&VICTIM).unwrap();
        let ScriptValue::Dict(avatar) = &victim.entry.as_ref().unwrap().base_properties else {
            panic!("expected Avatar");
        };
        assert_eq!(
            avatar["arenaExtraData"],
            ScriptValue::Python(wot_platform::mercury::script::PythonValue::Decoded(
                wot_platform::pickle!({
                    "bonusCapsOverrides": {2: {"add": {"COMMON_CHAT", "NO_ALLY_DAMAGE", "CUSTOM_ALLY_DAMAGE_EFFECT"}, "remove": {"LIFT_OVER"}}},
                    "battleLevel": 1
                })
            ))
        );
        let position = Vec3::new(10.0, 4.0, 0.0);
        let direction = Vec3::X * roll;
        victim
            .tank
            .sync_physics(position, direction, 0.0, 0.0, false);
        victim.vehicle.position = position;
        victim.vehicle.direction = direction;
        let entity = victim.vehicle.entity_id;
        let start = battle.started_at;
        let exporter = InMemorySpanExporter::default();
        let provider = SdkTracerProvider::builder()
            .with_simple_exporter(exporter.clone())
            .build();
        let subscriber = tracing_subscriber::registry().with(
            tracing_opentelemetry::layer().with_tracer(provider.tracer("overturn-destruction")),
        );
        let mut delivery = ImpactDelivery::default();
        tracing::subscriber::with_default(subscriber, || {
            battle.players.get_mut(&VICTIM).unwrap().pending_drive =
                Some(tracing::info_span!("test.overturn_command"));
            for tick in 1..=35 {
                battle.advance_vehicles(&mut delivery, &wire, id, start + TICK * tick);
                let victim = &battle.players[&VICTIM];
                if tick == 1 {
                    assert!(decoded_overturn(&delivery, &wire).is_empty());
                }
                if victim.death.is_some() {
                    break;
                }
                let seat = battle.bot_state(victim, None).own;
                let other = battle.bot_state(&battle.players[&SHOOTER], None).own;
                assert_eq!(seat.gun_locked, victim.tank.gun_lock_active());
                assert!(!other.gun_locked);
                assert_eq!(
                    other.overturn,
                    crate::application::bots::BotOverturnStatus::Safe
                );
                if victim.tank.is_resting_on_side() {
                    assert_eq!(
                        seat.overturn,
                        crate::application::bots::BotOverturnStatus::OnSide { ends_at_ms: None }
                    );
                }
            }
        });
        let victim = &battle.players[&VICTIM];
        let updates = decoded_overturn(&delivery, &wire);
        if roll == PI {
            let [(2, start, deadline), (0, _, _)] = updates.as_slice() else {
                panic!("expected roof countdown and close, got {updates:?}");
            };
            assert!((deadline - start - 1.0).abs() <= TICK.as_secs_f64());
            let death = victim.death.unwrap();
            assert_eq!(death.attacker, entity);
            assert_eq!(death.reason, avatar::OVERTURN_ATTACK_REASON);
            assert_eq!(victim.tank.health, 0);
            assert!(matches!(battle.round.phase, RoundPhase::Finished));
            drop(battle);
            drop(delivery);
            let spans = exporter.get_finished_spans().unwrap();
            let destruction = spans
                .iter()
                .find(|s| s.name == "battles.overturn_destruction")
                .unwrap();
            let command = spans
                .iter()
                .find(|s| s.name == "test.overturn_command")
                .unwrap();
            assert_eq!(
                destruction.span_context.trace_id(),
                command.span_context.trace_id()
            );
            assert!(spans.iter().any(|s| s.name == "battles.vehicle_death"
                && s.parent_span_id == destruction.span_context.span_id()
                && s.attributes.iter().any(
                    |a| a.key.as_str() == "input.damage.reason" && a.value.to_string() == "7"
                )));
        } else {
            assert!(victim.tank.is_resting_on_side());
            assert!(victim.tank.health > 0 && victim.death.is_none());
            assert!(matches!(updates.as_slice(), [(1, start, end)] if start == end));
        }
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU vehicle factors"]
fn side_changes_reload_progress_targeting_and_spotting_and_righting_restores_them() {
    let (id, mut battle, wire) = flight::flight_battle(10.0);
    let now = battle.started_at;
    let tank = &mut battle.players.get_mut(&SHOOTER).unwrap().tank;
    tank.parameters.combat_rng = true;
    let performance = tank.performance.as_mut().unwrap();
    performance.gun.loading.reload_time = 8.0;
    performance.gun.base_dispersion_angle = Some(0.005);
    performance.spotting = Some(wot_shared_kernel::VehicleSpotting {
        modifiers: Default::default(),
        view_range: 400.0,
        radio_range: 500.0,
        still_concealment: 0.0,
        moving_concealment: 0.0,
        firing_multiplier: 1.0,
        hull_bounds: [-Vec3::ONE, Vec3::ONE],
        hull_offset: Vec3::ZERO,
        turret_offset: Vec3::ZERO,
        turret_top: 1.0,
        gun_mount: Vec3::ZERO,
    });
    let base = tank.targeting_modifiers();
    let mut delivery = ImpactDelivery::default();
    assert_eq!(
        battle.fire(&mut delivery, &wire, id, SHOOTER, now).unwrap(),
        "launched"
    );
    let tank = &mut battle.players.get_mut(&SHOOTER).unwrap().tank;
    let roll = Vec3::X * FRAC_PI_2;
    let tipped_at = now + Duration::from_secs(2);
    tank.sync_physics(Vec3::ZERO, roll, 0.0, 0.0, false);
    assert_eq!(tank.targeting_modifiers(), base);
    tank.sync_physics(Vec3::ZERO, roll, 0.0, 0.0, true);
    assert!(tank.advance_ammunition(tipped_at));
    assert_eq!(tank.reload_timers()[0].unwrap().remaining(tipped_at), 12.0);
    let modifiers = tank.targeting_modifiers();
    assert_eq!(
        modifiers,
        [base[0] * 2.0, base[1] * 2.0, base[2] * 0.5, base[3] * 0.5]
    );
    assert_eq!(
        tank.spotting_state(12, 1, false, false, tipped_at)
            .view_range,
        200.0
    );
    wire.publish_targeting_info(&mut delivery, SHOOTER, tank, true)
        .unwrap();
    let attrs = owner_hud_updates(&delivery, &wire, SHOOTER, "syncVehicleAttrs");
    assert!(
        matches!(attrs.as_slice(), [ScriptValue::Dict(row)] if row["circularVisionRadius"] == ScriptValue::UInt16(200))
    );
    assert!(!tank.gun_lock_active());
    tank.sync_physics(Vec3::ZERO, Vec3::ZERO, 0.0, 0.0, true);
    let righted = tipped_at + Duration::from_secs(4);
    assert!(tank.advance_ammunition(righted));
    assert_eq!(tank.reload_timers()[0].unwrap().remaining(righted), 4.0);
    assert_eq!(tank.targeting_modifiers(), base);
    assert_eq!(
        tank.spotting_state(12, 1, false, false, righted).view_range,
        400.0
    );

    let filled = righted + Duration::from_secs(4);
    assert!(tank.advance_ammunition(filled));
    tank.sync_physics(Vec3::ZERO, roll, 0.0, 0.0, true);
    let player = battle.players.get_mut(&SHOOTER).unwrap();
    delivery.track_updates.clear();
    player.advance_ammunition(&mut delivery, &wire, SHOOTER, filled, 10.0);
    let reload = owner_hud_updates(&delivery, &wire, SHOOTER, "vehicleGunReloadTime");
    assert!(matches!(reload.as_slice(), [ScriptValue::Dict(row)]
        if row["baseTime"] == ScriptValue::Float32(16.0) && row["timeLeft"] == ScriptValue::Float32(0.0)));

    player.entered = false;
    delivery.observer_huds().follow(VICTIM, Some(SHOOTER));
    delivery.track_updates.clear();
    player
        .tank
        .sync_physics(Vec3::ZERO, Vec3::ZERO, 0.0, 0.0, true);
    player.advance_ammunition(&mut delivery, &wire, SHOOTER, filled, 10.0);
    assert!(!delivery.track_updates.is_empty());
    assert!(
        delivery
            .track_updates
            .iter()
            .all(|(peer, _, _)| *peer == VICTIM)
    );
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn submerged_barrel_rejects_the_shoot_command_without_spending_a_round() {
    let (id, mut battle, wire) = flight::flight_battle(10.0);
    let now = battle.started_at;
    let tank = &mut battle.players.get_mut(&SHOOTER).unwrap().tank;
    let profile = tank.performance.as_mut().unwrap();
    profile.gun.barrel_tip_z = Some(2.0);
    let tip = tank.barrel_tip();
    let pivot = tank.gun_ray().origin;
    battle.ground = Arc::new(terrain::Terrain::flat().with_water(
        tip + Vec3::new(-0.2, 0.1, -0.2),
        tip + Vec3::new(0.2, 0.1, 0.2),
    ));
    assert!(!battle.ground.submerged(pivot));
    let rounds = tank.rounds().collect::<Vec<_>>();
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let _subscriber = tracing::subscriber::set_default(
        tracing_subscriber::registry()
            .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("barrel"))),
    );
    let mut delivery = ImpactDelivery::default();
    let shoot = |battle: &mut Battle, delivery: &mut ImpactDelivery| {
        let request = tracing::info_span!("test.shoot");
        request.in_scope(|| {
            battle.control(
                delivery,
                &wire,
                id,
                VehicleControl {
                    participant: SHOOTER,
                    entity_id: 11,
                    method: "vehicle_shoot".into(),
                    argument_count: 0,
                    command: VehicleCommand::Shoot,
                },
                now,
                &request,
            )
        })
    };
    assert_eq!(shoot(&mut battle, &mut delivery), "barrel_under_water");
    assert_eq!(
        battle.players[&SHOOTER].tank.rounds().collect::<Vec<_>>(),
        rounds
    );
    assert!(delivery.tracers.is_empty());
    assert!(
        battle.players[&SHOOTER]
            .tank
            .reload_timers()
            .iter()
            .all(Option::is_none)
    );
    battle.players.get_mut(&SHOOTER).unwrap().tank.position += Vec3::Y;
    assert_eq!(shoot(&mut battle, &mut delivery), "launched");
    drop(battle);
    let spans = exporter.get_finished_spans().unwrap();
    for outcome in ["barrel_under_water", "launched"] {
        let shot = spans
            .iter()
            .find(|s| {
                s.name == "battles.shot"
                    && s.attributes.iter().any(|field| {
                        field.key.as_str() == "output.outcome" && field.value.to_string() == outcome
                    })
            })
            .unwrap();
        let control = spans
            .iter()
            .find(|s| {
                s.name == "battles.control" && s.span_context.span_id() == shot.parent_span_id
            })
            .unwrap();
        assert!(
            spans
                .iter()
                .any(|s| s.name == "test.shoot"
                    && s.span_context.span_id() == control.parent_span_id)
        );
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR"]
fn drowning_and_overturn_in_one_tick_resolve_each_death_before_the_round_result() {
    use crate::domain::round::{RoundOutcome, RoundWinner};
    for (roof_in_water, roof_deadline, reason) in [
        (false, 0.99, avatar::OVERTURN_ATTACK_REASON),
        (true, 0.99, avatar::OVERTURN_ATTACK_REASON),
        (true, 1.0, avatar::DROWNING_ATTACK_REASON),
        (true, 1.01, avatar::DROWNING_ATTACK_REASON),
    ] {
        let parameters = BattleParameters {
            auto_flip_enabled: false,
            drowning_seconds: 1.0,
            ..Default::default()
        };
        let (id, mut battle, wire) = prepare_projectile_battle(&[1, 2], parameters, None);
        let max_x = if roof_in_water { 30.0 } else { 5.0 };
        battle.ground = Arc::new(
            terrain::Terrain::flat()
                .with_water(Vec3::new(-10.0, 10.0, -10.0), Vec3::new(max_x, 10.0, 10.0)),
        );
        let victim = battle.players.get_mut(&VICTIM).unwrap();
        victim
            .tank
            .sync_physics(Vec3::X * 20.0, Vec3::X * PI, 0.0, 0.0, false);
        victim.tank.set_body_support(true);
        victim
            .tank
            .recovery
            .without_auto_flip(false, true, 0.0, roof_deadline, None);
        let start = battle.started_at;
        let mut delivery = ImpactDelivery::default();
        battle.advance_vehicle_hazards(&mut delivery, &wire, id, start, &[]);
        battle.advance_vehicle_hazards(
            &mut delivery,
            &wire,
            id,
            start + Duration::from_millis(1050),
            &[],
        );
        assert_eq!(
            battle.players[&SHOOTER].death.unwrap().reason,
            avatar::DROWNING_ATTACK_REASON
        );
        assert_eq!(battle.players[&VICTIM].death.unwrap().reason, reason);
        assert_eq!(
            battle.round.outcome(),
            Some(RoundOutcome::Elimination(RoundWinner::Draw))
        );
        let own = wire.dispatch.entity_from_name("OwnVehicle").unwrap().1;
        let index = own
            .properties
            .iter()
            .position(|p| &*p.name == "vehicleHealthInfo")
            .unwrap();
        let node = (1026 + index as u16).to_be_bytes();
        let mut recipients = delivery
            .track_updates
            .iter()
            .filter_map(|(peer, id, bytes)| {
                (*id == NrlData::ID && bytes.starts_with(&node)).then_some(peer.0)
            })
            .collect::<Vec<_>>();
        recipients.sort_unstable();
        assert_eq!(recipients, [SHOOTER.0, VICTIM.0]);
    }
}

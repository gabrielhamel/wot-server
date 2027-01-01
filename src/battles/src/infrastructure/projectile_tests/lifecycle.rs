use super::*;
use crate::application::{VehicleCommand, VehicleControl};

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn blind_hit_ends_the_shooters_tracer_without_sending_feedback() {
    let (id, mut battle, wire) = engine_fire_battle();
    battle.parameters.spotting_system = crate::domain::parameters::SpottingSystem::Arcade;
    let shooter = battle.players.get_mut(&SHOOTER).unwrap();
    shooter.visible_vehicles.remove(&22);
    let mut delivery = ImpactDelivery::default();
    let now = battle.started_at;
    let mut official = referee(id, &wire, &mut battle, &mut delivery);
    assert_eq!(
        official.attempts_to(fire_as(SHOOTER, now)).unwrap(),
        "launched"
    );
    official.attempts_to(advance_shells_to(now + Duration::from_secs(1)));
    let [(tracer, false, _)] = delivery.tracers.as_slice() else {
        panic!("Expected one tracer visible to the shooter");
    };
    assert_eq!(delivery.stops, [*tracer]);
    assert!(delivery.shot_results.is_empty());
    assert_eq!(delivery.damage_logs, 1);
    assert!(
        delivery
            .feedback_events
            .iter()
            .all(|(recipient, _)| *recipient != SHOOTER)
    );
    assert!(battle.players[&VICTIM].tank.health < 100);
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn leaving_holds_the_tank_until_the_last_driver_leaves_its_team() {
    let (id, mut battle, wire) = engine_fire_battle();
    assert!(battle.players.get_mut(&VICTIM).unwrap().tank.drive(1));
    let mut simulation = BattleSimulation {
        active: [(id, battle)].into(),
        engagements: [(SHOOTER, id), (VICTIM, id), (NEARBY_VICTIM, id)].into(),
        wire: Some(wire),
    };
    let mut delivery = ImpactDelivery::default();
    let analyst = telemetry_analyst("departure");
    {
        tracing::info_span!("game.leave").in_scope(|| {
            assert!(matches!(
                simulation.remove_participant_with_delivery(&mut delivery, VICTIM),
                Some(ParticipantDeparture::Entered)
            ));
            let active = &simulation.active[&id];
            let disconnected = &active.players[&VICTIM];
            assert_eq!(disconnected.tank.health, 100);
            assert!(disconnected.departed && !disconnected.entered);
            assert!(disconnected.ready);
            assert!(active.players[&SHOOTER].visible_vehicles.contains(&22));
            assert_ne!(disconnected.tank.drive_readback().0, 1);
            assert!(active.round.phase == RoundPhase::Battle);

            let active = simulation.active.get_mut(&id).unwrap();
            let wire = simulation.wire.as_deref().unwrap();
            let now = active.started_at;
            assert_eq!(
                active.fire(&mut delivery, wire, id, SHOOTER, now).unwrap(),
                "launched"
            );
            active.advance_projectiles(&mut delivery, wire, id, now + Duration::from_millis(200));
            assert!((1..100).contains(&active.players[&VICTIM].tank.health));

            simulation.remove_participant_with_delivery(&mut delivery, NEARBY_VICTIM);
            let [results] = delivery.results.as_slice() else {
                panic!("expected a result after the last driver left")
            };
            assert_eq!(results.players.len(), 3);
            assert!(results.players.iter().all(|p| p.has_entered));
            assert!(
                results
                    .players
                    .iter()
                    .all(|p| p.left_early == (p.team == 2) && p.watched_to_end == (p.team == 1))
            );
            assert_eq!(results.players[0].kills, 0);
            assert!(results.players[0].damage_dealt > 0);
            let active = &simulation.active[&id];
            assert_eq!(
                active.round.outcome(),
                Some(RoundOutcome::Elimination(RoundWinner::TeamOne))
            );
            for participant in [VICTIM, NEARBY_VICTIM] {
                let player = &active.players[&participant];
                assert_eq!(player.tank.health, 0);
                let death = player.death.unwrap();
                assert_eq!(death.victim, death.attacker);
                assert_eq!(death.reason, avatar::ABANDONED_ATTACK_REASON);
            }
        });
        drop(simulation);
    }
    let spans = analyst.asks(finished_spans);
    let request = spans.iter().find(|span| span.name == "game.leave").unwrap();
    assert!(spans.iter().any(|span| {
        span.name == "battles.remove_participant"
            && span.parent_span_id == request.span_context.span_id()
            && span.attributes.iter().any(|attr| {
                attr.key.as_str() == "output.roster.ready" && attr.value.as_str() == "true"
            })
    }));
    assert!(!spans.iter().any(|span| span.name == "battles.roster_ready"));
    let abandoned = spans
        .iter()
        .find(|span| span.name == "battles.abandon_team")
        .unwrap();
    assert_eq!(
        abandoned.span_context.trace_id(),
        request.span_context.trace_id()
    );
    assert!(
        abandoned
            .attributes
            .iter()
            .any(|attr| attr.key.as_str() == "output.vehicles.count"
                && attr.value.to_string() == "2")
    );
    assert_eq!(
        spans
            .iter()
            .filter(|span| span.name == "battles.vehicle_death"
                && span.parent_span_id == abandoned.span_context.span_id())
            .count(),
        2
    );
    let period = spans
        .iter()
        .find(|span| span.name == "battles.period")
        .unwrap();
    assert_eq!(period.parent_span_id, abandoned.span_context.span_id());
    for (key, value) in [
        ("ddd.bounded_context.name", "battles"),
        ("output.phase", "finished"),
        ("output.battle.winner_team", "1"),
        ("output.battle.finish_reason", "1"),
    ] {
        assert!(
            period
                .attributes
                .iter()
                .any(|attr| attr.key.as_str() == key && attr.value.to_string() == value)
        );
    }
}

#[test]
fn time_limit_publishes_one_result_and_returns_the_roster_after_the_results_period() {
    let (id, mut battle) = test_arena::active(&[1, 2]);
    let limit = battle.started_at + TICK;
    battle.round.deadline = limit;
    let mut host = Actor::named("Arena host").who_can(BattleSimulation {
        active: [(id, battle)].into(),
        engagements: [(SHOOTER, id), (VICTIM, id)].into(),
        wire: None,
    });
    let mut delivery = ImpactDelivery::default();
    let analyst = telemetry_analyst("time-limit");
    tracing::info_span!("game.tick").in_scope(|| {
        for now in [limit, limit + TICK] {
            let ending =
                host.attempts_to(|simulation| simulation.tick_with_delivery(&mut delivery, now));
            assert!(ending.is_empty());
        }
    });
    assert_eq!(delivery.round_results.len(), 2);
    for seat in [SHOOTER, VICTIM] {
        assert!(
            delivery
                .round_results
                .iter()
                .any(|&(recipient, winner, reason, _)| {
                    (recipient, winner, reason) == (seat, 0, 3)
                })
        );
    }
    drop(delivery);
    let deadline = host.asks(|simulation| simulation.active[&id].round.deadline);
    let (outbox, mut outputs) = tokio::sync::mpsc::channel(4);
    let mut queue = QueuedDelivery::new("127.0.0.1:20010".parse().unwrap(), outbox);
    host.attempts_to(|simulation| {
        assert_eq!(simulation.tick_with_delivery(&mut queue, deadline), [id]);
        simulation.return_round(&mut queue, id);
        assert!(simulation.engagements.is_empty());
    });
    match outputs.try_recv().unwrap() {
        BattleOutput::RoundReturn { participants, .. } => {
            assert_eq!(participants.len(), 2);
            assert!(
                participants
                    .iter()
                    .all(|(_, d)| matches!(d, ParticipantDeparture::Entered))
            );
        }
        _ => panic!("expected one round return"),
    }
    assert!(outputs.try_recv().is_err());

    let spans = analyst.asks(finished_spans);
    let request = spans.iter().find(|s| s.name == "game.tick").unwrap();
    let period = spans.iter().find(|s| s.name == "battles.period").unwrap();
    let closed = spans
        .iter()
        .find(|s| s.name == "battles.close_round")
        .unwrap();
    assert_eq!(closed.parent_span_id, period.span_context.span_id());
    assert_eq!(period.parent_span_id, request.span_context.span_id());
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn ready_roster_row_survives_death_and_departure_for_late_arrivals() {
    let (id, mut battle, wire) = projectile_battle(&[1, 2, 2, 1]);
    for participant in battle.players.values_mut() {
        participant.ready = false;
    }
    let late = battle.players.get_mut(&NEARBY_VICTIM).unwrap();
    late.entered = false;
    late.entry_pending = true;
    let bootstrap = late
        .entry
        .encode(
            &wire.dispatch,
            battle.map.geometry.clone(),
            std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, 0),
        )
        .unwrap();
    let unready = ParticipantId(4);
    let mut host = Actor::named("Arena host").who_can(BattleSimulation {
        engagements: battle.players.keys().map(|peer| (*peer, id)).collect(),
        active: [(id, battle)].into(),
        wire: Some(wire.clone()),
    });
    let mut delivery = ImpactDelivery::default();
    host.attempts_to(|simulation| {
        simulation.avatar_command_with_delivery(&mut delivery, VICTIM, 21, AvatarCommand::Ready)
    });
    let (_, _, ready_payload) = delivery
        .track_updates
        .iter()
        .find(|(peer, kind, _)| *peer == SHOOTER && *kind == NrlData::ID)
        .unwrap();
    let (&ready, ready_path) = ready_payload.split_last().unwrap();
    assert_eq!(ready, 1);
    let ready_path = ready_path.to_vec();
    delivery.track_updates.clear();
    let active = host.ability_mut().active.get_mut(&id).unwrap();
    active.players.get_mut(&VICTIM).unwrap().tank.health = 0;
    active.publish_death(&mut delivery, &wire, VICTIM, 12, 100, 0);
    host.attempts_to(|simulation| {
        simulation.remove_participant_with_delivery(&mut delivery, VICTIM)
    });
    host.attempts_to(|simulation| {
        simulation.remove_participant_with_delivery(&mut delivery, unready)
    });
    let active = host.asks(|simulation| &simulation.active[&id]);
    assert!(active.players[&VICTIM].ready);
    assert!(!active.players[&unready].ready);
    host.attempts_to(|simulation| {
        simulation.complete_entry(&mut delivery, NEARBY_VICTIM, id, Ok(bootstrap))
    })
    .unwrap();
    let readiness: Vec<_> = delivery
        .track_updates
        .iter()
        .filter_map(|(peer, kind, payload)| {
            (*kind == NrlData::ID)
                .then(|| payload.strip_prefix(ready_path.as_slice()))
                .flatten()
                .map(|value| (*peer, value))
        })
        .collect();
    assert_eq!(readiness, [(NEARBY_VICTIM, &[1][..])]);
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn postmortem_switch_only_follows_eligible_teammates() {
    let (id, mut battle, wire) = projectile_battle(&[1, 1, 2]);
    let now = battle.started_at;
    let mut delivery = ImpactDelivery::default();
    let analyst = telemetry_analyst("spectator");
    {
        let request = tracing::info_span!("game.spectate");
        request.in_scope(|| {
            let switch = |battle: &mut Battle, delivery: &mut ImpactDelivery, vehicle| {
                battle.control(
                    delivery,
                    &wire,
                    id,
                    VehicleControl {
                        participant: SHOOTER,
                        entity_id: 11,
                        method: "switchViewPointOrBindToVehicle".into(),
                        argument_count: 2,
                        command: VehicleCommand::Spectate {
                            vehicle,
                            fixed_viewpoint: false,
                        },
                    },
                    now,
                    &request,
                )
            };
            assert_eq!(
                switch(&mut battle, &mut delivery, 22),
                "spectator_unavailable"
            );
            let viewer = battle.players.get_mut(&SHOOTER).unwrap();
            viewer.apply_damage(100, now, &request);
            viewer.visible_vehicles.remove(&22);
            assert_eq!(
                switch(&mut battle, &mut delivery, 32),
                "spectator_target_unavailable"
            );
            assert_eq!(switch(&mut battle, &mut delivery, 22), "spectating");
            assert_eq!(delivery.viewpoints, [(SHOOTER, 22)]);
            let viewer = &battle.players[&SHOOTER];
            assert!(viewer.visible_vehicles.contains(&22));
            assert_eq!(viewer.spectating, Some(22));
            delivery.reject_viewpoint = Some(SHOOTER);
            assert_eq!(switch(&mut battle, &mut delivery, 0), "delivery_failed");
            assert_eq!(delivery.disconnected, [SHOOTER]);
            assert_eq!(battle.players[&SHOOTER].spectating, Some(22));
        });
    }
    let spans = analyst.asks(finished_spans);
    let focus = spans
        .iter()
        .find(|span| {
            span.name == "battles.spectator_focus"
                && span.attributes.iter().any(|attr| {
                    attr.key.as_str() == "output.outcome" && attr.value.to_string() == "spectating"
                })
        })
        .unwrap();
    assert!(
        spans
            .iter()
            .any(|span| span.name == "test.viewpoint_delivery"
                && span.parent_span_id == focus.span_context.span_id())
    );
    assert!(spans.iter().any(|span| {
        span.name == "battles.spectator_focus"
            && matches!(span.status, opentelemetry::trace::Status::Error { .. })
            && span.attributes.iter().any(|field| {
                field.key.as_str() == "output.outcome"
                    && field.value.to_string() == "delivery_failed"
            })
    }));
    let control = spans
        .iter()
        .find(|span| span.span_context.span_id() == focus.parent_span_id)
        .unwrap();
    assert_eq!(control.name, "battles.control");
    assert!(
        control
            .attributes
            .iter()
            .any(|attr| attr.key.as_str() == "input.spectator.target_id"
                && attr.value.to_string() == "22")
    );
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn observer_focus_uses_the_subjects_contacts_and_advances_on_death() {
    let mut runtime = battle_runtime();
    let wire = runtime.wire.clone();
    let (mut launch, ids) = battle_launch(&[2, 1, 2, 1, 2], Default::default());
    let seat = &mut launch.participants[0];
    seat.observer = true;
    seat.vehicle.health = 1;
    seat.vehicle.performance = None;
    let BattlePreparation::Ready(prepared) = runtime.prepare(launch, ids).unwrap() else {
        panic!("expected prepared arena");
    };
    let PreparedBattle { id, mut battle } = *prepared;
    let observer = &battle.players[&SHOOTER];
    assert_eq!((observer.tank.health, observer.tank.max_health), (0, 1));
    assert!(observer.death.is_none());
    for (&peer, player) in &mut battle.players {
        player.entered = true;
        player.ready = peer != SHOOTER;
        player.tank.position = Vec3::ZERO;
        player.vehicle.position = Vec3::ZERO;
        player.visible_vehicles.insert(player.vehicle.entity_id);
    }
    battle.parameters.spotting_max_metres = 100.0;
    battle.players.get_mut(&VICTIM).unwrap().tank.position = Vec3::X * 350.0;
    let now = battle.started_at;
    let mut delivery = ImpactDelivery::default();
    let mut official = referee(id, &wire, &mut battle, &mut delivery);
    official.attempts_to(update_visibility_at(now));
    let ally = &battle.players[&NEARBY_VICTIM];
    assert!(!ally.visible_vehicles.contains(&22));
    assert_eq!(
        battle.spectate(&mut delivery, &wire, SHOOTER, 22, "requested"),
        "spectating"
    );
    let mut simulation = BattleSimulation {
        active: [(id, battle)].into(),
        engagements: [(SHOOTER, id)].into(),
        wire: Some(wire.clone()),
    };
    for _ in 0..2 {
        simulation.avatar_command_with_delivery(&mut delivery, SHOOTER, 11, AvatarCommand::Ready);
    }
    let battle = simulation.active.get_mut(&id).unwrap();
    assert_eq!(delivery.viewpoints, [(SHOOTER, 22), (SHOOTER, 32)]);
    for (peer, subject) in [(NEARBY_VICTIM, 32), (VICTIM, 22)] {
        if subject == 22 {
            assert_eq!(
                battle.spectate(&mut delivery, &wire, SHOOTER, subject, "requested"),
                "spectating"
            );
        }
        let viewer = &battle.players[&SHOOTER];
        let followed = &battle.players[&peer];
        let mut visible = followed.visible_vehicles.clone();
        visible.insert(12);
        assert_eq!(viewer.visible_vehicles, visible);
        assert!(viewer.minimap_positions == followed.minimap_positions);
    }
    for (victim, next) in [(VICTIM, 32), (NEARBY_VICTIM, 52)] {
        battle
            .players
            .get_mut(&victim)
            .unwrap()
            .apply_damage(100, now, &tracing::Span::none());
        battle.publish_death(
            &mut delivery,
            &wire,
            victim,
            42,
            100,
            avatar::SHOT_ATTACK_REASON,
        );
        assert_eq!(delivery.viewpoints.last(), Some(&(SHOOTER, next)));
        assert_eq!(battle.players[&SHOOTER].spectating, Some(next));
        let destroyed = battle.players[&victim].vehicle.entity_id;
        assert_eq!(
            battle.spectate(&mut delivery, &wire, SHOOTER, destroyed, "requested"),
            "spectator_target_unavailable"
        );
    }
    let last_ally = ParticipantId(5);
    battle
        .players
        .get_mut(&last_ally)
        .unwrap()
        .apply_damage(100, now, &tracing::Span::none());
    battle.publish_death(
        &mut delivery,
        &wire,
        last_ally,
        42,
        100,
        avatar::SHOT_ATTACK_REASON,
    );
    assert_eq!(delivery.viewpoints.last(), Some(&(SHOOTER, 12)));
    assert_eq!(simulation.active[&id].players[&SHOOTER].spectating, None);
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn postmortem_tracers_use_the_followed_tanks_position() {
    let (id, mut battle, wire) = engine_fire_battle();
    let viewer = battle.players.get_mut(&NEARBY_VICTIM).unwrap();
    viewer.tank.health = 0;
    viewer.tank.position = Vec3::X * 1000.0;
    let mut delivery = ImpactDelivery::default();
    let now = battle.started_at;
    let mut official = referee(id, &wire, &mut battle, &mut delivery);
    official.attempts_to(update_visibility_at(now));
    assert_eq!(
        battle.spectate(&mut delivery, &wire, NEARBY_VICTIM, 22, "requested"),
        "spectating"
    );
    let mut official = referee(id, &wire, &mut battle, &mut delivery);
    assert_eq!(
        official.attempts_to(fire_as(SHOOTER, now)).unwrap(),
        "launched"
    );
    assert!(delivery.tracer_recipients.contains(&VICTIM));
    assert!(delivery.tracer_recipients.contains(&NEARBY_VICTIM));
    let mut official = referee(id, &wire, &mut battle, &mut delivery);
    official.attempts_to(advance_shells_to(now + Duration::from_millis(100)));
    assert!(delivery.indicators.iter().any(|(peer, _)| *peer == VICTIM));
    assert!(
        delivery
            .indicators
            .iter()
            .all(|(peer, _)| *peer != NEARBY_VICTIM)
    );
    assert!(delivery.damage_event_recipients.contains(&(VICTIM, 10)));
    assert!(
        !delivery
            .damage_event_recipients
            .contains(&(NEARBY_VICTIM, 10))
    );
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn observer_receives_the_followed_tanks_combat_feedback_and_detection_alert() {
    let (id, mut battle, wire) = engine_fire_battle();
    let now = battle.started_at;
    let watcher = NEARBY_VICTIM;
    battle.players.get_mut(&watcher).unwrap().observer = true;
    let mut delivery = ImpactDelivery::default();
    assert_eq!(
        battle.spectate(&mut delivery, &wire, watcher, 22, "requested"),
        "spectating"
    );
    let root = delivery
        .track_updates
        .iter()
        .find_map(|(peer, kind, body)| {
            (*peer == watcher
                && *kind == NrlCreateNode::ID
                && body.get(5..9) == Some(&22u32.to_le_bytes()))
            .then(|| u16::from_be_bytes(body[..2].try_into().unwrap()))
        })
        .unwrap();
    let component = wire.dispatch.entity_from_name("OwnVehicle").unwrap().1;
    let method = component
        .client_methods
        .iter()
        .position(|m| m.name.as_ref() == "onObservedByEnemy")
        .unwrap();
    let node = root + 2 + u16::try_from(component.properties.len() + method).unwrap();
    let [high, low] = node.to_be_bytes();
    let mut official = referee(id, &wire, &mut battle, &mut delivery);
    official.attempts_to(update_visibility_at(now));
    let first = now + Duration::from_secs(3);
    official.attempts_to(update_visibility_at(first));
    assert!(delivery.track_updates.iter().any(|(peer, kind, body)| {
        *peer == watcher && *kind == NrlData::ID && body == &[high, low, 0, 0]
    }));

    let mut official = referee(id, &wire, &mut battle, &mut delivery);
    assert_eq!(
        official.attempts_to(fire_as(SHOOTER, first)).unwrap(),
        "launched"
    );
    official.attempts_to(advance_shells_to(first + Duration::from_millis(100)));
    assert!(delivery.indicators.iter().any(|(peer, _)| *peer == watcher));
    assert!(delivery.damage_event_recipients.contains(&(watcher, 10)));
    assert!(
        !delivery
            .shot_results
            .iter()
            .any(|(peer, _)| *peer == watcher)
    );

    assert_eq!(
        battle.spectate(&mut delivery, &wire, watcher, 12, "requested"),
        "spectating"
    );
    delivery.indicators.clear();
    delivery.damage_event_recipients.clear();
    let second = first + Duration::from_secs(2);
    let mut official = referee(id, &wire, &mut battle, &mut delivery);
    assert_eq!(
        official.attempts_to(fire_as(SHOOTER, second)).unwrap(),
        "launched"
    );
    official.attempts_to(advance_shells_to(second + Duration::from_millis(100)));
    assert!(delivery.indicators.iter().all(|(peer, _)| *peer != watcher));
    assert!(delivery.damage_event_recipients.contains(&(watcher, 7)));
    assert!(!delivery.damage_event_recipients.contains(&(watcher, 10)));
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn consumable_activation_repairs_installed_tank_and_recharges_under_its_command() {
    use crate::domain::{armor::ImpactSegment, devices::DeviceStrike};
    use wot_shared_kernel::{Device, DeviceHealth};
    let (id, mut battle, wire) = projectile_battle(&[1, 2]);
    let now = battle.started_at;
    let repair = wire
        .consumables
        .values()
        .find(|definition| {
            definition.kind == crate::domain::consumables::ConsumableKind::Repair
                && definition.cooldown > 0
                && (definition.reusable || definition.quantity > 1)
        })
        .copied()
        .unwrap();
    let player = battle.players.get_mut(&SHOOTER).unwrap();
    player.tank.consumables = wire.installed_consumables(&[0, (i32::from(repair.id) << 8) | 11]);
    assert_eq!(player.tank.consumables[0].slot, 2);
    let strike = DeviceStrike {
        explosion: false,
        device: Device::TrackLeft,
        can_ignite_engine: false,
        health: Some(DeviceHealth {
            maximum: 10,
            repaired: 5,
            repair_seconds: 30.0,
            fire_chance: 0.0,
        }),
        damage: u16::MAX,
        impact: ImpactSegment {
            part: 0,
            start: [0; 3],
            end: [0; 3],
        },
    };
    player.apply_impact_criticals(&[Some(strike)], 1.0, now, &tracing::Span::none());
    assert!(player.tank.condition.disabled(Device::TrackLeft));
    assert_eq!(
        player.tank.condition.module_hp_lost(),
        [(Device::TrackLeft, 5)]
    );

    let mut delivery = ImpactDelivery::default();
    let analyst = telemetry_analyst("consumable");
    {
        let request = tracing::info_span!("game.equipment");
        request.in_scope(|| {
            let activate = |battle: &mut Battle, delivery: &mut ImpactDelivery, value| {
                battle.control(
                    delivery,
                    &wire,
                    id,
                    VehicleControl {
                        participant: SHOOTER,
                        entity_id: 11,
                        method: "vehicle_changeSetting".into(),
                        argument_count: 2,
                        command: VehicleCommand::ChangeSetting { setting: 16, value },
                    },
                    now,
                    &request,
                )
            };
            assert_eq!(
                activate(&mut battle, &mut delivery, -1),
                "invalid_equipment_id"
            );
            assert_eq!(
                activate(&mut battle, &mut delivery, i32::from(repair.id)),
                "consumable_activated"
            );
            assert!(
                !battle.players[&SHOOTER]
                    .tank
                    .condition
                    .disabled(Device::TrackLeft)
            );
            assert!(
                delivery
                    .track_updates
                    .iter()
                    .any(|(peer, _, _)| *peer == SHOOTER)
            );
            let delivered = (
                delivery.track_updates.len(),
                delivery.avatar_properties.len(),
            );
            assert_eq!(
                activate(&mut battle, &mut delivery, i32::from(repair.id)),
                "consumable_not_ready"
            );
            assert_eq!(
                delivered,
                (
                    delivery.track_updates.len(),
                    delivery.avatar_properties.len()
                )
            );
            battle.advance_consumables(
                &mut delivery,
                &wire,
                now + Duration::from_secs(u64::from(repair.cooldown)),
            );
            assert!(battle.players[&SHOOTER].tank.consumables[0].ready());
            assert!(
                battle.players[&SHOOTER]
                    .tank
                    .condition
                    .module_hp_lost()
                    .is_empty()
            );
            assert_eq!(
                battle.players[&SHOOTER].score.used_consumables,
                [(i32::from(repair.id) << 8) | 11]
            );
        });
    }
    let spans = analyst.asks(finished_spans);
    let ready = spans
        .iter()
        .find(|span| span.name == "battles.consumable_ready")
        .unwrap();
    let activation = spans
        .iter()
        .find(|span| span.span_context.span_id() == ready.parent_span_id)
        .unwrap();
    assert_eq!(activation.name, "battles.activate_consumable");
    let request = spans
        .iter()
        .find(|span| span.name == "game.equipment")
        .unwrap();
    for outcome in ["consumable_activated", "consumable_not_ready"] {
        let activated = spans
            .iter()
            .find(|span| {
                span.name == "battles.activate_consumable"
                    && span.attributes.iter().any(|attr| {
                        attr.key.as_str() == "output.outcome" && attr.value.as_str() == outcome
                    })
            })
            .unwrap();
        let control = spans
            .iter()
            .find(|span| span.span_context.span_id() == activated.parent_span_id)
            .unwrap();
        assert_eq!(control.name, "battles.control");
        assert_eq!(control.parent_span_id, request.span_context.span_id());
        assert_eq!(
            control.span_context.trace_id(),
            request.span_context.trace_id()
        );
    }
    assert!(
        activation
            .attributes
            .iter()
            .any(|attr| attr.key.as_str() == "input.equipment.id"
                && attr.value.to_string() == repair.id.to_string())
    );
}

fn assert_destroyed_weapon_hud(
    delivery: &ImpactDelivery,
    wire: &ArenaWire,
    owner: ParticipantId,
    descriptor: i32,
    quantity: u16,
) {
    for property in ["vehicleGunReloadTime", "vehicleClipReloadTime"] {
        let updates = owner_hud_updates(delivery, wire, owner, property);
        let [ScriptValue::Dict(fields)] = updates.as_slice() else {
            panic!("Expected a single {property} update")
        };
        for name in ["endTime", "timeLeft", "baseTime", "clipTime"] {
            assert_eq!(fields[name], ScriptValue::Float32(0.0), "{property}.{name}");
        }
    }
    let ammo = owner_device_updates(delivery, wire, owner, "vehicleAmmoList");
    let [rows] = ammo.as_slice() else {
        panic!("Expected one ammunition and equipment update")
    };
    let equipment = rows
        .iter()
        .find(|row| row["compactDescr"] == ScriptValue::Int32(descriptor))
        .unwrap();
    assert_eq!(equipment["quantity"], ScriptValue::UInt16(quantity));
    assert_eq!(equipment["quantityInClip"], ScriptValue::UInt16(2));
    assert_eq!(equipment["endTime"], ScriptValue::Float32(0.0));
    assert_eq!(equipment["totalTime"], ScriptValue::Int16(0));
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn completing_entry_after_destruction_corrects_the_owners_health_and_weapon_hud() {
    let mut runtime = battle_runtime();
    let wire = runtime.wire.clone();
    let equipment = wire
        .consumables
        .values()
        .find(|item| item.quantity > 0)
        .unwrap();
    let descriptor = (i32::from(equipment.id) << 8) | 11;
    let (mut launch, ids) = battle_launch(&[1, 2, 2], Default::default());
    launch.participants[0].vehicle.fittings.consumables = vec![descriptor];
    let BattlePreparation::Ready(prepared) = runtime.prepare(launch, ids).unwrap() else {
        panic!("Expected a prepared arena")
    };
    let crate::contract::PreparedBattle { id, mut battle } = *prepared;
    battle.round.phase = RoundPhase::Battle;
    let player = battle.players.get_mut(&SHOOTER).unwrap();
    player.entry_pending = true;
    let bootstrap = player
        .entry
        .encode(
            &wire.dispatch,
            battle.map.geometry.clone(),
            std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, 0),
        )
        .unwrap();
    let (previous, health) =
        player.apply_damage(u16::MAX, battle.started_at, &tracing::Span::none());
    assert_eq!(health, 0);
    let mut delivery = ImpactDelivery::default();
    battle.publish_death(
        &mut delivery,
        &wire,
        SHOOTER,
        22,
        previous,
        avatar::FIRE_ATTACK_REASON,
    );
    assert!(delivery.track_updates.is_empty());
    let mut host = Actor::named("Arena host").who_can(BattleSimulation {
        active: [(id, battle)].into(),
        engagements: [(SHOOTER, id)].into(),
        wire: Some(wire.clone()),
    });
    host.attempts_to(|simulation| {
        simulation.complete_entry(&mut delivery, SHOOTER, id, Ok(bootstrap))
    })
    .unwrap();
    assert!(host.asks(|simulation| simulation.active[&id].players[&SHOOTER].entered));
    let updates = owner_hud_updates(&delivery, &wire, SHOOTER, "vehicleHealthInfo");
    let [ScriptValue::Dict(row)] = updates.as_slice() else {
        panic!("Expected one corrected health update")
    };
    assert_eq!(row["health"], ScriptValue::Int16(0));
    assert_eq!(row["isCrewActive"], ScriptValue::UInt8(0));
    assert_eq!(
        row["deathReasonID"],
        ScriptValue::Int8(avatar::FIRE_ATTACK_REASON as i8)
    );
    assert_destroyed_weapon_hud(&delivery, &wire, SHOOTER, descriptor, equipment.quantity);
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn destruction_cancels_both_reload_timers_and_equipment_cooldown_without_restocking() {
    use crate::domain::{consumables::ConsumableKind, vehicle::AmmunitionCommand};

    let (id, mut battle, wire) = engine_fire_battle();
    let analyst = telemetry_analyst("destroyed-weapon-state");
    let now = battle.started_at;
    let medical = wire
        .consumables
        .values()
        .find(|item| {
            item.kind == ConsumableKind::Medical
                && item.cooldown > 0
                && (item.reusable || item.quantity > 1)
        })
        .unwrap();
    let descriptor = (i32::from(medical.id) << 8) | 11;
    let player = battle.players.get_mut(&SHOOTER).unwrap();
    let loading = &mut player.tank.performance.as_mut().unwrap().gun.loading;
    loading.capacity = 3;
    loading.intra_clip_time = 2.0;
    loading.autoreload_times = vec![3.0, 4.0, 5.0];
    player
        .tank
        .ammunition_command(now, AmmunitionCommand::SelectInitial(10));
    player.tank.consumables = wire.installed_consumables(&[descriptor]);
    player.pending_stun = Some((now + Duration::from_secs(5), tracing::Span::none()));
    let mut delivery = ImpactDelivery::default();
    assert_eq!(
        battle.activate_consumable(&mut delivery, &wire, SHOOTER, medical.id, now, false),
        "consumable_activated"
    );
    let mut official = referee(id, &wire, &mut battle, &mut delivery);
    assert_eq!(
        official.attempts_to(fire_as(SHOOTER, now)).unwrap(),
        "launched"
    );
    let player = &battle.players[&SHOOTER];
    assert!(player.tank.reload_timers().iter().all(Option::is_some));
    assert!(player.pending_reload.is_some());
    assert!(player.tank.consumables[0].ready_at.is_some());
    assert!(player.consumable_activations.contains_key(&medical.id));
    let quantity = player.tank.consumables[0].quantity;
    let shells: Vec<_> = player.tank.rounds().collect();

    delivery.track_updates.clear();
    battle.abandon_team(&mut delivery, &wire, id, 1, now);
    let player = &battle.players[&SHOOTER];
    assert_eq!(player.tank.health, 0);
    assert!(player.tank.reload_timers().iter().all(Option::is_none));
    assert!(player.pending_reload.is_none());
    assert!(player.tank.consumables[0].ready_at.is_none());
    assert!(player.consumable_activations.is_empty());
    assert_destroyed_weapon_hud(&delivery, &wire, SHOOTER, descriptor, quantity);

    delivery.track_updates.clear();
    let later = now + Duration::from_secs(u64::from(medical.cooldown) + 10);
    battle.advance_consumables(&mut delivery, &wire, later);
    let player = battle.players.get_mut(&SHOOTER).unwrap();
    player.advance_ammunition(&mut delivery, &wire, SHOOTER, later, 1000.0);
    assert_eq!(
        player
            .tank
            .ammunition_command(later, AmmunitionCommand::ReloadMagazine),
        "vehicle_unavailable"
    );
    assert_eq!(player.tank.fire(later).err(), Some("vehicle_unavailable"));
    assert_eq!(player.tank.rounds().collect::<Vec<_>>(), shells);
    assert_eq!(player.tank.consumables[0].quantity, quantity);
    assert_eq!(
        battle.activate_consumable(&mut delivery, &wire, SHOOTER, medical.id, later, false),
        "vehicle_unavailable"
    );
    assert!(delivery.track_updates.is_empty());
    drop(battle);
    let spans = analyst.asks(finished_spans);
    let abandoned = spans
        .iter()
        .find(|span| span.name == "battles.abandon_team")
        .unwrap();
    let death = spans
        .iter()
        .find(|span| span.name == "battles.vehicle_death")
        .unwrap();
    assert_eq!(death.parent_span_id, abandoned.span_context.span_id());
    assert!(spans.iter().any(|span| span.name == "test.track_delivery"
        && span.parent_span_id == death.span_context.span_id()));
    assert!(
        !spans
            .iter()
            .any(|span| span.name == "battles.consumable_ready")
    );
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn first_aid_clears_a_pending_stun_until_the_expiry_tick_runs() {
    let (id, mut battle, wire) = projectile_battle(&[1, 2]);
    let first_aid = wire
        .consumables
        .values()
        .find(|definition| definition.kind == crate::domain::consumables::ConsumableKind::Medical)
        .unwrap();
    let fitted = [(i32::from(first_aid.id) << 8) | 11];
    let now = battle.started_at;
    let mut delivery = ImpactDelivery::default();
    let player = battle.players.get_mut(&SHOOTER).unwrap();
    set_spotting_profile(player, 400.0, 0.0);
    player.tank.apply_stun_vision(100, 0.75);
    assert_eq!(player.tank.view_range(), 300.0);
    player.tank.consumables = wire.installed_consumables(&fitted);
    player.pending_stun = Some((now, tracing::Span::none()));
    assert_eq!(
        referee(id, &wire, &mut battle, &mut delivery).attempts_to(activate(
            SHOOTER,
            first_aid.id,
            now
        )),
        "consumable_activated"
    );
    let player = battle.players.get_mut(&SHOOTER).unwrap();
    assert!(player.pending_stun.is_none());
    assert_eq!(player.tank.view_range(), 400.0);
    player.tank.consumables = wire.installed_consumables(&fitted);
    player.pending_stun = Some((now, tracing::Span::none()));
    player.tank.set_stun_traverse(Some(0.5));
    battle.expire_stuns(&mut delivery, &wire, now);
    assert_eq!(
        referee(id, &wire, &mut battle, &mut delivery).attempts_to(activate(
            SHOOTER,
            first_aid.id,
            now
        )),
        "consumable_no_effect"
    );
    assert!(battle.players[&SHOOTER].tank.consumables[0].ready());
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn automatic_consumable_extinguishes_projectile_fire_for_each_viewer() {
    let (id, mut battle, wire) = engine_fire_battle();
    let extinguisher = wire
        .consumables
        .values()
        .find(|definition| {
            definition.automatic
                && definition.kind == crate::domain::consumables::ConsumableKind::Extinguisher
        })
        .unwrap();
    let target = battle.players.get_mut(&VICTIM).unwrap();
    target.tank.consumables = wire.installed_consumables(&[(i32::from(extinguisher.id) << 8) | 11]);
    let now = battle.started_at;
    let mut delivery = ImpactDelivery::default();
    let mut official = referee(id, &wire, &mut battle, &mut delivery);
    assert_eq!(
        official.attempts_to(fire_as(SHOOTER, now)).unwrap(),
        "launched"
    );
    official.attempts_to(advance_shells_to(now + Duration::from_millis(100)));
    let target = &battle.players[&VICTIM];
    assert!(!target.tank.condition.burning());
    assert!(target.active_fire.is_none());
    assert!(!target.tank.consumables[0].ready());
    for participant in [SHOOTER, VICTIM, NEARBY_VICTIM] {
        assert!(
            delivery
                .track_updates
                .iter()
                .any(|&(peer, kind, _)| peer == participant && kind == ApplyNrlUnlink::ID)
        );
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn surfacing_cancels_the_countdown_and_drowning_updates_the_roster() {
    let analyst = telemetry_analyst("drowning");
    let (id, mut battle, wire) = projectile_battle(&[1, 2]);
    battle.players.get_mut(&VICTIM).unwrap().pending_drive =
        Some(tracing::info_span!("test.drive_into_water"));
    let motions = battle.advance_world(0.1, 0.0);
    battle.parameters.drowning_seconds = 1.0;
    battle.ground = Arc::new(
        terrain::Terrain::flat().with_water(Vec3::new(1.0, 10.0, 1.0), Vec3::new(6.0, 10.0, 8.0)),
    );
    let now = battle.started_at;
    let wet = Vec3::new(2.0, 0.0, 4.0);
    battle.players.get_mut(&VICTIM).unwrap().tank.position = wet;
    let mut delivery = ImpactDelivery::default();
    battle.advance_vehicle_hazards(&mut delivery, &wire, id, now, &motions);
    assert!(battle.players[&VICTIM].drowning.is_some());
    battle.players.get_mut(&VICTIM).unwrap().tank.position = Vec3::X * 50.0;
    let mut official = referee(id, &wire, &mut battle, &mut delivery);
    official.attempts_to(update_hazards_at(now + Duration::from_millis(500)));
    assert!(battle.players[&VICTIM].drowning.is_none());
    battle.players.get_mut(&VICTIM).unwrap().tank.position = wet;
    battle.advance_vehicle_hazards(
        &mut delivery,
        &wire,
        id,
        now + Duration::from_secs(1),
        &motions,
    );
    assert_eq!(battle.players[&VICTIM].tank.health, 100);
    let mut official = referee(id, &wire, &mut battle, &mut delivery);
    official.attempts_to(update_hazards_at(now + Duration::from_secs(2)));
    assert_eq!(battle.players[&VICTIM].visible_health(), 100);
    assert!(delivery.health_changes.is_empty());
    let rows = owner_hud_updates(&delivery, &wire, VICTIM, "vehicleHealthInfo");
    let [ScriptValue::Dict(row)] = rows.as_slice() else {
        panic!("expected the drowned driver's final HUD")
    };
    assert_eq!(row["health"], ScriptValue::Int16(100));
    assert_eq!(row["isCrewActive"], ScriptValue::UInt8(0));
    assert_eq!(row["deathReasonID"], ScriptValue::Int8(5));
    let vehicle = wire.dispatch.entity_from_name("Vehicle").unwrap().1;
    let crew = vehicle
        .properties
        .iter()
        .position(|p| &*p.name == "isCrewActive")
        .unwrap() as u8;
    for recipient in [VICTIM, SHOOTER] {
        let updates: Vec<_> = delivery
            .track_updates
            .iter()
            .filter(|(peer, _, _)| *peer == recipient)
            .collect();
        let index = updates
            .iter()
            .position(|(_, kind, bytes)| {
                *kind == ArenaEntityProperties::ID && bytes == &[1, crew, 0]
            })
            .unwrap();
        assert!(
            updates[..index]
                .iter()
                .any(|(_, kind, bytes)| *kind == NrlData::ID
                    && bytes.ends_with(&[22, 0, 0, 0, 22, 0, 0, 0, 5, 0, 0, 1, 0]))
        );
    }
    let death = battle.players[&VICTIM].death.unwrap();
    assert_eq!(
        (death.victim, death.attacker, death.reason),
        (22, 22, avatar::DROWNING_ATTACK_REASON)
    );
    assert_eq!(
        battle.round.outcome(),
        Some(RoundOutcome::Elimination(RoundWinner::TeamOne))
    );
    assert!(
        !battle
            .project_visibility(&battle.players[&SHOOTER])
            .1
            .contains_key(&22)
    );
    drop(motions);
    drop(battle);
    let spans = analyst.asks(finished_spans);
    let drive = spans
        .iter()
        .find(|span| span.name == "test.drive_into_water")
        .unwrap();
    let motion = spans
        .iter()
        .find(|span| {
            span.name == "battles.world_motion"
                && span.parent_span_id == drive.span_context.span_id()
                && span.attributes.iter().any(|field| {
                    field.key.as_str() == "input.entity_id" && field.value.to_string() == "22"
                })
        })
        .unwrap();
    for outcome in ["surfaced", "destroyed"] {
        let countdown = spans
            .iter()
            .find(|span| {
                span.name == "battles.drowning"
                    && span.parent_span_id == motion.span_context.span_id()
                    && span.attributes.iter().any(|field| {
                        field.key.as_str() == "output.outcome" && field.value.to_string() == outcome
                    })
            })
            .unwrap_or_else(|| panic!("expected {outcome} countdown under the vehicle's motion"));
        assert!(
            countdown
                .attributes
                .iter()
                .any(|field| field.key.as_str() == "input.drowning.seconds"
                    && field.value.to_string() == "1")
        );
        let warning = spans
            .iter()
            .find(|span| {
                span.name == "battles.drowning_warning"
                    && span.parent_span_id == countdown.span_context.span_id()
                    && span.attributes.iter().any(|a| {
                        a.key.as_str() == "input.drowning.level" && a.value.to_string() == "danger"
                    })
            })
            .unwrap();
        assert!(spans.iter().any(|span| span.name == "test.track_delivery"
            && span.parent_span_id == warning.span_context.span_id()));
        if outcome == "destroyed" {
            assert!(spans.iter().any(|span| span.name == "battles.vehicle_death"
                && span.parent_span_id == countdown.span_context.span_id()));
        }
    }
}

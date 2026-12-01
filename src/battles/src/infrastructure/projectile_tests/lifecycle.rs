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
    assert_eq!(
        battle.fire(&mut delivery, &wire, id, SHOOTER, now).unwrap(),
        "launched"
    );
    battle.advance_projectiles(&mut delivery, &wire, id, now + Duration::from_secs(1));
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
fn leaving_holds_the_tank_until_the_last_human_leaves_its_team() {
    let (id, mut battle, wire) = engine_fire_battle();
    assert!(battle.players.get_mut(&VICTIM).unwrap().tank.drive(1));
    let mut simulation = BattleSimulation {
        active: [(id, battle)].into(),
        engagements: [(SHOOTER, id), (VICTIM, id), (NEARBY_VICTIM, id)].into(),
        wire: Some(wire),
    };
    let mut delivery = ImpactDelivery::default();
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("departure")));
    tracing::subscriber::with_default(subscriber, || {
        tracing::info_span!("game.leave").in_scope(|| {
            assert!(matches!(
                simulation.remove_participant_with_delivery(&mut delivery, VICTIM),
                Some(ParticipantDeparture::Entered)
            ));
            let active = &simulation.active[&id];
            let disconnected = &active.players[&VICTIM];
            assert_eq!(disconnected.tank.health, 100);
            assert!(disconnected.departed && !disconnected.entered);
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
    });
    let spans = exporter.get_finished_spans().unwrap();
    let request = spans.iter().find(|span| span.name == "game.leave").unwrap();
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
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn postmortem_switch_only_follows_eligible_teammates() {
    let (id, mut battle, wire) = projectile_battle(&[1, 1, 2]);
    let now = battle.started_at;
    let mut delivery = ImpactDelivery::default();
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("spectator")));
    tracing::subscriber::with_default(subscriber, || {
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
        });
    });
    let spans = exporter.get_finished_spans().unwrap();
    let delivery = spans
        .iter()
        .find(|span| span.name == "test.viewpoint_delivery")
        .unwrap();
    let control = spans
        .iter()
        .find(|span| span.span_context.span_id() == delivery.parent_span_id)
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

    let mut delivery = ImpactDelivery::default();
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("consumable")));
    tracing::subscriber::with_default(subscriber, || {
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
        });
    });
    let spans = exporter.get_finished_spans().unwrap();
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

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn first_aid_clears_a_pending_stun_until_the_expiry_tick_runs() {
    let (_, mut battle, wire) = projectile_battle(&[1, 2]);
    let first_aid = wire
        .consumables
        .values()
        .find(|definition| definition.kind == crate::domain::consumables::ConsumableKind::Medical)
        .unwrap();
    let fitted = [(i32::from(first_aid.id) << 8) | 11];
    let now = battle.started_at;
    let mut delivery = ImpactDelivery::default();
    let player = battle.players.get_mut(&SHOOTER).unwrap();
    player.tank.consumables = wire.installed_consumables(&fitted);
    player.pending_stun = Some((now, tracing::Span::none()));
    assert_eq!(
        battle.activate_consumable(&mut delivery, &wire, SHOOTER, first_aid.id, now, false),
        "consumable_activated"
    );
    let player = battle.players.get_mut(&SHOOTER).unwrap();
    assert!(player.pending_stun.is_none());
    player.tank.consumables = wire.installed_consumables(&fitted);
    player.pending_stun = Some((now, tracing::Span::none()));
    player.tank.set_stun_traverse(Some(0.5));
    battle.expire_stuns(&mut delivery, &wire, now);
    assert_eq!(
        battle.activate_consumable(&mut delivery, &wire, SHOOTER, first_aid.id, now, false),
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
    assert_eq!(
        battle.fire(&mut delivery, &wire, id, SHOOTER, now).unwrap(),
        "launched"
    );
    battle.advance_projectiles(&mut delivery, &wire, id, now + Duration::from_millis(100));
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
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("drowning")));
    let _subscriber = tracing::subscriber::set_default(subscriber);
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
    battle.advance_drowning(&mut delivery, &wire, id, now, &motions);
    assert!(battle.players[&VICTIM].drowning.is_some());
    battle.players.get_mut(&VICTIM).unwrap().tank.position = Vec3::X * 50.0;
    battle.advance_drowning(
        &mut delivery,
        &wire,
        id,
        now + Duration::from_millis(500),
        &[],
    );
    assert!(battle.players[&VICTIM].drowning.is_none());
    battle.players.get_mut(&VICTIM).unwrap().tank.position = wet;
    battle.advance_drowning(
        &mut delivery,
        &wire,
        id,
        now + Duration::from_secs(1),
        &motions,
    );
    assert_eq!(battle.players[&VICTIM].tank.health, 100);
    battle.advance_drowning(&mut delivery, &wire, id, now + Duration::from_secs(2), &[]);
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
    let spans = exporter.get_finished_spans().unwrap();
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
            .unwrap();
        assert!(
            countdown
                .attributes
                .iter()
                .any(|field| field.key.as_str() == "input.drowning.seconds"
                    && field.value.to_string() == "1")
        );
        assert!(spans.iter().any(|span| span.name == "test.track_delivery"
            && span.parent_span_id == countdown.span_context.span_id()));
        if outcome == "destroyed" {
            assert!(spans.iter().any(|span| span.name == "battles.vehicle_death"
                && span.parent_span_id == countdown.span_context.span_id()));
        }
    }
}

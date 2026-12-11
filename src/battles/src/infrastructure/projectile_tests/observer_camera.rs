use super::*;
use crate::application::{RemoteCamera, VehicleCommand, VehicleControl};

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn driver_camera_reaches_only_followers_and_observer_can_toggle_first_person() {
    let (id, mut battle, wire) = projectile_battle(&[1, 1, 2]);
    let viewer = battle.players.get_mut(&SHOOTER).unwrap();
    viewer.observer = true;
    viewer.spectating = Some(22);
    let sample = RemoteCamera {
        time: 12.5,
        shot_point: Vec3::new(1.0, 20.0, -3.0),
        zoom: 8,
        mode: 3,
    };
    let mut delivery = ImpactDelivery::default();
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("observer.camera")));
    tracing::subscriber::with_default(subscriber, || {
        let request = tracing::info_span!("game.camera");
        request.in_scope(|| {
            let toggle =
                |enabled, vehicle| VehicleCommand::ObserverFirstPerson { enabled, vehicle };
            let mut command = |participant, entity_id, command: VehicleCommand| {
                let (method, argument_count) = match command {
                    VehicleCommand::ObserverFirstPerson { .. } => ("switchObserverFPV", 2),
                    VehicleCommand::DetachObserverCamera => ("bindToVehicle", 1),
                    VehicleCommand::MoveObserverCamera(_) => ("moveTo", 1),
                    _ => ("setRemoteCamera", 1),
                };
                let event = VehicleControl {
                    participant,
                    entity_id,
                    method: method.into(),
                    argument_count,
                    command,
                };
                battle.control(&mut delivery, &wire, id, event, battle.started_at, &request)
            };
            let camera = VehicleCommand::RemoteCamera;
            let move_camera = VehicleCommand::MoveObserverCamera;
            assert_eq!(command(VICTIM, 21, toggle(false, 0)), "unchanged");
            assert_eq!(
                command(SHOOTER, 11, toggle(true, 32)),
                "spectator_target_unavailable"
            );
            assert_eq!(command(SHOOTER, 11, toggle(true, 22)), "camera_unavailable");
            assert_eq!(command(VICTIM, 12, camera(sample)), "vehicle_unavailable");
            for invalid in [
                RemoteCamera {
                    mode: 255,
                    ..sample
                },
                RemoteCamera {
                    time: f64::NAN,
                    ..sample
                },
                RemoteCamera {
                    shot_point: Vec3::NAN,
                    ..sample
                },
            ] {
                assert_eq!(command(VICTIM, 22, camera(invalid)), "invalid_camera");
            }
            assert_eq!(command(VICTIM, 22, camera(sample)), "accepted");
            assert_eq!(command(SHOOTER, 11, toggle(true, 22)), "accepted");
            assert_eq!(command(SHOOTER, 11, toggle(true, 22)), "unchanged");
            assert_eq!(command(NEARBY_VICTIM, 32, camera(sample)), "accepted");

            assert_eq!(
                command(SHOOTER, 11, move_camera(Vec3::Y)),
                "camera_attached"
            );
            assert_eq!(
                command(VICTIM, 21, VehicleCommand::DetachObserverCamera),
                "spectator_unavailable"
            );
            assert_eq!(
                command(SHOOTER, 11, VehicleCommand::DetachObserverCamera),
                "accepted"
            );
            assert_eq!(
                command(SHOOTER, 11, VehicleCommand::DetachObserverCamera),
                "unchanged"
            );
            assert_eq!(
                command(SHOOTER, 11, move_camera(Vec3::NAN)),
                "invalid_camera"
            );
            assert_eq!(command(SHOOTER, 11, move_camera(Vec3::Y)), "accepted");

            let next = RemoteCamera {
                time: 12.6,
                mode: 0,
                ..sample
            };
            assert_eq!(command(VICTIM, 22, camera(next)), "accepted");
            assert_eq!(command(SHOOTER, 11, toggle(false, 22)), "accepted");
            assert_eq!(command(VICTIM, 22, camera(next)), "accepted");

            assert_eq!(battle.players[&SHOOTER].detached_camera, None);
            assert_eq!(battle.players[&SHOOTER].spectating, Some(22));
            let properties = &delivery.avatar_properties;
            assert_eq!(properties.len(), 6);
            let cam = properties[0].1;
            let mode = properties[2].1;
            assert_ne!(cam, mode);
            assert_eq!(
                properties,
                &[
                    (SHOOTER, cam, encoded_camera(sample)),
                    (SHOOTER, cam, encoded_camera(sample)),
                    (SHOOTER, mode, vec![1]),
                    (SHOOTER, cam, encoded_camera(next)),
                    (SHOOTER, mode, vec![0]),
                    (SHOOTER, cam, encoded_camera(next)),
                ]
            );
            battle.advance_spotting(&mut delivery, &wire, id, battle.started_at, &[]);
            battle.advance_spotting(
                &mut delivery,
                &wire,
                id,
                battle.started_at + Duration::from_secs(4),
                &[],
            );
        });
    });
    let spans = exporter.get_finished_spans().unwrap();
    let request = spans
        .iter()
        .find(|span| span.name == "game.camera")
        .unwrap();
    let attr = |span: &opentelemetry_sdk::trace::SpanData, key: &str, value: &str| {
        span.attributes
            .iter()
            .any(|a| a.key.as_str() == key && a.value.to_string() == value)
    };
    for outcome in ["invalid_camera", "vehicle_unavailable"] {
        assert!(
            spans
                .iter()
                .any(|s| s.parent_span_id == request.span_context.span_id()
                    && attr(s, "output.outcome", outcome))
        );
    }
    let control = spans
        .iter()
        .find(|s| {
            s.parent_span_id == request.span_context.span_id()
                && attr(s, "output.recipients.count", "1")
                && attr(s, "input.camera.mode", "0")
        })
        .unwrap();
    assert!(attr(control, "input.camera.mode", "0") && attr(control, "input.camera.zoom", "8"));
    assert!(
        spans
            .iter()
            .any(|s| s.name == "test.avatar_property_delivery"
                && s.parent_span_id == control.span_context.span_id())
    );
}

fn encoded_camera(sample: RemoteCamera) -> Vec<u8> {
    let mut bytes = sample.time.to_le_bytes().to_vec();
    for coord in sample.shot_point.to_array() {
        bytes.extend(coord.to_le_bytes());
    }
    bytes.extend([sample.zoom, sample.mode]);
    bytes
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn driver_departure_ends_first_person_and_preserves_follow_on_a_living_tank() {
    use wot_platform::mercury::app::client::element::arena::{AvatarPosition, SetVehicle};

    let (id, mut battle, wire) = projectile_battle(&[1, 1, 1, 2]);
    let viewer = battle.players.get_mut(&SHOOTER).unwrap();
    viewer.observer = true;
    viewer.spectating = Some(22);
    viewer.observer_fpv = true;
    viewer.detached_camera = Some(Vec3::Y);
    battle.players.get_mut(&VICTIM).unwrap().remote_camera = Some(RemoteCamera {
        shot_point: Vec3::Z,
        time: 12.0,
        mode: 1,
        zoom: 4,
    });
    let mut simulation = BattleSimulation {
        engagements: battle.players.keys().map(|&peer| (peer, id)).collect(),
        active: [(id, battle)].into(),
        wire: Some(wire.clone()),
    };
    let mut delivery = ImpactDelivery::default();
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("observer.departure")));
    tracing::subscriber::with_default(subscriber, || {
        tracing::info_span!("game.depart").in_scope(|| {
            simulation.remove_participant_with_delivery(&mut delivery, VICTIM);
        });
    });

    let battle = simulation.active.get_mut(&id).unwrap();
    assert!(battle.players[&VICTIM].tank.health > 0);
    assert!(battle.players[&VICTIM].remote_camera.is_none());
    let viewer = &battle.players[&SHOOTER];
    assert_eq!(viewer.spectating, Some(22));
    assert!(viewer.detached_camera.is_none());
    assert!(!viewer.observer_fpv);
    assert!(
        matches!(delivery.avatar_properties.as_slice(), [(SHOOTER, _, value)] if value == &[0])
    );
    let [(SHOOTER, parent_id, parent), (SHOOTER, pose_id, pose)] =
        delivery.track_updates.as_slice()
    else {
        panic!("Expected reattachment followed by local Avatar pose");
    };
    assert_eq!((*parent_id, *pose_id), (SetVehicle::ID, AvatarPosition::ID));
    let parent = <SetVehicle as Codec<()>>::read(&mut &parent[..], &()).unwrap();
    assert_eq!((parent.passenger_id, parent.vehicle_id), (11, 22));
    assert_eq!(
        <AvatarPosition as Codec<()>>::read(&mut &pose[..], &())
            .unwrap()
            .position,
        Vec3::ZERO
    );
    assert_eq!(
        battle.set_observer_fpv(&mut delivery, &wire, SHOOTER, 22, true),
        "camera_unavailable"
    );

    let dead = battle.players.get_mut(&NEARBY_VICTIM).unwrap();
    dead.tank.health = 0;
    dead.spectating = Some(22);
    assert_eq!(
        battle.set_observer_fpv(&mut delivery, &wire, NEARBY_VICTIM, 22, true),
        "spectator_unavailable"
    );
    assert_eq!(
        battle.position_avatar_camera(&mut delivery, NEARBY_VICTIM, None),
        "spectator_unavailable"
    );
    assert_eq!(battle.players[&NEARBY_VICTIM].spectating, Some(22));
    let spans = exporter.get_finished_spans().unwrap();
    let departure = spans
        .iter()
        .find(|s| s.name == "battles.remove_participant")
        .unwrap();
    assert!(
        departure
            .attributes
            .iter()
            .any(|attr| attr.key.as_str() == "output.camera_resets.count"
                && attr.value.to_string() == "1")
    );
    assert!(
        spans
            .iter()
            .any(|s| s.name == "test.avatar_property_delivery"
                && s.parent_span_id == departure.span_context.span_id())
    );
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn bot_strategic_aim_publishes_to_followers_for_an_entered_spg_and_releases_the_camera() {
    use crate::contract::bots::BotAction;
    let (id, mut battle, wire) = prepare_projectile_battle(
        &[1, 2, 1],
        BattleParameters::default(),
        Some(crate::contract::BotBehavior::Stationary),
    );
    let driver = ParticipantId::bot(32);
    let viewer = battle.players.get_mut(&SHOOTER).unwrap();
    viewer.observer = true;
    viewer.spectating = Some(32);
    let point = Vec3::new(25.0, 7.0, -180.0);
    let updated_point = point + Vec3::X;
    let now = battle.started_at + Duration::from_secs_f64(9.25);
    let mut delivery = ImpactDelivery::default();
    let aim = |battle: &mut Battle, data: &mut ImpactDelivery, point: Vec3| {
        let control = BotAction::AimStrategic {
            point: point.to_array(),
            zoom: 40,
        }
        .vehicle_control(driver, 31)
        .unwrap();
        battle.control(data, &wire, id, control, now, &tracing::Span::current())
    };
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("bot.strategic")));
    let untraced = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    tracing::subscriber::with_default(subscriber, || {
        tracing::info_span!("bot.strategic.request").in_scope(|| {
            battle.players.get_mut(&driver).unwrap().entered = true;
            assert_eq!(
                aim(&mut battle, &mut delivery, point),
                "strategic_aim_unavailable"
            );
            assert!(delivery.avatar_properties.is_empty());
            battle
                .players
                .get_mut(&driver)
                .unwrap()
                .tank
                .performance
                .as_mut()
                .unwrap()
                .artillery = true;
            assert_eq!(aim(&mut battle, &mut delivery, Vec3::NAN), "invalid_aim");
            assert!(battle.players[&driver].remote_camera.is_none());

            assert_eq!(aim(&mut battle, &mut delivery, point), "accepted");
            assert_eq!(
                battle.set_observer_fpv(&mut delivery, &wire, SHOOTER, 32, true),
                "accepted"
            );
            let camera_property = delivery.avatar_properties[0].1;
            delivery.reject_avatar_property = Some((SHOOTER, camera_property));
            assert_eq!(aim(&mut battle, &mut delivery, updated_point), "accepted");
            assert_eq!(delivery.disconnected, [SHOOTER]);
            delivery.reject_avatar_property = None;
        });
    });
    drop(untraced);
    let expected = RemoteCamera {
        time: 9.25,
        shot_point: point,
        zoom: 40,
        mode: 1,
    };
    assert_eq!(
        battle.players[&driver].remote_camera,
        Some(RemoteCamera {
            shot_point: updated_point,
            ..expected
        })
    );
    assert!(
        battle
            .players
            .get_mut(&driver)
            .unwrap()
            .pending_aim
            .take()
            .is_some()
    );
    assert_eq!(delivery.avatar_properties.len(), 3);
    assert!(
        delivery
            .avatar_properties
            .iter()
            .all(|(recipient, _, _)| *recipient == SHOOTER)
    );
    assert_eq!(delivery.avatar_properties[0].2, encoded_camera(expected));
    assert_eq!(delivery.avatar_properties[1].2, encoded_camera(expected));
    assert_eq!(delivery.avatar_properties[2].2, [1]);
    battle.advance_spotting(&mut delivery, &wire, id, now, &[]);
    battle.advance_spotting(&mut delivery, &wire, id, now + Duration::from_secs(4), &[]);
    let spans = exporter.get_finished_spans().unwrap();
    let parent = spans
        .iter()
        .find(|s| s.name == "bot.strategic.request")
        .unwrap();
    let control_for = |outcome| {
        spans.iter().find(|s| {
            s.name == "battles.control"
                && s.parent_span_id == parent.span_context.span_id()
                && s.attributes
                    .iter()
                    .any(|a| a.key.as_str() == "output.outcome" && a.value.to_string() == outcome)
        })
    };
    assert!(control_for("invalid_aim").is_some());
    assert!(control_for("strategic_aim_unavailable").is_some());
    let failed_relay = control_for("delivery_failed").unwrap();
    assert!(matches!(
        failed_relay.status,
        opentelemetry::trace::Status::Error { .. }
    ));
    assert!(
        failed_relay
            .attributes
            .iter()
            .any(|a| a.key.as_str() == "output.recipients.count" && a.value.to_string() == "0")
    );
    let control = control_for("accepted").unwrap();
    for (key, value) in [
        ("input.camera.mode", "1"),
        ("input.camera.zoom", "40"),
        ("input.aim.kind", "world_point"),
        ("output.recipients.count", "1"),
    ] {
        assert!(
            control
                .attributes
                .iter()
                .any(|a| a.key.as_str() == key && a.value.to_string() == value),
            "{key}"
        );
    }
    assert!(
        spans
            .iter()
            .any(|s| s.name == "test.avatar_property_delivery"
                && s.parent_span_id == control.span_context.span_id())
    );

    battle.finish_bots(&mut delivery, Some(&wire), now, RoundOutcome::TimeLimit);
    assert!(battle.players[&driver].remote_camera.is_none());
    assert!(!battle.players[&SHOOTER].observer_fpv);
    assert_eq!(battle.players[&SHOOTER].spectating, Some(32));
    assert_eq!(delivery.avatar_properties.last().unwrap().2, [0]);
}

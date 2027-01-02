use super::*;
use wot_shared_kernel::ArenaSeason;

fn arena(season: ArenaSeason) -> BattleSimulation {
    let (id, mut battle) = test_arena::active(&[1, 2]);
    let sender = battle.players.get_mut(&SHOOTER).unwrap();
    sender.score.vehicle_type_id = 257;
    sender.tank.season = season;
    sender.ready = false;
    BattleSimulation {
        active: [(id, battle)].into(),
        engagements: [(SHOOTER, id), (VICTIM, id)].into(),
        wire: None,
    }
}

fn request(id: i16, command: i16, vehicle: i64, season: i64) -> AvatarCommand {
    AvatarCommand::Request(avatar_requests::decode(id, command, vehicle, season))
}

#[test]
fn avatar_season_confirms_only_the_entered_seat_and_its_existing_camouflage() {
    for (season, code) in [
        (ArenaSeason::Winter, 1),
        (ArenaSeason::Summer, 2),
        (ArenaSeason::Desert, 4),
    ] {
        let mut host = Actor::named("Arena host").who_can(arena(season));
        let mut delivery = ImpactDelivery::default();
        host.attempts_to(|simulation| {
            for (entity, command) in [
                (21, request(220, 121, 257, code)),
                (11, request(221, 121, i64::MAX, code)),
                (11, request(222, 121, 257, i64::MIN)),
                (11, request(223, 121, 257, if code == 1 { 2 } else { 1 })),
                (11, request(224, 121, 257, code)),
                (11, request(225, 121, 257, code)),
                (11, request(202, 121, 257, code)),
            ] {
                simulation.avatar_command_with_delivery(&mut delivery, SHOOTER, entity, command);
            }
        });
        assert_eq!(
            delivery.command_responses,
            [
                (SHOOTER, 221, -2),
                (SHOOTER, 222, -2),
                (SHOOTER, 223, -2),
                (SHOOTER, 224, 0),
                (SHOOTER, 225, 0),
            ]
        );
    }
}

#[test]
fn unsupported_avatar_commands_report_errors_even_without_a_callback() {
    let analyst = telemetry_analyst("avatar-command");
    let mut host = Actor::named("Arena host").who_can(arena(ArenaSeason::Summer));
    let mut delivery = ImpactDelivery::default();
    for id in [202, 220] {
        let command = request(id, -1, 257, 2);
        tracing::info_span!(
            "game.command",
            output.outcome = tracing::field::Empty,
            otel.status_code = tracing::field::Empty
        )
        .in_scope(|| {
            host.attempts_to(|simulation| {
                simulation.avatar_command_with_delivery(&mut delivery, SHOOTER, 11, command)
            })
        });
    }
    assert_eq!(delivery.command_responses, [(SHOOTER, 220, -1)]);
    let spans = analyst.asks(finished_spans);
    for (id, delivery) in [("202", "not_requested"), ("220", "queued")] {
        let operation = spans
            .iter()
            .find(|s| {
                s.name == "battles.avatar_command"
                    && s.attributes
                        .iter()
                        .any(|a| a.key.as_str() == "input.request_id" && a.value.to_string() == id)
            })
            .unwrap();
        assert!(
            operation
                .attributes
                .iter()
                .any(|a| a.key.as_str() == "output.delivery" && a.value.to_string() == delivery)
        );
        let parent = spans
            .iter()
            .find(|s| s.span_context.span_id() == operation.parent_span_id)
            .unwrap();
        assert_eq!(parent.name, "game.command");
        assert!(!operation.events.is_empty());
        for span in [operation, parent] {
            assert!(matches!(
                span.status,
                opentelemetry::trace::Status::Error { .. }
            ));
            assert!(
                span.attributes
                    .iter()
                    .any(|a| a.key.as_str() == "output.outcome"
                        && a.value.to_string() == "unimplemented")
            );
        }
    }
}

#[test]
fn closed_avatar_outbox_distinguishes_the_decision_from_delivery_failure() {
    let analyst = telemetry_analyst("avatar-outbox");
    let mut host = Actor::named("Arena host").who_can(arena(ArenaSeason::Summer));
    let (outbox, outputs) = tokio::sync::mpsc::channel(1);
    drop(outputs);
    let mut delivery = QueuedDelivery::new("127.0.0.1:20010".parse().unwrap(), outbox);
    host.attempts_to(|simulation| {
        simulation.avatar_command_with_delivery(
            &mut delivery,
            SHOOTER,
            11,
            request(220, 121, 257, 2),
        )
    });
    let spans = analyst.asks(finished_spans);
    let command = spans
        .iter()
        .find(|s| s.name == "battles.avatar_command")
        .unwrap();
    assert!(matches!(
        command.status,
        opentelemetry::trace::Status::Error { .. }
    ));
    assert!(!command.events.is_empty());
    for (field, value) in [
        ("output.outcome", "confirmed"),
        ("output.delivery", "enqueue_failed"),
    ] {
        assert!(
            command
                .attributes
                .iter()
                .any(|a| a.key.as_str() == field && a.value.to_string() == value)
        );
    }
}

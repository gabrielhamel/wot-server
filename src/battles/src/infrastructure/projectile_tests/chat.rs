use super::*;
use crate::chat::infrastructure::decode_request;
use flate2::read::ZlibDecoder;
use std::io::Read;
use wot_platform::mercury::app::entity::Bytes;

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn loading_recipients_get_only_their_own_channels_history_on_entry() {
    let (battle_id, mut battle, _) = projectile_battle(&[1, 1, 1, 2, 1]);
    for player in battle.players.values() {
        let ScriptValue::Dict(properties) = &player.entry.as_ref().unwrap().base_properties else {
            panic!("expected Avatar BASE_AND_CLIENT properties");
        };
        let ScriptValue::String(wot_platform::mercury::script::StringValue::String(session_id)) =
            &properties["sessionID"]
        else {
            panic!("expected Avatar session ID");
        };
        assert_eq!(session_id, &player.avatar_id.to_string());
    }
    let squad = std::num::NonZeroU8::new(1);
    let enemy = ParticipantId(4);
    for id in [SHOOTER, VICTIM, enemy] {
        battle.players.get_mut(&id).unwrap().tactical_unit = squad;
    }
    let other_squad = ParticipantId(5);
    battle.players.get_mut(&other_squad).unwrap().tactical_unit = std::num::NonZeroU8::new(2);
    for id in [VICTIM, NEARBY_VICTIM, enemy, other_squad] {
        battle.players.get_mut(&id).unwrap().entered = false;
    }
    let mut delivery = ImpactDelivery::default();
    let mut send = |sender, action, global, text: &str| {
        let args = avatar::MessengerArgs {
            int32Arg1: i32::from(global),
            strArg1: Bytes(text.as_bytes().to_vec()),
            ..Default::default()
        };
        battle
            .messenger(
                &mut delivery,
                battle_id,
                sender,
                decode_request(action, 5, args),
            )
            .unwrap();
    };
    send(SHOOTER, 129, false, "platoon");
    send(SHOOTER, 22, false, "allies");
    send(SHOOTER, 22, true, "too soon");
    send(VICTIM, 22, true, "unavailable");
    assert_eq!(
        delivery
            .messenger
            .iter()
            .map(|(id, action, _, _)| (*id, *action))
            .collect::<Vec<_>>(),
        [
            (SHOOTER, 130),
            (SHOOTER, 0),
            (SHOOTER, 23),
            (SHOOTER, 0),
            (SHOOTER, 1)
        ]
    );

    for (peer, expected_unit) in [
        (VICTIM, Some("platoon")),
        (NEARBY_VICTIM, None),
        (other_squad, Some("")),
        (enemy, Some("")),
    ] {
        delivery.messenger.clear();
        battle.players[&peer]
            .initialize_chat(&mut delivery, peer)
            .unwrap();
        let channels: Vec<_> = delivery
            .messenger
            .iter()
            .map(|(recipient, action, request, args)| {
                assert_eq!((*recipient, *request), (peer, 0));
                let mut pickle = Vec::new();
                ZlibDecoder::new(args.strArg1.0.as_slice())
                    .read_to_end(&mut pickle)
                    .unwrap();
                (
                    *action,
                    args.int32Arg1,
                    wot_platform::client_formats::pickle::from_bytes(pickle).unwrap(),
                )
            })
            .collect();
        let (action, prb_type, Value::List(arena_rows)) = &channels[0] else {
            panic!("expected arena history")
        };
        assert_eq!((*action, *prb_type), (19, 0));
        if peer == enemy {
            assert!(arena_rows.is_empty());
        } else {
            let [Value::Tuple(row)] = arena_rows.as_slice() else {
                panic!("expected one team message")
            };
            assert_eq!(
                &row[1..],
                &[
                    Value::Bool(false),
                    Value::I64(12),
                    Value::Bytes(b"allies".to_vec())
                ]
            );
        }
        if let Some(text) = expected_unit {
            assert_eq!(channels.len(), 2);
            let (action, prb_type, Value::List(rows)) = &channels[1] else {
                panic!("expected unit history")
            };
            assert_eq!((*action, *prb_type), (127, 1));
            if text.is_empty() {
                assert!(rows.is_empty());
            } else {
                let [Value::Tuple(row)] = rows.as_slice() else {
                    panic!("expected one unit message")
                };
                assert!(matches!(row[0], Value::F64(stamp) if stamp > 0.0));
                assert_eq!(
                    &row[1..],
                    &[
                        Value::I64(1),
                        Value::Bytes(b"Player 1".to_vec()),
                        Value::Bytes(text.as_bytes().to_vec())
                    ]
                );
            }
        } else {
            assert_eq!(channels.len(), 1);
        }
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with current EU entity definitions"]
fn chat_delivery_and_rejections_preserve_the_original_request_and_trace() {
    let (id, mut battle, _) = projectile_battle(&[1, 2]);
    let mut delivery = ImpactDelivery::default();
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("battle-chat")));
    tracing::subscriber::with_default(subscriber, || {
        let request = tracing::info_span!("test.avatar_messenger");
        request.in_scope(|| {
            for (action, request, selector, text) in [
                (22, 16, 2, ""),
                (-10, 17, 0, ""),
                (22, 18, 0, ""),
                (22, 19, 0, "allies"),
            ] {
                let args = avatar::MessengerArgs {
                    int32Arg1: selector,
                    strArg1: Bytes(text.as_bytes().to_vec()),
                    ..Default::default()
                };
                battle
                    .messenger(
                        &mut delivery,
                        id,
                        SHOOTER,
                        decode_request(action, request, args),
                    )
                    .unwrap();
            }
        });
    });
    let responses: Vec<_> = delivery
        .messenger
        .iter()
        .map(|(peer, action, request, args)| (*peer, *action, *request, args.int32Arg1))
        .collect();
    assert_eq!(
        responses,
        [
            (SHOOTER, 1, 16, 8),
            (SHOOTER, 1, 17, 7),
            (SHOOTER, 1, 18, 8),
            (SHOOTER, 23, 0, 0),
            (SHOOTER, 0, 19, 0),
        ]
    );
    let spans = exporter.get_finished_spans().unwrap();
    let request = spans
        .iter()
        .find(|s| s.name == "test.avatar_messenger")
        .unwrap();
    let ping = spans
        .iter()
        .find(|s| s.name == "battles.tactical_ping")
        .unwrap();
    let messenger = spans
        .iter()
        .find(|s| s.span_context.span_id() == ping.parent_span_id)
        .unwrap();
    assert_eq!(messenger.name, "battles.messenger");
    assert_eq!(messenger.parent_span_id, request.span_context.span_id());
    assert!(matches!(
        ping.status,
        opentelemetry::trace::Status::Error { .. }
    ));
    assert!(
        ping.attributes
            .iter()
            .any(|a| a.key.as_str() == "output.outcome" && a.value.to_string() == "unimplemented")
    );
    for (id, outcome) in [
        (16, "invalid_channel"),
        (18, "invalid_message"),
        (19, "broadcast"),
    ] {
        let span = spans
            .iter()
            .find(|s| {
                s.name == "battles.messenger"
                    && s.attributes.iter().any(|a| {
                        a.key.as_str() == "input.request_id"
                            && a.value.to_string() == id.to_string()
                    })
            })
            .unwrap();
        assert_eq!(span.parent_span_id, request.span_context.span_id());
        assert!(
            span.attributes
                .iter()
                .any(|a| a.key.as_str() == "output.outcome" && a.value.to_string() == outcome)
        );
    }
}

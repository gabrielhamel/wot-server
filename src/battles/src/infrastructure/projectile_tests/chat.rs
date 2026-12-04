use super::*;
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
            .messenger(&mut delivery, battle_id, sender, action, 5, Some(args))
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

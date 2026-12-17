use super::super::avatar::MessengerArgs;
use super::*;
use crate::chat::infrastructure::decode_request;
use wot_platform::mercury::app::entity::Bytes;

fn battle_chat() -> Actor<ImpactDelivery> {
    Actor::named("Battle chat").who_can(ImpactDelivery::default())
}

fn send_ping(
    battle: &mut Battle,
    id: u32,
    sender: ParticipantId,
    request: crate::chat::application::BattleChatRequest,
) -> impl FnOnce(&mut ImpactDelivery) -> Result<()> + '_ {
    move |delivery| battle.messenger(delivery, id, sender, request)
}

fn clear_messages(delivery: &mut ImpactDelivery) {
    delivery.messenger.clear();
}

fn messages(delivery: &ImpactDelivery) -> &[(ParticipantId, i16, u16, MessengerArgs)] {
    &delivery.messenger
}

fn recipients(action: i16) -> impl FnOnce(&ImpactDelivery) -> Vec<u64> {
    move |delivery| {
        let mut peers: Vec<_> = messages(delivery)
            .iter()
            .filter(|(_, id, request, _)| *id == action && *request == 0)
            .map(|(peer, _, _, _)| peer.0)
            .collect();
        peers.sort();
        peers
    }
}

fn reply(target: i32, name: &str) -> MessengerArgs {
    MessengerArgs {
        int32Arg1: target,
        strArg1: Bytes(name.as_bytes().to_vec()),
        ..Default::default()
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the Ruinberg replay map"]
fn base_pings_address_objectives_on_the_selected_ruinberg_variant() {
    let mut runtime = battle_runtime();
    for (mode, bases, commands) in [
        (
            0,
            &[16, 32][..],
            &[(36, 16, 7), (36, 17, 8), (36, 32, 0), (37, 16, 0)][..],
        ),
        (
            1,
            &[0][..],
            &[(36, 16, 8), (77, 32, 8), (36, 0, 0), (77, 0, 0)][..],
        ),
        (
            6,
            &[17, 18][..],
            &[(77, 16, 8), (78, 17, 7), (37, 17, 0), (77, 18, 0)][..],
        ),
    ] {
        let (mut launch, entities) = battle_launch(&[1, 1, 2], Default::default(), None);
        launch.arena_type = mode << 16 | 20;
        let BattlePreparation::Ready(prepared) = runtime.prepare(launch, entities).unwrap() else {
            panic!("expected Ruinberg gameplay {mode}");
        };
        let crate::contract::PreparedBattle { id, mut battle } = *prepared;
        assert_eq!(battle.map.base_ids, bases);
        for player in battle.players.values_mut() {
            player.entered = true;
        }
        for &(action, target, result) in commands {
            let mut chat = battle_chat();
            let args = MessengerArgs {
                int32Arg1: target,
                ..Default::default()
            };
            chat.attempts_to(send_ping(
                &mut battle,
                id,
                SHOOTER,
                decode_request(action, 123, args),
            ))
            .unwrap();
            if result == 0 {
                assert_eq!(chat.asks(recipients(action)), [1, 2]);
                assert!(
                    chat.asks(messages)
                        .iter()
                        .filter(|(_, id, _, _)| *id == action)
                        .all(|(_, _, _, args)| args.int32Arg1 == target)
                );
            } else {
                assert!(matches!(chat.asks(messages),
                    [(SHOOTER, 1, 123, args)] if args.int32Arg1 == result));
            }
        }
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn ground_pings_issue_marker_ids_and_only_the_senders_team_can_commit_or_withdraw() {
    let (id, mut battle, _) = prepare_projectile_battle(&[1, 1, 1, 2], Default::default(), None);
    let mut chat = battle_chat();
    let point = Bytes(
        [20.0f32, 7.0, -30.0]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect(),
    );
    let ping = MessengerArgs {
        int32Arg1: i32::MAX,
        int64Arg1: 42,
        strArg2: point.clone(),
        strArg1: Bytes(b"spoof".to_vec()),
        ..Default::default()
    };
    chat.attempts_to(send_ping(
        &mut battle,
        id,
        SHOOTER,
        decode_request(51, 101, ping),
    ))
    .unwrap();
    assert_eq!(chat.asks(recipients(51)), [1, 2, 3]);
    let first = &chat
        .asks(messages)
        .iter()
        .find(|(_, action, _, _)| *action == 51)
        .unwrap()
        .3;
    let marker = first.int32Arg1;
    assert_ne!(marker, i32::MAX);
    assert_eq!(first.int64Arg1, 12);
    assert_eq!(first.strArg2.0, point.0);
    assert!(first.strArg1.0.is_empty());
    assert!(
        chat.asks(messages)
            .iter()
            .any(|(peer, a, r, _)| *peer == SHOOTER && *a == 0 && *r == 101)
    );

    for actor in [ParticipantId(4), ParticipantId(2)] {
        chat.attempts_to(clear_messages);
        chat.attempts_to(send_ping(
            &mut battle,
            id,
            actor,
            decode_request(30, 102, reply(marker, "GOING_THERE")),
        ))
        .unwrap();
        if actor == ParticipantId(4) {
            assert!(chat.asks(recipients(30)).is_empty());
            assert!(matches!(chat.asks(messages), [(_,1,102, args)] if args.int32Arg1 == 7));
        } else {
            assert_eq!(chat.asks(recipients(30)), [1, 2, 3]);
            assert!(
                chat.asks(messages)
                    .iter()
                    .filter(|(_, action, _, _)| *action == 30)
                    .all(|(_, _, _, args)| args.int32Arg1 == marker
                        && args.int64Arg1 == 22
                        && args.strArg1.0 == b"GOING_THERE")
            );
        }
    }
    chat.attempts_to(clear_messages);
    chat.attempts_to(send_ping(
        &mut battle,
        id,
        ParticipantId(2),
        decode_request(31, 103, reply(marker, "GOING_THERE")),
    ))
    .unwrap();
    assert_eq!(chat.asks(recipients(31)), [1, 2, 3]);
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn private_shortcuts_and_targeted_attacks_validate_senders_visibility_and_recover_after_rejection()
{
    let (id, mut battle, _) = prepare_projectile_battle(&[1, 1, 1, 2], Default::default(), None);
    let mut chat = battle_chat();
    let target = |id| MessengerArgs {
        int32Arg1: id,
        ..Default::default()
    };
    chat.attempts_to(send_ping(
        &mut battle,
        id,
        SHOOTER,
        decode_request(44, 1, target(22)),
    ))
    .unwrap();
    assert_eq!(chat.asks(recipients(44)), [1, 2]);
    battle
        .players
        .get_mut(&ParticipantId(2))
        .unwrap()
        .visible_vehicles
        .remove(&42);
    chat.attempts_to(clear_messages);
    chat.attempts_to(send_ping(
        &mut battle,
        id,
        ParticipantId(2),
        decode_request(42, 2, target(42)),
    ))
    .unwrap();
    assert!(matches!(chat.asks(messages), [(_,1,2,args)] if args.int32Arg1 == 7));
    battle
        .players
        .get_mut(&ParticipantId(2))
        .unwrap()
        .visible_vehicles
        .insert(42);
    chat.attempts_to(clear_messages);
    chat.attempts_to(send_ping(
        &mut battle,
        id,
        ParticipantId(2),
        decode_request(42, 3, target(42)),
    ))
    .unwrap();
    assert_eq!(chat.asks(recipients(42)), [1, 2, 3]);
    assert!(
        chat.asks(messages)
            .iter()
            .filter(|(_, a, _, _)| *a == 42)
            .all(|(_, _, _, args)| args.int32Arg1 == 42 && args.int64Arg1 == 22)
    );
    chat.attempts_to(clear_messages);
    chat.attempts_to(send_ping(
        &mut battle,
        id,
        ParticipantId(2),
        decode_request(42, 4, target(42)),
    ))
    .unwrap();
    assert_eq!(chat.asks(recipients(42)), [1, 2, 3]);
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with an extracted EU client bundle"]
fn countdown_waypoints_have_team_scoped_ids_and_expire_on_early_finish() {
    use super::super::prebattle_markers::TeamMarker;
    use wot_resources::maps::PrebattleMarker;

    let (id, mut battle, _) = projectile_battle(&[1, 2]);
    let sample = PrebattleMarker {
        name: "#ingame_gui:prebattlemarker/prebattlemarker_18".into(),
        position: Vec3::new(-350.00644, 1.982673, -43.315254),
        teams: [true, true],
    };
    battle.prebattle_markers = vec![
        TeamMarker {
            id: 0,
            team: 1,
            marker: sample.clone(),
        },
        TeamMarker {
            id: 1,
            team: 2,
            marker: sample.clone(),
        },
    ];
    let mut chat = battle_chat();
    let now = battle.started_at;
    battle.round.phase = RoundPhase::Countdown;
    chat.attempts_to(|delivery| battle.publish_period(delivery, id, now, RoundPhase::Loading));
    assert!(battle.has_prebattle_marker(1, 0));
    assert!(!battle.has_prebattle_marker(2, 0));
    assert_eq!(chat.asks(messages).len(), 2);
    for (peer, action, request, args) in chat.asks(messages) {
        assert_eq!((*action, *request), (79, 0));
        assert_eq!(args.int32Arg1, if *peer == SHOOTER { 0 } else { 1 });
        assert_eq!(args.int64Arg1, i64::from(id));
        assert_eq!(args.strArg1.0, sample.name.as_bytes());
        assert_eq!(
            args.strArg2.0,
            [
                0xd3, 0x00, 0xaf, 0xc3, 0x3b, 0xc8, 0xfd, 0x3f, 0xd2, 0x42, 0x2d, 0xc2
            ]
        );
    }
    chat.attempts_to(clear_messages);
    for (peer, expected) in [(ParticipantId(2), 1), (SHOOTER, 0)] {
        chat.attempts_to(send_ping(
            &mut battle,
            id,
            peer,
            decode_request(30, 101, reply(0, "PREBATTLE_WAYPOINT")),
        ))
        .unwrap();
        assert!(
            chat.asks(messages)
                .iter()
                .any(|(recipient, action, request, _)| *recipient == peer
                    && *action == expected
                    && *request == 101)
        );
    }
    chat.attempts_to(clear_messages);
    battle.round.phase = RoundPhase::Finished;
    chat.attempts_to(|delivery| battle.publish_period(delivery, id, now, RoundPhase::Countdown));
    assert!(!battle.has_prebattle_marker(1, 0));
    assert_eq!(chat.asks(messages).len(), 2);
    for (_, action, _, args) in chat.asks(messages) {
        assert_eq!(*action, 74);
        assert_eq!(args.strArg1.0, b"PREBATTLE_WAYPOINT");
    }
    chat.attempts_to(clear_messages);
    chat.attempts_to(send_ping(
        &mut battle,
        id,
        SHOOTER,
        decode_request(31, 102, reply(0, "PREBATTLE_WAYPOINT")),
    ))
    .unwrap();
    assert!(matches!(chat.asks(messages), [(_, 1, 102, args)] if args.int32Arg1 == 7));
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with an extracted EU client bundle"]
fn quick_command_payloads_match_reload_and_affirmative_factories_and_protect_server_markers() {
    let (id, mut battle, _) = projectile_battle(&[1, 1, 1, 2]);
    let mut chat = battle_chat();
    for (action, count, seconds, expected_count, expected_seconds, audience) in [
        (43, 99, 41.0, 0, 41.0, vec![1, 2, 3]),
        (45, 3, 5.0, 3, 5.0, vec![1, 2, 3]),
        (46, 99, 8.5, 0, 0.0, vec![1, 2, 3]),
        (47, 2, 6.0, 2, 0.0, vec![1, 2, 3]),
        (48, 99, 8.5, 0, 0.0, vec![1, 2, 3]),
        (49, 99, 7.0, 0, 7.0, vec![1, 2, 3]),
        (27, 22, 8.0, 0, 0.0, vec![1, 2, 3]),
        (25, 22, 8.0, 22, 0.0, vec![1, 2]),
    ] {
        chat.attempts_to(clear_messages);
        let args = MessengerArgs {
            int32Arg1: count,
            floatArg1: seconds,
            int64Arg1: 42,
            int8Arg1: 3,
            strArg1: Bytes(b"unexpected".to_vec()),
            strArg2: Bytes(b"unexpected".to_vec()),
        };
        chat.attempts_to(send_ping(
            &mut battle,
            id,
            SHOOTER,
            decode_request(action, 1, args),
        ))
        .unwrap();
        assert_eq!(chat.asks(recipients(action)), audience);
        for (_, _, _, args) in chat
            .asks(messages)
            .iter()
            .filter(|(_, id, _, _)| *id == action)
        {
            assert_eq!(args.int32Arg1, expected_count);
            assert_eq!(args.floatArg1, expected_seconds);
            assert_eq!(args.int64Arg1, 12);
            assert_eq!(args.int8Arg1, 0);
            assert!(args.strArg1.0.is_empty() && args.strArg2.0.is_empty());
        }
    }

    for (action, args, code) in [
        (
            79,
            MessengerArgs {
                strArg2: Bytes(vec![0; 12]),
                ..Default::default()
            },
            7,
        ),
        (
            87,
            MessengerArgs {
                int8Arg1: 1,
                int32Arg1: 22,
                ..Default::default()
            },
            7,
        ),
        (25, MessengerArgs::default(), 7),
        (30, reply(22, "POSITIVE"), 8),
        (30, reply(0, "CONFIRM"), 8),
    ] {
        chat.attempts_to(clear_messages);
        chat.attempts_to(send_ping(
            &mut battle,
            id,
            SHOOTER,
            decode_request(action, 2, args),
        ))
        .unwrap();
        assert!(matches!(chat.asks(messages), [(_,1,2,args)] if args.int32Arg1 == code));
    }
}

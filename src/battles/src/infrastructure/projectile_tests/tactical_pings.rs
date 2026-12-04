use super::super::avatar::MessengerArgs;
use super::*;
use wot_platform::mercury::app::entity::Bytes;

fn recipients(delivery: &ImpactDelivery, action: i16) -> Vec<u64> {
    let mut peers: Vec<_> = delivery
        .messenger
        .iter()
        .filter(|(_, id, request, _)| *id == action && *request == 0)
        .map(|(peer, _, _, _)| peer.0)
        .collect();
    peers.sort();
    peers
}

fn reply(target: i32, name: &str) -> MessengerArgs {
    MessengerArgs {
        int32Arg1: target,
        strArg1: Bytes(name.as_bytes().to_vec()),
        ..Default::default()
    }
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn ground_pings_issue_marker_ids_and_only_the_senders_team_can_commit_or_withdraw() {
    let (id, mut battle, _) = prepare_projectile_battle(&[1, 1, 1, 2], Default::default(), None);
    let mut delivery = ImpactDelivery::default();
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
    battle
        .battle_ping(&mut delivery, id, SHOOTER, 51, 101, ping)
        .unwrap();
    assert_eq!(recipients(&delivery, 51), [1, 2, 3]);
    let first = &delivery
        .messenger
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
        delivery
            .messenger
            .iter()
            .any(|(peer, a, r, _)| *peer == SHOOTER && *a == 0 && *r == 101)
    );

    for actor in [ParticipantId(4), ParticipantId(2)] {
        delivery.messenger.clear();
        battle
            .battle_ping(
                &mut delivery,
                id,
                actor,
                30,
                102,
                reply(marker, "GOING_THERE"),
            )
            .unwrap();
        if actor == ParticipantId(4) {
            assert!(recipients(&delivery, 30).is_empty());
            assert!(
                matches!(delivery.messenger.as_slice(), [(_,1,102, args)] if args.int32Arg1 == 7)
            );
        } else {
            assert_eq!(recipients(&delivery, 30), [1, 2, 3]);
            assert!(
                delivery
                    .messenger
                    .iter()
                    .filter(|(_, action, _, _)| *action == 30)
                    .all(|(_, _, _, args)| args.int32Arg1 == marker
                        && args.int64Arg1 == 22
                        && args.strArg1.0 == b"GOING_THERE")
            );
        }
    }
    delivery.messenger.clear();
    battle
        .battle_ping(
            &mut delivery,
            id,
            ParticipantId(2),
            31,
            103,
            reply(marker, "GOING_THERE"),
        )
        .unwrap();
    assert_eq!(recipients(&delivery, 31), [1, 2, 3]);
}

#[test]
#[ignore = "Requires WOT_RESOURCE_DIR with the extracted EU client bundle"]
fn private_shortcuts_and_targeted_attacks_validate_senders_visibility_and_recover_after_rejection()
{
    let (id, mut battle, _) = prepare_projectile_battle(&[1, 1, 1, 2], Default::default(), None);
    let mut delivery = ImpactDelivery::default();
    let target = |id| MessengerArgs {
        int32Arg1: id,
        ..Default::default()
    };
    battle
        .battle_ping(&mut delivery, id, SHOOTER, 44, 1, target(22))
        .unwrap();
    assert_eq!(recipients(&delivery, 44), [1, 2]);
    battle
        .players
        .get_mut(&ParticipantId(2))
        .unwrap()
        .visible_vehicles
        .remove(&42);
    delivery.messenger.clear();
    battle
        .battle_ping(&mut delivery, id, ParticipantId(2), 42, 2, target(42))
        .unwrap();
    assert!(matches!(delivery.messenger.as_slice(), [(_,1,2,args)] if args.int32Arg1 == 7));
    battle
        .players
        .get_mut(&ParticipantId(2))
        .unwrap()
        .visible_vehicles
        .insert(42);
    delivery.messenger.clear();
    battle
        .battle_ping(&mut delivery, id, ParticipantId(2), 42, 3, target(42))
        .unwrap();
    assert_eq!(recipients(&delivery, 42), [1, 2, 3]);
    assert!(
        delivery
            .messenger
            .iter()
            .filter(|(_, a, _, _)| *a == 42)
            .all(|(_, _, _, args)| args.int32Arg1 == 42 && args.int64Arg1 == 22)
    );
    delivery.messenger.clear();
    battle
        .battle_ping(&mut delivery, id, ParticipantId(2), 42, 4, target(42))
        .unwrap();
    assert_eq!(recipients(&delivery, 42), [1, 2, 3]);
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
    let mut delivery = ImpactDelivery::default();
    let now = battle.started_at;
    battle.round.phase = RoundPhase::Countdown;
    battle.publish_period(&mut delivery, id, now, RoundPhase::Loading);
    assert!(battle.has_prebattle_marker(1, 0));
    assert!(!battle.has_prebattle_marker(2, 0));
    assert_eq!(delivery.messenger.len(), 2);
    for (peer, action, request, args) in &delivery.messenger {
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
    delivery.messenger.clear();
    battle.round.phase = RoundPhase::Finished;
    battle.publish_period(&mut delivery, id, now, RoundPhase::Countdown);
    assert!(!battle.has_prebattle_marker(1, 0));
    assert_eq!(delivery.messenger.len(), 2);
    for (_, action, _, args) in &delivery.messenger {
        assert_eq!(*action, 74);
        assert_eq!(args.strArg1.0, b"PREBATTLE_WAYPOINT");
    }
}

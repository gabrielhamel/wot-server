use super::*;
use std::time::Duration;

fn permit_ping(sender: u64, now: Instant) -> impl FnOnce(&mut TacticalPings) -> bool {
    move |pings| pings.permit(ParticipantId(sender), now)
}

fn reply_for(
    sender: u64,
    vehicle: u32,
    marker: MarkerKey,
    cancel: bool,
) -> impl FnOnce(&TacticalPings) -> Option<MarkerKey> {
    move |pings| pings.reply_key(ParticipantId(sender), vehicle, marker, cancel, false)
}

#[test]
fn only_a_finite_position_within_the_arena_is_a_ground_ping() {
    let scout =
        wot_screenplay::Actor::named("Scout").who_can([Vec2::splat(-500.0), Vec2::splat(500.0)]);
    assert!(scout.asks(|&bounds| valid_position(Vec3::new(-500.0, 3.0, 500.0), bounds)));
    for coords in [
        [500.1, 0.0, 0.0],
        [f32::NAN, 1.0, 1.0],
        [0.0, f32::INFINITY, 0.0],
        [1.0, f32::MAX, 1.0],
    ] {
        assert!(!scout.asks(|&bounds| valid_position(Vec3::from_array(coords), bounds)));
    }
}

#[test]
fn training_allows_bursts_up_to_an_independent_fanout_ceiling_per_seat() {
    let mut referee =
        wot_screenplay::Actor::named("Ping referee").who_can(TacticalPings::default());
    let now = Instant::now();
    for _ in 0..128 {
        assert!(referee.attempts_to(permit_ping(1, now)));
    }
    assert!(!referee.attempts_to(permit_ping(1, now)));
    assert!(referee.attempts_to(permit_ping(2, now)));
    assert!(referee.attempts_to(permit_ping(1, now + Duration::from_secs(5))));
}

#[test]
fn overlapping_private_markers_preserve_the_original_pair_and_release_only_the_matching_commitment()
{
    let mut referee =
        wot_screenplay::Actor::named("Ping referee").who_can(TacticalPings::default());
    let now = Instant::now();
    let public = MarkerKey {
        team: 1,
        action: HELP_ME,
        target: 12,
        private_pair: None,
    };
    let first = MarkerKey {
        private_pair: Some([12, 22]),
        ..public
    };
    let second = MarkerKey {
        private_pair: Some([12, 32]),
        ..public
    };
    referee.attempts_to(|pings| pings.record_marker(ParticipantId(1), 12, first, now));
    referee.attempts_to(|pings| {
        pings.record_marker(ParticipantId(1), 12, second, now + Duration::from_secs(3))
    });
    assert!(referee.asks(reply_for(4, 42, public, false)).is_none());
    let for_first = referee.asks(reply_for(2, 22, public, false)).unwrap();
    let for_second = referee.asks(reply_for(3, 32, public, false)).unwrap();
    assert!(for_first == first && for_second == second);
    assert_eq!(for_second.other_recipient(32), Some(12));
    referee.attempts_to(|pings| pings.set_commitment(ParticipantId(2), Some(for_first)));
    assert!(referee.asks(reply_for(3, 32, public, true)).is_none());
    referee.attempts_to(|pings| pings.expire(now + Duration::from_secs(10)));
    assert!(referee.asks(reply_for(2, 22, public, true)).is_some());
    assert!(referee.asks(reply_for(3, 32, public, false)).is_none());
    referee.attempts_to(|pings| pings.set_commitment(ParticipantId(2), None));
    referee.attempts_to(|pings| pings.expire(now + Duration::from_secs(11)));
    assert!(referee.asks(reply_for(2, 22, public, false)).is_none());
}

#[test]
fn destroying_a_marked_vehicle_removes_all_stale_commitments_without_reusing_location_ids() {
    let mut referee =
        wot_screenplay::Actor::named("Ping referee").who_can(TacticalPings::default());
    let target = MarkerKey {
        team: 1,
        action: ATTACK_ENEMY,
        target: 42,
        private_pair: None,
    };
    referee.attempts_to(|pings| pings.record_marker(ParticipantId(1), 12, target, Instant::now()));
    referee.attempts_to(|pings| pings.set_commitment(ParticipantId(2), Some(target)));
    referee.attempts_to(|pings| pings.vehicle_destroyed(ParticipantId(4), 42));
    assert!(referee.asks(reply_for(2, 22, target, true)).is_none());
    assert!(referee.asks(reply_for(1, 12, target, false)).is_none());
    assert_eq!(
        referee.attempts_to(TacticalPings::next_location_id),
        Some(0)
    );
    assert_eq!(
        referee.attempts_to(TacticalPings::next_location_id),
        Some(1)
    );
}

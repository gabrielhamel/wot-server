use super::*;
use std::time::Duration;

#[test]
fn only_a_finite_wire_vector_within_the_arena_is_a_ground_ping() {
    let bounds = [Vec2::splat(-500.0), Vec2::splat(500.0)];
    let vector = |coordinates: [f32; 3]| {
        coordinates
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>()
    };
    assert!(valid_position(&vector([-500.0, 3.0, 500.0]), bounds));
    for coords in [
        [500.1, 0.0, 0.0],
        [f32::NAN, 1.0, 1.0],
        [0.0, f32::INFINITY, 0.0],
        [1.0, f32::MAX, 1.0],
    ] {
        assert!(!valid_position(&vector(coords), bounds));
    }
    for len in [0, 11, 13, 30] {
        assert!(!valid_position(&vec![0; len], bounds));
    }
}

#[test]
fn training_allows_bursts_up_to_an_independent_fanout_ceiling_per_seat() {
    let mut pings = TacticalPings::default();
    let now = Instant::now();
    for _ in 0..128 {
        assert!(pings.permit(ParticipantId(1), now));
    }
    assert!(!pings.permit(ParticipantId(1), now));
    assert!(pings.permit(ParticipantId(2), now));
    assert!(pings.permit(ParticipantId(1), now + Duration::from_secs(5)));
}

#[test]
fn overlapping_private_markers_preserve_the_original_pair_and_release_only_the_matching_commitment()
{
    let mut pings = TacticalPings::default();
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
    pings.record_marker(ParticipantId(1), 12, first, now);
    pings.record_marker(ParticipantId(1), 12, second, now + Duration::from_secs(3));
    assert!(
        pings
            .reply_key(ParticipantId(4), 42, public, false, false)
            .is_none()
    );
    let for_first = pings
        .reply_key(ParticipantId(2), 22, public, false, false)
        .unwrap();
    let for_second = pings
        .reply_key(ParticipantId(3), 32, public, false, false)
        .unwrap();
    assert!(for_first == first && for_second == second);
    assert_eq!(for_second.other_recipient(32), Some(12));
    pings.set_commitment(ParticipantId(2), Some(for_first));
    assert!(
        pings
            .reply_key(ParticipantId(3), 32, public, true, false)
            .is_none()
    );
    pings.expire(now + Duration::from_secs(10));
    assert!(
        pings
            .reply_key(ParticipantId(2), 22, public, true, false)
            .is_some()
    );
    assert!(
        pings
            .reply_key(ParticipantId(3), 32, public, false, false)
            .is_none()
    );
    pings.set_commitment(ParticipantId(2), None);
    pings.expire(now + Duration::from_secs(11));
    assert!(
        pings
            .reply_key(ParticipantId(2), 22, public, false, false)
            .is_none()
    );
}

#[test]
fn destroying_a_marked_vehicle_removes_all_stale_commitments_without_reusing_location_ids() {
    let mut pings = TacticalPings::default();
    let target = MarkerKey {
        team: 1,
        action: ATTACK_ENEMY,
        target: 42,
        private_pair: None,
    };
    pings.record_marker(ParticipantId(1), 12, target, Instant::now());
    pings.set_commitment(ParticipantId(2), Some(target));
    pings.vehicle_destroyed(ParticipantId(4), 42);
    assert!(
        pings
            .reply_key(ParticipantId(2), 22, target, true, false)
            .is_none()
    );
    assert!(
        pings
            .reply_key(ParticipantId(1), 12, target, false, false)
            .is_none()
    );
    assert_eq!(pings.next_location_id(), Some(0));
    assert_eq!(pings.next_location_id(), Some(1));
}

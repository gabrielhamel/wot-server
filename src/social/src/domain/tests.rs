use super::{Conversation, Conversations, RequestBudget};
use std::time::{Duration, Instant};
use wot_screenplay::Actor;

const ALICE: i64 = 1;
const BOB: i64 = 2;
const OUTSIDER: i64 = 3;

fn chat_host() -> Actor<Conversations> {
    Actor::named("Chat host").who_can(Conversations::default())
}

fn open(owner: i64, peer: i64) -> impl FnOnce(&mut Conversations) -> Option<Conversation> {
    move |rooms| rooms.open(owner, peer)
}

fn close(id: u32, player: i64) -> impl FnOnce(&mut Conversations) -> Option<Conversation> {
    move |rooms| rooms.close(id, player)
}

fn joined(id: u32, player: i64) -> impl FnOnce(&Conversations) -> bool {
    move |rooms| rooms.joined(id, player).is_some()
}

fn peer_of(id: u32, player: i64) -> impl FnOnce(&Conversations) -> Option<i64> {
    move |rooms| rooms.peer(id, player)
}

fn conversation_exists(first: i64, second: i64) -> impl FnOnce(&Conversations) -> bool {
    move |rooms| rooms.between(first, second).is_some()
}

#[test]
fn private_rooms_authorize_both_participants_bound_capacity_and_reclaim_disconnects() {
    let mut host = chat_host();
    assert!(host.attempts_to(open(ALICE, ALICE)).is_none());
    let room = host.attempts_to(open(ALICE, BOB)).unwrap();
    assert_eq!(host.attempts_to(open(BOB, ALICE)).unwrap().id, room.id);
    assert!(host.asks(|rooms| rooms.between(ALICE, BOB).unwrap().is_subscribed(BOB)));
    assert_eq!(host.asks(peer_of(room.id, ALICE)), Some(BOB));
    assert_eq!(host.asks(peer_of(room.id, BOB)), Some(ALICE));

    assert!(host.asks(peer_of(room.id, OUTSIDER)).is_none());
    assert!(!host.asks(joined(room.id, OUTSIDER)));
    assert!(host.attempts_to(close(room.id, OUTSIDER)).is_none());
    assert!(host.asks(joined(room.id, BOB)));

    for peer in 3..=17 {
        assert!(host.attempts_to(open(ALICE, peer)).is_some());
    }
    assert!(host.attempts_to(open(ALICE, 18)).is_none());
    assert_eq!(host.attempts_to(|rooms| rooms.disconnect(ALICE)).len(), 16);
    assert!(!host.asks(joined(room.id, BOB)));
    assert!(host.attempts_to(open(BOB, 18)).is_some());
}

fn send_at(time: Instant) -> impl FnOnce(&mut RequestBudget) -> bool {
    move |budget| budget.admit(time)
}

#[test]
fn request_flood_is_bounded_and_recovers_after_window() {
    let mut sender = Actor::named("Sender").who_can(RequestBudget::default());
    let now = sender.asks(|budget| budget.since);
    for _ in 0..32 {
        assert!(sender.attempts_to(send_at(now)));
    }
    assert!(!sender.attempts_to(send_at(now)));
    assert!(!sender.attempts_to(send_at(now + Duration::from_millis(999))));
    assert!(sender.attempts_to(send_at(now + Duration::from_secs(1))));
}

#[test]
fn private_windows_open_and_close_independently_and_both_closed_reclaim_the_pair() {
    let mut host = chat_host();
    let first = host.attempts_to(open(ALICE, BOB)).unwrap();
    assert!(first.is_subscribed(ALICE));
    assert!(!first.is_subscribed(BOB));
    assert!(!host.asks(joined(first.id, BOB)));
    assert!(
        host.attempts_to(|rooms| rooms.subscribe(first.id, OUTSIDER))
            .is_none()
    );

    host.attempts_to(|rooms| rooms.subscribe(first.id, BOB))
        .unwrap();
    host.attempts_to(close(first.id, ALICE)).unwrap();
    assert!(!host.asks(joined(first.id, ALICE)));
    assert!(host.asks(joined(first.id, BOB)));
    let reopened = host.attempts_to(open(ALICE, BOB)).unwrap();
    assert_eq!(reopened.id, first.id);
    assert!(reopened.is_subscribed(BOB));

    host.attempts_to(close(first.id, ALICE)).unwrap();
    host.attempts_to(close(first.id, BOB)).unwrap();
    assert!(!host.asks(conversation_exists(ALICE, BOB)));
    assert_ne!(host.attempts_to(open(BOB, ALICE)).unwrap().id, first.id);
}

#[test]
fn disconnect_of_unnotified_recipient_also_reclaims_the_conversation() {
    let mut host = chat_host();
    let room = host.attempts_to(open(ALICE, BOB)).unwrap();
    assert!(!room.is_subscribed(BOB));
    assert_eq!(host.attempts_to(|rooms| rooms.disconnect(BOB)).len(), 1);
    assert!(!host.asks(conversation_exists(ALICE, BOB)));
}

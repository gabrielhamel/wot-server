use super::RequestBudget;
use std::time::{Duration, Instant};
use wot_screenplay::Actor;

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

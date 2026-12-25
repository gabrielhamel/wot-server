mod account_writes;
mod location;
pub(crate) mod matchmaking;
mod random_queue;
pub(crate) use account_writes::AccountWrites;
pub(crate) use location::SessionLocation;
pub(crate) use random_queue::RandomQueue;

use std::{
    collections::HashMap,
    net::SocketAddr,
    time::{Duration, Instant},
};

pub(crate) const STATIONARY_CONTROLLER: &str = "Stationary";

pub(crate) fn bot_display_name(controller: &str, number: usize) -> String {
    format!("{controller} {number}")
}

#[derive(PartialEq, Eq)]
enum AdmissionSnapshot {
    AwaitingIdentity,
    Reading(i64),
    Stale,
}

struct PendingAdmission {
    generation: u64,
    expires: Instant,
    snapshot: AdmissionSnapshot,
}

pub struct Admissions {
    pending: HashMap<SocketAddr, PendingAdmission>,
    next: u64,
    capacity: usize,
}

impl Admissions {
    pub fn new(capacity: usize) -> Self {
        Self {
            pending: HashMap::new(),
            next: 0,
            capacity,
        }
    }

    pub fn allocate(&mut self) -> Option<u64> {
        self.next = self.next.checked_add(1)?;
        Some(self.next)
    }

    pub fn begin(&mut self, addr: SocketAddr, now: Instant) -> Option<u64> {
        self.expire(now);
        if self.pending.contains_key(&addr) || self.pending.len() >= self.capacity {
            return None;
        }
        self.allocate()?;
        self.pending.insert(
            addr,
            PendingAdmission {
                generation: self.next,
                expires: now + Duration::from_secs(15),
                snapshot: AdmissionSnapshot::AwaitingIdentity,
            },
        );
        Some(self.next)
    }

    pub fn complete(&mut self, addr: SocketAddr, generation: u64, now: Instant) -> bool {
        if self.is_pending(addr, generation, now) {
            self.pending.remove(&addr);
            true
        } else {
            false
        }
    }

    pub fn is_pending(&self, addr: SocketAddr, generation: u64, now: Instant) -> bool {
        self.pending
            .get(&addr)
            .is_some_and(|admission| admission.generation == generation && admission.expires > now)
    }

    pub fn expire(&mut self, now: Instant) {
        self.pending.retain(|_, admission| admission.expires > now);
    }

    pub fn start_snapshot(
        &mut self,
        addr: SocketAddr,
        generation: u64,
        account_id: i64,
        now: Instant,
    ) -> bool {
        let Some(admission) = self
            .pending
            .get_mut(&addr)
            .filter(|admission| admission.generation == generation && admission.expires > now)
        else {
            return false;
        };
        admission.snapshot = AdmissionSnapshot::Reading(account_id);
        true
    }

    pub fn account_write_completed(&mut self, account_id: i64) {
        for admission in self.pending.values_mut() {
            if admission.snapshot == AdmissionSnapshot::Reading(account_id) {
                admission.snapshot = AdmissionSnapshot::Stale;
            }
        }
    }

    pub fn snapshot_changed(&self, addr: SocketAddr, generation: u64) -> bool {
        self.pending.get(&addr).is_some_and(|admission| {
            admission.generation == generation && admission.snapshot == AdmissionSnapshot::Stale
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    fn admit(address: SocketAddr, now: Instant) -> impl FnOnce(&mut Admissions) -> Option<u64> {
        move |admissions| admissions.begin(address, now)
    }

    fn needs_fresh_snapshot(
        address: SocketAddr,
        generation: u64,
    ) -> impl FnOnce(&Admissions) -> bool {
        move |admissions| admissions.snapshot_changed(address, generation)
    }

    #[test]
    fn only_writes_to_the_account_being_read_require_a_fresh_snapshot() {
        let now = Instant::now();
        let a = "127.0.0.1:1".parse().unwrap();
        let b = "127.0.0.1:2".parse().unwrap();
        let mut gateway = Actor::named("Gateway").who_can(Admissions::new(2));
        let first = gateway.attempts_to(admit(a, now)).unwrap();
        let second = gateway.attempts_to(admit(b, now)).unwrap();
        gateway.attempts_to(|admissions| admissions.account_write_completed(10));
        assert!(gateway.attempts_to(|admissions| admissions.start_snapshot(a, first, 10, now)));
        assert!(gateway.attempts_to(|admissions| admissions.start_snapshot(b, second, 20, now)));
        assert!(!gateway.asks(needs_fresh_snapshot(a, first)));

        gateway.attempts_to(|admissions| admissions.account_write_completed(10));
        assert!(gateway.asks(needs_fresh_snapshot(a, first)));
        assert!(!gateway.asks(needs_fresh_snapshot(b, second)));
        assert!(gateway.attempts_to(|admissions| admissions.start_snapshot(a, first, 10, now)));
        assert!(!gateway.asks(needs_fresh_snapshot(a, first)));
        gateway.attempts_to(|admissions| admissions.account_write_completed(20));
        assert!(!gateway.asks(needs_fresh_snapshot(a, first)));
        assert!(gateway.asks(needs_fresh_snapshot(b, second)));
    }

    #[test]
    fn bounds_work_and_rejects_stale_results_after_retry() {
        let mut gateway = Actor::named("Gateway").who_can(Admissions::new(1));
        let a = "127.0.0.1:1".parse().unwrap();
        let b = "127.0.0.1:2".parse().unwrap();
        let now = Instant::now();
        let first = gateway.attempts_to(admit(a, now)).unwrap();
        assert!(gateway.attempts_to(admit(a, now)).is_none());
        assert!(gateway.attempts_to(admit(b, now)).is_none());
        assert!(gateway.attempts_to(|admissions| admissions.start_snapshot(a, first, 7, now)));
        gateway.attempts_to(|admissions| admissions.account_write_completed(7));
        let later = now + Duration::from_secs(16);
        gateway.attempts_to(|admissions| admissions.expire(later));
        assert!(!gateway.asks(needs_fresh_snapshot(a, first)));
        let second = gateway.attempts_to(admit(a, later)).unwrap();
        assert!(!gateway.attempts_to(|admissions| admissions.start_snapshot(a, first, 7, later)));
        assert!(!gateway.attempts_to(|admissions| admissions.complete(a, first, later)));
        assert!(gateway.attempts_to(|admissions| admissions.complete(a, second, later)));
        assert!(gateway.attempts_to(admit(b, later)).is_some());
    }
}

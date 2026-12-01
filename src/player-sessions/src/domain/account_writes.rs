use std::collections::HashSet;

#[derive(Default)]
pub(crate) struct AccountWrites {
    pending: HashSet<i64>,
    epoch: u64,
}

impl AccountWrites {
    pub fn reserve(&mut self, account_id: i64) -> bool {
        self.pending.insert(account_id)
    }

    pub fn release(&mut self, account_id: i64) {
        if self.pending.remove(&account_id) {
            self.epoch = self.epoch.wrapping_add(1);
        }
    }

    pub fn is_pending(&self, account_id: i64) -> bool {
        self.pending.contains(&account_id)
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }
}

#[cfg(test)]
mod tests {
    use super::AccountWrites;

    #[test]
    fn only_a_completed_reservation_invalidates_in_flight_admissions() {
        let mut writes = AccountWrites::default();
        let admission_epoch = writes.epoch();
        assert!(writes.reserve(1));
        assert!(!writes.reserve(1));
        assert!(writes.reserve(2));
        assert!(writes.is_pending(1));
        assert_eq!(writes.epoch(), admission_epoch);

        writes.release(1);
        assert_ne!(writes.epoch(), admission_epoch);
        assert!(!writes.is_pending(1));
        assert!(writes.is_pending(2));
        let next_admission_epoch = writes.epoch();
        writes.release(1);
        assert_eq!(writes.epoch(), next_admission_epoch);
        assert!(writes.reserve(1));
    }
}

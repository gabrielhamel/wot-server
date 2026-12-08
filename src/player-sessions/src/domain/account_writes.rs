use std::collections::HashSet;

#[derive(Default)]
pub(crate) struct AccountWrites {
    pending: HashSet<i64>,
}

impl AccountWrites {
    pub fn reserve(&mut self, account_id: i64) -> bool {
        self.pending.insert(account_id)
    }

    pub fn release(&mut self, account_id: i64) -> bool {
        self.pending.remove(&account_id)
    }

    pub fn is_pending(&self, account_id: i64) -> bool {
        self.pending.contains(&account_id)
    }
}

#[cfg(test)]
mod tests {
    use super::AccountWrites;

    #[test]
    fn only_a_reserved_account_can_complete_a_write() {
        let mut writes = AccountWrites::default();
        assert!(writes.reserve(1));
        assert!(!writes.reserve(1));
        assert!(writes.reserve(2));
        assert!(writes.release(1));
        assert!(!writes.release(1));
        assert!(writes.is_pending(2));
        assert!(writes.reserve(1));
    }
}

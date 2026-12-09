use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const MATCHMAKING_WAIT: Duration = Duration::from_secs(30);

struct Entry<Member, Selection> {
    member: Member,
    selection: Selection,
    joined: Instant,
    preparing: bool,
}

pub(crate) struct RandomQueue<Member, Selection> {
    entries: VecDeque<Entry<Member, Selection>>,
    capacity: usize,
}

impl<Member: Eq, Selection: Clone> RandomQueue<Member, Selection> {
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            capacity,
        }
    }

    pub fn get(&self, member: &Member) -> Option<&Selection> {
        self.entries
            .iter()
            .find(|entry| &entry.member == member)
            .map(|entry| &entry.selection)
    }

    pub fn players(&self) -> impl Iterator<Item = &Selection> {
        self.entries.iter().map(|entry| &entry.selection)
    }

    pub fn join(&mut self, member: Member, selection: Selection, now: Instant) -> bool {
        if self.entries.len() >= self.capacity || self.get(&member).is_some() {
            return false;
        }
        self.entries.push_back(Entry {
            member,
            selection,
            joined: now,
            preparing: false,
        });
        true
    }

    pub fn leave(&mut self, member: &Member) -> Option<Selection> {
        let index = self
            .entries
            .iter()
            .position(|entry| &entry.member == member)?;
        self.entries.remove(index).map(|entry| entry.selection)
    }

    pub fn retry(&mut self, member: &Member) {
        if let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| &entry.member == member)
        {
            entry.preparing = false;
        }
    }

    pub fn take_due(
        &mut self,
        now: Instant,
        seats: usize,
        ready: impl Fn(&Selection) -> bool,
    ) -> Vec<Selection> {
        let mut waiting = self
            .entries
            .iter_mut()
            .filter(|entry| !entry.preparing && ready(&entry.selection))
            .peekable();
        if waiting
            .peek()
            .is_none_or(|first| now.saturating_duration_since(first.joined) < MATCHMAKING_WAIT)
        {
            return Vec::new();
        }
        waiting
            .take(seats)
            .map(|entry| {
                entry.preparing = true;
                entry.selection.clone()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oldest_deadline_groups_later_players_and_leaves_overflow_in_order() {
        let start = Instant::now();
        let later = start + Duration::from_secs(10);
        let mut queue = RandomQueue::new(32);
        for id in 0..32 {
            assert!(queue.join(id, id, if id < 29 { start } else { later }));
        }
        assert!(!queue.join(32, 32, later));
        assert!(!queue.join(0, 100, later));
        assert!(
            queue
                .take_due(
                    start + MATCHMAKING_WAIT - Duration::from_millis(1),
                    30,
                    |_| true
                )
                .is_empty()
        );
        assert_eq!(
            queue.take_due(start + MATCHMAKING_WAIT, 30, |_| true),
            (0..30).collect::<Vec<_>>()
        );
        assert!(
            queue
                .take_due(start + MATCHMAKING_WAIT, 30, |_| true)
                .is_empty()
        );
        assert_eq!(
            queue.take_due(later + MATCHMAKING_WAIT, 30, |_| true),
            [30, 31]
        );
    }

    #[test]
    fn busy_garages_cannot_block_ready_players_or_reset_their_own_deadlines() {
        let start = Instant::now();
        let mut queue = RandomQueue::new(31);
        for id in 0..31 {
            assert!(queue.join(id, id, start));
        }
        let deadline = start + MATCHMAKING_WAIT;
        assert_eq!(queue.take_due(deadline, 30, |id| *id == 30), [30]);
        assert_eq!(
            queue.take_due(deadline, 30, |_| true),
            (0..30).collect::<Vec<_>>()
        );
    }

    #[test]
    fn cancel_rejoin_and_retry_cannot_duplicate_or_reset_waiting_matches() {
        let start = Instant::now();
        let deadline = start + MATCHMAKING_WAIT;
        let mut queue = RandomQueue::new(3);
        assert!(queue.join(1, 'a', start));
        assert!(queue.join(2, 'b', start));
        assert!(!queue.join(2, 'x', deadline));
        assert_eq!(queue.get(&2), Some(&'b'));
        assert_eq!(queue.leave(&1), Some('a'));
        assert!(queue.join(1, 'c', deadline));
        assert_eq!(queue.take_due(deadline, 30, |_| true), ['b', 'c']);
        assert_eq!(queue.players().copied().collect::<Vec<_>>(), ['b', 'c']);
        assert_eq!(queue.leave(&1), Some('c'));
        queue.retry(&2);
        assert_eq!(queue.take_due(deadline, 30, |_| true), ['b']);
        assert!(queue.take_due(deadline, 30, |_| true).is_empty());
        assert_eq!(queue.leave(&2), Some('b'));
        assert_eq!(queue.players().count(), 0);
    }
}

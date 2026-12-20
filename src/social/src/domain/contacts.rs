use super::{Friendship, FriendshipRejection};

pub(crate) const MAX_ROSTER_CONTACTS: i64 = 300;
pub const MAX_BLOCK_LIST_ITEMS: usize = 300;

#[derive(Clone, Copy, Debug)]
pub enum BlockListAction {
    Block,
    Unblock,
}

pub enum BlockListUpdate {
    Applied {
        players: Vec<super::Player>,
        changed: usize,
    },
    Rejected(FriendshipRejection),
}

impl BlockListUpdate {
    pub fn outcome(&self) -> &'static str {
        match self {
            Self::Applied { changed: 0, .. } => "unchanged",
            Self::Applied { .. } => "changed",
            Self::Rejected(reason) => reason.outcome(),
        }
    }
}

pub(super) fn roster_has_room(other_contacts: i64) -> bool {
    other_contacts < MAX_ROSTER_CONTACTS
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ContactEntry {
    pub ignored: bool,
    pub friendship: Friendship,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ContactPair {
    pub owner: Option<ContactEntry>,
    pub peer: Option<ContactEntry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ContactTransition {
    Changed(ContactPair),
    Unchanged(ContactPair),
    Rejected(FriendshipRejection),
}

impl ContactTransition {
    pub(crate) fn outcome(self) -> &'static str {
        match self {
            Self::Changed(_) => "changed",
            Self::Unchanged(_) => "unchanged",
            Self::Rejected(rejection) => rejection.outcome(),
        }
    }
}

impl ContactPair {
    #[tracing::instrument(name = "social.contacts.decide", skip_all, fields(
        ddd.bounded_context.name = "social", input.change = ?change, input.roster.other_contacts = tracing::field::Empty,
        output.outcome = tracing::field::Empty
    ))]
    pub(crate) fn decide(
        self,
        change: BlockListAction,
        other_owner_contacts: i64,
    ) -> ContactTransition {
        let span = tracing::Span::current();
        if matches!(change, BlockListAction::Block) {
            span.record("input.roster.other_contacts", other_owner_contacts);
        }
        let transition = self.transition(change, other_owner_contacts);
        span.record("output.outcome", transition.outcome());
        transition
    }

    fn transition(self, change: BlockListAction, other_owner_contacts: i64) -> ContactTransition {
        if matches!(change, BlockListAction::Block) && !roster_has_room(other_owner_contacts) {
            return ContactTransition::Rejected(FriendshipRejection::ContactLimit);
        }
        let mut next = self;
        match change {
            BlockListAction::Block => {
                next.owner = Some(ContactEntry {
                    ignored: true,
                    friendship: Friendship::Accepted,
                });
                if let Some(entry) = next.peer.as_mut().filter(|entry| !entry.ignored) {
                    entry.friendship = Friendship::Saved;
                }
            }
            BlockListAction::Unblock => {
                if next.owner.is_some_and(|entry| entry.ignored) {
                    next.owner = None;
                }
            }
        }
        if next == self {
            ContactTransition::Unchanged(self)
        } else {
            ContactTransition::Changed(next)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wot_screenplay::Actor;

    fn friend(friendship: Friendship) -> Option<ContactEntry> {
        Some(ContactEntry {
            ignored: false,
            friendship,
        })
    }

    fn ignored() -> Option<ContactEntry> {
        Some(ContactEntry {
            ignored: true,
            friendship: Friendship::Accepted,
        })
    }

    fn changing_contact(
        change: BlockListAction,
        other_contacts: i64,
    ) -> impl FnOnce(&ContactPair) -> ContactTransition {
        move |contacts| contacts.decide(change, other_contacts)
    }

    #[test]
    fn blocking_a_player_requires_space_on_the_roster() {
        let owner = Actor::named("Owner").who_can(ContactPair::default());
        assert_eq!(
            owner.asks(changing_contact(BlockListAction::Block, 299)),
            ContactTransition::Changed(ContactPair {
                owner: ignored(),
                peer: None
            })
        );
        assert_eq!(
            owner.asks(changing_contact(BlockListAction::Block, 300)),
            ContactTransition::Rejected(FriendshipRejection::ContactLimit)
        );
    }

    #[test]
    fn ignore_downgrades_only_a_nonignored_reciprocal_entry() {
        for (peer, expected_peer) in [
            (None, None),
            (friend(Friendship::Pending), friend(Friendship::Saved)),
            (friend(Friendship::Accepted), friend(Friendship::Saved)),
            (ignored(), ignored()),
        ] {
            let pair = ContactPair {
                owner: friend(Friendship::Accepted),
                peer,
            };
            let owner = Actor::named("Owner").who_can(pair);
            assert_eq!(
                owner.asks(changing_contact(BlockListAction::Block, 299)),
                ContactTransition::Changed(ContactPair {
                    owner: ignored(),
                    peer: expected_peer
                })
            );
        }
    }

    #[test]
    fn unblocking_only_removes_an_ignored_entry_and_can_be_repeated() {
        let peer = friend(Friendship::Accepted);
        let blocked = ContactPair {
            owner: ignored(),
            peer,
        };
        let removed = ContactPair { owner: None, peer };
        let unchanged = ContactPair {
            owner: friend(Friendship::Saved),
            peer,
        };
        for (pair, expected) in [
            (blocked, ContactTransition::Changed(removed)),
            (removed, ContactTransition::Unchanged(removed)),
            (unchanged, ContactTransition::Unchanged(unchanged)),
        ] {
            let owner = Actor::named("Owner").who_can(pair);
            assert_eq!(
                owner.asks(changing_contact(BlockListAction::Unblock, 300)),
                expected
            );
        }
    }

    #[test]
    fn blocking_an_ignored_player_again_leaves_both_entries_unchanged() {
        let pair = ContactPair {
            owner: ignored(),
            peer: friend(Friendship::Saved),
        };
        let owner = Actor::named("Owner").who_can(pair);
        assert_eq!(
            owner.asks(changing_contact(BlockListAction::Block, 299)),
            ContactTransition::Unchanged(pair)
        );
    }
}

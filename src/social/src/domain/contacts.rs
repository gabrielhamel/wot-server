use super::{Friendship, FriendshipRejection, Player};

pub(crate) const MAX_ROSTER_CONTACTS: i64 = 300;
pub const MAX_BLOCK_LIST_ITEMS: usize = 300;

#[derive(Clone, Copy, Debug)]
pub enum BlockListAction {
    Block,
    Unblock,
}

impl From<BlockListAction> for ContactChange {
    fn from(action: BlockListAction) -> Self {
        match action {
            BlockListAction::Block => Self::Ignore,
            BlockListAction::Unblock => Self::RemoveIgnored,
        }
    }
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

#[derive(Clone, Copy, Debug)]
pub enum ContactChange {
    Friend,
    Ignore,
    RemoveFriend,
    RemoveIgnored,
}

impl ContactChange {
    pub(crate) fn adds_entry(self) -> bool {
        matches!(self, Self::Friend | Self::Ignore)
    }
}

/// The committed peer information needed to acknowledge a legacy contact edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditedContact {
    Listed {
        player: Player,
        ignored: bool,
    },
    Removal {
        peer: i64,
        still_listed_as_friend: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContactEdit {
    Changed(EditedContact),
    Unchanged(EditedContact),
    Rejected(FriendshipRejection),
}

impl ContactEdit {
    pub fn outcome(&self) -> &'static str {
        match self {
            Self::Changed(_) => "changed",
            Self::Unchanged(_) => "unchanged",
            Self::Rejected(rejection) => rejection.outcome(),
        }
    }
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
        change: ContactChange,
        other_owner_contacts: i64,
    ) -> ContactTransition {
        let span = tracing::Span::current();
        if change.adds_entry() {
            span.record("input.roster.other_contacts", other_owner_contacts);
        }
        let transition = self.transition(change, other_owner_contacts);
        span.record("output.outcome", transition.outcome());
        transition
    }

    fn transition(self, change: ContactChange, other_owner_contacts: i64) -> ContactTransition {
        if change.adds_entry() && !roster_has_room(other_owner_contacts) {
            return ContactTransition::Rejected(FriendshipRejection::ContactLimit);
        }
        let mut next = self;
        match change {
            ContactChange::Friend | ContactChange::Ignore => {
                let ignored = matches!(change, ContactChange::Ignore);
                next.owner = Some(ContactEntry {
                    ignored,
                    friendship: Friendship::Accepted,
                });
                if ignored && let Some(entry) = next.peer.as_mut().filter(|entry| !entry.ignored) {
                    entry.friendship = Friendship::Saved;
                }
            }
            ContactChange::RemoveFriend | ContactChange::RemoveIgnored => {
                let ignored = matches!(change, ContactChange::RemoveIgnored);
                if next.owner.is_some_and(|entry| entry.ignored == ignored) {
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
        change: ContactChange,
        other_contacts: i64,
    ) -> impl FnOnce(&ContactPair) -> ContactTransition {
        move |contacts| contacts.decide(change, other_contacts)
    }

    #[test]
    fn legacy_add_accepts_a_directed_contact_at_299_and_rejects_a_full_roster() {
        let pair = ContactPair {
            owner: None,
            peer: ignored(),
        };
        let owner = Actor::named("Owner").who_can(pair);
        assert_eq!(
            owner.asks(changing_contact(ContactChange::Friend, 299)),
            ContactTransition::Changed(ContactPair {
                owner: friend(Friendship::Accepted),
                peer: ignored()
            })
        );
        for change in [ContactChange::Friend, ContactChange::Ignore] {
            assert_eq!(
                owner.asks(changing_contact(change, 300)),
                ContactTransition::Rejected(FriendshipRejection::ContactLimit)
            );
        }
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
                owner.asks(changing_contact(ContactChange::Ignore, 299)),
                ContactTransition::Changed(ContactPair {
                    owner: ignored(),
                    peer: expected_peer
                })
            );
        }
    }

    #[test]
    fn removals_only_affect_the_matching_directed_entry_and_can_be_repeated() {
        let peer = friend(Friendship::Accepted);
        for (owner, change, other) in [
            (
                ignored(),
                ContactChange::RemoveIgnored,
                ContactChange::RemoveFriend,
            ),
            (
                friend(Friendship::Saved),
                ContactChange::RemoveFriend,
                ContactChange::RemoveIgnored,
            ),
        ] {
            let pair = ContactPair { owner, peer };
            let owner = Actor::named("Owner").who_can(pair);
            assert_eq!(
                owner.asks(changing_contact(other, 300)),
                ContactTransition::Unchanged(pair)
            );
            let removed = ContactPair { owner: None, peer };
            assert_eq!(
                owner.asks(changing_contact(change, 300)),
                ContactTransition::Changed(removed)
            );
            assert_eq!(
                Actor::named("Owner")
                    .who_can(removed)
                    .asks(changing_contact(change, 300)),
                ContactTransition::Unchanged(removed)
            );
        }
    }

    #[test]
    fn repeated_adds_leave_existing_entries_unchanged() {
        let pair = ContactPair {
            owner: ignored(),
            peer: friend(Friendship::Saved),
        };
        let owner = Actor::named("Owner").who_can(pair);
        assert_eq!(
            owner.asks(changing_contact(ContactChange::Ignore, 299)),
            ContactTransition::Unchanged(pair)
        );
        let friends = ContactPair {
            owner: friend(Friendship::Accepted),
            ..pair
        };
        assert_eq!(
            owner.asks(changing_contact(ContactChange::Friend, 299)),
            ContactTransition::Changed(friends)
        );
        assert_eq!(
            Actor::named("Owner")
                .who_can(friends)
                .asks(changing_contact(ContactChange::Friend, 299)),
            ContactTransition::Unchanged(friends)
        );
    }
}

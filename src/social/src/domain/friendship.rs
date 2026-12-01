#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FriendshipStates {
    pub owner: Option<Friendship>,
    pub peer: Option<Friendship>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Friendship {
    Saved,
    Pending,
    Accepted,
}

#[derive(Clone, Copy, Debug)]
pub enum FriendshipAction {
    Save,
    Request,
    Accept,
    Decline,
    Cancel,
    Remove,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FriendshipChange {
    Changed(FriendshipStates),
    Unchanged(FriendshipStates),
    Rejected(FriendshipRejection),
}

impl FriendshipChange {
    pub fn committed(self) -> Result<FriendshipStates, FriendshipRejection> {
        match self {
            Self::Changed(states) | Self::Unchanged(states) => Ok(states),
            Self::Rejected(rejection) => Err(rejection),
        }
    }

    pub(crate) fn outcome(self) -> &'static str {
        match self {
            Self::Changed(_) => "changed",
            Self::Unchanged(_) => "unchanged",
            Self::Rejected(FriendshipRejection::Ignored) => "blocked",
            Self::Rejected(FriendshipRejection::ContactLimit) => "contact_limit",
            Self::Rejected(FriendshipRejection::RequestLimit) => "request_limit",
            Self::Rejected(FriendshipRejection::InvalidParticipants) => "invalid_participants",
            Self::Rejected(FriendshipRejection::UnknownPlayer) => "unknown_player",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum FriendshipRejection {
    #[error("Friendship blocked")]
    Ignored,
    #[error("Contact limit reached")]
    ContactLimit,
    #[error("Recipient has too many pending requests")]
    RequestLimit,
    #[error("Invalid friendship participants")]
    InvalidParticipants,
    #[error("Unknown player")]
    UnknownPlayer,
}

pub(crate) struct FriendshipPair {
    pub states: FriendshipStates,
    pub ignored: bool,
    pub other_owner_contacts: i64,
    pub other_peer_contacts: i64,
    pub other_incoming_requests: i64,
}

impl FriendshipPair {
    #[tracing::instrument(name = "social.friendships.decide", skip_all, fields(
        ddd.bounded_context.name = "social", input.action = ?action, output.outcome = tracing::field::Empty
    ))]
    pub fn decide(&self, action: FriendshipAction) -> FriendshipChange {
        let change = self.transition(action);
        tracing::Span::current().record("output.outcome", change.outcome());
        change
    }

    fn transition(&self, action: FriendshipAction) -> FriendshipChange {
        use Friendship::{Accepted, Pending, Saved};
        use FriendshipAction::{Accept, Cancel, Decline, Remove, Request, Save};

        let mut next = self.states;
        if self.ignored && matches!(action, Save | Request | Accept) {
            return FriendshipChange::Rejected(FriendshipRejection::Ignored);
        }
        match action {
            Save | Request => {
                if matches!(action, Request) && self.other_incoming_requests >= 100 {
                    return FriendshipChange::Rejected(FriendshipRejection::RequestLimit);
                }
                if self.other_owner_contacts >= 300 {
                    return FriendshipChange::Rejected(FriendshipRejection::ContactLimit);
                }
                if matches!(action, Request) && next.owner != Some(Accepted) {
                    next.owner = Some(Pending);
                } else {
                    next.owner.get_or_insert(Saved);
                }
            }
            Accept if next.peer == Some(Pending) => {
                if self.other_owner_contacts >= 300 || self.other_peer_contacts >= 300 {
                    return FriendshipChange::Rejected(FriendshipRejection::ContactLimit);
                }
                next.owner = Some(Accepted);
                next.peer = Some(Accepted);
            }
            Decline if next.peer == Some(Pending) => next.peer = Some(Saved),
            Cancel if next.owner == Some(Pending) => next.owner = Some(Saved),
            Remove => {
                next.owner = None;
                next.peer = next.peer.map(|_| Saved);
            }
            Accept | Decline | Cancel => {}
        }
        if next == self.states {
            FriendshipChange::Unchanged(next)
        } else {
            FriendshipChange::Changed(next)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(owner: Option<Friendship>, peer: Option<Friendship>) -> FriendshipPair {
        FriendshipPair {
            states: FriendshipStates { owner, peer },
            ignored: false,
            other_owner_contacts: 0,
            other_peer_contacts: 0,
            other_incoming_requests: 0,
        }
    }

    #[test]
    fn acceptance_requires_an_inbound_request_and_space_on_both_rosters() {
        let mut contacts = pair(Some(Friendship::Saved), None);
        assert_eq!(
            contacts.decide(FriendshipAction::Accept),
            FriendshipChange::Unchanged(contacts.states)
        );
        contacts.states.peer = Some(Friendship::Pending);
        contacts.other_peer_contacts = 300;
        assert_eq!(
            contacts.decide(FriendshipAction::Accept),
            FriendshipChange::Rejected(FriendshipRejection::ContactLimit)
        );
        contacts.other_peer_contacts = 299;
        assert_eq!(
            contacts.decide(FriendshipAction::Accept),
            FriendshipChange::Changed(FriendshipStates {
                owner: Some(Friendship::Accepted),
                peer: Some(Friendship::Accepted)
            })
        );
    }

    #[test]
    fn requests_preserve_accepted_contacts_and_bound_other_pending_requests() {
        let mut contacts = pair(Some(Friendship::Accepted), Some(Friendship::Accepted));
        assert_eq!(
            contacts.decide(FriendshipAction::Request),
            FriendshipChange::Unchanged(contacts.states)
        );
        contacts.states.owner = None;
        contacts.other_incoming_requests = 100;
        assert_eq!(
            contacts.decide(FriendshipAction::Request),
            FriendshipChange::Rejected(FriendshipRejection::RequestLimit)
        );
    }

    #[test]
    fn decline_can_clear_an_incoming_request_while_owner_ignores_peer() {
        let mut contacts = pair(None, Some(Friendship::Pending));
        contacts.ignored = true;
        assert_eq!(
            contacts.decide(FriendshipAction::Accept),
            FriendshipChange::Rejected(FriendshipRejection::Ignored)
        );
        assert_eq!(
            contacts.decide(FriendshipAction::Decline),
            FriendshipChange::Changed(FriendshipStates {
                owner: None,
                peer: Some(Friendship::Saved)
            })
        );
    }
}

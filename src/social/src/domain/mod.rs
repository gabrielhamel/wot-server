use wot_shared_kernel::AccountId;

pub(super) fn distinct_accounts(first: i64, second: i64) -> bool {
    matches!(
        (AccountId::new(first), AccountId::new(second)),
        (Some(first), Some(second)) if first != second
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Player {
    pub id: i64,
    pub name: String,
}

mod contacts;
pub use contacts::{BlockListAction, BlockListUpdate, MAX_BLOCK_LIST_ITEMS};
pub(crate) use contacts::{ContactEntry, ContactPair, ContactTransition, MAX_ROSTER_CONTACTS};

mod friendship;
pub(crate) use friendship::FriendshipPair;
pub use friendship::{
    Friendship, FriendshipAction, FriendshipChange, FriendshipRejection, FriendshipRoster,
    FriendshipStates,
};

#[derive(Clone, Debug)]
pub struct Contact {
    pub player: Player,
    pub ignored: bool,
    pub friendship: Friendship,
}

pub struct RequestBudget {
    since: std::time::Instant,
    remaining: u8,
}
impl Default for RequestBudget {
    fn default() -> Self {
        Self {
            since: std::time::Instant::now(),
            remaining: 32,
        }
    }
}
impl RequestBudget {
    pub fn admit(&mut self, now: std::time::Instant) -> bool {
        if now.saturating_duration_since(self.since) >= std::time::Duration::from_secs(1) {
            self.since = now;
            self.remaining = 32;
        }
        if self.remaining == 0 {
            return false;
        }
        self.remaining -= 1;
        true
    }
}

#[derive(Clone, Debug)]
pub struct ChatMessage {
    pub id: i64,
    pub sender: Player,
    pub sent_at: f64,
    pub text: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PrivateMessageRejection {
    InvalidRecipient,
    InvalidBody,
    Blocked,
    ConversationLimit,
}

impl PrivateMessageRejection {
    pub fn outcome(self) -> &'static str {
        match self {
            Self::InvalidRecipient => "invalid_recipient",
            Self::InvalidBody => "invalid_body",
            Self::Blocked => "blocked",
            Self::ConversationLimit => "conversation_limit",
        }
    }
}

pub(super) fn valid_message_body(text: &str) -> bool {
    !text.trim().is_empty()
        && text.len() <= 2048
        && !text.chars().any(|c| c.is_control() && c != '\n')
}

#[derive(Clone, Debug)]
pub struct PrivateConversation {
    pub players: [Player; 2],
    pub history: Vec<ChatMessage>,
}

impl PrivateConversation {
    pub fn peer(&self, player: i64) -> Option<&Player> {
        if self.players[0].id == player {
            Some(&self.players[1])
        } else if self.players[1].id == player {
            Some(&self.players[0])
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests;

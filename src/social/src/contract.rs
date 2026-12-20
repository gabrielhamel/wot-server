//! Social operations and value types used by session adapters.

pub use super::application::SocialService;
pub use super::domain::{
    BlockListAction, BlockListUpdate, ChatMessage, Contact, Friendship, FriendshipAction,
    FriendshipChange, FriendshipRejection, FriendshipRoster, FriendshipStates,
    MAX_BLOCK_LIST_ITEMS, Player, PrivateConversation, PrivateMessageRejection, RequestBudget,
};

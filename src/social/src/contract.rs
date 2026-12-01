//! Social operations and value types used by session adapters.

pub use super::application::SocialService;
pub use super::domain::{
    ChatMessage, Contact, ContactChange, Conversation, Conversations, Friendship, FriendshipAction,
    FriendshipChange, FriendshipRejection, FriendshipStates, Player, PrivateChatEligibility,
    PrivateConversation, PrivateConversationBlocked, PrivateMessageRejection, RequestBudget,
};

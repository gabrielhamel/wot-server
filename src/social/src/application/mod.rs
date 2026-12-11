use super::domain::{
    BlockListAction, BlockListUpdate, ChatMessage, Contact, ContactChange, ContactEdit,
    FriendshipAction, FriendshipChange, FriendshipRejection, FriendshipRoster,
    MAX_BLOCK_LIST_ITEMS, Player, PrivateChatEligibility, PrivateConversation,
    PrivateMessageRejection, valid_message_body,
};
use std::sync::Arc;

#[async_trait::async_trait]
pub(super) trait SocialRepository: Send + Sync + 'static {
    async fn search(&self, prefix: &str, online_ids: Option<&[i64]>)
    -> anyhow::Result<Vec<Player>>;
    async fn roster(&self, owner: i64) -> anyhow::Result<Vec<Contact>>;
    async fn change(
        &self,
        owner: i64,
        peer: i64,
        change: ContactChange,
    ) -> anyhow::Result<ContactEdit>;
    async fn update_block_list(
        &self,
        owner: i64,
        peers: &[i64],
        action: BlockListAction,
    ) -> anyhow::Result<BlockListUpdate>;
    async fn friendship(
        &self,
        owner: i64,
        peer: i64,
        action: FriendshipAction,
    ) -> anyhow::Result<FriendshipChange<FriendshipRoster>>;
    async fn inbound_requests(&self, owner: i64) -> anyhow::Result<Vec<Player>>;
    async fn observers(&self, player: i64, online: &[i64]) -> anyhow::Result<Vec<i64>>;
    async fn player(&self, id: i64) -> anyhow::Result<Option<Player>>;
    async fn private_chat_eligibility(
        &self,
        owner: i64,
        peer: i64,
    ) -> anyhow::Result<PrivateChatEligibility>;
    async fn history(&self, owner: i64, peer: i64) -> anyhow::Result<Vec<ChatMessage>>;
    async fn open(&self, owner: i64, peer: i64) -> anyhow::Result<PrivateConversation>;
    async fn send_private_message(
        &self,
        owner: i64,
        peer: i64,
        text: &str,
    ) -> anyhow::Result<Result<ChatMessage, PrivateMessageRejection>>;
    async fn send(
        &self,
        owner: i64,
        conversation: u32,
        text: &str,
    ) -> anyhow::Result<PrivateConversation>;
    async fn close(&self, owner: i64, conversation: u32) -> anyhow::Result<()>;
    async fn restore(&self, owner: i64) -> anyhow::Result<Vec<PrivateConversation>>;
}

#[derive(Clone)]
pub struct SocialService {
    repository: Arc<dyn SocialRepository>,
}

impl SocialService {
    pub(super) fn new(repository: impl SocialRepository) -> Self {
        Self {
            repository: Arc::new(repository),
        }
    }

    #[tracing::instrument(name = "social.search", skip_all, fields(ddd.bounded_context.name = "social", output.count = tracing::field::Empty, input.prefix.bytes = prefix.len()), err)]
    pub async fn search(
        &self,
        prefix: &str,
        online_ids: Option<&[i64]>,
    ) -> anyhow::Result<Vec<Player>> {
        anyhow::ensure!(
            !prefix.trim().is_empty()
                && prefix.len() <= 128
                && !prefix.chars().any(char::is_control),
            "Invalid player search"
        );
        self.repository
            .search(prefix, online_ids)
            .await
            .inspect(|values| {
                tracing::Span::current().record("output.count", values.len());
            })
    }

    #[tracing::instrument(name = "social.roster", skip_all, fields(ddd.bounded_context.name = "social", output.count = tracing::field::Empty, input.owner = owner), err)]
    pub async fn roster(&self, owner: i64) -> anyhow::Result<Vec<Contact>> {
        self.repository.roster(owner).await.inspect(|values| {
            tracing::Span::current().record("output.count", values.len());
        })
    }

    #[tracing::instrument(name = "social.change", skip_all, fields(
        ddd.bounded_context.name = "social", input.owner = owner, input.peer = peer, input.change = ?change,
        output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty
    ))]
    pub async fn change(
        &self,
        owner: i64,
        peer: i64,
        change: ContactChange,
    ) -> anyhow::Result<ContactEdit> {
        let span = tracing::Span::current();
        let decision = if super::domain::distinct_accounts(owner, peer) {
            self.repository
                .change(owner, peer, change)
                .await
                .inspect_err(|error| {
                    span.record("otel.status_code", "ERROR")
                        .record("output.outcome", "failed");
                    tracing::error!(%error, "Could not change the contact");
                })?
        } else {
            ContactEdit::Rejected(FriendshipRejection::InvalidParticipants)
        };
        span.record("output.outcome", decision.outcome());
        Ok(decision)
    }

    #[tracing::instrument(name = "social.update_block_list", skip_all, fields(
        ddd.bounded_context.name = "social", input.owner = owner, input.peers.count = peers.len(),
        input.action = ?action, output.changed.count = tracing::field::Empty, output.outcome = tracing::field::Empty,
        otel.status_code = tracing::field::Empty
    ))]
    pub async fn update_block_list(
        &self,
        owner: i64,
        peers: &[i64],
        action: BlockListAction,
    ) -> anyhow::Result<BlockListUpdate> {
        let span = tracing::Span::current();
        let update = if !(1..=MAX_BLOCK_LIST_ITEMS).contains(&peers.len())
            || peers
                .iter()
                .any(|&peer| !super::domain::distinct_accounts(owner, peer))
        {
            BlockListUpdate::Rejected(FriendshipRejection::InvalidParticipants)
        } else {
            self.repository
                .update_block_list(owner, peers, action)
                .await
                .inspect_err(|error| {
                    span.record("output.outcome", "failed");
                    span.record("otel.status_code", "ERROR");
                    tracing::error!(%error, "Could not update the block list");
                })?
        };
        span.record("output.outcome", update.outcome());
        if let BlockListUpdate::Applied { changed, .. } = &update {
            span.record("output.changed.count", *changed);
        }
        Ok(update)
    }

    #[tracing::instrument(name = "social.friendship", skip_all, fields(ddd.bounded_context.name = "social", input.owner = owner, input.peer = peer, input.action = ?action, output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty), err)]
    pub async fn friendship(
        &self,
        owner: i64,
        peer: i64,
        action: FriendshipAction,
    ) -> anyhow::Result<FriendshipChange<FriendshipRoster>> {
        let span = tracing::Span::current();
        let decision = if super::domain::distinct_accounts(owner, peer) {
            self.repository.friendship(owner, peer, action).await
        } else {
            Ok(FriendshipChange::Rejected(
                FriendshipRejection::InvalidParticipants,
            ))
        };
        match &decision {
            Ok(change) => span.record("output.outcome", change.outcome()),
            Err(_) => span
                .record("otel.status_code", "ERROR")
                .record("output.outcome", "failed"),
        };
        decision
    }

    #[tracing::instrument(name = "social.inbound_requests", skip_all, fields(ddd.bounded_context.name = "social", output.count = tracing::field::Empty, input.owner = owner), err)]
    pub async fn inbound_requests(&self, owner: i64) -> anyhow::Result<Vec<Player>> {
        self.repository
            .inbound_requests(owner)
            .await
            .inspect(|values| {
                tracing::Span::current().record("output.count", values.len());
            })
    }

    #[tracing::instrument(name = "social.observers", skip_all, fields(ddd.bounded_context.name = "social", output.count = tracing::field::Empty, input.player = player), err)]
    pub async fn observers(&self, player: i64, online: &[i64]) -> anyhow::Result<Vec<i64>> {
        self.repository
            .observers(player, online)
            .await
            .inspect(|values| {
                tracing::Span::current().record("output.count", values.len());
            })
    }
    #[tracing::instrument(name = "social.player", skip_all, fields(ddd.bounded_context.name = "social", input.id = id), err)]
    pub async fn player(&self, id: i64) -> anyhow::Result<Option<Player>> {
        self.repository.player(id).await
    }
    #[tracing::instrument(name = "social.private_chat_eligibility", skip_all, fields(ddd.bounded_context.name = "social", input.owner = owner, input.peer = peer, output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty))]
    pub async fn private_chat_eligibility(
        &self,
        owner: i64,
        peer: i64,
    ) -> anyhow::Result<PrivateChatEligibility> {
        let span = tracing::Span::current();
        if !super::domain::distinct_accounts(owner, peer) {
            span.record("output.outcome", "invalid_pair");
            return Ok(PrivateChatEligibility::Blocked);
        }
        let result = self.repository.private_chat_eligibility(owner, peer).await;
        match &result {
            Ok(eligibility) => {
                span.record("output.outcome", eligibility.outcome());
            }
            Err(error) => {
                span.record("output.outcome", "unavailable");
                span.record("otel.status_code", "ERROR");
                tracing::error!(%error, "Could not check private chat eligibility");
            }
        }
        result
    }

    #[tracing::instrument(name = "social.history", skip_all, fields(
        ddd.bounded_context.name = "social", input.owner = owner, input.peer = peer,
        output.count = tracing::field::Empty, otel.status_code = tracing::field::Empty
    ), err)]
    pub async fn history(&self, owner: i64, peer: i64) -> anyhow::Result<Vec<ChatMessage>> {
        let span = tracing::Span::current();
        let result = if super::domain::distinct_accounts(owner, peer) {
            self.repository.history(owner, peer).await
        } else {
            Err(anyhow::anyhow!("Invalid private recipient"))
        };
        match &result {
            Ok(messages) => span.record("output.count", messages.len()),
            Err(_) => span.record("otel.status_code", "ERROR"),
        };
        result
    }

    #[tracing::instrument(name = "social.open", skip_all, fields(ddd.bounded_context.name = "social", input.owner = owner, input.peer = peer), err)]
    pub async fn open(&self, owner: i64, peer: i64) -> anyhow::Result<PrivateConversation> {
        anyhow::ensure!(
            super::domain::distinct_accounts(owner, peer),
            "Invalid private recipient"
        );
        self.repository.open(owner, peer).await
    }

    #[tracing::instrument(name = "social.send_private_message", skip_all, fields(ddd.bounded_context.name = "social", input.owner = owner, input.peer = peer, input.text.bytes = text.len(), output.outcome = tracing::field::Empty, output.message.id = tracing::field::Empty, otel.status_code = tracing::field::Empty))]
    pub async fn send_private_message(
        &self,
        owner: i64,
        peer: i64,
        text: &str,
    ) -> anyhow::Result<Result<ChatMessage, PrivateMessageRejection>> {
        let result = if !super::domain::distinct_accounts(owner, peer) {
            Ok(Err(PrivateMessageRejection::InvalidRecipient))
        } else if !valid_message_body(text) {
            Ok(Err(PrivateMessageRejection::InvalidBody))
        } else {
            self.repository
                .send_private_message(owner, peer, text)
                .await
        };
        let span = tracing::Span::current();
        match &result {
            Ok(Ok(message)) => {
                span.record("output.outcome", "committed");
                span.record("output.message.id", message.id);
            }
            Ok(Err(reason)) => {
                span.record("output.outcome", reason.outcome());
            }
            Err(error) => {
                span.record("output.outcome", "failed");
                span.record("otel.status_code", "ERROR");
                tracing::error!(%error, "Could not save private message");
            }
        }
        result
    }
    #[tracing::instrument(name = "social.send", skip_all, fields(ddd.bounded_context.name = "social", input.owner = owner, input.conversation = conversation, input.text.bytes = text.len()), err)]
    pub async fn send(
        &self,
        owner: i64,
        conversation: u32,
        text: &str,
    ) -> anyhow::Result<PrivateConversation> {
        anyhow::ensure!(valid_message_body(text), "Invalid message");
        self.repository.send(owner, conversation, text).await
    }
    #[tracing::instrument(name = "social.close", skip_all, fields(ddd.bounded_context.name = "social", input.owner = owner, input.conversation = conversation), err)]
    pub async fn close(&self, owner: i64, conversation: u32) -> anyhow::Result<()> {
        self.repository.close(owner, conversation).await
    }
    #[tracing::instrument(name = "social.restore", skip_all, fields(ddd.bounded_context.name = "social", output.count = tracing::field::Empty, input.owner = owner), err)]
    pub async fn restore(&self, owner: i64) -> anyhow::Result<Vec<PrivateConversation>> {
        self.repository.restore(owner).await.inspect(|values| {
            tracing::Span::current().record("output.count", values.len());
        })
    }
}

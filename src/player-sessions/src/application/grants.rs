use tokio::sync::{mpsc, oneshot};
use wot_accounts::contract::{AccountView, GrantError, GrantOperationId, PlayerGrant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantDelivery {
    QueuedForGarage,
    OnNextSync,
    AlreadyApplied { committed_revision: i64 },
}

impl GrantDelivery {
    pub(crate) fn outcome(self) -> &'static str {
        match self {
            Self::QueuedForGarage => "queued",
            Self::OnNextSync => "next_sync",
            Self::AlreadyApplied { .. } => "already_applied",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum GrantRequestError {
    #[error("Player not found.")]
    NotFound,
    #[error("The account is busy. Try again shortly.")]
    Busy,
    #[error("This grant operation was already used for a different request.")]
    OperationConflict,
    #[error("The game gateway is unavailable.")]
    Unavailable,
    #[error(transparent)]
    Rejected(#[from] GrantError),
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

pub(crate) type GrantResult = Result<(AccountView, GrantDelivery), GrantRequestError>;

pub struct GrantRequest {
    pub parent: tracing::Span,
    pub account_id: i64,
    pub operation: Option<GrantOperationId>,
    pub grant: PlayerGrant,
    pub reply: oneshot::Sender<GrantResult>,
}

#[derive(Clone)]
pub struct PlayerGrants {
    sender: mpsc::Sender<GrantRequest>,
}

impl PlayerGrants {
    pub(crate) fn channel() -> (Self, mpsc::Receiver<GrantRequest>) {
        let (sender, receiver) = mpsc::channel(16);
        (Self { sender }, receiver)
    }

    pub async fn grant(&self, account_id: i64, grant: PlayerGrant) -> GrantResult {
        self.request(account_id, None, grant).await
    }

    pub async fn grant_once(
        &self,
        account_id: i64,
        operation: GrantOperationId,
        grant: PlayerGrant,
    ) -> GrantResult {
        self.request(account_id, Some(operation), grant).await
    }

    #[tracing::instrument(name = "player_sessions.grants.grant", skip_all, fields(ddd.bounded_context.name = "player_sessions", input.account_id = account_id, input.grant = ?grant), err)]
    async fn request(
        &self,
        account_id: i64,
        operation: Option<GrantOperationId>,
        grant: PlayerGrant,
    ) -> GrantResult {
        let (reply, result) = oneshot::channel();
        self.sender
            .try_send(GrantRequest {
                parent: tracing::Span::current(),
                account_id,
                operation,
                grant,
                reply,
            })
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => GrantRequestError::Busy,
                mpsc::error::TrySendError::Closed(_) => GrantRequestError::Unavailable,
            })?;
        result.await.map_err(|_| GrantRequestError::Unavailable)?
    }
}

use super::super::domain::{
    Friendship, FriendshipAction, FriendshipChange, FriendshipPair, FriendshipRejection,
    FriendshipStates, Player,
};
use super::PostgresSocial;
use sqlx::{Postgres, Transaction};
use wot_platform::observability::database;

type Tx<'a> = Transaction<'a, Postgres>;

pub(super) fn stored_friendship(value: i16) -> Friendship {
    match value {
        1 => Friendship::Pending,
        2 => Friendship::Accepted,
        _ => Friendship::Saved,
    }
}

#[derive(sqlx::FromRow)]
struct StoredPair {
    owner_state: Option<i16>,
    peer_state: Option<i16>,
    ignored: bool,
    other_owner_contacts: i64,
    other_peer_contacts: i64,
    other_incoming_requests: i64,
}

async fn load_pair(tx: &mut Tx<'_>, owner: i64, peer: i64) -> anyhow::Result<FriendshipPair> {
    let statement = "SELECT
        (SELECT friendship FROM social.social_contacts WHERE owner_id=$1 AND peer_id=$2 AND NOT ignored) AS owner_state,
        (SELECT friendship FROM social.social_contacts WHERE owner_id=$2 AND peer_id=$1 AND NOT ignored) AS peer_state,
        EXISTS(SELECT 1 FROM social.social_contacts WHERE ignored AND ((owner_id=$1 AND peer_id=$2) OR (owner_id=$2 AND peer_id=$1))) AS ignored,
        (SELECT count(*) FROM social.social_contacts WHERE owner_id=$1 AND peer_id<>$2) AS other_owner_contacts,
        (SELECT count(*) FROM social.social_contacts WHERE owner_id=$2 AND peer_id<>$1) AS other_peer_contacts,
        (SELECT count(*) FROM social.social_contacts WHERE peer_id=$2 AND owner_id<>$1 AND friendship=1 AND NOT ignored) AS other_incoming_requests";
    let row: StoredPair = database(
        "social",
        statement,
        sqlx::query_as(statement)
            .bind(owner)
            .bind(peer)
            .fetch_one(&mut **tx),
    )
    .await?;
    Ok(FriendshipPair {
        states: FriendshipStates {
            owner: row.owner_state.map(stored_friendship),
            peer: row.peer_state.map(stored_friendship),
        },
        ignored: row.ignored,
        other_owner_contacts: row.other_owner_contacts,
        other_peer_contacts: row.other_peer_contacts,
        other_incoming_requests: row.other_incoming_requests,
    })
}

#[tracing::instrument(name = "social.friendships.save", skip_all, fields(ddd.bounded_context.name = "social", input.owner = owner, input.peer = peer), err)]
async fn save(
    tx: &mut Tx<'_>,
    owner: i64,
    peer: i64,
    state: Option<Friendship>,
) -> anyhow::Result<()> {
    if let Some(state) = state {
        let value: i16 = match state {
            Friendship::Saved => 0,
            Friendship::Pending => 1,
            Friendship::Accepted => 2,
        };
        let statement = "INSERT INTO social.social_contacts(owner_id,peer_id,friendship) VALUES($1,$2,$3) ON CONFLICT(owner_id,peer_id) DO UPDATE SET friendship=EXCLUDED.friendship";
        database(
            "social",
            statement,
            sqlx::query(statement)
                .bind(owner)
                .bind(peer)
                .bind(value)
                .execute(&mut **tx),
        )
        .await?;
    } else {
        let statement =
            "DELETE FROM social.social_contacts WHERE owner_id=$1 AND peer_id=$2 AND NOT ignored";
        database(
            "social",
            statement,
            sqlx::query(statement)
                .bind(owner)
                .bind(peer)
                .execute(&mut **tx),
        )
        .await?;
    }
    Ok(())
}

async fn apply_friendship(
    tx: &mut Tx<'_>,
    owner: i64,
    peer: i64,
    action: FriendshipAction,
) -> anyhow::Result<FriendshipChange> {
    for id in [owner.min(peer), owner.max(peer)] {
        let statement = "SELECT pg_advisory_xact_lock($1)";
        database(
            "social",
            statement,
            sqlx::query(statement).bind(id).execute(&mut **tx),
        )
        .await?;
    }
    let pair = load_pair(tx, owner, peer).await?;
    let decision = pair.decide(action);
    if let FriendshipChange::Changed(next) = decision {
        if next.owner != pair.states.owner {
            save(tx, owner, peer, next.owner).await?;
        }
        if next.peer != pair.states.peer {
            save(tx, peer, owner, next.peer).await?;
        }
    }
    Ok(decision)
}

impl PostgresSocial {
    #[tracing::instrument(name = "social.friendships.change_friendship", skip_all, fields(ddd.bounded_context.name = "social", input.owner = owner, input.peer = peer, input.action = ?action), err)]
    pub(super) async fn change_friendship(
        &self,
        owner: i64,
        peer: i64,
        action: FriendshipAction,
    ) -> anyhow::Result<FriendshipChange> {
        if matches!(
            action,
            FriendshipAction::Save | FriendshipAction::Request | FriendshipAction::Accept
        ) && self.player_names(&[owner, peer]).await?.len() != 2
        {
            return Ok(FriendshipChange::Rejected(
                FriendshipRejection::UnknownPlayer,
            ));
        }
        let mut tx = database("social", "BEGIN", self.pool.begin()).await?;
        match apply_friendship(&mut tx, owner, peer, action).await {
            Ok(decision) => {
                database("social", "COMMIT", tx.commit()).await?;
                Ok(decision)
            }
            Err(error) => {
                database("social", "ROLLBACK", tx.rollback()).await?;
                Err(error)
            }
        }
    }

    #[tracing::instrument(name = "social.friendships.pending_inbound", skip_all, fields(ddd.bounded_context.name = "social", input.owner = owner), err)]
    pub(super) async fn pending_inbound(&self, owner: i64) -> anyhow::Result<Vec<Player>> {
        let ids: Vec<i64> = {
            let statement = "SELECT c.owner_id FROM social.social_contacts c WHERE c.peer_id=$1 AND c.friendship=1 AND NOT c.ignored AND NOT EXISTS (SELECT 1 FROM social.social_contacts b WHERE b.owner_id=$1 AND b.peer_id=c.owner_id AND b.ignored) ORDER BY c.owner_id LIMIT 100";
            wot_platform::observability::database(
                "social",
                statement,
                sqlx::query_scalar(statement)
                    .bind(owner)
                    .fetch_all(&self.pool),
            )
            .await
        }?;
        let mut names = self.player_names(&ids).await?;
        Ok(ids
            .into_iter()
            .filter_map(|id| {
                Some(Player {
                    id,
                    name: names.remove(&id)?,
                })
            })
            .collect())
    }
}

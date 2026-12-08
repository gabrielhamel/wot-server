use super::PostgresSocial;
use crate::domain::{
    BlockListAction, BlockListUpdate, ContactChange, ContactEdit, ContactEntry, ContactPair,
    ContactTransition, EditedContact, Friendship, FriendshipRejection, Player,
};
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

async fn lock_roster(tx: &mut Tx<'_>, owner: i64) -> anyhow::Result<()> {
    let statement = "SELECT pg_advisory_xact_lock($1)";
    database(
        "social",
        statement,
        sqlx::query(statement).bind(owner).execute(&mut **tx),
    )
    .await?;
    Ok(())
}

pub(super) async fn lock_pair(tx: &mut Tx<'_>, owner: i64, peer: i64) -> anyhow::Result<()> {
    lock_roster(tx, owner.min(peer)).await?;
    lock_roster(tx, owner.max(peer)).await
}

pub(super) async fn save_entry(
    tx: &mut Tx<'_>,
    owner: i64,
    peer: i64,
    entry: Option<ContactEntry>,
) -> anyhow::Result<()> {
    if let Some(entry) = entry {
        let friendship: i16 = match entry.friendship {
            Friendship::Saved => 0,
            Friendship::Pending => 1,
            Friendship::Accepted => 2,
        };
        let statement = "INSERT INTO social.social_contacts(owner_id,peer_id,ignored,friendship) VALUES($1,$2,$3,$4) ON CONFLICT(owner_id,peer_id) DO UPDATE SET ignored=EXCLUDED.ignored,friendship=EXCLUDED.friendship";
        database(
            "social",
            statement,
            sqlx::query(statement)
                .bind(owner)
                .bind(peer)
                .bind(entry.ignored)
                .bind(friendship)
                .execute(&mut **tx),
        )
        .await?;
    } else {
        let statement = "DELETE FROM social.social_contacts WHERE owner_id=$1 AND peer_id=$2";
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

async fn apply_contact_change(
    tx: &mut Tx<'_>,
    owner: i64,
    peer: i64,
    change: ContactChange,
) -> anyhow::Result<ContactTransition> {
    let statement = "SELECT owner_id,ignored,friendship FROM social.social_contacts WHERE (owner_id=$1 AND peer_id=$2) OR (owner_id=$2 AND peer_id=$1)";
    let rows: Vec<(i64, bool, i16)> = database(
        "social",
        statement,
        sqlx::query_as(statement)
            .bind(owner)
            .bind(peer)
            .fetch_all(&mut **tx),
    )
    .await?;
    let mut pair = ContactPair::default();
    for (id, ignored, value) in rows {
        let entry = Some(ContactEntry {
            ignored,
            friendship: stored_friendship(value),
        });
        if id == owner {
            pair.owner = entry;
        } else {
            pair.peer = entry;
        }
    }
    let other_owner_contacts = if change.adds_entry() {
        let statement =
            "SELECT count(*) FROM social.social_contacts WHERE owner_id=$1 AND peer_id<>$2";
        database(
            "social",
            statement,
            sqlx::query_scalar(statement)
                .bind(owner)
                .bind(peer)
                .fetch_one(&mut **tx),
        )
        .await?
    } else {
        0
    };
    let decision = pair.decide(change, other_owner_contacts);
    if let ContactTransition::Changed(next) = decision {
        if next.owner != pair.owner {
            save_entry(tx, owner, peer, next.owner).await?;
        }
        if next.peer != pair.peer {
            save_entry(tx, peer, owner, next.peer).await?;
        }
    }
    Ok(decision)
}

async fn apply_block_list(
    tx: &mut Tx<'_>,
    participants: &[i64],
    owner: i64,
    players: Vec<Player>,
    action: BlockListAction,
) -> anyhow::Result<BlockListUpdate> {
    for &participant in participants {
        lock_roster(tx, participant).await?;
    }
    let mut changed = 0;
    for player in &players {
        match apply_contact_change(tx, owner, player.id, action.into()).await? {
            ContactTransition::Changed(_) => changed += 1,
            ContactTransition::Unchanged(_) => {}
            ContactTransition::Rejected(reason) => return Ok(BlockListUpdate::Rejected(reason)),
        }
    }
    Ok(BlockListUpdate::Applied { players, changed })
}

impl PostgresSocial {
    pub(super) async fn change_block_list(
        &self,
        owner: i64,
        peers: &[i64],
        action: BlockListAction,
    ) -> anyhow::Result<BlockListUpdate> {
        let mut participants = peers.to_vec();
        participants.push(owner);
        participants.sort_unstable();
        participants.dedup();
        let names = self.player_names(&participants).await?;
        if !names.contains_key(&owner) {
            return Ok(BlockListUpdate::Rejected(
                FriendshipRejection::UnknownPlayer,
            ));
        }
        let players: Option<Vec<_>> = peers
            .iter()
            .map(|&id| {
                Some(Player {
                    id,
                    name: names.get(&id)?.clone(),
                })
            })
            .collect();
        let Some(players) = players else {
            return Ok(BlockListUpdate::Rejected(
                FriendshipRejection::UnknownPlayer,
            ));
        };
        let mut tx = database("social", "BEGIN", self.pool.begin()).await?;
        match apply_block_list(&mut tx, &participants, owner, players, action).await {
            Ok(update @ BlockListUpdate::Applied { .. }) => {
                database("social", "COMMIT", tx.commit()).await?;
                Ok(update)
            }
            result => {
                database("social", "ROLLBACK", tx.rollback()).await?;
                result
            }
        }
    }

    #[tracing::instrument(name = "social.contacts.change", skip_all, fields(
        ddd.bounded_context.name = "social", input.owner = owner, input.peer = peer, input.change = ?change
    ), err)]
    pub(super) async fn change_contact(
        &self,
        owner: i64,
        peer: i64,
        change: ContactChange,
    ) -> anyhow::Result<ContactEdit> {
        let player = if change.adds_entry() {
            let mut names = self.player_names(&[owner, peer]).await?;
            let Some(name) = names.remove(&peer).filter(|_| names.contains_key(&owner)) else {
                return Ok(ContactEdit::Rejected(FriendshipRejection::UnknownPlayer));
            };
            Some(Player { id: peer, name })
        } else {
            None
        };
        let mut tx = database("social", "BEGIN", self.pool.begin()).await?;
        let decision = async {
            if matches!(change, ContactChange::Ignore) {
                lock_pair(&mut tx, owner, peer).await?;
            } else {
                lock_roster(&mut tx, owner).await?;
            }
            apply_contact_change(&mut tx, owner, peer, change).await
        }
        .await;
        match decision {
            Ok(decision) => {
                database("social", "COMMIT", tx.commit()).await?;
                let pair = match decision {
                    ContactTransition::Rejected(reason) => {
                        return Ok(ContactEdit::Rejected(reason));
                    }
                    ContactTransition::Changed(pair) | ContactTransition::Unchanged(pair) => pair,
                };
                let edited = match player {
                    Some(player) => EditedContact::Listed {
                        player,
                        ignored: pair.owner.is_some_and(|entry| entry.ignored),
                    },
                    None => EditedContact::Removal {
                        peer,
                        still_listed_as_friend: pair.owner.is_some_and(|entry| !entry.ignored),
                    },
                };
                Ok(if matches!(decision, ContactTransition::Changed(_)) {
                    ContactEdit::Changed(edited)
                } else {
                    ContactEdit::Unchanged(edited)
                })
            }
            Err(error) => {
                database("social", "ROLLBACK", tx.rollback()).await?;
                Err(error)
            }
        }
    }
}

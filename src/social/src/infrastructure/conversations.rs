use super::super::domain::{ChatMessage, Player, PrivateConversation, PrivateMessageRejection};
use super::PostgresSocial;
use sqlx::{Postgres, Transaction};

type Tx<'a> = Transaction<'a, Postgres>;

#[tracing::instrument(name = "social.conversations.lock_pair", skip_all, fields(ddd.bounded_context.name = "social", input.first = first, input.second = second), err)]
async fn locked_pair_is_blocked(tx: &mut Tx<'_>, first: i64, second: i64) -> anyhow::Result<bool> {
    super::contacts::lock_pair(tx, first, second).await?;
    let statement = "SELECT EXISTS(SELECT 1 FROM social.social_contacts WHERE ignored AND ((owner_id=$1 AND peer_id=$2) OR (owner_id=$2 AND peer_id=$1)))";
    let ignored: bool = wot_platform::observability::database(
        "social",
        statement,
        sqlx::query_scalar(statement)
            .bind(first)
            .bind(second)
            .fetch_one(&mut **tx),
    )
    .await?;
    Ok(ignored)
}

#[tracing::instrument(name = "social.conversations.retain_recent", skip_all, fields(ddd.bounded_context.name = "social", input.owner = owner, input.conversation = conversation), err)]
async fn retain_recent(tx: &mut Tx<'_>, owner: i64, conversation: i32) -> anyhow::Result<()> {
    {
        let statement = "UPDATE social.private_conversations SET first_open=CASE WHEN first_id=$1 THEN FALSE ELSE first_open END, second_open=CASE WHEN second_id=$1 THEN FALSE ELSE second_open END WHERE id IN (SELECT id FROM social.private_conversations WHERE id<>$2 AND ((first_id=$1 AND first_open) OR (second_id=$1 AND second_open)) ORDER BY last_used DESC,id DESC OFFSET 15)";
        wot_platform::observability::database(
            "social",
            statement,
            sqlx::query(statement)
                .bind(owner)
                .bind(conversation)
                .execute(&mut **tx),
        )
        .await
    }?;
    Ok(())
}

struct StoredConversation {
    participants: [i64; 2],
    messages: Vec<StoredMessage>,
}

type StoredMessage = (i64, i64, f64, String);

impl StoredConversation {
    fn with_names(
        self,
        names: &std::collections::BTreeMap<i64, String>,
    ) -> Option<PrivateConversation> {
        let [first, second] = self.participants;
        Some(PrivateConversation {
            players: [
                Player {
                    id: first,
                    name: names.get(&first)?.clone(),
                },
                Player {
                    id: second,
                    name: names.get(&second)?.clone(),
                },
            ],
            history: named_messages(self.messages, names),
        })
    }
}

fn named_messages(
    messages: Vec<StoredMessage>,
    names: &std::collections::BTreeMap<i64, String>,
) -> Vec<ChatMessage> {
    messages
        .into_iter()
        .rev()
        .filter_map(|(id, sender, sent_at, text)| {
            Some(ChatMessage {
                id,
                sender: Player {
                    id: sender,
                    name: names.get(&sender)?.clone(),
                },
                sent_at,
                text,
            })
        })
        .collect()
}

#[tracing::instrument(name = "social.conversations.load", skip_all, fields(ddd.bounded_context.name = "social", input.id = id), err)]
async fn load(tx: &mut Tx<'_>, id: i32) -> anyhow::Result<StoredConversation> {
    let (first, second): (i64, i64) = {
        let statement = "SELECT first_id, second_id FROM social.private_conversations WHERE id=$1";
        wot_platform::observability::database(
            "social",
            statement,
            sqlx::query_as(statement).bind(id).fetch_one(&mut **tx),
        )
        .await
    }?;
    let messages: Vec<StoredMessage> = {
        let statement = "SELECT id,sender_id,sent_at,body FROM social.private_messages WHERE conversation_id=$1 ORDER BY id DESC LIMIT 100";
        wot_platform::observability::database(
            "social",
            statement,
            sqlx::query_as(statement).bind(id).fetch_all(&mut **tx),
        )
        .await
    }?;
    Ok(StoredConversation {
        participants: [first, second],
        messages,
    })
}

async fn find_or_create_conversation(
    tx: &mut Tx<'_>,
    first: i64,
    second: i64,
) -> anyhow::Result<Option<i32>> {
    let statement =
        "SELECT id FROM social.private_conversations WHERE first_id=$1 AND second_id=$2";
    if let Some(id) = wot_platform::observability::database(
        "social",
        statement,
        sqlx::query_scalar(statement)
            .bind(first)
            .bind(second)
            .fetch_optional(&mut **tx),
    )
    .await?
    {
        return Ok(Some(id));
    }
    for player in [first, second] {
        let count: i64 = {
            let statement = "SELECT count(*) FROM social.private_conversations WHERE first_id=$1 OR second_id=$1";
            wot_platform::observability::database(
                "social",
                statement,
                sqlx::query_scalar(statement)
                    .bind(player)
                    .fetch_one(&mut **tx),
            )
            .await
        }?;
        if count >= 300 {
            return Ok(None);
        }
    }
    let id: i32 = {
        let statement = "INSERT INTO social.private_conversations(first_id,second_id) VALUES($1,$2) RETURNING id";
        wot_platform::observability::database(
            "social",
            statement,
            sqlx::query_scalar(statement)
                .bind(first)
                .bind(second)
                .fetch_one(&mut **tx),
        )
        .await
    }?;
    Ok(Some(id))
}

async fn append_message(
    tx: &mut Tx<'_>,
    participants: [i64; 2],
    id: i32,
    owner: i64,
    text: &str,
) -> anyhow::Result<(i64, f64)> {
    for player in participants {
        retain_recent(tx, player, id).await?;
    }
    let saved: (i64, f64) = {
        let statement = "INSERT INTO social.private_messages(conversation_id,sender_id,body) VALUES($1,$2,$3) RETURNING id,sent_at";
        wot_platform::observability::database(
            "social",
            statement,
            sqlx::query_as(statement)
                .bind(id)
                .bind(owner)
                .bind(text)
                .fetch_one(&mut **tx),
        )
        .await
    }?;
    {
        let statement = "DELETE FROM social.private_messages WHERE conversation_id=$1 AND id NOT IN (SELECT id FROM social.private_messages WHERE conversation_id=$1 ORDER BY id DESC LIMIT 100)";
        wot_platform::observability::database(
            "social",
            statement,
            sqlx::query(statement).bind(id).execute(&mut **tx),
        )
        .await
    }?;
    {
        let statement = "UPDATE social.private_conversations SET first_open=TRUE,second_open=TRUE,last_used=extract(epoch FROM clock_timestamp()) WHERE id=$1";
        wot_platform::observability::database(
            "social",
            statement,
            sqlx::query(statement).bind(id).execute(&mut **tx),
        )
        .await
    }?;
    Ok(saved)
}

async fn send_to_peer(
    tx: &mut Tx<'_>,
    sender: Player,
    peer: i64,
    text: &str,
) -> anyhow::Result<Result<ChatMessage, PrivateMessageRejection>> {
    let (first, second) = (sender.id.min(peer), sender.id.max(peer));
    if locked_pair_is_blocked(tx, first, second).await? {
        return Ok(Err(PrivateMessageRejection::Blocked));
    }
    let Some(conversation) = find_or_create_conversation(tx, first, second).await? else {
        return Ok(Err(PrivateMessageRejection::ConversationLimit));
    };
    let (id, sent_at) = append_message(tx, [first, second], conversation, sender.id, text).await?;
    Ok(Ok(ChatMessage {
        id,
        sender,
        sent_at,
        text: text.to_owned(),
    }))
}

impl PostgresSocial {
    #[tracing::instrument(name = "social.conversations.history", skip_all, fields(
        ddd.bounded_context.name = "social", input.owner = owner, input.peer = peer,
        output.outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty
    ), err)]
    pub(super) async fn message_history(
        &self,
        owner: i64,
        peer: i64,
    ) -> anyhow::Result<Vec<ChatMessage>> {
        let names = self.require_players(owner, peer).await?;
        let (first, second) = (owner.min(peer), owner.max(peer));
        let mut tx =
            wot_platform::observability::database("social", "BEGIN", self.pool.begin()).await?;
        let read = async {
            if locked_pair_is_blocked(&mut tx, first, second).await? {
                return Ok(("blocked", Vec::new()));
            }
            let statement = "SELECT m.id,m.sender_id,m.sent_at,m.body FROM social.private_messages m JOIN social.private_conversations c ON c.id=m.conversation_id WHERE c.first_id=$1 AND c.second_id=$2 ORDER BY m.id DESC LIMIT 100";
            let messages: Vec<StoredMessage> = wot_platform::observability::database(
                "social",
                statement,
                sqlx::query_as(statement)
                    .bind(first)
                    .bind(second)
                    .fetch_all(&mut *tx),
            ).await?;
            let outcome = if messages.is_empty() { "empty" } else { "loaded" };
            Ok::<_, anyhow::Error>((outcome, messages))
        }.await;
        match read {
            Ok((outcome, messages)) => {
                wot_platform::observability::database("social", "COMMIT", tx.commit()).await?;
                tracing::Span::current().record("output.outcome", outcome);
                Ok(named_messages(messages, &names))
            }
            Err(error) => {
                tracing::Span::current().record("otel.status_code", "ERROR");
                wot_platform::observability::database("social", "ROLLBACK", tx.rollback()).await?;
                Err(error)
            }
        }
    }

    pub(super) async fn save_private_message(
        &self,
        owner: i64,
        peer: i64,
        text: &str,
    ) -> anyhow::Result<Result<ChatMessage, PrivateMessageRejection>> {
        let names = self.player_names(&[owner, peer]).await?;
        let (Some(name), Some(_)) = (names.get(&owner), names.get(&peer)) else {
            return Ok(Err(PrivateMessageRejection::InvalidRecipient));
        };
        let sender = Player {
            id: owner,
            name: name.clone(),
        };
        let mut tx =
            wot_platform::observability::database("social", "BEGIN", self.pool.begin()).await?;
        match send_to_peer(&mut tx, sender, peer, text).await {
            Ok(Ok(message)) => {
                wot_platform::observability::database("social", "COMMIT", tx.commit()).await?;
                Ok(Ok(message))
            }
            result => {
                wot_platform::observability::database("social", "ROLLBACK", tx.rollback()).await?;
                result
            }
        }
    }

    #[tracing::instrument(name = "social.conversations.restore_conversations", skip_all, fields(ddd.bounded_context.name = "social", input.owner = owner), err)]
    pub(super) async fn restore_conversations(
        &self,
        owner: i64,
    ) -> anyhow::Result<Vec<PrivateConversation>> {
        let mut tx =
            wot_platform::observability::database("social", "BEGIN", self.pool.begin()).await?;
        {
            let statement = "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY";
            wot_platform::observability::database(
                "social",
                statement,
                sqlx::query(statement).execute(&mut *tx),
            )
            .await
        }?;
        let ids: Vec<i32> = {
            let statement = "SELECT c.id FROM social.private_conversations c WHERE ((c.first_id=$1 AND c.first_open) OR (c.second_id=$1 AND c.second_open)) AND NOT EXISTS (SELECT 1 FROM social.social_contacts b WHERE b.ignored AND ((b.owner_id=c.first_id AND b.peer_id=c.second_id) OR (b.owner_id=c.second_id AND b.peer_id=c.first_id))) ORDER BY c.last_used DESC,c.id DESC LIMIT 16";
            wot_platform::observability::database(
                "social",
                statement,
                sqlx::query_scalar(statement)
                    .bind(owner)
                    .fetch_all(&mut *tx),
            )
            .await
        }?;
        let mut rooms = Vec::new();
        for id in ids {
            rooms.push(load(&mut tx, id).await?);
        }
        wot_platform::observability::database("social", "COMMIT", tx.commit()).await?;
        let ids: Vec<_> = rooms.iter().flat_map(|room| room.participants).collect();
        let names = self.player_names(&ids).await?;
        Ok(rooms
            .into_iter()
            .filter_map(|room| room.with_names(&names))
            .collect())
    }
}

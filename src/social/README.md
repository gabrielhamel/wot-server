# Social

The `wot-social` library publishes its operations through `wot_social::contract`.

Social owns durable, directed contacts, native private conversations and retained
messages. Player Sessions supplies authenticated account IDs. Social does not authenticate
users, own socket connections, alter account identities, or implement battles.

| Layer | Responsibility |
| --- | --- |
| `domain/` | Player/contact concepts, friendship and block-list changes, durable private conversations, messages and request budgets. |
| `application/` | Validated search, roster, friendship, block-list, history, send and restore operations through `SocialRepository`. |
| `infrastructure/mod.rs` | Accounts directory adapter, PostgreSQL contacts and presence-observer queries. |
| [`domain/contacts.rs`](src/domain/contacts.rs) | Decides how a block or unblock affects each player’s contact entry. Defines the roster capacity for blocking and friendship commands. |
| [`infrastructure/contacts.rs`](src/infrastructure/contacts.rs) | Locks rosters, reads contact entries and stores the changes selected by the domain. |
| [`domain/friendship.rs`](src/domain/friendship.rs) | Decides both directed roster states from the requested action, block status and remaining capacity. |
| [`infrastructure/friendships.rs`](src/infrastructure/friendships.rs) | Locks both participants, loads the current states and counts, and commits the changed entries together. |
| `infrastructure/conversations.rs` | Durable pairs, atomic message writes, recent restoration and bounded history. |

Social owns the `social` PostgreSQL schema and its
[embedded migrations](src/infrastructure/migrations/). It resolves player names
and checks participants through Accounts' published `PlayerDirectory` before
writes. Reads load Social records and resolve names with bounded batches. The
directory calls run outside Social transactions, which permits a shared pool
with a single connection. Social stores numeric account IDs and retains its own
conversation-to-message foreign key. A missing identity is omitted from roster
and history responses. Friendship changes, blocks and private writes lock both
participants in account ID order. Social counts entries for other peers so an
existing contact can still change type when the roster has 300 entries.

For native friendships, Social resolves the two canonical names in one Accounts lookup
before taking the participant locks. Changed and unchanged results carry both
committed roster states and the available names. XMPP builds both players’ roster
and presence pushes from that result. Saving, requesting and accepting require
both identities. Decline, cancel and removal can clean up existing entries by
ID if names are missing or the directory is unavailable.

Native block-list updates take one action and up to 300 peer IDs. Social resolves the
participants through Accounts before opening its transaction. The transaction locks
the participants in ascending account ID order. A block marks the owner's entry
as ignored and returns any nonignored reciprocal entry to saved. An unblock
removes only an ignored entry. A rejected item rolls back the batch. A successful
update returns the selected players with their canonical names for one XMPP push.

For native direct messages, `SocialService::send_private_message` accepts the
sender, recipient and text. It validates the body before opening the conversation.
One transaction checks the block and capacity rules, saves the message, and
updates both recent-conversation lists. XMPP receives the committed message with
its stable ID, timestamp and canonical sender for delivery. Explicit history
requests call `SocialService::history`. It reads retained messages under the same
ordered participant locks and returns an empty list for a blocked or missing
conversation. Only a committed message changes the list of recent conversations.

Player Sessions consumes the [published Social contract](src/contract.rs), which
exposes Social operations without the repository or PostgreSQL adapter. Server
composition constructs the service and supplies its player directory. The native
XMPP adapter owns XML/JID translation, presence and socket delivery.

| Term | Meaning |
| --- | --- |
| Player | Durable account ID and canonical display name, without credentials. |
| Contact | One player's roster entry for a peer, either saved or ignored. |
| Friendship change | A changed or unchanged pair of directed roster states, or a typed rejection. XMPP translates the committed pair into each player’s roster push. |
| Friendship request | Pending permission to share presence with another player. |
| Friend | A player with an accepted friendship. Each player appears in the other's roster. |
| Private conversation | Durable, unique unordered pair of player IDs. |
| Message | Committed text with authenticated sender, timestamp and stable ID. |
| Recent conversation | Saved pair selected for bounded restoration on reconnect. |
| Presence | Availability of a native chat resource, supplied by Player Sessions. |

Social permits 300 contacts and 300 saved pairs per account. It retains up to
100 messages per pair, restores 16 recent conversations and accepts up to
2048 bytes per message. Recent-set rotation preserves the pair's retained
history. Offline delivery uses the same committed history.
See [protocol findings](../../docs/social.md) for client
sources, endpoint/authentication contracts and validation limits.

Social application and PostgreSQL repository spans preserve the calling XMPP
request trace. Inputs include participant IDs, conversation IDs,
message sizes and bounded operation metadata. Query spans carry complete
parameterized SQL and transaction boundaries. See the
[telemetry contract](../../docs/telemetry.md).

# Social

The `wot-social` library publishes its operations through `wot_social::contract`.

Social owns durable, directed contacts, native private conversations and retained
messages. Player Sessions supplies authenticated account IDs. Social does not authenticate
users, own socket connections, alter account identities, or implement battles.

| Layer | Responsibility |
| --- | --- |
| `domain/` | Player/contact concepts, typed changes, durable private-conversation/message models, legacy room subscriptions and request budgets. |
| `application/` | Validated search, contact, private history, open, send and restore operations through `SocialRepository`. |
| `infrastructure/mod.rs` | Accounts directory adapter, PostgreSQL contacts and presence-observer queries. |
| [`domain/contacts.rs`](src/domain/contacts.rs) | Decides directed legacy contact changes and ignore transitions. Defines the roster capacity for both legacy and native friendship commands. |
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
and history responses. Native friendship changes, ignore commands and private writes lock both
participants in account ID order. Other legacy contact edits lock the owner's
roster. Social counts entries for other peers so an existing contact can still
change type when the roster has 300 entries.
A legacy contact edit returns the committed change or no-op for the edited peer,
or a typed rejection. Adds carry the canonical player name resolved before the
transaction. Removals identify the peer and whether a friend entry remains.
The session acknowledges the edit and applies its presence subscription immediately.
For native friendships, Social resolves the two canonical names in one Accounts lookup
before taking the participant locks. Changed and unchanged results carry both
committed roster states and the available names. XMPP builds both players’ roster
and presence pushes from that result. Saving, requesting and accepting require
both identities. Decline, cancel and removal can clean up existing entries by
ID if names are missing or the directory is unavailable.
A separately timed roster refresh reconciles other changes, including XMPP edits.
A failed refresh leaves the committed acknowledgement and peer update intact.

Social publishes private chat eligibility for live legacy windows. Each lookup
locks both participants in account ID order and reads the same bilateral block
rule as durable opens and sends. Durable operations retain the locks through
their write transaction.

Native block-list updates take one action and up to 300 peer IDs. Social resolves the
participants through Accounts before opening its transaction. The transaction locks
the participants in ascending account ID order and applies the same directed contact
rules as the legacy commands. A rejected item rolls back the batch. A successful
update returns the selected players with their canonical names for one XMPP push.

For native direct messages, `SocialService::send_private_message` accepts the
sender, recipient and text. It validates the body before opening the conversation.
One transaction checks the block and capacity rules, saves the message, and
updates both recent-conversation lists. XMPP receives the committed message with
its stable ID, timestamp and canonical sender for delivery. Explicit history
requests call `SocialService::history`. It reads retained messages under the same
ordered participant locks and returns an empty list for a blocked or missing
conversation. Only explicit opens and sends change the recent windows.

Player Sessions consumes the [published Social contract](src/contract.rs), which
exposes Social operations without the repository or PostgreSQL adapter. Server
composition constructs the service and supplies its player directory. The native
XMPP adapter owns XML/JID translation and presence/socket delivery. Its BW adapter
still uses the separate in-memory `Conversations` model; that legacy lifecycle
is not the durable native conversation contract.

| Term | Meaning |
| --- | --- |
| Player | Durable account ID and canonical display name, without credentials. |
| Contact | Owner's directed roster or ignored-player entry; never both. |
| Friendship change | A changed or unchanged pair of directed roster states, or a typed rejection. XMPP translates the committed pair into each player’s roster push. |
| Friendship request | Pending permission to share presence; approval adds both players to each other's rosters. |
| Friend | Saved player, independent of whether they saved the owner. |
| Private conversation | Durable, unique unordered pair of player IDs. |
| Message | Committed text with authenticated sender, timestamp and stable ID. |
| Recent conversation | Saved pair selected for bounded restoration on reconnect. |
| Legacy subscription | One initialized BW client window; closing leaves the peer alone. |
| Presence | Availability of a native chat resource, supplied by Player Sessions. |

Limits: 300 contacts and 300 saved pairs per account, 100 retained messages per
pair, 16 recent native conversations restored, 2048 message bytes. Recent-set
rotation preserves the pair's retained history. Offline delivery uses the same
committed history; it does not allocate an unbounded mailbox. Legacy rooms remain
capped at 16 per player. See [protocol findings](../../docs/social.md) for client
sources, endpoint/authentication contracts and validation limits.

Social application and PostgreSQL repository spans preserve the calling XMPP
or garage command trace. Inputs include participant IDs, conversation IDs,
message sizes and bounded operation metadata. Query spans carry complete
parameterized SQL and transaction boundaries. See the
[telemetry contract](../../docs/telemetry.md).

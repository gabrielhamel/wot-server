# Player Sessions

The `wot-player-sessions` library publishes grant coordination, garage access
for Store, and Training battle launches for selected garage players through
`wot_player_sessions::contract`. Server composition supplies the Battles adapter
when binding the gateway.

Player Sessions owns the lifecycle of a player connection, from admission and
short-lived handoff tickets through authenticated play and disconnection.
Accounts owns durable player state and publishes the snapshots and operations
that the garage adapter translates into the versioned BigWorld protocol.

Social owns contacts, private conversations and retained messages. The gateway
authenticates XMPP tokens through game sessions, translates roster and message
requests, tracks presence and routes delivery.
Player Sessions delivers Training chat and roster updates to live room members.
[Training Rooms](../training-rooms/README.md) owns membership, host departure,
invitation eligibility and readiness. When a room is ready to launch, Player
Sessions sends the selected map,
duration and equipped roster through the [Battles contract](../battles/src/contract.rs).
The room remains discoverable during the round. Player Sessions handles the
arena handoff and restores the same membership on garage return. It maps the
current admission generation to the live Mercury client for battle delivery and
for returns scheduled by Battles. The gateway queues the whole round's garage
resets together. As clients enable entities again, a bounded pool encodes up to
four Account creations at a time. The gateway attaches completed Accounts to
their current sessions and queues `showGUI` on each client's channel. The dashboard uses the same handoff from
synchronized garages. Accounts projects temporary catalog tanks for connected
players and bots and applies battle-only edits to owned tanks. Player Sessions
resolves the selected connector and hands Battles a uniform participant roster.

The [gateway](src/infrastructure/gateway/battles.rs) gives each bot a
single participant name for the Avatar, roster and visible vehicle. Dashboard
launches number bots in request order across both teams. Random Battles
number them separately for each controller. Both use the registered display
name or `Stationary` for a local seat. The dashboard launch receipt keeps the
original connector names for restoration after a reconnect.

The [garage response adapter](src/infrastructure/gateway/garage_response.rs) delivers the Accounts write outcome for both native ammunition and progression commands. A committed native write, grant or Store purchase applies its diff only to a garage at the matching base revision. A revision mismatch or failed enqueue disconnects the transport so the next garage sync loads the committed account. Accounts returns the revisions observed in the settings transaction. Repeating a saved preference on a current garage receives a successful acknowledgement without a cache update. Native commands queue their receipt after the diff, and the progression handler then resumes queued crew commands.

For a currency grant, Accounts publishes the currency and its resulting balance.
The [native update adapter](src/infrastructure/gateway/account_updates.rs) selects
the client stat key and encodes the previous and committed garage revisions.
For a depot grant, it uses the committed item and total to update the equipment,
crew book or crew skin inventory table and includes the accompanying garage statistics.
Player Sessions forwards a grant operation ID to
Accounts when the caller supplies one. A matching committed receipt returns
the current account view and original revision to the caller. Only a fresh
commit triggers garage publication.
If the original commit never reached the gateway, a retry refreshes an older
handoff ticket or session cache. A player already synchronized to the older
garage reconnects and loads the saved revision. A player in an arena receives
the refreshed garage on return.

The [Random Battle queue](../../docs/battle-mechanics.md#random-battles) holds a
player’s admission and selected inventory vehicle until cancellation, disconnect
or arena handoff. Player Sessions groups waiting humans, balances the teams,
selects the map and fills empty seats with temporary sessions. Accounts supplies vehicle
tiers, classes and equipped or stock battle loadouts.

[Battle results](src/infrastructure/gateway/battle_results.rs) ties the final
roster to the admission and, for Random Battles, to the vehicle and crew
captured at handoff. Bounded workers settle each account and assemble its
[native report](../../docs/battle-results-wire.md). The stream waits for the
end of the results period. A late worker can hold the reset for up to two
seconds. An early departure still has a garage report. Temporary clients
receive their own stream without a durable account. Garage queries and
acknowledgements check the session and account again before delivery.
The [service channel](src/infrastructure/gateway/battle_results/notifications.rs)
handles `chatCommandFromClient` command 22 on lobby entry. It requests unread
results from Accounts and suppresses repeat notifications within the session.
Graceful shutdown stops the simulation at a work boundary, collects published
results and allows ten seconds for queued and in-flight account settlements.
The gateway reports a timeout if the database cannot finish within that window.

Each admission has one session location. Garage creation moves through awaiting entities,
encoding, loading and synchronization. All three launch paths recheck the admission
generation, garage entity and account revision captured at preparation. They
switch the player to the arena after Mercury queues the handoff. A failed
delivery disconnects that transport.

For a native Training Room, the bounded Battles preparation worker resolves the confirmed
vehicle and observer seats while the gateway continues serving other clients. The same worker
projects dashboard player and bot loadouts from the captured selections.
Player Sessions returns seat-specific rejections to the dashboard. It reserves connector capacity
before preparation and sends invitations once the arena is prepared.
`BotConnectorUnavailable` identifies an unavailable reservation.
`BotAdmissionFailed` identifies an invited seat that failed to join.
The gateway rechecks garages after all temporary seats have joined.

The roster handoff counts completed transfers
and retains the failed seats for departure when the arena activates. A dashboard
launch with selected garage players requires at least one successful transfer.
A bot-only launch activates once every temporary session has enabled entities.
It reports zero garage transfers. A native room has already
acknowledged and committed the round, so it activates even if every transfer
fails. Battles then processes those departures and releases the arena.
A garage return begins a fresh
entity bootstrap for the same admission. Player Sessions records each preparation ID issued by Battles with its Training Room,
Random Battle or dashboard launch. Completion consumes that entry once. The
gateway logs and ignores further results for that ID or any unknown ID. If a
worker stops, each outstanding launch follows its own failure path, including
the room cancellation, queue update or dashboard reply.
Dashboard launch options publish the entrant cap and duration settings. The
duration bounds and increment come from Training Rooms. Player Sessions also
checks draft settings and supplies current defaults through `TrainingBattleSetup`.
The launch receipt returns the map label, player names and connector names in
request order so Player Administration can record the setup after activation. Player Sessions owns connector
identity, capacity and [temporary admission](../../docs/bot-control.md).
It leaves the round and team rules to Battles. A temporary client stays
connected until its final reliable reset is acknowledged or a two-second
deadline expires. During this interval the seat accepts no arena commands.

| Layer | Responsibilities |
| --- | --- |
| `domain/` | Bounded admission generations, expiry, and freshness tracking for each authenticated account's in-flight snapshot. |
| `application/` | Credential input policy, preferences, and garage command translation and dispatch to Accounts' published application contract. |
| `domain/location.rs` | Garage bootstrap, synchronization and arena location for one admission. |
| `domain/account_writes.rs` | Garage write reservations keyed by account. |
| `infrastructure/gateway/` | UDP event loop, bounded async workers, ticket/session lifecycle and garage command translation. |
| `domain/random_queue.rs`, `infrastructure/gateway/random_queue.rs`, `random_roster.rs` and `random_battle.rs` | Track queue deadlines, select teams and vehicles, prepare matches and recheck garage seats before handoff. |
| `infrastructure/gateway/battles.rs` | Submit typed battle work, deliver queued outputs through the live BaseApp, and reset sessions for garage entry. |
| [Connectors](src/application/connectors.rs) and [management](src/infrastructure/connectors/mod.rs) | Register names, reserve seats and issue invitations through the gRPC stream. |
| [Temporary sessions](src/infrastructure/gateway/temporary.rs) | Admit a single Mercury session per invitation and release it on cancellation or round return. |
| `infrastructure/gateway/admission.rs` | Authorize handoff, replace a previous session or ticket, and hold logins while an account write finishes. |
| `infrastructure/gateway/training.rs` | Adapt the Training Rooms contract to native commands, check maps through Battles, and deliver room settings and roster updates. |
| `application/admin_battles.rs` | Bounded request and reply contract for dashboard battle setup. |
| [Dashboard launch](src/infrastructure/gateway/admin_battles.rs) and [roster projection](src/infrastructure/gateway/admin_battles/roster.rs) | The gateway lists connected players, checks seat readiness, and transfers current sessions into the Training arena. The preparation worker resolves owned, custom, observer, and bot loadouts for the selected roster. |
| `infrastructure/gateway/training/start.rs` | Submit the room-confirmed roster for asynchronous arena preparation, recheck session generations and garage revisions, and hand off the committed participants. |
| `infrastructure/gateway/training/chat.rs` | Open and close the native Training channel, apply the request budget and message cooldown, and relay messages to the active room roster. |
| `infrastructure/gateway/training/invites.rs` | Keep active invitations by account ID and deliver them immediately or on garage sync. |
| `infrastructure/gateway/ammunition.rs` | Shell request validation, bounded proposal/commit jobs and committed inventory, balance and receipt delivery. |
| `infrastructure/gateway/progression.rs` | Equipment, directive, module, tank and depot request validation, bounded progression jobs and committed cache delivery. |
| `infrastructure/gateway/grants.rs` | Schedule operator grants alongside garage writes using the Accounts command contract. |
| `application/store.rs` | Garage Store tokens and the bounded request contract for token lookup and checkout coordination. |
| `infrastructure/gateway/premium.rs` | Notify the live garage when an account’s Premium time expires. |
| `infrastructure/gateway/store.rs` | Advertise the Store origin, resolve native tokens to live accounts, and coordinate purchase writes and garage publication. |
| `infrastructure/gateway/account_updates.rs` | Apply committed garage changes to session snapshots, check diff revisions before delivery, and update outstanding handoff tickets for external writes. |
| `infrastructure/gateway/cosmetics.rs` | Decode native cosmetic stock purchases and binary seasonal and common outfits for the shared progression transaction. |
| `infrastructure/gateway/expendables.rs` | Decode consumable and directive layouts and auto-resupply settings for the shared progression transaction. |
| `infrastructure/xmpp/` | Bounded TCP/XML handling, game-issued token admission, native roster, presence, offline/history and WG extension translation. |
| `infrastructure/credentials.rs` | Translate the basic-login JSON envelope into an account identity; reject official token methods. |
| `infrastructure/schema.rs` | Bind the Account wire schema and select its version property and default at startup from the Mercury ABI built with [Game Resources](../resources/) script definitions. |
| `infrastructure/bootstrap.rs` | Client bootstrap settings, the Store hostname allowlist, account-specific GUI context and placeholder web-service token responses. |
| `infrastructure/endpoint.rs` | Resolve direct LoginApp and BaseApp routes for temporary seats. Apply the public BaseApp override for remote players. |

Player Sessions traces game commands, XMPP requests, worker scheduling, completion
handling and response delivery. It retains request parents across the grant,
crew, completion, battle and XMPP output queues. Spans identify operations and
ddd.bounded_context.name without architecture layer labels. The gateway exports
its online session count, the active arena count from Battles, and shared battle
tick timings and skipped intervals. See the [telemetry contract](../../docs/telemetry.md).

The [server composition](../server-runtime/src/lib.rs) runs LoginApp and BaseApp together. Player Sessions uses [Platform Mercury](../shared-infrastructure/mercury/src/mercury) for shared UDP transport
and shares the [client format codecs](../shared-infrastructure/mercury/src/client_formats/README.md)
with Accounts.

| Term | Meaning |
| --- | --- |
| Mercury | BigWorld UDP protocol for login, handoff and Account traffic. |
| Admission | One bounded, asynchronous credential lookup for a network address. |
| Generation | Identifies a lookup so a timed-out completion cannot approve a later attempt. |
| Handoff ticket | Random, one-use key granting a same-IP client access to BaseApp for 30 seconds. |
| Session | One admitted client and its account projection; one session per account. |
| Store session token | Random credential issued in the Store URL fragment, kept for the game session and accepted while the garage is synchronized. |
| Account entity | Client protocol representation created after the client enables entities. |
| Resource stream | CRC-described, fragmented transfer correlated with an account command request ID. |
| Arena unique ID | Native battle cache key shared by arena entry, result delivery and garage history. |
| Arena handoff | Transfer of a prepared garage player to a battle using the admission generation, garage entity and account revision selected at preparation. |
| Connector | A registered controller process that accepts invitations to launch native clients. |
| Temporary session | One in-memory admission for a single battle seat. It has no persistent account or garage. |
| Admin battle launch | A direct handoff of selected garage sessions to a Training arena commissioned by the dashboard. |
| Training Room | A discoverable lobby with one host and optional guests. Membership spans rounds and the host can close the room by leaving. |
| Training channel | Live text conversation shared by Training Room members in the garage. |
| Training invitation | An account-addressed invitation to join a specific active Training Room. |

A successful login replaces the previous session or pending handoff for that
account, including a session whose client crashed. The gateway waits for
an in-flight write and refreshes the account snapshot before issuing a
replacement ticket. A successful authentication request can reuse its account's
existing capacity slot. The gateway invalidates older tickets, removes the
previous transport and revokes its Store and XMPP access.

Disconnect and two minutes without incoming client traffic reclaim the session and
transport state. Idle heartbeats count as activity. Admission capacity is bounded
independently of the SQL connection pool. Preferences, inventory commands,
Store purchases and admin grants share one pending write per account.
The reservation survives a session disconnect. Admission waits for the write,
then reloads the account before handing off a replacement connection. Native
crew actions can queue while another crew action is writing, with
32 pending requests allowed per session. Inventory mutations also use global
worker permits and hold account admission until pending completion is processed.
The Admin grant queue is bounded. A grant reserves the account's write slot until
its commit and session update complete. The gateway updates outstanding handoff
tickets. If a write to the authenticating account overlaps its garage snapshot
read, admission refreshes that snapshot before issuing a ticket. Other accounts
can finish garage writes while the login proceeds with its original snapshot.

[Store](../store/README.md) uses the [published garage access contract](src/contract.rs)
to verify the in-game token and to coordinate checkout for both channels.
Checkout uses the same write slot and cache publication as other external
account changes. Player Administration uses the published grant and Training
battle launch contracts. The server injects Accounts and Social contracts
into the gateway. The catalog,
account view, and committed changes expose the projections needed for client
delivery. Session state is held in memory.

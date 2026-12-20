# Context map

See the [bounded context guide](docs/bounded-contexts.md) for naming criteria,
published contracts, and storage ownership rules.

## wot-server workspace

Accounts, Social, Player Sessions, Battles, Player Administration, Store, and
Training Rooms compile
as separate Rust libraries under `src/`. The server binary starts the [server
runtime library](src/server-runtime/README.md), which wires the contexts’ published
contracts and adapters.
The [web workspace](src/server-runtime/src/infrastructure/web/package.json) bundles the context-owned browser pages.

![wot-server context map](docs/context-maps/generated/wot-server.svg)

[Shared Kernel](src/shared-kernel/README.md) supplies the account ID model to
Player Administration, Player Sessions, and Social. Accounts and Battles
share the equipped vehicle fittings, performance and seasonal outfit types.
Battles and QuickyBaby use the Shared Kernel's gun-angle solver for ballistic
aiming with the equipped shell and current hull pose.
[Platform](src/shared-infrastructure/README.md) supplies shared codecs to Accounts and
Player Sessions, [Mercury transport and script dispatch](src/shared-infrastructure/mercury/README.md) to Player Sessions, Battles and the standalone client library, bounded HTTP serving to the shared web listener, and
tracing adapters to runtime infrastructure and server composition. The admin and Store browser views use Platform's TypeScript HTTP transport, telemetry and theme. Both support boundaries are independent of their consumers.

[Accounts](src/accounts/README.md) publishes commands, read operations and an
opaque account view upstream of [Player Sessions](src/player-sessions/README.md), which adapts them into login
and garage sessions. Accounts verifies the login credentials and supplies the
garage snapshot. Player Sessions checks that snapshot against writes to the
authenticating account before issuing the handoff ticket. Both translate external client data through anti-corruption
layers. Accounts' PostgreSQL adapter persists user state, including revision-checked
ammunition, tank/module research, vehicle purchases and module, equipment, consumable and directive loadouts, cosmetic ownership and outfits, shared depot stock, balances and Premium Account expiration. Accounts plans progression and grants from catalog facts. Its Garage domain applies crew books to eligible crew and consumes their stock in the same revision. Currency grants persist the changed balance and revision. Depot grants update the granted stock entry and revision. The crew roster decides special-recruit ownership and capacity. For a vehicle sale, the Garage domain determines proceeds, demount charges, retained fittings and what happens to the crew. Its resource adapter supplies the vehicle and item facts for that sale. Player Sessions adapts shell, equipment, consumable, directive, camouflage, module and tank progression requests and publishes committed
inventory/balance changes and purchase receipts. Player Sessions binds garage RPCs to the extracted script definitions.
For keyed grants, Accounts commits an operation receipt with the account change.
A matching retry returns the original grant revision and current account view.
Accounts publishes the currency balance or depot item and total from a committed grant.
Player Sessions encodes the corresponding native stat or inventory update.
Accounts reports whether a settings write changed the garage and returns the revision it observed.
Player Sessions acknowledges an unchanged write without sending a garage delta.
Player Sessions publishes Premium Account
activation, renewal and expiry to the garage. Both contexts use the shared
[client formats](src/shared-infrastructure/mercury/src/client_formats/README.md) infrastructure.

[Store](src/store/README.md) selects the directives offered for credits or bonds,
sets its bond vehicle and curated crew skin prices, and validates quotes for both storefronts.
Server composition supplies those terms when Accounts builds the garage
catalog. Accounts resolves vehicle definitions, publishes opaque offers and
applies the same purchasing restrictions to the catalog listing and checkout.
It commits the purchase against the submitted account revision. Player Sessions
authenticates native Store entry and reserves one pending write per account
across purchases, grants, preferences and inventory commands. Accounts reports a revision conflict explicitly. Player Sessions maps it to a stale checkout or a busy grant and synchronizes the live garage after a successful write.
Dashboard catalog reads use Accounts directly.

[Training Rooms](src/training-rooms/README.md) owns hosted room state,
invitations, roster assignment and team confirmations. Host authorization covers assignment, swaps, settings, invitations and kicks. The registry enforces one room per member and preserves the selected seat on a repeat join. The room
confirms a roster of combat and observer seats, invalidates the prepared roster
when a confirmation no longer holds, and marks entrants in battle at handoff.
Player Sessions resolves those seats to live sessions and garage loadouts.

[Resource Extraction](tools/wot-extract/README.md) runs offline and publishes one
bundle for the server and QuickyBaby. [Game Resources](src/resources/README.md)
owns discovery, extension lookup, file decoding and read-only geometry queries.
Accounts uses its catalog readers to build garage projections. Platform builds the
Mercury ABI from ordered script definitions for the server and the standalone client library. Battles uses the
arena catalog and immutable map geometry to build each simulation. QuickyBaby
resolves the selected arena ID to its local bounds, spawns and geometry for
steering and shot checks. Equipped module IDs select the track width, gun limits
and muzzle offset in the same catalog. Game Resources
decodes client armor meshes and stock ammunition into Shared Kernel types for
Accounts and QuickyBaby. The controller resolves a spotted vehicle’s rendered
components and estimates hits using its own observations.

[Battles](src/battles/README.md) owns live arenas, round phases, participants,
vehicle simulation, projectile flight and native battle replication. Player Sessions submits a
confirmed Training Room roster using the Battles launch contract and handles
the garage handoff and return. Player Sessions maps participant IDs to live
connections. Battles registers its Avatar and Vehicle cell controls with BaseApp
against the loaded bundle. Its Mercury adapter translates registered calls,
including native auto-aim, into typed battle commands. Battles follows the
tracked vehicle's visible pose and sends any lock loss to the owning client.
Separate bounded in-process queues link Player Sessions to
the Battles preparation and simulation tasks. Battles issues opaque preparation
IDs and Player Sessions associates them with the workflows awaiting results.
For native Training Rooms and dashboard launches, Player Sessions captures the selected
garage revisions and projects loadouts on the bounded preparation worker.
The simulation owns live arena state and advances the tick. The round decides
the winner and finish reason from the surviving teams, triggering event and
clock. The wire adapter encodes the result for delivery.
Player Sessions rechecks the room confirmation, live session identities and garage revisions,
hands off the roster once and records which admissions transferred for either launch path, assigns scenery controller IDs and delivers arena updates via BaseApp. Battles validates the combined round phases before preparing either launch. Its parameter validation identifies the fields an administrator needs to correct. Battles reports the active
arena count and worker tick timings for telemetry.

Player Administration lists live [bot connectors](docs/bot-control.md) through
Player Sessions. Player Sessions reserves assignments and issues a temporary
login per seat at launch. The [connector protocol](src/bot-protocol/) carries
registration, connection instructions, failures and cancellation over gRPC.
[QuickyBaby](bots/bot-quickybaby/README.md) runs its own decision policy.
Player Sessions starts stationary clients on loopback. Both use
[`wot-client`](bots/wot-client/) for a separate Mercury UDP connection per
seat to LoginApp and BaseApp. Arena entry, readiness, replication and commands
follow the native game protocol. Battles receives one roster of participants and determines when play ends
from the same team, vehicle and clock rules for every seat. Player Sessions
keeps temporary channels open through the final reliable reset.

[Social](src/social/README.md) owns directed contacts and private conversation
membership, durable history and legacy per-player subscriptions. Accounts publishes the PlayerDirectory application contract. Social owns its
PostgreSQL schema and stores numeric account references. Accounts, Social and Player Administration
run independent SQLx migrations on one shared pool. Player Sessions
consumes Social application operations and adapts native XMPP, both legacy
messenger RPC versions, presence and committed participant delivery. Social commits a multi-player block-list change as one operation and returns the players for the XMPP push. Social applies one roster capacity rule to legacy contact edits and XMPP friendship transitions. It returns the committed contact edit for the native acknowledgement. XMPP receives the resulting state for both players and the names resolved before the change. Social checks bilateral ignores for XMPP conversations and legacy private chat. Social commits a recipient-directed message and both recent-window updates in one transaction. Player Sessions checks live delivery eligibility and maps
the Social decision to each protocol. See [social protocol](docs/social.md).

[Player Administration](src/player-administration/README.md) authenticates operators and adapts Accounts' player
listing, bootstrap, provisioning, roles, garage inspection and dashboard sessions to HTTP and the React Admin dashboard. It submits
currency, vehicle and cosmetic grants through Player Sessions for serialized
garage updates and supplies the embedded Store's dashboard HTTP transport.
It owns private named setups and launch history in the `player_administration`
schema. Player Sessions supplies the launch receipt and resolved roster names.
Battles keeps the active simulation in memory.

[Binary Mapping](tools/wot-binary-map/src/binary_mapping/README.md) runs in its
own workspace package. It reads the external executable and produces offline
research artifacts. Catalog and Battle Allocation are future candidate
boundaries and do not appear as implemented contexts.

Editable models live in [docs/context-maps](docs/context-maps). Run
`cargo context-maps` to render them with the
[checksummed Rust tool](tools/wot-context-maps/README.md). Each context README documents its actual
layers and ubiquitous language; [server guide](docs/server.md) maps runtime sources
and integration contracts. The existing workflow validates and regenerates SVGs.

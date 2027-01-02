# Bot control

A connector registers once. Each tank then joins its assigned battle through
its own Mercury UDP session. Player Sessions holds the temporary identities
in memory. Battles receives one participant per seat and applies the same
entry, visibility, controls, physics and result delivery to everyone.

## Register and launch

Start the [game server](server.md). The default management endpoint listens
on TCP at `127.0.0.1:20018`. Run the following in a second terminal, using the
same extracted EU resource bundle as the server.

```sh
cargo run --locked -p bot-quickybaby -- --resource-dir /path/to/resources
```

Open **Admin → Battles**, select a map and add a bot to each team. Choose a
vehicle for each bot and select **QuickyBaby** under **Behavior**. You can
start the battle without a connected player or add players from their garages.
The dropdown restores saved connectors
by display name. Each live name must be unique. **Stationary** starts the
same native client inside the server process, with its own UDP socket and
idle controls. Both choices work without creating any accounts in advance.

A single registration handles up to 32 simultaneous seats. Each seat consumes
one of the server's client slots. Allow for all 30 entrants when using Random
Battles. The server accepts up to 32 registered connectors. See the
[standalone client](../bots/bot-quickybaby/README.md) for executable and
container setup.

## Remote connectors

The management stream uses plaintext gRPC over HTTP/2. Anyone who can
reach the listener can register a connector. Seat invitations carry one-use
credentials in cleartext. Keep the listener on a trusted network and avoid
publishing its port to the internet.

For separate pods, set `--bot-bind 0.0.0.0:20018` on the server and
`--endpoint http://bot-control:20018` on the connector, where `bot-control`
is the internal Service name. The default listener remains loopback only.

Allow the connector to reach both game listeners directly over UDP (LoginApp
on 20016 and BaseApp on 20017 by default). For each listener, Player Sessions
uses the bound IPv4 address and port. With a wildcard bind it selects the
interface facing the connector for the invitation and the interface facing
the LoginApp sender for the BaseApp reply.

Temporary seats bypass the public `--advertised-base` override. This keeps
in-cluster traffic on the direct route. Both listeners must see the same
source IP for the seat because LoginApp binds its one-use ticket to that IP.
If the connector runs on another network, provide routes to both listeners.

## Session lifecycle

1. Open the bidirectional [management stream](../src/bot-protocol/bot.proto).
   Send `Register` first, with a display name of 1–64 UTF-8 bytes after
   trimming and no control characters. `Registered` returns the connector
   session ID used by the dashboard. A reconnect always gets a new ID.
2. On launch, Player Sessions reserves capacity and generates a participant
   ID and a public roster identity for each temporary seat. Public IDs count
   down from the largest exactly representable JavaScript safe integer.
   This keeps adjacent IDs distinct in the native Gameface results table.
   Accounts projects
   the selected tank and loadout from the catalog. No account, password,
   inventory or garage record is created.
3. After arena preparation succeeds, each remote seat receives a `Connect`
   message with an assignment ID, LoginApp endpoint, one-use credentials,
   login public key (PKCS#1 DER when configured) and optional trace parent.
   The server spaces invitations by 160 ms to respect LoginApp limits.
   Each invitation has a 12-second deadline to enable entities. The gateway
   prioritizes earlier reservations among prepared arenas.
4. The [native client](../bots/wot-client/) opens its own UDP socket. LoginApp
   authenticates the invitation and returns an IP-bound, single-use BaseApp
   ticket. The client joins BaseApp and sends `enableEntities`. The gateway
   rechecks the selected garages and starts the prepared arena when every
   temporary session has enabled entities. Temporary sessions enter directly
   as Avatars. Persistent sessions transition from their garage.
5. The client receives the native roster, entity creation and world updates,
   sends `setClientReady`, acknowledges reliable traffic and submits Avatar
   and Vehicle methods over Mercury. Server-side recipients, precision,
   timing and visibility are the same for every driver. Packet contents are
   preserved even when the graphical client would suppress an effect or
   omit an event from its HUD. The controller reads its own received packets
   and resolves maps, models, modules and ammunition locally from the bundle.
6. Leaving the arena affects only that participant. A team with a connected
   combatant stays in play even if everyone playing uses a temporary session.
   Battles decides the result from team survival and the round clock.
7. On return, every entered client receives the native reset. Player Sessions
   keeps a temporary channel and reservation until its reliable queue is
   acknowledged, the client disconnects or two seconds elapse. Only persistent
   sessions have a garage to load.

## Battle packets

Use [`Client::run_native`](../bots/wot-client/src/application.rs) to consume
each accepted Mercury bundle, starting with arena entry. A
[`NativeBundle`](../bots/wot-client/src/native.rs) retains the decrypted
packets, ordered elements, decoded component changes and derived observations.
Each method carries its actual target, exposed slot, name and complete script
arguments. Repeated properties and effects stay in order. A seat learns only
what its own channel receives. Keep each session's stream separate, including
the early bundles that precede assignment of the vehicle entity ID.

The arena identity for the controller is the space ID from
`CreateCellPlayer`. The current Avatar also has a distinct 64-bit arena
cache key. When the round closes, each connected combatant receives its own
[native report](battle-results-wire.md) as a `ResourceHeader` and
`ResourceFragment` packets on stream 100. The connector preserves those
elements, including the final public roster and that seat’s private scores.
Temporary seats have no garage balance to update.

Two optional Avatar actions use that seat's own Mercury channel. A controller
can send `Action::KillCamSimulationData` and observe changes to
`shouldSendKillcamSimulationData` as an Avatar `EntityProperty`. This sets the
preference only. It does not expose a replay or another driver's view.
`Action::ConfirmVehicleSeason` uses the vehicle type from the received roster
and the camouflage season from the public map definition. Match the request
ID to the Avatar's `onCmdResponse` in the native stream. Neither action runs
automatically. The garage service channel (`Account.chatCommandFromClient`)
belongs to permanent accounts and is absent on temporary battle seats.

The controller can send all battle operations handled by the server, including
battle chat, map pings, settings, simultaneous movement inputs and camera
controls. Controllers can also supply the 11 additional [engine elements](../bots/wot-client/src/infrastructure/controls/engine.rs)
that [BaseApp](../src/shared-infrastructure/mercury/src/mercury/app/base/mod.rs)
currently reads and skips. Their contents and send times are caller supplied.
`Action::bundle` preserves command order and sets reliability for the group.
The client automatically enables entities and signals readiness. The connector chooses
when to send gameplay actions. QuickyBaby uses the smaller observation stream
from `Client::run`. Both modes share the receiver, replication and command
encoder. A full local queue waits up to two seconds per item. A stalled or
closed receiver fails that session explicitly. Network position traffic remains
unreliable and may be superseded before Mercury accepts it.

## Cancellation and failures

Send `ConnectFailed` with the assignment ID when a client cannot join.
A failed dashboard assignment rejects the launch with the affected bot row.
Random Battles use a fresh Stationary admission if a remote assignment fails
before entry. An aborted launch invalidates outstanding credentials and
tickets, closes provisional channels and sends `Cancel` for pending remote
assignments. A stale report cannot affect a different reservation.

Losing the management stream removes the connector from discovery. Already
connected drivers continue on their own Mercury channels. A dropped game
channel follows native disconnect handling. A new registration cannot take
over a participant. The stream carries no battle state or gameplay commands.

## Trace propagation

`bot.register` propagates a W3C parent to `player_sessions.bot.register`.
The launch trace reaches `player_sessions.bot.assign`, the invitation and
`bot.connect`. For a failed start, compare the assignment's `output.stage`
with the `client.handshake` spans for `login_app` and `base_app`.
Native game commands start their usual Mercury traces.
Correlate the client and server using battle and entity IDs. Do not append
trace headers to game packets or record passwords, login tickets or key
material in telemetry. See [telemetry](telemetry.md).

## Verification

The [integration tests](testing.md) exercise the native server with Rust
clients. Compare the same seat and actions against a bidirectional capture
from the current EU executable before claiming complete wire fidelity.
Compare decoded methods, payloads, recipient scope, ordering and cadence,
accounting for session-specific identifiers, encryption and timing.
A replay alone cannot establish what the client sent.

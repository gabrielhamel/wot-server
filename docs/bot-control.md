# Bot control

The server listens for gRPC bot connectors on TCP `0.0.0.0:20018`. Set
`--bot-bind` to change the address or port. The listener uses plaintext HTTP/2
and accepts unauthenticated registrations. Keep it on a network reachable only
by intended controllers, or bind it to loopback for a local controller.

## Register and launch

Generate a client from [bot.proto](../src/bot-protocol/bot.proto) and call
`wot.bot.v1.BotConnector/Open` with a bidirectional stream. Send `Register`
first with a display name of 1 to 64 UTF-8 bytes after trimming. Keep the request
and response streams open. The first response, `Registered`, carries the
session ID used by the admin dashboard. Registration is available throughout the
server's lifetime. A reconnect creates a fresh session ID.

In [Admin → Battles](admin.md#launch-a-training-battle), add bots and select
**Stationary** or a connected client in **Behavior**. A single connector can
control multiple tanks across concurrent battles. Each seat starts ready with
its configured vehicle. If a connector disappears between selection and
launch, the launch reports the affected seat. If it disconnects during a
battle, the server clears its held movement and the tanks settle under normal
physics. They stay in the battle with idle controls.

Run the standalone reference controller using the same extracted resource
bundle as the server. The published image includes this bundle. A native
installation looks for `resources/` beside the executable and accepts
`--resource-dir` to select another local copy.

```sh
cargo run --locked -p bot-quickybaby -- --resource-dir /path/to/resources
```

The tool defaults to `http://127.0.0.1:20018` and display name `QuickyBaby`.
Use `--endpoint` and `--name` for a different server or display name.
The server starts with an empty connector list. See the [QuickyBaby guide](../bots/bot-quickybaby/README.md)
for its behavior and startup options.

## Stream messages

Every seat event and command carries `(battle_id, bot_id)`. The battle ID is
the admin launch receipt's ID. The bot ID is the vehicle entity ID in the
battle. Commands can address only seats assigned to the current stream.

| Direction | Message | Behavior |
| --- | --- | --- |
| Server → Connector | `BattleStarted` | Sent per assigned seat at activation. Includes map and variant, bounds and team spawn points, initial round phase and clock, roster and team assignment, own vehicle descriptor and seasonal outfit, installed modules, equipment, consumables, directive, crew size, the artillery class flag, ammunition families and penetration values, gun limits and initial observations. |
| Connector → Server | `Command` | Submit driving, world, strategic or relative aim, hull-relative gun angles, firing, selecting or queuing ammunition, supported manual reload, visible enemy armor inspection, gun marker visibility, or leaving the battle. Request IDs strictly increase per seat. |
| Server → Connector | `CommandResult` | Echoes the request ID. Includes the processing tick when handled by the worker. A repeated or lower ID receives `stale_request`. `fired` acknowledges the shot. Player-visible impact and damage arrive separately. `busy`, `invalid_command`, and `seat_unavailable` can be returned without a tick. |
| Server → Connector | `StateChanged` | Replaces the prior roster, phase, own vehicle status, visible contacts and minimap contacts. |
| Server → Connector | `Poses` | Latest authoritative own and visible vehicle poses and enabled server gun marker. Intermediate poses may be coalesced. |
| Server → Connector | `Combat` | Recipient-visible shots, tracers, hit direction, damage, own device changes and Sixth Sense. |
| Server → Connector | `BattleEnded` | Includes the winner and reason. If the last human departs early, connected bots receive a technical draw. The connector can continue serving its other seats. |
| Server → Connector | `SeatClosed` | A seat ended independently, for example after a successful leave command. |

### Trace propagation

Send a sampled W3C `traceparent` in the gRPC `Open` metadata to join
registration to the connector trace. The metadata applies to the whole
stream. To trace a decision independently, set `Command.traceparent` for that
message. The server uses a valid sampled parent for submission, carries it
through the arena worker, and sets `CommandResult.traceparent` from the
delivery span so the connector can continue the trace on receipt. Missing,
malformed or unsampled context falls back to local tracing without changing
the command result.

Drive holds the last accepted controls until replaced or detached. The server
allows up to 32 connector streams and 32 assigned seats per stream, with
bounded input size, message rates and queues. Bot commands use a queue
separate from native commands. Serialization and network writes run on a dedicated Tokio runtime outside
the simulation worker and game gateway. Slow readers can lose intermediate pose frames. If
ordered deliveries exceed the queue or delivery deadline, the server closes the
affected seat or stream and clears its held controls.

Trusted in-process callers can still list seats and attach to **Stationary**
bots using [`wot_battles::contract::bots`](../src/battles/src/contract.rs).
`run_with_bot_control` supplies the handle when starting the runtime.

## Map alignment and visibility

Use the `map_resource` geometry name to load local resources and `map_id`
to identify the gameplay variant. Positions are metres in `[x, y, z]`, with
`y` up. Angles are radians. Hull yaw is zero facing positive `z` and
increases toward positive `x`. Use Y-X-Z hull rotation order for yaw, pitch and
roll. Gun angles are relative to the hull. Minimap coordinates are rounded to
metres.

The roster follows the native player's current roster rules. Contact poses,
health, minimap updates and combat events use the existing per-viewer spotting
and combat projections. A disappeared contact's last pose and health are
stale. A connector controlling several tanks receives each tank's own view.
The stream identifies the map and its bounds. QuickyBaby uses the corresponding
terrain and collision meshes. Each seat receives reliable `SceneryChanged`
messages containing the remaining HP of damaged map fragments. Match a fragment
by its native destructible ID or placement ID and its part number. Zero HP
means broken, including modules removed by a destruction cascade. The two
ID namespaces can contain the same number.

A newly attached seat receives the current damaged parts in batches of up to
128 per observation. Later updates contain only parts that changed. Seats in
one arena can share this information, taking the lowest reported HP for each
part. Reset the damage history for each new battle. Scenery updates describe
the map and carry no enemy positions.

### Armor inspection and strategic aiming

Send `inspect_vehicle` with a visible living enemy's entity ID to request aim
options for that seat. Zero clears the request. The server acknowledges the
selection through `CommandResult`. Inspecting an unavailable target returns
`target_unavailable`. Check the target pose's `shot_options_evaluated` flag
before treating an empty option list as an assessment. Each option identifies a
world-space point, an equipped shell, its estimated chance of penetrating the
vehicle's damageable armor, and whether the shot can damage a track, vehicle
HP, or both. The chance is conditional on the shot following that path.
Dispersion, target movement and intervening map objects can change the outcome.

The server samples up to twelve face and component points per equipped shell
for a single inspected enemy. It traces the shell's arrival direction against
mounted armor, including intervening screens. It evaluates the same plate and
device rules as a live hit without drawing combat RNG. Penetration probability
uses the configured uniform or truncated normal roll. The track flag represents
a possible device strike at nominal penetration. The hull flag represents a
possible loss of vehicle HP. Unchanged muzzle and target geometry reuse the
seat's previous assessment.

Each equipped shell also reports obstacle damage in HP, whether it can pass
through a destroyed fragment and the penetration loss in millimetres per
fragment. For a shell with positive loss, entry zero in a shot option's
`covered_penetration_chance` gives the estimate after one fragment, entry one
after two, up to the projectile limit of eight. Omitted trailing entries
represent zero probability. With zero loss the unobstructed estimate applies.
Actual continuation also requires destroying each fragment hit.

The loadout's `artillery` flag comes from the game's SPG vehicle tag. QuickyBaby
sends `aim_strategic` for strategic shots, including current enemy minimap contacts
outside draw distance. It obtains the map height for a minimap contact locally.
Only a visible vehicle can supply track condition and armor samples. The pose
also carries the vehicle’s track half-width in metres for clearance checks.

`aim_strategic` takes a world point and a zoom byte (0–255). For an active
SPG seat the server uses the ordinary world-point gun aim and sends the same
point to native followers in a strategic camera sample, timestamped in arena
seconds. QuickyBaby uses zoom byte 40. An observer following that SPG can press
Space to enter its strategic view after the first sample. The camera grants no
additional target observations to the bot. Detaching the controller returns
observers to the follow camera. A non-SPG seat receives
`strategic_aim_unavailable`. The server validates the world point and zoom
before publication.

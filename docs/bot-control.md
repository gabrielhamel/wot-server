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
session ID used to launch battles. Display names are unique among connected
clients, compared exactly after trimming. The server rejects a duplicate with
gRPC `ALREADY_EXISTS` and the message “A bot connector with this display name is
already connected”. After disconnect, the same name can register with a fresh
session ID.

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

[Skill4ltu](../bots/bot-skill4ltu/README.md) is a driving-only connector.
Train its model from the supplied replays, then run
`cargo run --locked -p bot-skill4ltu -- --model .local/skill4ltu.onnx`.
It registers as **Skill4ltu** and uses only the assigned tank's pose history.

## Stream messages

Every seat event and command carries `(battle_id, bot_id)`. The battle ID is
the admin launch receipt's ID. The bot ID is the vehicle entity ID in the
battle. Commands can address only seats assigned to the current stream.

| Direction | Message | Behavior |
| --- | --- | --- |
| Server → Connector | `BattleStarted` | Identifies the selected arena variant, own vehicle, installed fittings and outfit. Includes the public roster, phase, ammunition inventory, initial seat observations and visible scenery destruction. |
| Connector → Server | `Command` | Submit driving, world, strategic or relative aim, hull-relative gun angles, firing, selecting or queuing ammunition, supported manual reload, gun marker visibility, or leaving the battle. Request IDs strictly increase per seat. |
| Server → Connector | `CommandResult` | Echoes the request ID. Includes the processing tick when handled by the worker. A repeated or lower ID receives `stale_request`. `fired` acknowledges the shot. Player-visible impact and damage arrive separately. `busy`, `invalid_command`, and `seat_unavailable` can be returned without a tick. Internal simulation failures produce a generic `unavailable` result. |
| Server → Connector | `StateChanged` | Replaces the prior roster, phase, own vehicle status, visible contacts and minimap contacts. |
| Server → Connector | `Poses` | Player-visible own and contact poses, plus the enabled server gun marker. Intermediate poses may be coalesced. |
| Server → Connector | `SceneryChanged` | Adds native object/part pairs whose destruction this seat can observe. |
| Server → Connector | `Combat` | Recipient-visible shots, tracers, enemy artillery minimap impacts, hit direction, damage, own device changes, Sixth Sense, first-spot credit and spotting-assisted damage. |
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

The server sends the selected native arena type in `map_id`. Resolve the full
ID in the local arena definitions to find the geometry, bounds and spawns for
that gameplay variant. Positions are metres in `[x, y, z]`, with
`y` up. Angles are radians. Hull yaw is zero facing positive `z` and
increases toward positive `x`. Use Y-X-Z hull rotation order for yaw, pitch and
roll. Gun angles are relative to the hull. Minimap coordinates are rounded to
metres. The connector estimates speed and turn rate from successive own poses.
It derives the muzzle from its local mount and pose. The driver's `Avatar.isGunLocked`
gates shooting. `OwnVehicle.fixAngles` holds the current aim while the turret is
fixed. A tank on its side can still aim and shoot when those restrictions are clear.
The driver's `OwnVehicle.drownLevel` exposes shallow-water caution or a deep-water
deadline on the arena clock. The warning clears on surfacing or elimination.
The map and equipped gun geometry supply the information for estimating barrel
immersion locally.

The assignment identifies the seat’s vehicle, equipped modules, equipment,
consumables, directive and seasonal outfit. The connector uses the selected
chassis, turret and gun to load the track width, pivots, muzzle offset and gun
limits. It matches the shell IDs in the live ammunition inventory to the
fitted gun’s shot definitions for range, muzzle velocity and gravity. Effective
range is capped by damage falloff. A seat with an unknown arena or fitted
vehicle stays idle. QuickyBaby skips individual shells it cannot resolve.

The native roster supplies names, teams, assigned combat vehicles and avatar
readiness. A roster death announcement marks the vehicle destroyed even when its
hull retains positive HP after drowning. Readiness stays set after a player disconnects. Observer seats have
no assigned combat vehicle type. On attachment and each native period
announcement, the seat receives the countdown or battle deadline on the arena
tick clock. Later state updates retain that announced timestamp.

An `EnemyArtilleryImpact` combat event carries the opposing SPG shell's
horizontal impact coordinates rounded to metres. It occurs at impact even
outside the tracer’s visibility range. Its native source is the ten-second
minimap dot delivered by `Avatar.enemySPGHit`. Reattaching starts with
subsequent impacts. [Recorded minimap markers](battle-replays.md#artillery-tracer-recipients-and-camera-position)

The `FirstSpot` ribbon identifies the vehicle the seat first detected for its
team. `SpottingAssist` includes the target and the HP credited to the seat.
Both come from its native `Avatar.onBattleEvents` stream, types 0 and 1.
The client’s detection ribbon lists the targets and its radio-assist ribbon
shows the credited damage. Both events are delivered live. A new connection
starts with the current contacts and receives subsequent ribbons.
A destroyed scout at its own wreck can still receive a radio-assist ribbon
from its retained personal sighting. The recipient gate suppresses that
ribbon when an ordinary dead player follows a teammate.
[Spotting replay evidence](battle-replays.md#first-spotting-radio-assistance-and-artillery-draw-distance) ·
[Native ribbon implementations](references/wot-src/sources/res/scripts/client/gui/Scaleform/daapi/view/battle/shared/ribbons_aggregator.py)

A visible contact adds HP, fire status, broken
tracks and an optional `VehicleAppearance`. Its five identifiers select the nation,
vehicle type, chassis, turret and gun model. Battles extracts this projection from
the native vehicle's `publicInfo.compDescr` when the arena starts. Private fittings
stay on the owner's loadout. A minimap contact carries only entity ID, rounded
position and reported HP. A previous sighting becomes stale when the contact disappears.

Hull position and orientation have the precision of the native `VehiclePosition`
frame. Turret yaw and gun pitch are decoded from native `gunAnglesPacked` (10
and 6 bits). The disabled left/right tracks correspond to the same
`publicStateModifiers` the visible native vehicle receives.
[Native vehicle creation](../src/battles/src/infrastructure/wire.rs) ·
[Spotting projection](../src/battles/src/infrastructure/wire/spotting.rs)

Track speeds, relative RPM and gear become available after the corresponding
native driver update on this attachment. The optional server gun marker carries
its current origin and direction. A seat
can observe a tracer’s start position and unit direction when it can see the
shooter. For an artillery shell entering the seat’s draw range during flight,
the start position and direction describe the visible segment. Ricochet origins and projectile endpoints may be outside the seat’s
view and are omitted. Health, device and hit-direction
feedback leave an unseen attacker's optional ID empty. A repeated hit on an
already broken track updates the driver's repair timer. A received damage event
uses zero for an unknown vehicle. The immediate ramming `CriticalHit` event
mirrors native `Avatar.onBattleEvents` types 6 (dealt) and 9 (received).
It carries the number of critical hits, the direction and attack reason 2.
The attacker sees the cue when the target is visible to that seat. The
victim sees zero for an unidentified attacker. The ramming damage log arrives after
one second without another hit from the same opponent in that direction.
It carries the summed HP and hit count. A received group retains zero if
the attacker was unidentified during any of its hits or at delivery.
Reattaching starts a fresh log. [Combat projection](../src/battles/src/infrastructure/bots/observations.rs)

Each seat remembers the native scenery changes it can see. The snapshot's
`destroyed_fragments` and reliable `SceneryChanged.fragments` contain native
object IDs and part numbers from the arena's rendered `AreaDestructibles`
records. The seat must be alive and ready, within draw range, and have a
clear sightline to the part. Terrain, surviving solid geometry and foliage can obscure it. On attachment or approach, bounded scans discover
previously broken parts as they come into view. A break another seat witnessed
does not change this seat's map. An unconfirmed part keeps its catalog durability
in local estimates. [Scenery projection](../src/battles/src/infrastructure/scenery/bot_view.rs)

### Local armor estimates and strategic aiming

QuickyBaby resolves a visible appearance against its packaged client catalog.
It transforms the mounted chassis, hull, turret and gun using the observed pose,
checks candidate track and HP-bearing plates, and estimates what the available
rounds can do at that distance. Movement, dispersion and intervening scenery
still affect the outcome. The controller estimates shot geometry, penetration
and cover damage locally. Battles resolves the eventual shot with the actual
combat state. [Local estimator](../bots/bot-quickybaby/src/domain/armor.rs)

The controller derives its artillery role from the equipped vehicle's stock
client tag. An SPG can aim at a visible enemy or a current minimap contact's
position, using local terrain height for the latter.

`aim_strategic` takes a world point and a zoom byte (0–255). For an active
SPG seat the server uses the ordinary world-point gun aim and sends the same
point to native followers in a strategic camera sample, timestamped in arena
seconds. QuickyBaby uses zoom byte 40. An observer following that SPG can press
Space to enter its strategic view after the first sample. The camera grants no
additional target observations to the bot. Detaching the controller returns
observers to the follow camera. A non-SPG seat receives
`strategic_aim_unavailable`. The server validates the world point and zoom
before publication.

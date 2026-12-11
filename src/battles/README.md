# Battles

The `wot-battles` library publishes its runtime and roster types through `wot_battles::contract`.

Battles owns the live arena from preparation through the departure of the last
participant. It allocates battle IDs, loads arena geometry, spawns vehicles,
advances rounds, resolves vehicle controls and hits, and replicates battle state
to connected players. Active battles and simulation state live in memory.

For Random Battles the launch carries the regular arena mode and battle tier.
Battles admits stock bot vehicles and equipped player vehicles through the
same arena path as Training. Its connector registry reserves each requested
bot seat on a randomly selected controller with available capacity.

[Game Resources](../resources/) loads arena variants, terrain, water and static
collision records. Battles selects launchable variants, builds Rapier colliders
and owns damage, fallen trees and all other per-arena changes. QuickyBaby uses
the same static map reader in its own process.

[Training Rooms](../training-rooms/README.md) owns room discovery,
invitations, membership and team confirmation. Player Sessions delivers room
updates and handles the handoff between the garage and the arena. When the room
is ready, Player Sessions resolves equipped vehicles through Accounts and
submits the map, duration and assigned roster to Battles. A dashboard launch submits
the same Training battle mode and can include bots. Battles
gives bots a vehicle and a roster row and marks them ready. Bots share the
player simulation. Stationary seats start idle. An admin can assign seats to
a connected client through the [gRPC bot contract](../../docs/bot-control.md).
One connector stream can control seats across multiple arenas. Each seat sees a spotted vehicle's rendered components, public track condition and native-precision gun angles. The connector computes its own aim estimates.
The last connected player's departure releases the arena and its bots.

The [Battle mechanics guide](../../docs/battle-mechanics.md) maps the official
game's rules to the current Training implementation and identifies open work.

| Source directory | Responsibilities |
| --- | --- |
| `domain/` | Round timing, phase transitions and typed outcomes, vehicle movement and world contact, aim, ammunition, hit resolution, consumable effects and cooldowns, fire progression, drowning countdowns, direct detection and radio sharing. |
| `application/` | Participant identity, launch inputs, roster eligibility and typed Avatar, vehicle and bot commands and bot observations. |
| `infrastructure/` | In-memory arena and participant lifecycle, bundled arena definitions, terrain and obstacle collision, and native battle payload encoders. The delivery port connects those encoders to the local Mercury adapter. |
| [`chat/`](src/chat) | Chat audience, text, cooldown and history rules, the typed messenger request, and the native codec for chat requests and notifications. |

Callers use [the published contract](src/contract.rs). Player Sessions assigns each
connected participant the identifier of the current session admission and keeps the
mapping to the live Mercury client. The Mercury adapter translates incoming
methods into typed commands and applies outputs from the arena delivery port.
At startup it registers the supported Avatar and Vehicle cell methods and their
argument types with BaseApp. The bundle supplies their wire IDs. A spectator
camera request enters the same dispatch path as vehicle controls. Battles owns
target eligibility, Avatar attachment and the selected tank's HUD and
visibility. Dedicated observer seats can also receive the driver's camera
sample for first-person viewing. A strategic aim command reports the driver's aim decision. If an observer's camera update fails, Battles disconnects that observer and records the delivery failure on the control span.

Mercury decodes Avatar messenger arguments into a typed request before the
battle worker receives it. An invalid channel selector or oversized argument
produces a rejection with the original request ID.
[Decoder](src/chat/infrastructure/decode.rs) · [Request](src/chat/application.rs)

The arena supplies each seat’s team, tactical unit and entry status. The chat
rules use these facts and the global chat setting to determine who can receive
a message. They validate text and enforce separate cooldowns for arena
broadcasts, tactical-unit broadcasts and history requests. Loading seats retain
eligible messages for replay on entry. Entered seats also receive them live.
Each seat retains up to 10 team or global messages and 20 tactical-unit messages.
[Chat rules](src/chat/domain.rs)

The chat encoder prepares histories and live messages for the native client.
The arena delivers them and routes tactical pings to its marker handler.
[Native encoder](src/chat/infrastructure/encode.rs) · [Arena adapter](src/infrastructure/battle_chat.rs)

The runtime holds participant IDs and arena entity IDs. The adapter owns
access to the live BaseApp, including entity creation and packet delivery.
The simulation task in [worker.rs](src/infrastructure/worker.rs) owns live
arena state and the 100 ms tick. A bounded queue carries activation, entry,
Avatar and vehicle commands, and disconnects. A bounded FIFO carries Mercury
deliveries and garage returns to Player Sessions. Position snapshots carry each participant’s visible entities over unreliable UDP. Under output pressure the simulation task drops position
snapshots and waits for space to enqueue ordered deliveries. The gateway
disconnects a participant whose command cannot be queued and retries cleanup
as capacity becomes available.

Player Sessions submits the roster and reserved entity IDs to the dedicated
[preparation task](src/infrastructure/preparation.rs). Battles returns an opaque
preparation ID on acceptance and echoes it with the result. Its bounded request
and result queues are independent of simulation delivery. It validates the
roster and the combined loading, countdown, active and results duration for each
launch. A rejected launch returns a typed reason before Battles allocates an ID.
Once validation succeeds, preparation loads terrain and collision geometry and
builds the client payloads while the gateway handles requests and the simulation
runs existing arenas.
Player Sessions revalidates the room and account snapshots before acknowledging
the launch and passing the prepared arena to the simulation task. Both tasks
share the server process. The gateway assigns native scenery controller IDs
from the same sequence as other arena entities before activation. Each queued
operation retains its originating span.
The gRPC adapter uses per-seat bounded delivery and a dedicated input queue.
Connector sessions and transport encoding run outside the simulation worker.
The Battles bot contract supplies the connector ID type used to validate
dashboard choices and reserve connector seats. HTTP and gRPC carry its
string representation.
The simulation starts the arena clock and increments its active count on
activation. The launch carries the arena's [battle parameters](src/domain/parameters.rs).
The [round model](src/domain/round.rs) decides the outcome from the clock,
surviving teams and the event that triggered the check. The worker applies
impacts and departures in simulation order and publishes the resulting period.
The Battles contract publishes defaults and bounds for dashboard overrides.
Each client requests arena entry independently after its reset. A bounded pool
encodes the Avatar, space and component messages for up to four players at a
time. The simulation completes each entry as its encoding finishes and adds
current vehicle, roster and round state. The Battle ID is allocated
independently of the Training Room ID. When a participant leaves early, Battles
updates the remaining players. At the end of a round, Battles publishes the
outcome through the [round wire adapter](src/infrastructure/wire/round.rs),
which converts it into the native result and period messages. Battles
continues pose and chassis replication while vehicles coast to a
stop. When the results timer expires, the simulation closes the arena and
queues one return for the remaining roster. Each Avatar receives
its player’s customization display preference at entry. Battles selects each
vehicle’s encoded garage outfit using the arena definition’s camouflage season.

[Rapier hull physics](../../docs/battle-mechanics.md#rapier-hull-physics)
owns one rigid-body world per arena. The domain supplies drive demands from
the fitted mobility profile and the terrain sampled under the chassis. The
physics adapter uses mounted track and wheel geometry to resolve grip and solid obstacle climbs, along with planted steering and airborne motion.
A separate collider follows the equipped turret on the same rigid body.
Destroyed combat vehicles retain the same dynamic bodies and can push other
vehicles or fracture map scenery. When one tank supports another, both can take periodic pressure damage. The surviving tank can continue taking world-collision damage from the wreck. A shell stops on a wreck at its current pose.
Battles times hydraulic siege switches and publishes each change to the driver
and to seats that can see the vehicle. Mode-specific hull rotation determines
whether a pivot preserves stationary concealment, binoculars and camouflage nets.
Battles classifies shallow water, deep submersion, side support and roof support.
It applies the mounted gun’s underwater firing check and the client’s side-position
performance factors. For overturned vehicles the arena either tests clearance
for automatic righting or runs the destruction timer selected at launch. If
drowning and overturn expire during the same tick, the hazard rule chooses
the earlier deadline and gives drowning precedence on a tie. Each batch of hazard deaths
or fire deaths reaches the roster before Battles decides the round result for that batch.
[Hazard rule](src/domain/hazards.rs)

The driver receives independent track speeds in the Avatar auxiliary physics
property. Peers receive engine mode and, on compatible chassis, wheel scroll
and steering properties.

Battles uses the equipped gun and chassis factors from Accounts to widen the
dispersion circle as the vehicle moves, traverses or fires. It contracts the
circle over the gun's aiming time. Each accepted shot uses the pre-shot
circle for its launch direction. Disabling Combat RNG centers every shot on
the gun marker.

The simulation advances fired shells alongside 60 Hz vehicle movement.
It sweeps their flight against terrain, current scenery and the equipped
armor meshes. The first reached contact resolves armor, screens, direct-fire
HE, artillery splash and modeled device damage. At contact the simulation
applies HP loss if applicable, sends the outcome and local hit ray, and
replicates penetration marks. The auto-aim lock follows a spotted vehicle's
hull and updates the aiming point before launch. See [projectile
flight](../../docs/battle-mechanics.md#projectile-flight).

The shooter receives damage feedback about visible victims. The bot projection
identifies an attacker to the victim only when that seat can already identify
the other vehicle. A visible muzzle flash identifies the firing vehicle. A
visible tracer carries its segment’s start and unit direction. Artillery tracers
enter the recipient’s 565 m draw sphere during flight. The shooter can be
outside it. Opposing seats also receive the terminal minimap impact marker.
Ramming delivers the native critical-hit cue immediately and groups repeated
HP losses by opponent and direction for the damage log.
[Bot combat observations](src/infrastructure/bots/observations.rs)

Battles projects native scenery destruction to each living seat using draw range and
sightlines to the rendered part. The initial snapshot and subsequent updates
identify the native object and part. [Bot control](../../docs/bot-control.md#map-alignment-and-visibility)

| Term | Meaning |
| --- | --- |
| Bot | A combat tank and roster entry with idle controls or a connector assignment. It shares player tank physics, combat and spotting rules. |
| Bot connector | One live gRPC registration with a display name and a session ID. It receives seat events and issues commands for the seats assigned to it. |
| Battle | A live match on one arena with an assigned roster and round clock. |
| Arena | The shared space where the battle runs, identified by its geometry and gameplay variant. |
| Participant | A connected player assigned to a team with a combat or observer vehicle. |
| Tactical unit | A group of players assigned within one team at arena launch. Members share the native squad chat channel. |
| Participant ID | Gateway-local admission generation used to route battle inputs and deliveries to one specific session. A new login gets a new ID. |
| Round | The progression through loading, countdown, active battle and results. |
| Battle parameters | The validated round timing and simulation settings carried at launch and used for one arena. |
| Loadout | The equipped vehicle descriptor, health, crew size, ammunition, locked outfit and base performance at launch. |
| Armor plate | A projectile collision surface with a material that specifies thickness, damage factor and applicable angle rules. |
| Ramming | A closing vehicle impact that can damage live tanks, modules and crew. Wrecks keep their mass and participate in impacts. Allied contacts use the friendly fire setting. See the [ramming model](../../docs/ramming.md). |
| Vehicle pressure | The load one vehicle bears while supporting another. Battles integrates contact impulses and applies the loss to each live tank at the configured interval. |
| Engine compartment | A module collision region from authored geometry or a volume estimated from the mounted hull’s exhaust hardpoints. |
| Vehicle fire | Attributed damage over time after eligible engine damage or fuel tank destruction. The arena replicates ignition, HP loss and cleanup. |
| Direct spot | One living observer’s detection of an enemy through proximity or an unblocked sight ray. |
| Radio link | A direct pair of living allies with working radios who are separated by at most their combined signal range. Each shares its own sightings with the other. |
| Damage sticker | A persistent penetration mark replicated on the struck vehicle when the shell defines one. |
| Scene impact | The first projectile contact with terrain or a placed obstacle, reported with its effect material and any native references to fragments broken on impact. |
| Scenery controller | A native `AreaDestructibles` entity that publishes broken objects and tree falls for one map chunk. Its state belongs to one arena. |

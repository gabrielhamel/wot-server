# Battle replay research

Use official-client recordings to measure client-visible behavior before
implementing or tuning a battle mechanic. A replay stores timestamped playback
records from one client's perspective, including entity updates and local
playback state. The decompiled client's
[BattleReplay.py](references/wot-src/sources/res/scripts/client/BattleReplay.py)
sets replay state directly for gun marker parameters, control mode and arena
period. A replay provides no guarantee of complete client-to-server commands,
UDP framing, full map visibility or server simulation state. Use a matching
bidirectional capture to establish input messages and wire formats. The pinned
Toolkit's [capture player](references/wg-toolkit-rs/wg-toolkit-wot/src/replay.rs)
and [drive comparison](references/wg-toolkit-rs/wg-toolkit-wot/src/base/physics/drive_replay.rs)
read the Toolkit's own proxy format.

## Random Battle entry on 9 December 2026

The local EU client on `v.2.4.2.1 #1011` logged a Random Battle on
`105_germany` at 17:00. The executable SHA-256 was
`0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`.
The space loaded in 7.438 s. At 17:00:39.544, the dog-tag marker callback
raised an exception looking up a component during `Avatar.setClientReady`.
The stack passes through `Avatar.__startVehicleVisual` and
`DogTagsController.__addDogTagMarker`. The same exception occurred on
Siegfried Line and Ensk.

The client's `replays/replay_last_battle.wotreplay` had SHA-256
`babc4c98a5d98ea285938986ea834ea0b4b2a5e5cd1564f80ee9e57ba011eb35`.
It had zero metadata blocks. For offline inspection with `cargo wot-replay`,
a working copy supplied one empty JSON object in the header and preserved
the encrypted playback stream. All 32,912 type `0x0A` position records had
45-byte payloads and a playback clock of 0.000 s. The wall-clock timings
above come from `game.log`.

| Inflated offset | Recorded pose |
| --- | --- |
| 8280 | Avatar 1810354523 rides Vehicle 1810354524 at local (0, 0, 0). All 2,057 Avatar poses have that parent and local offset. |
| 8964 | Vehicle 1810354524 is unparented at world (−401.024, 0, 176.662) m. The stream also contains positions for 14 other vehicles. |

The [EU3 Prokhorovka sample](#strv-103b-siege-transitions) shows the same
coordinate convention at offsets 14451 and 14508. The Avatar is within
0.000004 m of its parent's local origin and the Vehicle is at world
(1.652, 7.257, −471.675) m.

The client sets its ready flag before iterating the visible vehicles. It
starts each visual and raises the vehicle-entered event before updating the
matrix providers. The marker callback reads both the background and engraving
from `Vehicle.dogTag`. An exception there interrupts the loop before the
ready RPC, minimap position refresh and Avatar-ready event. This accounts
for an on-screen tank at spawn while the minimap and camera still use the
origin. The minimap follows the own-vehicle matrix and sniper aiming uses
the stabilised vehicle matrix. [Avatar startup](references/wot-src/sources/res/scripts/client/Avatar.py),
[dog-tag marker lookup](references/wot-src/sources/res/scripts/client/gui/battle_control/controllers/dog_tags_ctrl.py),
[minimap matrices](references/wot-src/sources/res/scripts/client/gui/battle_control/matrix_factory.py)
and [gun aiming matrices](references/wot-src/sources/res/scripts/client/AvatarInputHandler/AimingSystems/__init__.py).

The installed dog-tag catalog selects background 66 and engraving 300 for a
starting tag. The Toolkit capture also supplies these components in both
the selected and default tags. Its engraving has grade 9. The catalog grades
that engraving by account age. The server sends starter progress and grade
zero for all seats. [Toolkit Vehicle creation](references/wg-toolkit-rs/wg-toolkit-wot/src/base/battle/vehicle.rs)
and [client catalog](references/wot-src/sources/res/scripts/item_defs/dog_tags/dog_tags.xml).

## Inspect a capture

The repository includes raw Random Battle samples under
`docs/replay-samples/`, including the [Mines spotting sample](#mines-visibility-lifecycle-from-2026-11-27).
For additional captures, download an individual replay
from the [Wotlytics replay archive](https://wotlytics.com/replays/) or copy a
recording from the official client's `replays/` directory. Save working
downloads in the checkout's ignored `.local/replays/` directory. Track
provenance, hashes and selected decoded observations in this guide. Raw files
include player metadata and can include chat.

```sh
mkdir -p .local/replays
cargo wot-replay summary docs/replay-samples/wotlytics-1344.wotreplay
cargo wot-replay positions docs/replay-samples/wotlytics-1344.wotreplay > .local/replays/wotlytics-1344.positions.jsonl
```

Use `positions FILE --entity ENTITY_ID` to select a trajectory. The first JSON
block's `vehicles` roster contains the entity IDs as object keys in the
sampled files. To find the recorder, match `playerName` to the roster entry and
use its `avatarSessionID`. The header's `playerID` is an account ID.

The offline [Rust tool](../tools/wot-replay/src/replay.rs) reads length-prefixed
JSON blocks, decodes the Blowfish stream with previous-plaintext XOR chaining
and inflates the zlib stream. It checks advertised lengths, enforces file and
stream size bounds, and reads each record as little-endian
`payload length (u32), type (u32), replay clock in seconds (f32), payload`.
`summary` inventories records by type and payload size. `positions` decodes
type `0x0A` with a 45-byte payload and reports the record header's offset in
the inflated stream. Other payloads, including embedded pickle, stay opaque.

The [Wotto packet research](https://intelliagent.gitlab.io/wotto-wiki/packets/packet0a/)
documented the position layout on an earlier recording and identified a parser
implementation that reads the adjacent error vector as position.
[`wot_replay_parser`](https://github.com/rajesh-rahul/wot-battle-results-parser)
offers a general packet stream and typed events whose layouts depend on client
version. The repository tool verifies the sampled shape and uses the offsets
confirmed below.

## Native battle chat, commands and minimap markers

Two EU Random Battle replays use the same XML label as the registered client,
`v.2.4.2.1 #1011`. Its executable SHA-256 was
`0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`.

| Replay | SHA-256 | Observations from the recorder's seat |
| --- | --- | --- |
| [Ruinberg download](https://wotlytics.com/api/v1/replays/1806/download/) · [retained sample](replay-samples/wotlytics-1806.wotreplay) | `a68562e3cdf457db3a69d50a86f9dd880c56140eafb0511c0bbba9e27473101f` | Action 19 opens arena chat at 0.000 s (offset 97970). At 3.210 s action 79 places four countdown waypoints. The map's first standard-mode `PrebattleMarker` and the replay agree on the location name and all twelve position bytes at 133399. At 33.105 s action 74 removes the four markers. |
| [Lakeville download](https://wotlytics.com/api/v1/replays/1809/download/) · [retained sample](replay-samples/wotlytics-1809.wotreplay) | `f210beda9b2bb4d88b1b60c4122b23450a8d9d65f68232c7dfe60979ba973819` | Actions 19 and 127 arrive at 0.000 s (70315 and 70509). Action 127 carries unit type 1, the native squad channel. At 18.705 s action 29 places a player's attention marker with ID 6 at (−381.39, 14.69, 158.67), offset 274889. At 106 s the recorder sees green team text (1312688). |
| [Westfield download](https://wotlytics.com/api/v1/replays/1657/download/) · [retained sample](replay-samples/wotlytics-1657.wotreplay) | `d630a2768ae95d138386a88219da85c03c8fe02d9d6f92a79979abc93824e92c` | This EU3 recording carries the earlier XML label `v.2.4.2.0 #1007`. Of its 37 rendered chat lines, 34 have an orange message body and three have a green body. At 22.620 s (273652) both the sender and the UTF-8 message body use the tactical-unit color `#FFC364`. |

Replay type `0x31` stores a length-prefixed callback name followed by a
length-prefixed pickle. `bw_chat2.onActionReceived` carries the action,
request correlation and native argument dictionary. For a player ping,
`int64Arg1` identifies the sender vehicle. For a countdown waypoint it
contains the arena unique ID. In Ruinberg, SPG action 38 places a marker at
(−40.96, 4.45, 45.31) at 247.415 s. The same player repeats the ping at
264.215 s with identical coordinates. Its marker ID advances from 9 to 10.
At 347.415 s action 36 marks base 16. Action 30 at 347.715 s references the
same base and carries the command name `ATTACK_BASE`. In the extracted
`08_ruinberg.xml`, standard battle has one base per team (IDs 16 and 32).
Its reversed assault variant has two team-one bases (17 and 18), and
encounter has a single neutral control point (0). The native minimap uses
the selected variant's point numbers to construct these IDs.
[Arena point numbering](references/wot-src/sources/res/scripts/client/gui/battle_control/arena_visitor.py) ·
[Minimap base markers](references/wot-src/sources/res/scripts/client/gui/Scaleform/daapi/view/battle/classic/minimap.py)

Replay type `0x23` records the rendered chat line with its byte length and
a trailing byte. On Ruinberg the ally's typed message at 141.125 s uses
`#80D63A` for both sender and body. The recorder's outgoing team message
at 253.715 s uses `#FFC364` for the sender and green for the body.
The registered graphical client also displayed the quick requests for help
and supporting fire, followed by the ally's typed message, in the team feed.
[Quick commands on the HUD](replay-samples/wotlytics-1806-quick-chat.jpg) ·
[Typed team chat on the HUD](replay-samples/wotlytics-1806-team-chat.jpg)

```sh
cargo wot-replay records docs/replay-samples/wotlytics-1806.wotreplay 133399 3324927 3474178 4262426 4265567 2040664
cargo wot-replay records docs/replay-samples/wotlytics-1809.wotreplay 70315 70509 274889 1312688
cargo wot-replay records docs/replay-samples/wotlytics-1657.wotreplay 273652
```

These recordings show delivery to one player. The outgoing method and its
dictionary layout come from the Avatar messenger definition and client send
paths. The [multi-peer reproduction](../tests/support/battle_chat_flow.rs)
exercises both directions through the server and checks who receives team,
tactical-unit and global messages. [Messenger provider](references/wot-src/sources/res/scripts/client/messenger/proto/bw_chat2/provider.py) ·
[Battle command serialization](references/wot-src/sources/res/scripts/client/messenger/proto/bw_chat2/battle_chat_cmd.py)

## Position record observed in the sample corpus

Offsets are relative to the start of the payload. Keep unknown fields and
entity relationships raw until a controlled capture establishes their meaning.

| Offset | Field | Encoding |
| ---: | --- | --- |
| 0 | Entity ID, which may match a roster entry | `u32` |
| 4 | Parent vehicle ID. Most entities are unparented. The Avatar normally rides the recorder’s vehicle and can attach to a followed tank after death. See the [spectator recordings](#postmortem-target-switches-on-munich-glacier-and-pilsen) | `u32` |
| 8 | Position X, Y, Z. X/Z are the map plane and Y is vertical on the sampled roster trajectories | Three `f32` values |
| 20 | Position error X, Y, Z, inferred from the small values and the historical [BigWorld movement filter](references/BigWorld-Engine-14.4.1/programming/bigworld/lib/connection/movement_filter.hpp) | Three `f32` values |
| 32 | Yaw, pitch, roll in radians | Three `f32` values |
| 44 | Raw flags observed as 0 or 1 | `u8` |

In replay 1344 an off-roster entity had the recorder vehicle as its secondary
ID and a zero position at clock 0. Use roster IDs and check the secondary ID
when selecting world-space vehicle trajectories. A roster entry can have no
position samples. The recorded interval measures replay cadence, which may
differ from server simulation or wire cadence.

## Shots through cover, layered armor and a long ricochet

Two public EU1 Random Battle recordings from 2026-12-03 have the same XML label
as the registered installation, `v.2.4.2.1 #1011`. Its `WorldOfTanks.exe`
SHA-256 was `0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`.
The downloads record a T29's view in each battle.

| Map | Download and retained replay | SHA-256 | Playback records |
| --- | --- | --- | ---: |
| Ruinberg | [1806 download](https://wotlytics.com/api/v1/replays/1806/download/) · [sample](replay-samples/wotlytics-1806.wotreplay) | `a68562e3cdf457db3a69d50a86f9dd880c56140eafb0511c0bbba9e27473101f` | 109,422 |
| Overlord | [1808 download](https://wotlytics.com/api/v1/replays/1808/download/) · [sample](replay-samples/wotlytics-1808.wotreplay) | `26ba5890ade61be35279b24b465b0a4e2fecb888f773651ac67c0031563af53c` | 117,408 |

**Ricochet from a Panther turret into stone.** At 77.930 s on Ruinberg, Avatar
method 37 shows the T21's 76 mm APCR shot 8694106. Method 28 stops it at
(25.626, 3.774, 53.141). At 78.030 s the Panther's method 10 reports a turret
contact and zero damage. At 78.130 s method 37 starts a reflected tracer for
the same shooter and shot, with 466.315 m of its original 720 m left. Method
67 ends it on stone (effect material 2) at (5.284, 6.976, 59.578), 21.575 m
from the bounce. The archive's ten-caliber figure would allow a 76 mm shot
only 0.76 m. The recorder observed both vehicles. Shooter and victim HUD
messages for this incident are outside that viewpoint.

**Piercing cover followed by a hull block.** At 328.215 s on Ruinberg, method
37 shows the Cromwell's 75 mm AP shot 9109850. Its trajectory intersects metal
fragile object `0x7d7e0039` at 126.38 m. The Black Prince is about 53 m farther
along the path. Method 28 stops the same tracer at the hull. Method 10 reports
hull effect 3, zero damage. The type-`0x24` change to the chunk's
`AreaDestructibles` entity at 328.315 s ends in `00 39 01`, the matching fragile
index and shot-destruction flag. The entity's creation at offset 24300 places
it in chunk `0x7d7e`. [Chunk and fragment decoding](references/wot-src/sources/res/scripts/common/DestructiblesCache.py)

**Piercing cover followed by hull damage.** At 405.645 s on Overlord, a Panther's
75 mm AP shot 16155011 intersects fragile object `0x80820024` at 112.72 m.
The target Panther is about 21 m beyond it. The chunk entity, created at
offset 888483, gets a type-`0x24` update ending in `00 24 01`. The vehicle's
method 10 identifies the same attacker, one hull point and 128 damage. Method
4 confirms 274 → 146 HP. Each of these cover incidents has one launch and one
vehicle tracer stop. The destruction property identifies the object and cause.
Attribution to the particular shell comes from matching time and trajectory.

**Screen, armor and device feedback on one target.** The Ruinberg recorder fires
90 mm APCR shot 8878426 at the Ju-To at 153.825 s. Its private method 54 returns
one target with flags `0x00100550`, covering the direct projectile, pierced
screen, pierced main armor and pierced and damaged device. The Ju-To's public
method 10 carries two turret points, effects 0 and 6. Its health callback reports
529 → 295 HP. The flags establish the combined outcome. The recording does
not identify the exact device or either plate's private penetration roll.
[Hit codes and flags](references/wot-src/sources/res/scripts/common/constants.py)

With 12:58 on the battle clock, the native replay HUD shows 234 damage
caused and one critical hit to the Ju-To. Its target marker shows 295/1300 HP.
[T29 gunner's replay view](replay-samples/wotlytics-1806-ju-to-hit.jpg)

The Cliff shooter in [1707](#friendly-hits-and-artillery-stun-in-eu-random-battles)
provides a second layered example. At 473.530 s its method 54 (offset 5943243)
reports `0x00100150` for the T49. Method 10 (5943761) has a gun point with
effect 0 and a turret point with effect 4. The shot deals 448 HP.

**A device stops a projectile.** Two EU `v.2.4.2.1 #1011` recordings contain
the shooter's `DEVICE_NOT_PIERCED_BY_PROJECTILE` bit (`0x200`).

- At 110.610 s, method 54 at 2021830 contains ten results on the FV4005.
  The last is `0x00100240`, a pierced screen and a device stop. The FV4005's
  method 10 at 2023725 shows a hull point with effect 0, then a chassis point
  with effect 3 and zero damage. SHA-256
  `96aa67f584725dcfdcb59b2fe00b255f8459d75f93478ec2a19842626eecbfbb`.
  [EU replay 1748](https://wotlytics.com/api/v1/replays/1748/download/)
- At 309.015 s, method 54 at 4811185 reports one Tiger-Maus with
  `0x00100710`. The projectile penetrated main armor, pierced and damaged
  a device, and stopped at a device. Method 10 at 4811741 reports one
  turret point with effect 5 and 432 HP. The impact identifies the vehicle
  part and leaves the individual devices unnamed. SHA-256
  `ac612c50c09997ba2c9a97032306aa9c830cb27e590f247bedb09e1e03557c86`.
  [EU replay 1776](https://wotlytics.com/api/v1/replays/1776/download/)

**Hitting a wreck.** In Overlord the T29 hits the destroyed Jagdpanzer at
166.560 s. Its private method 54 (2241450) returns `0x00100012`, a direct
projectile, main-armor penetration and an already-dead target. Method 10
(2241955) has a hull point with effect 0 in both the segment and parameters
and zero HP loss. At 298.460 s the dead VK 45.03 receives a chassis point,
also effect 0, while the result includes a pierced device (4053364 and
4054212). The [Redshire recording](#friendly-hits-and-artillery-stun-in-eu-random-battles)
also has a blocked wreck hit at 615.925 s with result `0x00100022` (6148161).
The server resolves wreck armor for these callbacks and stops the shot. A hit
cannot injure the dead crew, change HP, or score the kill again.

**Receiving artillery splash.** In Ruinberg a scene explosion at 176.825 s
(2496105) accompanies a type-`0x37` victim direction event (2496295) with
158 HP, a damaged track (`0x10`), the HE flag set and the blocked flag clear.
The directional yaw of −2.429 radians is within 0.01 radians of the horizontal
incoming shell direction. The subsequent Avatar battle event (2496457)
reports the same 158 HP. With 12:35 on the battle clock, the T29's native
HUD names the G.W. Panther on the 158-damage direction indicator. Its log
shows HE damage and one critical hit, and the module message identifies the
right track. [T29 victim's replay view](replay-samples/wotlytics-1806-t29-splash.jpg)

Use the inflated record-header offsets below to inspect the raw records. The
`records` command prints offset, playback seconds, type and hex payload. For
type `0x08` the first three little-endian `u32` values are the receiving entity,
exposed method and argument size. Method 37 carries muzzle position, velocity,
gravity and range starting at argument bytes 16, 28, 40 and 44. Method 28
carries shot ID and endpoint. Method 67 also carries the effect material.
[Avatar method definitions](references/wot-src/sources/res/scripts/entity_defs/Avatar.def)

```sh
cargo wot-replay records docs/replay-samples/wotlytics-1806.wotreplay 1124793 1126525 1127731 1128249 1128323
cargo wot-replay records docs/replay-samples/wotlytics-1806.wotreplay 4079140 4080118 4080435 4081003
cargo wot-replay records docs/replay-samples/wotlytics-1808.wotreplay 5085858 5085932 5086086 5086252 5086336
cargo wot-replay records docs/replay-samples/wotlytics-1806.wotreplay 2200070 2200144 2200184 2200874 2200974
```

The [reproduction tests](../src/battles/src/infrastructure/projectile_tests/flight/replay_shots.rs)
send a normal shoot command at the recorded muzzle position, velocity and
gravity using the extracted map geometry. For the ricochet they reconstruct
the local plate normal from both tracer directions and check that the stone
endpoint and remaining tracer range agree within 0.1 m. For the cover shots
they use the recorded fragile and hull locations, a controlled plate and
fixed penetration and damage. They check destruction, tracer continuity,
the struck player's blocked or damaging indicator, and final HP. These tests
reproduce the geometry and recipient outcomes with known inputs. Neither
replay supplies authoritative RNG or a simultaneous capture from both seats.

### What a second impact means

| First contact | What can happen next | Verification |
| --- | --- | --- |
| Ricochet from the outside of a tank | The same shot can strike scenery, another part of that tank, or a second tank. | The Ruinberg replay ends on stone. Controlled shots hit a hull after a turret bounce, hit a turret after a hull bounce, and damage a second vehicle 15 m beyond the bounce. [Ricochet tests](../src/battles/src/infrastructure/projectile_tests.rs) |
| Screen, gun or track without main armor behind it | The shot can carry the remaining penetration into the next vehicle. If it also encounters main armor on the first vehicle, that armor decides its outcome. | Two vehicles in line receive one launch and one terminal tracer stop. The front tank's screen permits a second hull hit. Replacing the screen with a penetrated main plate leaves the rear tank at full health. [Flight tests](../src/battles/src/infrastructure/projectile_tests/flight.rs) |
| Screen or gun followed by a hull or turret | One target can receive several component-local impacts and one hull damage charge. | The Cliff and Ruinberg recordings have two contact points. The shooter, driver, visible witness and player outside visibility have recipient-specific assertions. [Client feedback tests](../src/battles/src/infrastructure/projectile_tests/flight/hit_feedback.rs) |
| Destructible cover | A round that breaks eligible cover and retains enough penetration can reach the tank behind it. | The Ruinberg tank blocks the shot and the Overlord tank loses 128 HP. Controlled tests also cover two successive fragments and shells that stop at cover. [Recorded trajectories](../src/battles/src/infrastructure/projectile_tests/flight/replay_shots.rs) |

Wargaming's PC rules end the projectile inside a penetrated main hull. Internal
device strikes and a reflected shell reaching another tank account for different
kinds of secondary contact. [Wargaming PC armor penetration](https://wargaming.net/support/en/products/wot/article/10220/)

## Artillery tracer recipients and camera position

A recorder can receive the enemy artillery minimap marker without receiving
the tracer. Two completed EU battles on `v.2.4.2.1 #1011` expose the
difference. The second JSON block's `vehicles[entity][0].shots` counts fired
rounds. The inflated stream identifies the source of each non-ricochet Avatar
method 37. Neither recording contains an anonymous method 37. These counts
measure delivery to the recorded connection. Whether the client draws visible
pixels also depends on the camera and projectile effects.

| Recorder and source | Fired | Launches received | Other evidence on that connection |
| --- | ---: | ---: | --- |
| [Overlord T29](replay-samples/wotlytics-1808.wotreplay), enemy SU-14-1 | 4 | 2 | Shot `0xef8183` at 120.660 s (1621529) and `0xf53983` at 321.155 s (4297355). The other two impact markers at 202.260 and 245.860 s (2777565, 3359592) are approximately 953 m from the recorder's hull. |
| Overlord T29, allied G.W. Panther | 14 | 12 | The recorder survived with 476 HP. |
| [Pilsen replay 1772](https://wotlytics.com/api/v1/replays/1772/download/), enemy M44 | 6 | 0 | All six impacts produce markers, 831–1,127 m from the recorder. The first is at 84.085 s (1030979), the last at 341.285 s (3181652). |
| Pilsen Jagdpanzer, allied M44 | 9 | 9 | The recorder survived with 800 HP. The Czech map is identified as `114_czech` in the header. |

The [retained Pilsen recording](replay-samples/wotlytics-1772.wotreplay) has 120,683 inflated records and SHA-256
`ef8dfb504a6e128032b34a37e14af22a93d634333b6ef632be4929b5ecc669aa`.
Method 23 carries only the impact's world `VECTOR3`. In [Ruinberg](replay-samples/wotlytics-1806.wotreplay)
at 176.825 s, the position in method 23 (2496170) agrees within a centimetre
with the scene explosion immediately before it (2496105). The client forwards
`enemySPGHit` to the minimap controller. [Avatar handler](references/wot-src/sources/res/scripts/client/Avatar.py#L943)

**Impact markers across shell types and camera modes.** The Concept 1B’s
Himmelsdorf recording contains 122,752 records on EU `v.2.4.2.1 #1011`,
SHA-256 `29b8d456f56dd5fc59ca8cb696e4bb7124033cd501149b13260608bb048a0109`.
The enemy M53/M55's 203 mm AP tracers (method 37, kind 2, offsets 2300730
and 3720743) lead to both kinds of terminal contact.

| Time | Recorded impact | Enemy artillery minimap marker |
| --- | --- | --- |
| 134.310 s | Vehicle stop at 2322417, followed by the LPT-67's method 10 at 2323507 | Method 23 at 2322457, (268.250, 46.648, 67.416) |
| 196.110 s | Scene impact at 3739255 | Method 23 at 3739320, (279.765, 52.948, 15.654) |

Each marker contains just three float32 coordinates. The vehicle marker matches the stop byte for byte. The scene marker differs from its explosion by one float32 unit on Z (less than 0.000001 m).
The 212A in Prokhorovka 1770 receives 13 matched enemy HE markers in
artillery trajectory view, including nine vehicle stops and four scene
impacts. In Glacier 1706 the destroyed SU-100M1 still receives enemy HE
scene markers at 816.465 s and 890.085 s in postmortem view. The client
draws each enabled marker as a separate dot for ten seconds. An opposing
recipient outside tracer range can receive the dot alone.
[Himmelsdorf sample](replay-samples/wotlytics-1799.wotreplay) ·
[Wotlytics source](https://wotlytics.com/api/v1/replays/1799/download/) ·
[Minimap controller](references/wot-src/sources/res/scripts/client/gui/Scaleform/daapi/view/battle/shared/minimap/plugins.py#L1520) ·
[Wargaming SPG changes](https://worldoftanks.com/en/news/updates/update-1-13-spg-changes/)

**Terminal effects.** Across the sampled current-build connections, 196 of 225
enemy method-23 markers had both a matching transmitted trajectory and a
stop or explosion at that position. The remaining 29 had neither. For the
150, 155 and 203 mm shell effects unique to SPGs in these recordings, all
75 allied and 66 enemy method-67 scene explosions had a preceding launch
with the same shot ID. On Overlord, eight of the allied G.W. Panther's 12
transmitted tracers ended in method 67 and four in method 28. No other scene
explosion carried its 150 mm effect pair (44, 5). A recipient can receive a
terminal outside the current draw radius after seeing a tracer. Of the 258
identified SPG scene explosions, 34 were over 565 m away when delivered,
as were 19 of 170 vehicle stops. In [Steppes 1743](https://wotlytics.com/api/v1/replays/1743/download/),
the method-37 launch at 5152137 ends in method 67 at 5165838 (594.400 s),
947.5 m from the recorder's witness. The observations do not isolate
a camera move as the sole cause of crossing that distance.

The Himmelsdorf regression launches both rounds from the recorded visible
tracer positions and velocities against the extracted map, with a controlled
plate for the vehicle shot. It advances the usual 100 ms battle clock.
Both minimap markers land within 0.1 m of the recorded coordinates and agree
with the simulated stop or scene explosion. [Replay regression](../src/battles/src/infrastructure/projectile_tests/flight/artillery_impacts.rs)

**Source visibility and launch position.** Track vehicle creation (type
`0x05`) and removal (`0x04`) separately from the roster. In the Ruinberg T29
recording, 12 launches from enemy SPGs with no current vehicle entity carry
their real roster IDs. The advertised point on the trajectory for shot
`0x008be95a` (382.915 s, 4656218) is 598 m from the T29, about 147° from
the horizontal direction to its last recorded gun marker in sniper mode.
This excludes a 445 m or 25° launcher-position cutoff for this shot. The
gun marker describes the aim direction. The playback record leaves the exact visible pixel
rectangle unmeasured.

The Ruinberg regression reconstructs the muzzle for this M44 round by stepping
back 100 ms from method 37. The replay itself supplies the later reference
point (381.050, 20.999, −128.922), velocity (−336.738, 73.617, 62.663) m/s
and gravity 95.966 m/s². Using the last T29 position (4655211) as the
witness, the firing command on the Ruinberg map reproduces the incoming
point and velocity within 0.02 m and 0.02 m/s, and the advertised 9,964.884 m
remaining range within 0.05 m. The shooter and recipient receive the same
shot ID. [Replay regression](../src/battles/src/infrastructure/projectile_tests/flight/artillery_tracers.rs)

All 12 launches from these hidden enemy SPGs have roughly 35–38 m spent out
of 10,000 m, consistent with one 100 ms step at their transmitted speed.
Five modeled allied SPG launches have the full 10,000 m and a start 2.1–3.3 m
from the latest hull position. In [Abbey 1787](https://wotlytics.com/api/v1/replays/1787/download/),
the same hidden FV304 also fires shots with 23 or 45 m already spent at
roughly 220 m/s, including launches within 230 m of the recorder. The
measurements support hiding the immediate origin. They do not determine the
server's displacement distribution. Wargaming describes a randomly displaced
visual start at least 10 m down the SPG trajectory. [Update 1.13](https://worldoftanks.com/en/news/updates/update-1-13-spg-changes/)

**Entry during flight.** For a reproducible distance check, select identified
SPG launches in arcade or sniper mode (last type `0x1b`), with remaining
range between 8,500 and 9,850 m from Wotlytics samples 1740, 1743, 1746,
1764, 1780, 1791, 1799, 1808, 1817 and 1819. Compare the method 37 start
to the recorder's most recent type `0x0a` vehicle position. All 69 start
points are 566.46–598.98 m from that position in three dimensions. Advancing
the transmitted velocity for 0.1 s and subtracting half the transmitted
gravity times `0.1²` vertically gives 530.46–564.55 m. The data support
sending the start of the step that enters the 565 m radius. The shooter ID,
shot ID, shell effects, shell kind and caliber remain in the 50-byte method
37 even when this happens well after firing. Its position, velocity and
remaining range describe that point in flight.

**Detached artillery cameras.** In [Glacier 1684](replay-samples/wotlytics-1684.wotreplay)
the M12's own shooting method at 97.125 s (1288458) precedes its tracer
at 97.825 s (1292851). The latter starts 328.5 m from the hull and has
9,670.18 m remaining. A detached Avatar position record has parent zero.
Using the most recent such position for Avatar `560219314`, all 13 strategic
launches with 150–1,500 m already spent cross 565 m in the next 100 ms.
At 404.400 s the tracer (4710326) goes from 599.8 to 559.3 m from the
Avatar position (4709538). The same points are 608.0 and 568.4 m from the
gun marker and 328.6 and 368.7 m from the hull.

The [Prokhorovka 212A replay](https://wotlytics.com/api/v1/replays/1770/download/)
on EU `v.2.4.2.1 #1011` records artillery trajectory view (`arty`). It has
156,276 inflated records and SHA-256
`862405e343ef8e3bb9072d1ba8bba267cb4bf613de6d269d7aec3fae192d6ad0`.
At 211.180 s, the shooter's own 203 mm HE tracer `0x01f3a8aa` (2559860)
starts 323.6 m from the hull, with 9,675.99 m remaining. Its next step
moves from 575.0 to 544.7 m from the detached Avatar (2558793). Nineteen
of the 20 trajectory-view launches selected by the same range window cross
the radius. One starts inside it at 68.785 s during a view change. The
header reports 16 shots from the recorder, all 16 have launch records.
[Retained replay](replay-samples/wotlytics-1770.wotreplay) ·
[Strategic camera movement](references/wot-src/sources/res/scripts/client/AvatarInputHandler/DynamicCameras/StrategicCamera.py#L136) ·
[Artillery camera movement](references/wot-src/sources/res/scripts/client/AvatarInputHandler/DynamicCameras/ArtyCamera.py#L173)

The registered EU client also played the Prokhorovka recording. At 13:47 on
the battle clock, the 212A’s trajectory view shows a bright shell trail
descending into the target area. Its first 203 mm HE launch (102.185 s,
offset 1354453) and vehicle stop (103.785 s, offset 1372785) carry shot ID
`0x01eef8aa`. This image verifies rendering for this shot and camera.
[Native replay frame](replay-samples/wotlytics-1770-artillery-tracer.jpg)

## Friendly hits and artillery stun in EU Random Battles

The four official-client recordings in the table identify both vehicles'
teams in the roster. They report battle type 1, gameplay `ctf`, XML label `v.2.4.2.0 #1007` and executable label `2.4.2.0`. The registered
research installation currently reports `v.2.4.2.1 #1011` and executable SHA-256
`0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`.
Wargaming documents team-damage protection for Random Battles. A recording carries
no per-battle admin switch value. [EU release notes](https://worldoftanks.eu/en/content/docs/release_notes/Release-Notes-1-6/)

| Download | Map and viewpoint | Replay SHA-256 |
| --- | --- | --- |
| [1674](https://wotlytics.com/api/v1/replays/1674/download/) | Siegfried Line, O-Ni receiving a teammate’s shot | `41ee68c93ff605a558c27a4be1ab2da33119c4b5a39b847d4e599da9bae27f38` |
| [1664](https://wotlytics.com/api/v1/replays/1664/download/) | Pilsen, Jagdpanzer E 100 observing one enemy hit another enemy | `fb95b070dd2663cf58d2f192774873f9ebb8daf6ca314c540918be5545b19086` |
| [1684](https://wotlytics.com/api/v1/replays/1684/download/) ([retained sample](replay-samples/wotlytics-1684.wotreplay)) | Glacier, M12 firing a stunning HE shell | `dce4903efedf270dde1c4363ee6c6ac1c2fdcb1fe27647925175352cb052311e` |
| [1707](https://wotlytics.com/api/v1/replays/1707/download/) | Cliff, Manticore shooting a living teammate | `a52e2d151bee725f274351cc646c7cdaec4df9188f87c0248a4e407f70f47219` |

`cargo wot-replay summary` inventories each recording. The following
offsets refer to headers in the inflated stream. Type `0x08` contains
the receiving entity, method index and argument length as three
little-endian `u32` values. Type `0x07` uses that layout for properties.
Each Vehicle method 10 hit point carries a network ID, packed segment and
packed parameters. The segment's low byte selects the visual effect and
the next byte selects the vehicle part. [Hit-point decoder](references/wot-src/sources/res/scripts/client/VehicleEffects.py)

- **Friendly direct hit from the shooter’s seat.** In 1707 (EU1,
  188,554 records), the recording team 1 Manticore `4618946` fires
  105 mm AP at the team 1 BZT-70 `4618921`. At 138.940 s Avatar
  `4618951` gets method 37 at 2228005 (shot `0x00b088bc`, kind 2,
  ricochet byte 0), method 28 at 2228079 (stop for the same shot), and
  method 54 at 2228119. Its ten argument bytes
  `01 a9 7a 46 00 60 01 10 00 00` identify the ally, flags
  `0x00100160` and gun 0. The flags record a direct projectile, a
  pierced screen, a pierced device and resisted main armor. The
  ricochet and kill bits are clear. At 2228597 the ally's method 10
  reports no HP damage. It carries a chassis segment (effect 0, params
  `0x00041a20`) and a hull segment (effect 1, params `0x00041a22`).
  No reflected tracer with this shot ID appears in the recording.
  At 162.945 s the BZT-70 takes enemy fire, falling from 2,420 to
  1,857 HP. These observed flags describe this combination of parts.
  The replay does not establish a universal mask for friendly contact.
- **Friendly direct hit from the victim’s seat.** In 1674, team 2 T20
  `544474118` fires 76 mm AP (tracer kind 2, shot `0x0658b130`) at
  378.120 s, offset 6339571. Its tracer stops beside the team 2 O-Ni
  `544474124` at 378.225 s, offset 6341165. Vehicle method 10 at
  6341547 reports two static segments, `0x0d50330842000000` and
  `0x171bc11110850101`. The chassis and hull have segment effects
  0 and 1 (intermediate ricochet), and parameters `0x0002f820` and
  `0x0002f822`. Hull hit type 2 denotes final ricochet. The callback
  reports 0 damage and damage factor 0. No reflected tracer follows within 0.475 s.
  Component record `0x37` at 6341294 gives the O-Ni a blocked hit
  indicator with yaw −0.667677 rad, attacker `544474118`, nominal
  damage 160, critical mask 0, HE false and reason 0. No blocked-damage
  event 5 names this attacker from 376–380 s. HP callbacks at 6341698
  and 6341821 name a different tank and reason 2 (ramming). The
  victim's POV supplies no shooter-side shot-result flags.
- **Friendly direct hits from a third viewpoint.** In 1664, team 2 Ares
  `557107902` fires 90 mm AP into live team 2 Ashigaru `557107918`.
  Tracers `0x098bc184` and `0x098bd184` end at offsets 4321589
  and 4325248. The respective impact callbacks at 4323501 (372.310 s)
  and 4326495 (372.510 s) both report 0 damage. The first targets
  turret part 2 with segment `0x8668f63e81fd0203` (effect 3) and
  parameters `0x00038424`. The second targets hull part 1 with
  `0x9ecae474eaff0102` (effect 2) and `0x00038422`. The first
  segment's effect and the parameters' low nibble differ. The recorder
  received neither player's private HUD.
- **Friendly SPG splash from the shooter's seat.** In 1684, team 1 M12
  `560188862` launches 155 mm HE (tracer kind 1, shot `0x0c7b9a31`)
  at 404.400 s, offset 4710326. At 405.800 s Avatar method 67
  explodes that shot at (−68.52, 1.79, 445.52), offset 4722061.
  The last recorded position of allied Vz. 44-1 `560188861` is 8.33 m
  from that point. Shooter method 54 at 4722018 contains
  `0x00600000` for the ally (external explosion and stun started) and
  `0x0063e000` for enemy `560188869`, both gun 0. Allied Vehicle
  property 23 at 4722750 sets `stunInfo` to server time 321406.325.
  The enemy loses 151 HP at 4722453. The ally has no HP loss
  attributed to the M12. A subsequent health callback at 406.100 s
  identifies the ally itself with reason 3. That death cuts short the
  observed stun. [Hit flags](references/wot-src/sources/res/scripts/common/constants.py)
- **Direct SPG impact and stun in the same recording.** In 1684 at
  187.620 s, the M12 fires shot `0x0c775a31` at enemy `560188871`
  (Avatar method 37, offset 2455238). At 188.820 s, method 28 stops
  the tracer at 2470192. Method 54 at 2470232 returns one entry for the
  victim, flags `0x0050a020`, gun 0. This sets direct projectile
  (`0x00100000`), stun started (`0x00400000`) and armor/device flags
  (`0x0000a020`). The external-explosion bit `0x00200000` is clear.
  Vehicle method 10 at 2470415 reports 17 damage with hull segment effects
  3 and 4. Property 23 at 2470489 sets the stun deadline and method 4
  at 2470547 reports 2000 → 1983 HP, attributed to the M12. The
  405.800 s ally splash above instead has external explosion and stun
  in one result, `0x00600000`.
- **Shooter callback order.** Across Wotlytics samples 1522, 1525, 1526,
  1541, 1567, 1676, 1684 and 1727 (EU builds `#993` and `#1007`),
  shooter results with splash or stun flags
  were compared with the same shooter's shell or vehicle effects at the same
  replay clock. All 22 matching tracer stops preceded the result. All 22 scene
  explosions, 21 matching direct vehicle effects and 17 matching splash vehicle
  effects followed it. In the B-C 155 58 [sample 1526](https://wotlytics.com/api/v1/replays/1526/download/)
  (`v.2.4.1.1 #993`, SHA-256 `7540d86adc05501a018c860debfb653484b1d130863d0867afc16a196fb9fec3`),
  the ground hit at 417.555 s gives method 54 at 3835149, method 67 at
  3835183 and vehicle method 7 at 3835362. The direct hit at 757.350 s
  gives method 28 at 5453794, method 54 at 5453834 and vehicle method 10
  at 5454540. These comparisons describe packet order on the shooter's connection.

A separate recording distinguishes a friendly wreck. At 490.33 s in EU
[Redshire 1701](https://wotlytics.com/api/v1/replays/1701/download/)
(`v.2.4.2.0 #1007`, SHA-256
`9b6b405e70f2f8253a6be601b659cb94c2947f74007a549cd5552dcc5e0efe0c`),
the recorder’s shot `0x09783b11` reaches its own team’s destroyed AMX 67
Imbattable. Vehicle method 10 at offset 5259456 reports zero damage.
Shooter method 54 at 5259832 includes `0x00100112`, with both the
direct-projectile and already-dead bits set. This callback at 490.430 s
contains seven results for the recorder’s successive autocannon rounds
against two vehicles. Its single-result wreck hit at 615.925 s instead gives
method 54 at 6148161 before method 10 at 6148605, as do the two
[Overlord wreck hits](#shots-through-cover-layered-armor-and-a-long-ricochet).
The recordings establish that distinct rounds can share a callback. The
server currently groups targets from one explosion. The native boundary for
batching separate rounds is unresolved. The client skips the ally-hit message
for results with the already-dead bit.
[Client result handler](references/wot-src/sources/res/scripts/client/Avatar.py#L1476)

These captures establish zero-damage vehicle feedback on a protected ally
and an incoming blocked indicator for one AP hit. The Cliff shooter
received an ordinary direct shot result identifying its living teammate. The M12 capture
establishes that team HP protection permits a stunning shell's blast to
stun a teammate. Wargaming also documents an exception for HE shells
striking an allied gun barrel. The four recordings do not isolate that
geometry. [Wargaming’s description of allied shell interactions](https://worldoftanks.eu/fr/news/general-news/1-6-team-damage/)

## Munich obstacle stalls from 2026-11-29

The Mac LAN client recorded the Char Mle. 75 on `17_munchen` at 21:06:03.
The working copy is `.local/replays/latest-obstacle-2026-11-29.wotreplay`,
SHA-256 `9bb67c5ea5365d48aa36dfaa0ec2080b10362c871c346f0ebcd0caba00d6b3a4`.
The replay identifies EU `v.2.4.2.0 #1007`. The installed executable SHA-256
is `0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`.

Vehicle `1353059176` remains nearly stationary around
(-125.315, -0.170, -140.327) at replay time 40.325 s (type `0x0A`, 45 bytes,
offset 130343) and around (-95.985, -0.170, -112.679) at 100.320 s (offset
321311). The [Munich fixture](../src/battles/src/infrastructure/physics/tests/munich.rs)
recreates both locations with the extracted terrain, scenery, and Char Mle. 75
track geometry, then applies forward drive from rest. In the original solver,
both tracks remain supported, but the box-shaped hull contacts the ramp while
the rounded leading ends still sit clear. The climb probe rediscovers the foot
of the incline and finds too little rise. Sampling the approaching incline up
to one suspension stroke ahead gives the leading tracks enough support to start
ascending. The final fixture verifies forward and upward progress at both stops.
The replay records poses, and the fixture supplies controlled input.

## Munich EBR spin from 2026-11-29

The latest Mac LAN recording at 21:57:45 shows a Panhard EBR 105 on
`17_munchen`. The working copy is
`.local/replays/ebr-obstacle-2026-11-29.wotreplay`, SHA-256
`5b78f7182d9de3f86ed9c9cc0635faafb86fff272b758dc191e40dfaa5d70428`.
The replay reports EU `v.2.4.2.0 #1007`. The installed executable identity
matches the Munich obstacle capture above.

At 130.200 s a type `0x06` AreaDestructibles update adds one fallen tree
(inflated offset 463956). Vehicle `1472661595` yaws from −0.61 to −1.16 rad
between 130.300 and 130.400 s, when it is travelling horizontally at about
17.1 m/s (type `0x0A`, offsets 464167 and 464569). Unwrapping the yaw from
130.200 to 132.800 s gives 9.11 rad of rotation, about 522°. The last pose
in that interval is at offset 473658. The replay establishes the timing
of the tree fall and the hull motion. It does not identify the impulses or
the player's exact inputs.

The first change adjusted tyre grip using a flat-ground fixture seeded after
the impact. The [native retest below](#munich-ebr-debris-impact-retest-from-2026-11-29)
exposed the velocity change while debris was breaking.

## Munich EBR debris impact retest from 2026-11-29

The Mac LAN client recorded the EBR 105 on `17_munchen` at 22:10:31.
The working copy is `.local/replays/ebr-latest.wotreplay`, SHA-256
`dc88ba282b3e4d76a46df4a37fb1612e0364f70af6e5cec55819dd353ee3b1e7`.
The client build and executable match the previous Munich EBR capture.

Type `0x06` updates add destroyed fragments at 31.010 and 31.210 s
(inflated offsets 113606 and 114277). Vehicle `1578700254` then travels
about 15.4 m/s at 31.310 s and 21.9 m/s at 31.410 s while its hull turns
1.25 rad in a tenth of a second (type `0x0A`, offsets 114517 and 114919).

The [Munich debris fixture](../src/battles/src/infrastructure/physics/tests/munich.rs)
uses the recorded approach at 30.810 s, extracted Munich scenery and EBR
collision shapes, and an approximate loadout and drive command. It reproduces
the kick inside the server's post-solve fracture handling. The old impulse
refund added up to 5.99 m/s and the fixture reached 7.08 rad/s of yaw. After
keeping the solved collision response, the fixture records no speed gain
from fracture handling and peaks at 0.67 rad/s. A fresh native pass through
the debris is pending.

## Munich light fragile props from 2026-11-29

The EBR 105 recording at 22:18:09 on WoT Server Mac LAN was saved as
`.local/replays/ebr-small-obstacles.wotreplay`, SHA-256
`5b90021c910bbca5855303c2a0e88b632b325b6730c84e5c4618f9534e88cd9d`.
The client build and executable match the earlier Munich recordings. Type
`0x06` updates identify the damaged fragiles. The map's `WGDE` placements
and collision resource paths identify the props.

| Replay clock and inflated offset | Prop breakage | Nearby motion |
| --- | --- | --- |
| 18.105 s, 61024 | Small sandbag end `0x7e7d017b` | The EBR drops from 11.65 to 5.01 m/s by 18.205 s. |
| 20.505 s, 70412 | Town box `0x7e7d00ba` | Speed drops from 6.83 to 0.87 m/s by 20.705 s. |
| 34.400 s, 124171 | Park fence sections `0x7e7e004a`, `0x7e7e0089`, `0x7e7e008e` | Speed drops from 14.87 to 2.85 m/s by 34.500 s at pose offset 124411. |
| 39.200 s, 142425 | Brick fence tiles `0x7e7e002d` and `0x7e7e0129` | Speed drops from 14.31 to 3.70 m/s by 39.400 s. |

The authored fragile durability is 1 for the sandbags, boxes and park fence
and 10 for the brick fence. The [Munich fixture](../src/battles/src/infrastructure/physics/tests/munich.rs)
recreates the 34.200 s approach using the extracted EBR and Carro collision
shapes. Both vehicles break three fragile props. The minimum forward speeds
are 14.73 m/s from a 14.7 m/s approach for the EBR and 10.00 m/s from a
10 m/s approach for the Carro. The existing curb and solid-wall fixture
continues to exercise physical contacts.

## Munich Carro rubble recovery from 2026-11-29

The Mac LAN client recorded the Carro 45 t on `17_munchen` at 21:13:06.
The working copy is `.local/replays/latest-rubble-2026-11-29.wotreplay`
with SHA-256 `8107866e47d479818a8617982f6825416a71842d595e25319b70929cc48bd267`.
The replay and installed executable use the EU build identified in the previous
Munich capture. Vehicle `1387528469` stays near (-141.434, 1.027, -144.183)
with about 0.54 rad of roll and 0.18 rad of pitch. The type `0x0A` record at
90.715 s and offset 301530 contains this pose.

The resource-backed fixture uses the recorded pose and extracted Munich
geometry. The Carro assets supply 220 hull triangles, 2,753 chassis triangles,
and 460 turret triangles. Rapier derives separate convex hull and track pieces
and attaches a convex turret at the authored pivot. With drive-through
fragiles enabled, the metal road poles at this pose break and the hull
settles onto the rubble below. The fixture applies right steer followed by
reverse drive and returns to level ground. A separate 45 cm
curb is crossed in forward and reverse from a 5 m/s start, with a minimum
tested speed above 4.6 m/s. A 2 m wall stops the tank.

## Abbey track break capture from 2026-11-29

The installed client's latest completed recording was copied from
`replays/replay_last_battle.wotreplay` into
`.local/replays/track-break-last-2026-11-29.wotreplay`.
Its SHA-256 is
`f5055eb1608bc39b2308596d2e0be7a178bd294365b711f20ec31367917247b9`.
The header labels the battle 20:55:17, Abbey (`19_monastery`), Carro 45 t,
EU `v.2.4.2.0 #1007`. The installed executable SHA-256 is
`0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`.

The recorder's vehicle is `1877079920`. At 92.325 s, type `0x08`
method 4 at stream offset 327945 reports its HP changing from 1900 to
1608, attributed to vehicle `1877079923`. The reciprocal health update
is at 328199. This is the collision associated with the user's reported
track break. The decoded positions show 3.75 m travel by 93.025 s and
another 20.54 m by 98.025 s. It still travels 4.85 m between 98.025 and
99.025 s. The position records use the 45-byte layout documented above.
Replay positions establish continued motion, while the precise module state
and command timing need correlation with the native callbacks or server trace.

The server's `Tank::drive_demand` returned an empty demand for an immobilized
vehicle, suppressing braking along with engine power. Broken tracks now
request the existing service-brake deceleration and steering stop, while
retaining ground contact, gravity and collision forces. The moving-track
regression covers forward and reverse momentum and existing grade holding.

## Malinovka gun emplacement from 2026-12-04

The EU client recorded the AMX 30 on `Local Mac` at 15:18:52 Paris time,
map `02_malinovka`, vehicle entity `1867624425`. The client XML label is
`v.2.4.2.1 #1011`. The executable reports `2.4.2.0` and has SHA-256
`0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`.
The local working copy is `.local/replays/malinovka-2026-12-04-1518.wotreplay`
with SHA-256 `8ecc9c5848b90f986cabe86eada0c20652d4e569e7849752eb3e6d6675f33ea9`.

The 45-byte type-`0x0a` position records at inflated offsets 155550 and
155951 show the tank approaching at 17.8 m/s. At 46.815 s, the
AreaDestructibles property record at offset 156304 reports a contact fracture
of material kind 74 on chunk-local object 2. At 46.915 s the tank is at
`(-231.71, 9.59, -8.81)` (offset 156540), recoils on the next sample, and
continues to move around the same obstacle until it reverses away.

The matching `WGDE` object `0x7c7e0002` uses
`hd_mle_UNI_204_AreaForGun_02.havok`. Its two vehicle-only helpers
`s_wall_1` and `s_wall_2` have Havok material kinds 73 and 74. The old
extractor used the numeric suffix as a zero-based module slot. That assigned
`s_wall_1` to kind 74 and left `s_wall_2` permanently solid after kind 74 broke.
The [extractor](../tools/wot-extract/src/infrastructure/obstacles/destructibles.rs)
now uses the authored material kind for helper ownership.
The ramp has material kind 108 and remains independent. Re-extract the
client resources to apply the corrected module assignments.

## Malinovka Training capture from 2026-11-29

The EU client recorded the Carro da Combattimento 45 t on `WoT Server Public`
at 11:38:21 Paris time. The client label is `v.2.4.2.0 #1007`, map
`02_malinovka`, entity `868169312`, replay SHA-256
`5af9c365ae6564debcfbe9144f33e67274be1628de6a1a3132b6463e98c98ed9`, and
executable SHA-256 `0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`.
The local working copy is `.local/replays/latest-training-2026-11-29.wotreplay`.
The 45-byte type-`0x0a` position records give 1,404 distinct timestamps for
the recorder. Carro collision extents and mobility data come from the
extracted client bundle. The server traces give the actual drive bitmask.

| Evidence | Observation |
| --- | --- |
| Replay 12.04–20.04 s, inflated offsets 50006–79934 | The hull gained about 13 mm on X with essentially constant heading. |
| Server trace `d83c252f759660558f7c7968cf4524e7` | The server accepted forward-only input. Both tracks were planted. The signed drive speed remained about −0.003 m/s across consecutive ticks. |
| Replay 22.04–24.04 s, offsets 87180–95194, server trace `6abb4da58efbdabe6d270819eaf4eae` | The accepted mask was forward plus left. The tank changed heading and accelerated. |
| Replay 92.05–134.04 s, offsets 362127–514222, server trace `62663c433e3929366926e82ce9926788` | The hull stayed near 165° of left roll while creeping. A countdown started, cleared 0.6 s later, and restarted 7.8 s after the clear. The server restored the upright pose 15 s after the second start. |

The [Malinovka regression](../src/battles/src/infrastructure/rapier_scenarios/acceptance/malinovka.rs)
uses the recorded spawn and heading, approximates the Carro's loadout, and
seeds 0.003 m/s of backward motion before sending forward input.

## Westfield Training rollover from 2026-11-28

The installed client's `replay_last_battle.wotreplay` recorded a Skorpion
on `WoT Server Public` at 19:56 Paris time. The client label is
`v.2.4.2.0 #1007`, map `23_westfeld`, entity `962917940`, SHA-256
`a08eb7cf86517f982b80368e2a4a28aefe888afde8a51d982b214f4553d9215a`.
A local working copy is `.local/replays/westfield-training-2026-11-28-1956.wotreplay`.
The 45-byte type-`0x0a` records give 635 distinct world-space timestamps for
the recorder. The server build and battle tuning are unknown.

| Replay clock | Inflated offset | Observation |
| ---: | ---: | --- |
| 53.01 s | 285548 | The hull rolled 24.8° left with a pitch of −0.24°. Centred horizontal displacement gave about 41 m/s along its heading. |
| 54.01 s | 288818 | Roll reached 89.7° left. The hull origin had risen from 42.60 m to 44.43 m. |
| 63.01 s | 318289 | The vehicle was almost stationary with 86.1° of left roll. The recording ends 0.4 s later. |

This capture grounds the speed and attitude used in the high-speed handling
regression. The replay ends too early to measure a recovery countdown. It
does not identify which wheels carried load or the collision that started the roll.

The [Westfield regression](../src/battles/src/infrastructure/rapier_scenarios/acceptance/westfield.rs)
starts a test chassis at the recorded 52.01 s map position and heading,
settles its suspension, then seeds the measured velocity. With an approximate
steering input, it kept both tracks planted for all 120 physics steps through
54.01 s and ended within 10 m of the recorded horizontal position. The test
checks handling on this stretch of road using a synthetic loadout.

## El Halluf Training capture from 2026-11-27

The development server's El Halluf Training battle at 12:20:36 Paris time
was recorded by the EU client as `replay_last_battle.wotreplay`, XML label
`v.2.4.2.0 #1007`, SHA-256
`83614ce511d985ad72712a4987aa191e50dd427b6730d3b396f780fa0154af2f`.
The AMX 30 has 480 type-`0x0a`, 45-byte vehicle position records with
419 distinct timestamps. Speeds below use a centred 200 ms difference
projected onto the middle sample's horizontal heading and right axis.

| Time | Observation |
| --- | --- |
| 16.02 s | During a left turn, the AMX 30 moved at 11.03 m/s forwards and 1.82 m/s to its right. At the centre of the hull, the extracted terrain had a 2.3° grade. Position offset 55913. |
| 22.52 s | On the downhill approach under forward-only input, an `AreaDestructibles` property update at offset 78360 added object 36 to `fallenTrees` in chunk `0x8181`. The older tree catalog placed its contact proxy at (217.73, 54.59, 237.37). The hull descended throughout the contact and changed heading by about 17° between 22.32 and 23.02 s. Position offsets 77548, 78236 and 80066. |
| 35.12 s | The hull first rolled beyond 90° on a later descent. The terrain beneath its centre had steepened from 3° at 32.02 s to 53° here. |

The recording documents handling on the development server. The fresh
`#1007` extraction from [Latest client E2E](https://github.com/gabrielhamel/wot-server/actions/runs/46123717246)
keeps `0x81810024` in `foliage.bin` and excludes it from the verified tree
catalog. The [Rapier driving scenarios](battle-mechanics.md#rapier-hull-physics)
use the recorded approach to check that the bush no longer falls. They use
verified tree `0x80810014` at (179.89, 53.72, 271.80) for the downhill
tree impact check.

## Widepark Training capture from 2026-11-23

User-supplied `damage_physics.wotreplay` records a Standard Training battle
on `17_munchen` at 19:11:52 on EU1. The replay reports `v.2.4.1.1 #993` from
XML and `2.4.1.0` from the executable. The raw file SHA-256 is
`1dbb7aff7ac43d78e76f17a937fb636113301aa2e86dfbfa071d3e8c4f8386c4`.
The locally extracted client reports the same XML label with executable
SHA-256 `fc80a8fcd804dba1ce54482d87950f4cbe31b3742eefd0c3de03dc28e941af7c`.
Inspect with `cargo wot-replay summary` and `cargo wot-replay positions`.
The stream contains 6,860 type-`0x0a`, 45-byte position records.

| Observation | Replay evidence |
| --- | --- |
| Leopard 1 stops on the approach to the railway stock | Entity `3654511` advances about 1.02 m in the map plane from 55.82 to 55.92 s, then about 0.19 m over the next 100 ms. At 56.02–56.32 s its X/Z stays within 1 cm of `(124.93, -35.65)`. Position record offsets are 216981, 217513, 218098 and 219657. |
| TKS z n.k.m. 20 mm turns nearly in place | Entity `3654510` changes yaw by 0.298 rad over 128.12–128.62 s with 0.036 m of net X/Z translation. Position record offsets are 559962 and 562241. The player reported a wall fracture during pivoting. The position records establish the motion and do not identify the fracture or server force. |

The extracted map places the nearest flat carriage at approximately
`(126.26, 8.49, -41.51)` in world X/Y/Z, with `WGDE` chunk `0x807e` and
local index `46`. Its asset is `hd_rw_UNI_004_Carriage_01.havok`. Its intact
shootable body is distinct from the vehicle-only `s_wall_0` helper. A hull
sweep using the recorded position and yaw confirms contact with that
carriage at the stop. Training keeps the authored vehicle wall after
the visual body breaks so the same approach stays blocked. The replay
does not establish how the native server treats the helper after damage.


## Widepark LAN pivot capture from 2026-11-23

User-supplied `replay_last_battle.wotreplay` records a Widepark Training match
on the development server at 19:41:02. The replay reports the EU client
`v.2.4.1.1 #993`, executable label `2.4.1.0`, and contains 4,812 type-`0x0a`
position records with 45-byte payloads. The raw SHA-256 is
`26de01f6666bb95641eb7a83c5de424905160d250a5d82a071136be2d74e1d36`.

The recording AMX 30 B, entity `1963090098`, is at
`(246.39528, 7.99810, -33.58478)` with yaw `0.756306` rad at 132.91 s.
This is position record offset 476216. The position remains fixed during
the surrounding turn samples. The replay records state updates for the
destruction controller centered at `(254.28, 0, -48.61)`. Its cumulative
fragile-object list adds fence index `46` at 127.91 s and index `40` at
129.51 s. Index `45` appears at 137.01 s at stream offset 491130.
The position records do not establish how long the steering key was held.

With the two earlier breaks applied to the arena, the recorded hull pose
and a 0.04 rad turn increase horizontal overlap with fence panel `45`
in WGDE chunk `0x817e`. The previous code compared the footprint's global
reach along a single normal and could reject this corner contact before
applying scenery damage. The bundle-backed regression verifies that the
per-triangle test selects the panel and clears the contact after fracture.


## EU capture evidence from 2026-11-21

All four recordings report `v.2.4.1.1 #993` from XML and `2.4.1.0` from the
executable. The installed EU client reported the same XML label and an
executable SHA-256 of
`fc80a8fcd804dba1ce54482d87950f4cbe31b3742eefd0c3de03dc28e941af7c`.
The recordings contain version labels, so executable identity is available
only for the local client. The launcher update check could not verify the
installation because it is managed by Wargaming Game Center. [EU release history](https://worldoftanks.eu/en/content/docs/release_notes/)

All four recordings report `battleType: 1` (Random Battle) and
`gameplayID: "ctf"` (Standard). Replays 1344 and 1345 are tracked as
[Prokhorovka](replay-samples/wotlytics-1344.wotreplay) and
[Karelia](replay-samples/wotlytics-1345.wotreplay). Save the other linked files
as `.local/replays/wotlytics-<id>.wotreplay`. All position records in these
captures used the 45-byte layout.

| Replay and download | Battle date | Map and recorder vehicle | Records / position records | Raw file SHA-256 |
| --- | --- | --- | ---: | --- |
| [1343](https://wotlytics.com/replays/cav-mod-71-oooompf-el-halluf-1343/) [Download](https://wotlytics.com/api/v1/replays/1343/download/) | 2026-11-20 | El Halluf, CAV mod. 71 | 133,549 / 63,183 | `6510c4bb459525834190a44941fafa57d1a0be375ce43248b42d04fc1b66869f` |
| [1344](https://wotlytics.com/replays/lt-432-alexgogogo2-prokhorovka-1344/) [Download](https://wotlytics.com/api/v1/replays/1344/download/) | 2026-11-20 | Prokhorovka, LT-432 | 153,939 / 65,105 | `149642699bac91fcaf5b4f848032feb8843b6f0173df754ea3e51c76c8c9fa21` |
| [1345](https://wotlytics.com/replays/sfac-105-mastershadowsoul-karelia-1345/) [Download](https://wotlytics.com/api/v1/replays/1345/download/) | 2026-11-20 | Karelia, SFAC 105 | 139,801 / 69,391 | `7e0cff323bc8313658c3b64a8d42f81861aeeb9f258345d6d6db5d2a113bb948` |
| [1356](https://wotlytics.com/replays/elc-even-90-theblackfoxjumpinthebox-prokhorovka-1356/) [Download](https://wotlytics.com/api/v1/replays/1356/download/) | 2026-11-21 | Prokhorovka, ELC EVEN 90 | 103,219 / 56,541 | `e43d0196e97e7c1fb3e8ce00d5f7c32376c80cb51ebc9b39992f48291eaf98d8` |

The recording vehicle in replay 1344 is entity `553323838`. Its 9,116
position records have a median interval of about 100 ms. These three records
show the LT-432 moving about 24.8 m horizontally over two replay seconds.
All three have secondary ID 0, a zero position error vector and flags 1.
An independent OpenSSL Blowfish and Python zlib decode reproduced the position
count and these three payloads.

| Replay clock (s) | Stream byte offset | Position X, Y, Z (m) | Yaw, pitch, roll (rad) |
| ---: | ---: | --- | --- |
| 36.04 | 479184 | 67.257, 5.041, −414.699 | −0.9790, 0.0132, −0.0025 |
| 37.04 | 493645 | 56.337, 5.020, −410.146 | −1.3354, −0.0045, 0.0011 |
| 38.04 | 508379 | 43.647, 5.488, −407.109 | −1.3363, −0.0739, −0.0058 |

Taking the 11 distinct type-`0x0a` positions from 36.04 through 37.04 s,
the LT-432 changed heading by 20.42° and covered 11.83 m in the map plane.
The largest absolute hull roll was 0.903° at 36.34 s (stream offset 483511).
This provides a reference for a powered turn at road speed. Suspension loads
and individual track contacts are absent from these position records.

To reproduce this window:

```sh
cargo wot-replay positions docs/replay-samples/wotlytics-1344.wotreplay --entity 553323838 |
  jq -c 'select(.clock_seconds == 36.04 or .clock_seconds == 37.04 or .clock_seconds == 38.04)'
```

For new mechanics, record the capture hash, client label, battle mode, entity
and clock range, record type and payload shape. Compare several observations
and check the matching client definitions. Use a controlled client session to
vary one input at a time when inferring command semantics, timing or physics.

## Battle position cadence

Use `cargo wot-replay positions` to select type-`0x0a` records for roster
vehicles with secondary ID zero. Group by entity and remove repeated
timestamps before calculating intervals. The local comparison uses the
[Tundra Training capture](#direction-indicator-in-the-2026-11-22-training-room-capture)
from WoT Server Public.

| Capture | Recorder vehicle | Distinct recorder timestamps | Median recorder interval | Median intervals for other observed vehicles | Other-vehicle intervals of 190–210 ms |
| --- | ---: | ---: | ---: | --- | ---: |
| EU 1344, Prokhorovka | 553323838 | 9,058 | 100 ms | 29 at 100 ms | 11.9% |
| EU 1345, Karelia | 543436810 | 7,127 | 100 ms | 24 at 100 ms, 1 at 200 ms | 22.8% |
| WoT Server Public Training, Tundra | 1925198086 | 2,482 | 100 ms | 3 at 100 ms | 0% |

Both EU replays show 100 ms as the usual recorder cadence, with more gaps
in the other vehicles' position streams. The reason for individual gaps
cannot be determined from playback records. The
[battle simulation](../src/battles/src/infrastructure/mod.rs) produces a
snapshot for each 100 ms tick. Each recipient receives their own pose and every
visible vehicle pose, including parked vehicles.
[Mercury](../src/shared-infrastructure/mercury/src/mercury/app/base/mod.rs) packs
the clock, Avatar pose and selected vehicle poses into one unreliable bundle.
The gateway encodes each recipient's positions and applies channel sequencing,
pending ACKs and encryption. The archived
Battle Mechanics page gives historical intervals for spotting checks and
flags them as outdated after 9.16. It gives no position replication or ACK
frequency. A bidirectional wire capture is needed to compare datagram
counts, bytes, ACK timing and retransmissions.
[Archived Battle Mechanics](https://web.archive.org/web/20250303052442/https://wiki.wargaming.net/en/Battle_Mechanics#Rate_of_Visibility_Checks)

## Historical parked vehicle cadence experiments from 2026-11-26

An initial native client experiment on WoT Server Mac LAN used a 500 ms
parked refresh for all recipients, including their own hull, with one player
and two Leopard 1 bots. The EU client reported
`v.2.4.2.0 #1000` and the launcher identified game build `2.4.2.5524`.
The launched `win64/WorldOfTanks.exe` SHA-256 was
`0547c40d8f55bb94437ba54603ddb7cec0075aca1a0d5a51cf181f1e044496f5`.
The working replay `.local/parked-poses-500ms.wotreplay` has SHA-256
`4f1a6eaf805f3eecf6cc86b1a7828d89a2f2aee5544f08e66a568c06ec5352a5`.

Use `cargo wot-replay positions` and remove duplicate timestamps for each
entity. The 45-byte type-`0x0a` records give a median interval of 100 ms for
640 Avatar samples (entity `490780339`, relative to `490780340)). Each bot
(`490780343` and `490780346`) has 128 samples with a 500 ms median interval.
Leopard 1 `490780340` has 20 samples in the 26–28 s window while pivoting in
place, and four identical samples per two seconds from 52 through 64 s after
stopping. The corresponding server log has 100 consecutive snapshots and 60
vehicle pose records at arena ticks 600–699. A full refresh of three tanks
would include 300 records. At 30 bytes per Mercury VehiclePosition element,
the experimental build sent 720 fewer bytes/s of pose elements per recipient
before UDP framing.

A second native experiment on Prokhorovka reproduced the sparse own-hull
cadence. The driver reported about a second of movement response delay when
starting from rest. In a control battle on the same map with all vehicles at
100 ms, the driver reported that the delay disappeared. The 500 ms and
100 ms control replays have SHA-256 values
`23a7c090eec3bf0a0bc86c3dac5319e68c5ce78664e5bd95353ecbfbe1e88473` and
`fca1d9437442816a6219138225c9137fb430fd1c6c5d5d85ff0646e0a88c47f7`,
respectively. Historical
[BigWorld interpolation](references/BigWorld-Engine-14.4.1/programming/bigworld/lib/connection/avatar_filter_helper.cpp)
uses a buffer measured in recent input intervals. This is a possible
explanation for the delay in the current client.

## Vehicle movement and chassis animation

Replay 1344's LT-432 (entity `553323838`) was stationary through 32.04 s.
Measuring horizontal displacement over each following second gives 0.50, 5.27,
8.61, 10.57, 11.83, 13.05 and 13.85 m/s for windows starting at 32.04 through
38.04 s. The position records at those endpoints span stream offsets 424652
through 522385. The 71 position samples from 32.04 through 39.04 s all fall on
medium terrain in the installed `05_prohorovka` map at the hull center.
Steering, slope, loadout and throttle can all affect these rates.

In the same replay, type `0x07` has a 12-byte property header with entity ID,
property index and argument length, all little-endian `u32`.
The recorder's Vehicle property 15 (`engineMode`) carries a two-byte tuple.
It changes from `01 00` at 32.74 s (offset 433382), through `03 05` at
32.84 s (434922) and `03 01` at 33.94 s (449788), to `02 01` at 35.14 s
(465782). The second byte carries the movement flags. The older local Tundra
training capture below has no property 15 updates for its recorder Vehicle
(`1925198086`).

The supplied client executable has the SHA-256 in the EU evidence above.
Its Prokhorovka, Karelia and Tundra packages contain version 1
`terrain2/dominanttextures` maps. Each sampled tile has a 128 × 128 zlib-compressed,
row-major cell grid after the texture-name table. The high nibble of each cell
is the ground class (1 hard, 2 medium, 3 soft), matching the pinned Toolkit
[decoder](references/wg-toolkit-rs/wg-toolkit/src/space/terrain.rs).
The low nibble is the texture index. During driving, each loaded track or
tyre station samples the cell at its world contact. Solid scenery contributes
hard ground. The normal loads weight the fitted chassis resistance and rolling
friction at a boundary. Missing and unpainted cells fall back to medium.

The server models longitudinal acceleration from engine power per unit mass,
surface resistance, rolling friction and hull pitch. It separately ramps the
yaw rate and integrates speed through throttle release, braking, and reversal.
The acceleration curve and its low-speed cap are approximations informed by
the replay and the Toolkit's
[capture comparisons](references/wg-toolkit-rs/wg-toolkit-wot/src/base/physics/drive.rs).
The server now uses [Rapier hull physics](battle-mechanics.md#rapier-hull-physics)
for terrain and scenery contact, suspension, and track grip.

For the driver, `Avatar.ownVehicleAuxPhysicsData` carries separate left and
right track scroll speeds in bits 40–47 and 48–55, from −15 to 30 m/s.
`Avatar.__onSetOwnVehicleAuxPhysicsData` forwards them to the appearance.
For other vehicles, the client forwards `Vehicle.engineMode` to the track
controller. Chassis with general wheels use the byte tuples `wheelsScroll`
and `steeringAngles`. The client unpacks each element into its wheel filters.
The wire layouts are validated against the extracted definitions at startup.
See [Avatar handling](references/wot-src/sources/res/scripts/client/Avatar.py#L1033),
[Vehicle handling](references/wot-src/sources/res/scripts/client/Vehicle.py#L749)
and the [Toolkit's field measurements](references/wg-toolkit-rs/wg-toolkit-wot/src/base/physics/client.rs).

Validation with the extracted local bundle covered 16,976 surface tiles.
The encrypted Training Room E2E verified driver track differential during
a turn, the remote engine mode, and the drive command's simulation and
delivery spans. A separate two-peer check with the EBR 105 decoded eight
wheel speeds and four steering angles on each peer and observed their
return to neutral after releasing the controls. Native visual verification
is pending.

### Lakeville climb and descent on the same drive input

EU1 replay 1809 records a Ho-Ri 3 crossing a depression on Lakeville on
2026-12-02. Both the replay and the extracted map report `v.2.4.2.1 #1011`.
The download has 151,416 playback records and SHA-256
`f210beda9b2bb4d88b1b60c4122b23450a8d9d65f68232c7dfe60979ba973819`.
[Online replay](https://wotlytics.com/api/v1/replays/1809/download/) ·
[retained recording](replay-samples/wotlytics-1809.wotreplay)

The matching local extraction has 16,536 dominant-texture tiles across 72
spaces. Their high nibbles range from 0 through 3. Lakeville's 144 tiles
contain 231,602 hard cells, 1,282,615 medium cells, 124,183 soft cells and
720,896 unpainted cells. The low nibble selects the visual texture independently.

The recorder's Vehicle (`5552555`) receives property 15, `engineMode`, at
789.600 s (inflated offset 8502464). Its two bytes are `02 01` with the
forward movement flag. The value holds across both windows. Each contains
31 unparented `0x0A` position records at 100 ms intervals. Sampling the
hull center against the extracted `07_lakeville` dominant-texture tiles
gives ground class 2 (medium) for all 62 positions.

| Replay interval | First and last position offsets | Start and end elevation | Speed in first and last 0.5 s |
| --- | --- | --- | --- |
| 790.500–793.500 s, descending | 8509098 and 8530672 | 6.971 to 3.949 m | 7.84 to 10.71 m/s |
| 794.900–797.900 s, climbing | 8540568 and 8562301 | 0.854 to 2.292 m | 10.78 to 9.72 m/s |

Speed uses the 3D displacement between half-second endpoints. These windows
show how speed changed with grade under the same reported forward input.
The positions do not identify per-track contact load or the retail force
coefficients. The server regression tests the same relationship on a
controlled grade with one loadout in forward and reverse.
[Grade and surface tests](../src/battles/src/infrastructure/physics/tests/grip.rs)

## Driver engine audio from EU replays on 2026-11-27 and 2026-11-29

The four [Wotlytics](https://wotlytics.com/replays/) downloads below and the
two local Training captures report EU client `v.2.4.2.0 #1007`. The installed
`win64/WorldOfTanks.exe` SHA-256 is
`a13b2bac5f76e5399f399f8421630730da4b02ff35f9d866f0bc36d10f8cae80`.
The archive downloads are in `.local/replays/engine-eu-<id>.wotreplay`.

| Replay | Server | Driver Avatar / Vehicle | Gear updates | RPM updates | Driver engine mode updates |
| --- | --- | --- | ---: | ---: | ---: |
| [1642, Karelia, Ashbringer](https://wotlytics.com/replays/ashbringer-theentehd-karelia-1642/) | EU2 | 4312794 / 4312764 | 168 | 2192 | 297 |
| [1644, Cliff, KR-1](https://wotlytics.com/replays/kr-1-ologas2009-cliff-1644/) | EU2 | 17176543 / 17176521 | 611 | 3363 | 770 |
| [1645, Paris, FV230 Canopener](https://wotlytics.com/replays/fv230-canopener-bucixeba7-paris-1645/) | EU1 | 546548339 / 546548309 | 238 | 2260 | 360 |
| [1647, Airfield, T-34-2G FT](https://wotlytics.com/replays/t-34-2g-ft-nigorcina-airfield-1647/) | EU2 | 552802811 / 552802781 | 408 | 3377 | 625 |
| [Malinovka Training](#malinovka-training-capture-from-2026-11-29) | WoT Server Public | 868169311 / 868169312 | 0 | 1293 | 75 |
| [Munich Training](#munich-carro-rubble-recovery-from-2026-11-29) | WoT Server Mac LAN | 1387528468 / 1387528469 | 0 | 818 | 114 |

Download SHA-256 values:

| Replay | SHA-256 |
| --- | --- |
| 1642 | `2caacee7d3833edb5ec6f6550a606582f24adcd1a9a68298b041b17820f6caea` |
| 1644 | `c3df02a41cd08afb2f97cfaf8b5d5c06ac97795030c29fbf927ff4ddfa77a069` |
| 1645 | `8d99ac43f8c961f37f8471a003db19df9c58db66cd9a2ae6d14df007cea8d786` |
| 1647 | `78b3ed9763539cf549dfe7063b5d7d028abb97110840bd24d64564b89e07d775` |

Counts are type `0x07` property records. Each starts with entity ID, property
index and argument length as little-endian `u32` values. The driver Avatar
receives `ownVehicleGear` at index 10 (one byte) and
`ownVehicleAuxPhysicsData` at index 19 (eight bytes). Its eighth argument
byte encodes relative RPM as `code × 1.2 / 255`. Vehicle index 15 is
`engineMode` (two bytes). These are replay indices.

On Cliff the KR-1 upshifts from gear 2 to 3 at 35.925 s. The relative RPM
code drops from 212 to 65 (about 1.00 to 0.31). The old RPM record is at
inflated offset 509962. The new RPM and gear records are at 511992 and
512024, respectively. Position records around the shift show steady travel
at about 8.4 m/s. At 44.325 s the same tank shifts into gear 4, with an RPM
code drop from 242 to 84 (offsets 638511, 639970 and 640002 for old RPM,
new RPM and gear). In the two local Training replays the RPM code varies
between 42 and 213. The server builds used for those captures derived RPM
from speed and turn rate without gear shifts. They sent packed RPM and
engine mode but omitted `ownVehicleGear` updates.

The pinned client's
[`_initDrivetrain`](references/wot-src/sources/res/scripts/client_common/vehicle_appearance/common_tank_appearance.py#L753)
links the driven vehicle's detailed engine state to both Avatar properties
when a client-side gearbox is absent. Its gear-up callback calls
`VehicleAudition.onEngineGearUp`. The
[drivetrain assembler](references/wot-src/sources/res/scripts/client/vehicle_systems/model_assembler.py#L545)
creates a client-side gearbox for the driver's wheeled vehicles.
[`changeEngineMode`](references/wot-src/sources/res/scripts/client_common/vehicle_appearance/common_tank_appearance.py#L1110)
also feeds detailed engine state and track scroll. Other vehicles use
movement-derived speed and turn rate with engine mode rather than the
driver's private gear and RPM properties.

The [server's gear and RPM model](battle-mechanics.md#engine-audio) now
supplies both inputs to the driver. The speed bands approximate the observed
gear shifts. A live listening test with the patched server is still needed
to verify the audible result.

## Direct hit in replay 1344

The recorder's vehicle is `553323838` and its Avatar entity is `553323883`.
The following records show its shot at vehicle `553323845`. Record type
`0x08` carries three little-endian `u32` fields before the method arguments.
They identify the receiving entity, the exposed method index in that entity's
dispatch table, and the argument byte count. The stream offsets below point
to the record headers. Match the method indices against the [dispatch
snapshot](wg-toolkit/dispatch-snapshot.md) and validate the argument layout
against the resource definitions.

| Replay clock (s) | Stream byte offset | Recipient entity | Exposed method index and argument size | Observation |
| ---: | ---: | --- | --- | --- |
| 87.74 | 999971 | Avatar | 37, 50 bytes | `showTracer` identifies the recorder as the shooter and assigns shot ID `0x0b9451ab`. |
| 87.74 | 1000252 | Shooter Vehicle | 1, 3 bytes | `showShooting` has burst count 1, gun 0 and shell kind 1. |
| 88.14 | 1003333 | Avatar | 28, 16 bytes | `stopTracer` supplies the endpoint for the same shot ID. |
| 88.14 | 1003373 | Avatar | 54, 10 bytes | `showShotResults` contains one result for the target with flags `0x00100010` and gun installation 0. |
| 88.14 | 1003797 | Target Vehicle | 10, 34 bytes | `showDamageFromShot` identifies the shooter and contains one packed hit-point entry and 281 damage. |
| 88.14 | 1003881 | Target Vehicle | 4, 10 bytes | `onHealthChanged` attributes the drop from 800 to 519 HP to the shooter. |

A type `0x07` record at offset 1003855 updates the target's health to 519
before the health-change callback. The recorder also received a hit at
77.14 s. The corresponding impact at offset 918302 and health callback
at 918398 identify the same attacker and show a drop from 1100 to 825 HP.
The two impacts involve different pairs of vehicles. The new and previous
health fields account for the reported damage in each case.

The impact at 88.14 s uses static network ID 0, hull index 1 and
penetration effect 4. At 77.14 s the point uses static network ID 0,
chassis index 0 and critical hit effect 5. The client decodes the segment against
the selected part's bounding box and tests it against the local collision
mesh. Its impact handler exits before audiovisual feedback when the
decoded point list is empty. The legacy shot effect tables can select a separate `impactNPC_PC` sound
when the local player receives a penetrating hit. See [point decoding](references/wot-src/sources/res/scripts/client/VehicleEffects.py),
[vehicle impact handling](references/wot-src/sources/res/scripts/client/Vehicle.py#L461)
and [shot effects](references/wot-src/sources/res/scripts/item_defs/vehicles/common/shot_effects.xml).

Component record `0x37` at offset 1003496 contains a dealt-damage event
(type 7) for `553323845`. Its packed details, `0x0007f8023200fe10`, decode
to 281 HP, primary reason 0 (shot), damage-log shell type 127 (unknown), secondary
reason 16 (none) and extended reason −1 (none). The component record at
918123 contains a received-damage event (type 10) for attacker `553323830`.
Its packed details, `0x0007f80226000210`, decode to 275 HP, reason 0 and shell
type 1 (AP). See the [battle feedback field
definitions](references/wot-src/sources/res/scripts/common/BattleFeedbackCommon.py)
and the [client damage-log shell enum](references/wot-src/sources/res/scripts/common/constants.py).
The tracer uses the projectile-effect enum, where AP is 2. Training sends
feedback through `Avatar.onBattleEvents` using the damage-log enum, with the
shell's mechanics and stun flag distinguishing the HE variants.

Replay 1345 corroborates the target and health fields for lethal shots. At
524.42 s, the recorder's shot result at offset 4741469 names target
`543436828` and carries flags `0x00100111`. The health callback at
4742054 reports 60 to 0 HP. At 704.76 s, offsets 6056615 and 6057018 show
flags `0x00100511` and a drop from 165 to 0 HP for `543436820`. Both carry
the kill bit `0x1` and additional device flags.

The fired command, the other client's private feedback for the same shot,
delivery acknowledgments, and the remaining component updates require a
controlled capture of both live connections. The approximately 400 ms
between the launch and impact records measures this replay's shot. The
sample does not establish a fixed delay or a collision algorithm.

## Direction indicator in the 2026-11-22 Training Room capture

The local EU client identified above saved a Tundra training replay after
midnight. The working copy is
`.local/replays/training-2026-11-22-tundra.wotreplay` with SHA-256
`c0470b410aa72d471a9e02e34026d27581d1b05f18cbcccb1dce2ca9bad57734`.
`cargo wot-replay summary` reports three 33-byte entity method records.
Each has the 12-byte entity method header, Avatar method index 32
(`showOwnVehicleHitDirection`) and 21 argument bytes. At 38.81 s, stream
offset 214528, the old server sent −2.824 radians. The contemporaneous
attacker-to-victim positions give approximately 0.319 radians. The
opposite yaw matches the player's report of a rear hit highlighting the
front. Battles now sends the projectile travel yaw. The encrypted E2E
asserts the wire angle, while native rendering still needs a walkthrough.

The [Widepark Training capture](#widepark-training-capture-from-2026-11-23)
contains two incoming non-penetrations from TKS entity `3654510` to Leopard 1
entity `3654511`. At 172.42 s and 172.52 s, type-`0x37` records at stream
offsets 772294 and 773009 contain a 21-byte hit direction value starting at
payload byte 7. In [`VEHICLE_HIT_DIRECTION`](references/wot-src/sources/res/scripts/entity_defs/alias.xml)
field order, the yaw is about −1.04 radians, the amount is 11 HP, and
`isBlocked` is true. The matching `showDamageFromShot` records at offsets
772391 and 773142 carry impact group 3 and zero actual damage. The
[TKS 20 mm AP shell definitions](references/wot-src/sources/res/scripts/item_defs/vehicles/poland/components/shells.xml)
list 11 nominal armor damage.

For AP, APCR and HEAT armor blocks, ricochets and screen stops with zero
hull, device or crew damage, Battles sends
the same Avatar method with the incoming projectile's travel yaw and
`isBlocked=true`. The [client Avatar](references/wot-src/sources/res/scripts/client/Avatar.py)
forwards the flag to the battle HUD, whose [marker builder](references/wot-src/sources/res/scripts/client/gui/Scaleform/daapi/view/battle/shared/indicators.py)
chooses the blocked marker before checking the amount. The extended marker
uses that amount for its label and size. Battles supplies nominal shell damage
for the blocked indicator. The resource-backed projectile test checks
victim-only delivery and shot traces for armor blocks, ricochets and screen
stops.

## Scene impacts and gun audio

### Ensk railway impacts from 2026-12-04

The AMX 30 replay from `Local Mac` at 15:28:10 Paris time uses
`06_ensk` and EU client XML label `v.2.4.2.1 #1011`. Its working copy is
`.local/replays/ensk-2026-12-04-1528.wotreplay` with SHA-256
`f7cb4263889b6b89b521b508d2e1e4f5ecb0ffde7fd1554c5be0c8ac3bbd3170`.
The executable SHA-256 is
`0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`.

All five type-`0x08` `showTracer` records have a matching
`explodeProjectile` endpoint on a destructible. The first shot hit a factory
building. The four remaining shots hit rail cars. Each impact used material
effect index 0 (ground) even though each hit an authored metal surface.
Shot 3 launched at 38.10 s (inflated offset 128543) and ended near
`(61.377, 2.172, -133.140)` (offset 129161), breaking object
`0x7f7d0011`, the `hd_rw_UNI_004_Carriage_04.havok` car.

The car has an intact `n_metal0` body (material kind 73), a vehicle-only
`s_wall_0` helper, and a damaged `c_c_metal0` body. The latter is listed in
Havok's flag data as `c_metal0` with material kind 87 and flags 0. Previously
the intact body disappeared from shell collision on destruction and the
extractor omitted the damaged body. A follow-up shell could then pass through
the damaged car. The recorded shots each broke a different car or building.
The [Ensk regression](../src/battles/src/infrastructure/projectile_tests/flight.rs)
repeats shot 3 through the same car. With the original bundle, the second
impact was 8.8 m beyond the first. With regenerated resources, both shots
terminated on the car and used the metal impact effect. Re-extract the
bundle to update the collision data.

### Scene impact records

The two tracked EU replays carry Avatar method `explodeProjectile` at exposed
index 67 in record type `0x08`. Match its first field to `showTracer`'s shot ID
on the same Avatar. The little-endian argument layout is `i32` shot ID,
four `u8` values (legacy effect, prefab effect, material and shell kind),
`f32` effect caliber in millimetres, two three-component `f32` vectors
(endpoint and travel direction), `f32` speed, and a packed-length array of
`u32` destructible references. An empty array uses one zero byte, giving
41 argument bytes. Nonempty arrays in replay 1344 have 45, 49 and 73
argument bytes. The direction vector can have a length greater than one.

| Replay | Shot ID | Tracer clock / offset | Impact clock / offset | Material | Shell and caliber | Legacy / prefab |
| --- | ---: | --- | --- | --- | --- | --- |
| 1344 | 194388395 | 140.24 s / 1443772 | 140.34 s / 1444839 | 0, ground | APCR, 85 mm | 34 / 3 |
| 1344 | 195316139 | 613.64 s / 4967341 | 613.84 s / 4968844 | 0, ground | AP, 85 mm | 29 / 2 |
| 1344 | 194294187 | 108.74 s / 1178233 | 109.04 s / 1181009 | 2, stone | AP, 90 mm | 29 / 2 |
| 1344 | 194937259 | 325.84 s / 2921297 | 326.24 s / 2924145 | 5, metal | APCR, 128 mm | 42 / 3 |
| 1345 | 31690887 | 690.56 s / 5910446 | 690.86 s / 5913979 | 0, ground | APCR, 105 mm | 34 / 3 |
| 1345 | 31187079 | 61.22 s / 852581 | 61.52 s / 856720 | 2, stone | AP, 100 mm | 29 / 2 |

Replay 1344 also includes eight destructible references in the wood impact at
13.14 s, offset 221491. The material names follow first occurrence in
[`material_kinds.xml`](references/wot-src/sources/res/system/data/material_kinds.xml),
as read by the [client material table](references/wot-src/sources/res/scripts/common/material_kinds.py).
The [projectile mover](references/wot-src/sources/res/scripts/client/ProjectileMover.py)
looks up the material-specific hit effect and emits a scene event carrying
the shell kind and caliber. The [shot effect table](references/wot-src/sources/res/scripts/item_defs/vehicles/common/shot_effects.xml)
includes different sound switches for ground, stone and metal.

For muzzle audio, the [shooting extra](references/wot-src/sources/res/scripts/client/vehicle_extras.py)
loads effects from the equipped gun in the vehicle descriptor and forwards the
shell kind from `Vehicle.showShooting`. The [gun effect table](references/wot-src/sources/res/scripts/item_defs/vehicles/common/gun_effects.xml)
defines sound families such as automatic, small and large, with separate
local and other-player events. Gun definitions select the effect family.
For incoming hits, `Vehicle.showDamageFromShot` selects the hit group and
forwards the caliber and shell kind decoded from the packed hit point. The
87.74 s tracer in replay 1344 identifies an 85 mm HE shell with legacy/prefab
indices 31/1. Its `showShooting` also carries HE kind 1.

The initial Training implementation tested terrain, placed obstacles and
vehicles at their launch poses along a straight ray. Training now sweeps
the curved trajectory against terrain, intact or destroyed scenery and
moving vehicles. At a scene impact, `explodeProjectile` carries the
collision point, material effect index and loaded shell data. See
[projectile flight](battle-mechanics.md#projectile-flight).

The obstacle extractor adapts the pinned Toolkit's
[compiled space readers](references/wg-toolkit-rs/wg-toolkit/src/space/bin)
and [Havok mesh decoder](references/wg-toolkit-rs/wg-toolkit/src/havok).
`BSMI` supplies transforms and visibility masks, `BSMO` links models to
their collision hashes, and `BWST` resolves those hashes to resource paths.
The current client's `BSMI` model records have an eight-byte stride and
the model index is the first word. The extractor stores the placement and
the material of each collision triangle. It skips bodies marked as passing
shells and bodies named as destruction remains, per the reference's
classification. Battles filters placements by gameplay visibility and
translates raw material kinds to the client's effect table.

As a check against the extracted EU client geometry identified above, a
ray through the recorded stone impact in replay 1345 at 61.52 s struck
material kind 111 (stone, effect index 2) approximately 0.9 mm from the
recorded endpoint. The scene extraction found 2,979 usable collision meshes
across 74 compiled spaces. It reported 10 unavailable or unsupported
models. At the time of this comparison, Training sent an empty destructibles
list. The [Ruinberg and Overlord recordings](#shots-through-cover-layered-armor-and-a-long-ricochet)
show how current Training reproduces destruction during a shot. The rendered
scene effects and audio still need a graphical client check.

## Persistent vehicle impact marks

`Vehicle.showDamageFromShot` plays the transient impact. The client's
[`Vehicle.set_damageStickers`](references/wot-src/sources/res/scripts/client/Vehicle.py#L668)
adds and removes marks as the `Vehicle.damageStickers` array changes.
[`setDamageSticker`](references/wot-src/sources/res/scripts/common/helpers_common.py#L277)
uses the shell's configured `targetStickers.armorPierced` or
`targetStickers.armorResisted` sticker as the low byte of the segment and
the prefab effect index as the high byte of the hit parameters. Battles
uses the penetration sticker for a penetration that removes HP. It uses the
resisted sticker for ricochets, armor blocks and screen stops. Both use the
hit part and segment from the armor solver and retain the impact group in
the hit parameters. The [client sticker renderer](references/wot-src/sources/res/scripts/client/VehicleStickers.py)
selects the prefab decal or the legacy sticker. New arena viewers receive the current
array as part of entry. The server keeps the 15 most recent distinct marks
per vehicle, because a one-byte count plus 16 bytes per point fits the
property's Variable8 wire framing. This is a server limit. The client's
renderer limit remains unmeasured.
The blocked-impact regression verifies the serialized property for both
viewers and its trace. The EU replay confirms the blocked hit effects.
Rendering the new persistent marks in a live native battle remains unverified.

The November 23 Mac LAN Training Room capture on Munich at 14:04 Paris
time used the EU executable identified above. Its SHA-256 was
`b9400e54b5be220dedb3cd58a222a3ea314c4313dffc9bc0aaa5297c0fc1d121`.
The replay contained three `showDamageFromShot` calls with legacy effect 0
and prefab 255, and no Vehicle property 33 updates. The running server's
bundle lacked the shot effect and damage sticker definitions. That bundle
explains the absence of sticker updates even though the impacts reached the
client.

After restarting Mac LAN with the newly extracted bundle, the next Training
Room replay recorded property 33 with a single hull sticker at 44.62 s
(offset 170370, APCR, sticker 12, prefab 3) and at 62.22 s (offset 220972,
HE, sticker 14, prefab 5). The in-progress replay snapshot had SHA-256
`e0852264206934c55573f78fae7b612db22650731df0828a7605fe9870fb7934`.
The tester confirmed visible marks on the vehicles in that battle.

## Range expiry

The 2026-11-22 WGUS lookup returned EU production build `2.4.1.5514` for
both Windows x64 client profiles. The local executable identified above and
the extracted bundle used for E2E report the same XML label as the replays.

In the tracked Random Battle recordings identified above, the last four-byte
float in the 50-byte `showTracer` arguments is the range in metres (offset
44, followed by gun and installation indices). For these examples the same
Avatar receives no matching `stopTracer` (index 28) or `explodeProjectile`
(index 67) later in the recording.

| Replay | Clock (s) | Stream offset | Shot ID | Range (m) |
| --- | ---: | ---: | ---: | ---: |
| 1344 | 101.54 | 1119649 | 194279851 | 720 |
| 1344 | 219.14 | 2103468 | 194632107 | 431.99 |
| 1345 | 89.12 | 1212381 | 31221895 | 720 |
| 1345 | 700.96 | 6020152 | 31694983 | 720 |

These observations are consistent with the client expiring tracers locally.
[`Avatar.showTracer`](references/wot-src/sources/res/scripts/client/Avatar.py)
passes the range to [`ProjectileMover.add`](references/wot-src/sources/res/scripts/client/ProjectileMover.py),
which gives it to the client ballistics engine. The records measure the range
advertised to that client. The shorter values may reflect shots first
replicated partway through flight. The direct hit at 87.74 s in replay
1344 (shot `194269611`) also advertises 720 m. The separate stop packet
defines the earlier endpoint.

Training starts with the equipped gun's nominal `maxDistance` and limits it
by the zero crossings of the shell's penetration and damage curves. The
server and tracer use the resulting range, launch velocity and configured
shell gravity.
An unobstructed shell expires without an impact message. A missing or
invalid shot definition rejects the shot before it consumes ammunition.
The client’s
[`computeShotMaxDistance`](references/wot-src/sources/res/scripts/common/helpers_common.py)
is the reference for the range calculation.

## Post-battle player scores and rewards

These four public EU Random Battles report XML label `v.2.4.2.1 #1011`,
executable label `2.4.2.0` and `battleType` 1. The installed EU client used to
check the result layout reports `v.2.4.2.2 #1018`. Its `win64/WorldOfTanks.exe`
has SHA-256 `b7a9768513180087ef7b72efa6eb1202d98bde164359b66f776f0d8e9fc18fd5`.

The downloads were saved as `.local/replays/<id>.wotreplay`.
`cargo wot-replay summary` counted the playback records below, including
45-byte position payloads of type `0x0A`. JSON offsets are byte positions in
the original file. Each file begins with little-endian magic `0x11343212`,
block count 2 and two JSON blocks, each prefixed by its little-endian
`u32` byte length. The first JSON payload starts at offset 12. The second
contains the final scores.

Run the [scores reader](../tools/wot-replay/src/replay/scores.rs) against
a completed recording to compare the recorder's earnings with the team
scoreboard. The command reads the second JSON block directly and leaves
the playback stream untouched.

```sh
cargo wot-replay scores docs/replay-samples/wotlytics-1806.wotreplay
cargo wot-replay scores docs/replay-samples/wotlytics-1809.wotreplay
cargo wot-replay scores docs/replay-samples/wotlytics-1995.wotreplay
```

Each command prints one JSON object. `common` gives the winning team,
finish reason and duration in seconds. `recorder` gives the recorder's
contributions, original and final awards, and service costs. `vehicles`
groups the public rows by vehicle entity ID. The output omits account
IDs and names. The reader expects one vehicle per participant, two JSON
blocks and a final block of at most 2 MiB. A recording that ends before
the results arrive may only have its first block.

| Replay and map | SHA-256 | Second JSON offset / bytes | Playback records / positions |
| --- | --- | ---: | ---: |
| [1806 Ruinberg](https://wotlytics.com/api/v1/replays/1806/download/) · [sample](replay-samples/wotlytics-1806.wotreplay) | `a68562e3cdf457db3a69d50a86f9dd880c56140eafb0511c0bbba9e27473101f` | 71723 / 108418 | 109,422 / 56,895 |
| [1809 Lakeville](https://wotlytics.com/api/v1/replays/1809/download/) · [sample](replay-samples/wotlytics-1809.wotreplay) | `f210beda9b2bb4d88b1b60c4122b23450a8d9d65f68232c7dfe60979ba973819` | 78321 / 106183 | 192,139 / 101,130 |
| [1995 Nordskar](https://wotlytics.com/api/v1/replays/1995/download/) · [sample](replay-samples/wotlytics-1995.wotreplay) | `c0d44de13b60ff83caf94d75d309a30116ffdf717b28e7c034a1431f9f2aafa9` | 78480 / 110197 | 184,958 / 80,124 |
| [1997 Outpost](https://wotlytics.com/api/v1/replays/1997/download/) | `86ae4dd3f6c80cd8eee1ac5efd825ec4e1ad6932be4cb04beebd1ac31b99d011` | 78677 / 108380 | 167,602 / 82,731 |

Element zero of the second JSON array contains `arenaUniqueID`, `common`,
`players`, `avatars`, `vehicles` and `personal`. In all four files the low
32 bits of `arenaUniqueID` equal `common.arenaCreateTime`. The match has
30 player rows, 30 vehicle rows and `finishReason` 1 (elimination). Match
the recorder's `personal.avatar.accountDBID` against the vehicle rows to find
their public score. The other key in `personal` is the vehicle type compact
descriptor. Its `details` entries use keys of the form `(vehicleID, 0)`.
Summing those entries reproduces the vehicle's direct hits, penetrations,
damage dealt, radio and track assistance, damage blocked and spots in all
four cases. All four record zero stun assistance.

| Replay and recorder | Result / duration | Shots / hits / penetrations | Damage / blocked (HP) | Spots / radio HP / track HP | Kills / final HP |
| --- | --- | ---: | ---: | ---: | ---: |
| 1806 T29 | Defeat, 366 s | 21 / 18 / 17 | 3,891 / 2,295 | 1 / 252 / 42 | 3 / 0 |
| 1809 Ho-Ri 3 | Victory, 769 s | 12 / 11 / 9 | 6,038 / 1,600 | 0 / 404 / 0 | 2 / 106 |
| 1995 Panhard EBR 105 | Victory, 731 s | 16 / 12 / 12 | 3,513 / 0 | 15 / 6,547 / 86 | 4 / 568 |
| 1997 AMX 50 B | Victory, 599 s | 23 / 21 / 19 | 5,718 / 730 | 0 / 0 / 0 | 9 / 266 |

Public `xp` and `credits` equal `originalXP` and `originalCredits` in the
recorder's personal vehicle row. The arrows below follow the personal
vehicle's original and final fields. Credits are gross. The last column
shows the credit component of `autoRepairCost`, `autoLoadCost` and
`autoEquipCost`.

| Replay | Combat XP | Free XP | Credits | Repair / shells / supplies |
| --- | ---: | ---: | ---: | ---: |
| 1806 | 1,478 → 2,217 | 74 → 111 | 41,454 → 68,399 | 8,501 / 92,400 / 6,000 |
| 1809 | 1,170 → 10,793 | 59 → 356 | 46,314 → 118,101 | 22,594 / 76,800 / 20,000 |
| 1995 | 1,476 → 2,546 | 74 → 350 | 54,711 → 135,411 | 12,582 / 22,550 / 23,000 |
| 1997 | 1,418 → 3,191 | 71 → 107 | 51,490 → 115,853 | 26,397 / 110,400 / 0 |

* The defeated T29 earned High Caliber (record 228). Its `achievementXP`
  is 523, `achievementCredits` is 3,511 and `originalTMenXP` is 955, the
  difference between 1,478 and 523. The crew list awards 1,433 XP to five
  crew members and 3,650 XP to the sixth.
* Lakeville adds 7,020 `eventXP` to 3,773 `factualXP`. Nordskar adds
  41,034 event credits to 94,377 and 222 event free XP to 128. Its
  `autoEquipCost` is `[23000, 0, 8]`, including the eight bonds also shown
  under `autoEquipBoostersCost`. Outpost adds 1,064 event XP to 2,127 and
  38,618 event credits to 77,235.
* The Outpost recorder survived 58 direct hits and earned Steel Wall (38),
  Top Gun (34) and Radley-Walters' Medal (73). Nordskar includes both
  Scout (40) and Patrol Duty (72).

The samples establish the distinction between public scores, personal
awards and expenses. The production coefficients and complete set of event
modifiers cannot be recovered from these totals. The recorded JSON is the
expanded form. For the compact stream layout see the client
[Avatar receiver](references/wot-src/sources/res/scripts/client/Avatar.py)
and [battle result cache](references/wot-src/sources/res/scripts/client_common/shared_utils/account_helpers/BattleResultsCache.py).
The recordings alone cannot confirm transport timing or acknowledgements.

## Round end and movement

Both recorded Avatars receive `onRoundFinished` (index 10, arguments
`02 01` for team 2 and elimination), immediately followed by `updateArena`
(index 58, update type 3) on the same replay clock. Its inflated pickle
contains period 4, an arena-clock deadline, a `60.0` second period length
and the tuple `(2, 1)`. The recordings continue to carry position samples
for about six seconds, considerably shorter than the advertised period.

| Replay | Clock (s) | Outcome / period offsets | Last recorded pose clock (s) |
| --- | ---: | --- | ---: |
| 1344 | 899.34 | 6579777 / 6579803 | 905.745 |
| 1345 | 710.26 | 6107541 / 6107567 | 716.66 |

In 1345, vehicle `543436815` travels about 0.70 m between the outcome and
rest. At 710.56 s (offset 6109356) it makes its last individual position
step greater than 2 cm. Its pose is still replicated at 716.66 s (offset
6159939). Replay 1344's remaining vehicles are stationary at the outcome.

Training sends the two outcome methods in the recorded order. It preserves
the 60-second period on the wire and uses six seconds before returning
remaining participants to the garage. Vehicles coast on the server with
neutral drive input while position and chassis updates continue. The native
[game messages controller](references/wot-src/sources/res/scripts/client/gui/battle_control/controllers/game_messages_ctrl.py)
handles the in-arena outcome banner. Both Training and Random Battles freeze
[player scores](#post-battle-player-scores-and-rewards) at the outcome and
produce detailed reports. Eligible Random Battle participants also receive
garage rewards and pay service costs. Training leaves the garage unchanged.
The replay alone cannot establish the complete live transport teardown.

## Turret and reticle replication

In the same EU sample corpus, replay record `0x07` carries an entity ID,
exposed property index and value length as three little-endian `u32` fields,
followed by the value. The current resource dispatch identifies Vehicle index
13 as `gunAnglesPacked`, a two-byte value. The same property appears 5,604
times for the LT-432 in replay 1344 and 2,514 times for the SFAC 105 in 1345.
These offsets point to the start of each replay record.

| Replay | Clock (s) | Stream offset | Recorder vehicle ID | Packed value |
| --- | ---: | ---: | ---: | --- |
| 1344 | 87.64 | 999394 | 553323838 | `0x3199` |
| 1344 | 87.74 | 1000323 | 553323838 | `0x311c` |
| 1345 | 32.42 | 425277 | 543436810 | `0x81ba` |

A local Lost City training recording from 21:04 Paris time on 2026-11-21
used the same XML client label. The running `win64/WorldOfTanks.exe`
had SHA-256 `58325ded3e2db7134638971e33de1eab09737f8b66401554d9723a2bf246bb11`.
The Lost City replay's SHA-256 was
`e4272373a3afb3cd383b2660be5770211cfb3b75f7a814827f9c842960f02d74`.
`cargo wot-replay summary` found 810 type-`0x26` 40-byte playback records
and no type-`0x07` records. The Sand River recording from 22:02
(SHA-256 `1f021e714e574a2fb71c522a9a754d3743b1cc29710fa4d610d6a91ada20c925`)
also had no type-`0x07` records. The `0x26` counts describe playback
records whose purpose is unconfirmed here.

The [client gun rotator](references/wot-src/sources/res/scripts/client/VehicleGunRotator.py)
compares its predicted turret yaw with the decoded server yaw and corrects it
when the difference exceeds its latency-adjusted tolerance.
The client calls `Avatar.setServerMarker` through its cell mailbox when the
server aim setting changes. The [gun marker component](references/wot-src/sources/res/scripts/client/GunMarkerComponent.py)
feeds the optional server marker using a launch position, initial velocity
and angular dispersion. [Toolkit's vehicle replication](references/wg-toolkit-rs/wg-toolkit-wot/src/base/battle/vehicle.rs)
confirms the selected Vehicle property and owner component routes.

Training sends live packed angles as standalone Vehicle property updates
and uses the current resource definitions for their index and size. It attaches
the gun marker component to the owner's Vehicle node, then sends changed
marker values to that owner when the setting is enabled. The marker follows
the center of the gun's aim with the loaded shell's speed and the gun's
current dispersion, including bloom and recovery. The client projects that
marker using its own collision and trajectory logic. Training samples the
launch direction inside the current circle when Combat RNG is enabled and
uses the center direction when it is disabled. The tracer uses the resulting
initial velocity and the loaded shell's gravity.

The Ensk recording from 22:15 Paris time on 2026-11-21 (SHA-256
`550f08b6bc8d074798108d109bdbbeaf2adee2d9a865c844dcd467373c590691`)
contains 420 turret updates for the recording AMX 30, entity `1508983177`.
It accompanies a screen recording of the turret snapping during a stationary
crosshair sweep near a railcar. The hull stayed at approximately
`(15.99, 0.63, −9.82)` during the following samples. The type-`0x1c`
playback payload is a little-endian `f32` consistent with the recorded
client turret yaw, including samples that snap to the decoded server yaw.

| Replay clock (s) | Server record offset | Server yaw | Client yaw |
| ---: | ---: | ---: | ---: |
| 103.73 | 325426 | 21.80° | 37.77° |
| 103.83 | 325779 | 18.63° | 41.93° |
| 103.93 | 326132 | 18.63° | 18.63° |

The angle updates establish that native aim reached the server. The
[Avatar client script](references/wot-src/sources/res/scripts/client/Avatar.py)
uses `ownVehicleAuxPhysicsData` for the stabilised rotation, and
[the Toolkit capture](references/wg-toolkit-rs/wg-toolkit-wot/src/base/physics/client.rs)
records its bit layout. Training now initializes that field with the spawn
orientation and updates the owning Avatar as the hull changes. The server solves
aim in hull coordinates using the equipped chassis, turret and gun offsets.
Solving the lateral gun offset directly makes a stationary target independent
of the current turret angle. The Training simulation uses a fallback gun mount
when the equipped resource definitions have no usable geometry.

## Direct-fire ballistics in the Mines replay

The [EU1 Mines recording](replay-samples/mines-2026-11-27.wotreplay) reports
`v.2.4.2.0 #1007` and has SHA-256
`a0088ae4d967b627ca018aea716af75d0bd740baccffd8bce5df3a9f7a3e5c74`.
`cargo wot-replay summary` confirms the recording label. The local EU client
reports the same XML label with executable SHA-256
`0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`.

Match type-`0x08` methods 37 (`showTracer`, 50 argument bytes) and 28
(`stopTracer`, 16 argument bytes) on the same Avatar and shot ID. Argument
offsets 16, 28 and 40 of `showTracer` contain the launch position, initial
velocity and downward acceleration. The `stopTracer` endpoint starts at
argument offset 4. Both examples have the ricochet flag cleared. Their
shooter IDs resolve through the replay metadata to the listed vehicles.

| Shooter | Shell | Shot ID | Inflated launch / stop offsets | Initial speed (m/s) | Gravity (m/s²) | Inferred flight (s) | Straight / curved vertical error (m) |
| --- | --- | ---: | --- | ---: | ---: | ---: | ---: |
| E 50 Ausf. M (9028) | HEAT | 1245765 | 1248984 / 1254306 | 1047.36 | 7.47306 | 0.351 | +0.470 / +0.0093 |
| IS-4 (9030) | AP | 1249861 | 1272432 / 1277811 | 752.00 | 6.27840 | 0.496 | +0.773 / +0.0012 |

Flight time comes from projecting horizontal displacement onto the launch
velocity. To predict height, use the initial vertical velocity and subtract
half the transmitted gravity times the squared flight time. The recorded
endpoints support a curved flight for both tanks. The replay clocks measure
message playback timing. A controlled bidirectional capture is still needed
to compare the client's selected aim point, gun pitch and server launch on
the same shot.

### Dispersion after firing

The same Mines recording contains 6,983 type-`0x1a` aiming records with
60-byte payloads. Interpret the payload as 15 little-endian `f32` values.
The vector at byte 20 is consistent with the world-space gun marker position.
The float at byte 12 behaves like its diameter in metres. This interpretation
follows the changes around the recorder's shot below and the values the
client saves for playback. [Client replay writer](references/wot-src/sources/res/scripts/client/BattleReplay.py)

| Replay clock (s) | Inflated record offset | Observation |
| ---: | ---: | --- |
| 340.170 | 5603347 | Marker diameter 3.525 m at a range of 445.63 m. |
| 340.270 | 5603451 | `showTracer` for entity 9029, shot 1608261. |
| 340.270 | 5604529 | Marker diameter increases to 11.765 m. |
| 340.370 | 5605671 | Marker diameter contracts to 11.333 m. |
| 340.470 | 5607014 | Marker diameter contracts to 10.916 m. |

The marker position varies by less than 1 mm across these samples. Projecting
the tracer along its recorded velocity and gravity to the pre-shot marker's
horizontal range puts it 0.435 m from the center, inside the 1.762 m pre-shot
radius. The two successive diameter ratios of 0.9632 per 0.1 s correspond
to an exponential recovery time of 2.67 s. Measuring the distribution of
launch directions would require many shots with known server aim.

The installed EU client's `scripts.pkg` from `v.2.4.2.1 #1011`
(`WorldOfTanks.exe` SHA-256
`0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`)
corroborates that recovery shape. In `scripts/client/Avatar.pyc`,
`getOwnVehicleShotDispersionAngle` (lines 3293–3360) decays the previous
factor by `exp(-elapsed / aimingTime)` down to the current movement and
firing floor. In `VehicleGunRotator.pyc`, `__getGunMarkerInfo` (lines
1001–1007) computes diameter as twice the range times the dispersion angle.
The same gun rotator stores the turret and gun rotation limits received in
`targetingInfo` (lines 266–267). It multiplies these limits by frame time for
yaw and pitch (lines 674–676 and 914). Training sends the effective rates
when stun, impact injuries or first aid change traverse.

## Ramming in the Mines replay

The [user-supplied EU1 Mines recording](replay-samples/mines-2026-11-27.wotreplay)
reports `v.2.4.2.0 #1007` and has SHA-256
`a0088ae4d967b627ca018aea716af75d0bd740baccffd8bce5df3a9f7a3e5c74`.
Use `cargo wot-replay summary` for its record inventory and
`cargo wot-replay positions` for the vehicle trajectories. The observations
below use type `0x08` playback records. Each begins with a recipient entity,
method index and argument length, all little-endian `u32` values.

| Replay clock | Inflated stream offset | Observation |
| --- | ---: | --- |
| 101.975 s | 1723864, 1724064 | Two enemies take damage in the same frame. Vehicle 9043 loses 96 HP (2,500 to 2,404), and 9025 loses 83 HP (869 to 786). Each health method names the other vehicle as attacker. |
| 183.075 s | 3161484 | Vehicle 9027 drops from 426 HP to the destruction value −2, with attacker 9042. |
| 285.870 and 286.270 s | 4887385, 4894122 | Vehicle 9040 loses 23 HP and then 5 HP, both attributed to 9038. Playback does not distinguish continued pressure from a second impact. |
| 661.860 s | 9127223 | Allied vehicle 9032 receives a collision effect. Its energy is 721.319, its speed difference is 12.231, and its world point is (−58.364, 22.956, −6.996). Its HP stays unchanged. |

The health records use Vehicle method 4, with ten bytes for new HP and old HP
(`i16`), attacker (`u32`), attack reason (`u8`, 2 for ramming) and extended
reason (`i8`, −1). The effect uses Vehicle method 6, with five little-endian
`f32` values. The point lies between the centers of 9032 and allied 9030.
Between 661.66 and 661.76 s, 9032 moves approximately 1.25 m and 9030 is
stationary. This is consistent with a speed difference in m/s. The playback
record leaves the conversion from collision energy to effect intensity
unresolved. See the [ramming damage model](ramming.md) for the server approximation.

## Stacked vehicles and wreck pressure on Siegfried Line and Glacier

Two public EU Random Battles record damage while one vehicle rests on another. Both report XML label `v.2.4.2.0 #1007` and executable label `2.4.2.0`. The two downloads were fetched again on 2026-12-04 and checked against the hashes below.

| Map and recording | Replay SHA-256 |
| --- | --- |
| [Siegfried Line, EU3](https://wotlytics.com/api/v1/replays/1674/download/) · [retained O-Ni recording](replay-samples/wotlytics-1674.wotreplay) | `41ee68c93ff605a558c27a4be1ab2da33119c4b5a39b847d4e599da9bae27f38` |
| [Glacier, EU2](https://wotlytics.com/api/v1/replays/1684/download/) · [retained M12 recording](replay-samples/wotlytics-1684.wotreplay) | `dce4903efedf270dde1c4363ee6c6ac1c2fdcb1fe27647925175352cb052311e` |

On Siegfried Line the O-Ni (544474124) drove onto the Tiger (P) (544474134) beside a wall. The registered native client, XML label `v.2.4.2.1 #1011`, warned about the older recording and played the 374–383 s interval. Its executable SHA-256 was `0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`. The 377.9 s screenshot shows the upper track over the Tiger (P). The postmortem HUD reports 405 ramming damage received, 477 dealt and the O-Ni's left track destroyed by ramming. The kill feed then reports that the Tiger (P) crashed. [Vehicles in contact](replay-samples/wotlytics-1674-stacked.jpg) · [Native result](replay-samples/wotlytics-1674-ramming-result.jpg)

| Replay clock | Inflated record offsets | Client observation |
| --- | --- | --- |
| Siegfried, 377.910 and 378.015 s | 6336826, 6337229, 6338258, 6338636 | Both tanks lose 62 HP and then 37 HP. Each names the other vehicle and reason 2. At 378.330 s component record 6343421 includes received-critical event 9, opponent Tiger (P), one critical, reason 2. |
| Siegfried, 379.305–380.595 s | 6358507, 6359254, 6360595, 6377665 | The O-Ni goes from 5 HP to −2, attributed to the Tiger (P). From that frame the Tiger (P) takes 14 self-attributed world-collision updates, 233 → 216 → 200 HP and eventually −2, about 0.1 s apart. Its last position is still alongside and below the O-Ni wreck. |
| Siegfried, 380.295 s | 6372880 | The recorder receives grouped damage log events 7 and 10. The Tiger (P) is the target of both. The amounts and counts are 477 HP over 15 hits dealt and 405 HP over 16 hits received. The group arrives 0.99 s after the last live-pair health change. |
| Glacier, 410.600–411.600 s | 4763950, 4764238, 4764875, 4765132, 4770394, 4770568, 4774574, 4774992 | The M12 sees an SU-122-44 (560188881) on an enemy Tiger I (560188869). Both take 15 HP, then 8 HP. At 411.2 s their origins are 0.62 m apart horizontally and 2.625 m apart vertically. Both take another 13 HP that frame and 10 HP at 411.6 s. |
| Glacier, 411.700 s | 4775582, 4776003 | The lower Tiger dies with reason 2. The upper SU loses 14 HP in the same frame with itself as attacker and reason 3. |

Reproduce the records with `cargo wot-replay records FILE OFFSETS...` and the trajectories with `cargo wot-replay positions FILE --entity ID`. Vehicle method 4 in type `0x08` uses the ten-byte health layout above. Type `0x0a` supplies the two positions. The type `0x37` damage log uses a one-byte event type, four-byte target, eight-byte packed details and two-byte count. The amounts vary between ticks. Some frames contain an additional unilateral hit. Neither replay exposes contact force, server input commands or a general formula for separating ramming from pressure. The [server pressure model](ramming.md#sustained-vehicle-pressure) uses measured Rapier support impulse and configurable tuning.

## World collision after a descent on Cliff

Two EU recordings show type-`0x08` Vehicle health calls after a descent.
The health call is method 4 with a ten-byte payload. Both calls report
attack reason 3, extended reason −1, and the vehicle itself as the attacker.
The surrounding type-`0x0a` positions show the descent and its slowdown.

| Replay | Client label | Health call | Position evidence |
| --- | --- | --- | --- |
| [1305](https://wotlytics.com/replays/jezevec-nigorcina-cliff-1305/) | `v.2.4.1.1 #993` | At 49.430 s, entity 537387526 drops from 1,300 to 1,259 HP at inflated offset 675591. | From 48.930 to 49.430 s, Y falls from −11.215 m to −14.609 m. The largest sampled downward interval is 10.93 m/s from 49.030 to 49.130 s. At 49.530 s the tank is rising. |
| [1514](https://wotlytics.com/replays/jezevec-mazurionn-cliff-1514/) | `v.2.4.2.0 #1000` | At 277.825 s, entity 546646399 drops from 103 to 81 HP at inflated offset 4225499. | From 277.325 to 277.825 s, Y falls from 5.766 m to 2.391 m. The first sampled interval averages 9.26 m/s down. Descent slows near 278.125 s. |

The [1305 download](https://wotlytics.com/api/v1/replays/1305/download/) SHA-256 is
`0f3b88dad05b388f8b97f7a7f9993d3fcd4607091d4fde2f10cedb41dfbad8ca`.
The [1514 download](https://wotlytics.com/api/v1/replays/1514/download/) SHA-256 is
`9ee0eae0ac9a26672fc3704d2bf53d8fdaca77ffc7caa4c6a7a09b1d2fde968a`.
The archive downloads end before the advertised ciphertext boundary. The
strict replay reader rejects them. The analysis used the available aligned
Blowfish blocks with XOR chaining, inflated their zlib prefixes, and read
complete records up to the cut. The two health calls and their surrounding
positions are within those prefixes. The complete Mines and local Training
samples had no Vehicle health call with reason 3 in the decoded records.

The local reference executable identified by `cargo game-client status --json`
had SHA-256 `0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`.
The [client constants](references/wot-src/sources/res/scripts/common/constants.py)
identify reason 3 as world collision, and define a shared fall and ramming
destruction marker at −2. The replay positions are sampled and do not
provide the pre-solve impact velocity or production damage formula.
Wargaming's guide describes hazardous cliff landings and possible vehicle,
module and crew damage. The [server fall damage rule](battle-mechanics.md#fall-damage)
uses original tuning. [Wargaming newcomer guide](https://worldoftanks.eu/en/content/guide/newcomers-guide/how_to_survive/)

## Vehicle fire

EU playback examples show `Vehicle.onHealthChanged` in type `0x08` records.
Each payload is 22 bytes: three little-endian `u32` fields (vehicle, method
index and argument length), then new and previous HP (`i16`), attacker
entity ID (`u32`), reason (`u8`) and extended reason (`i8`). In these replays
the method index is 4, the argument length is 10, and fire uses reason 1
with extended reason −1.

| Sample | Client label | Observation | Inflated record offsets |
| --- | --- | --- | --- |
| [1499, Redshire](https://wotlytics.com/api/v1/replays/1499/download/) | EU `v.2.4.2.0 #1000`, exe label `2.4.2.0` | Remote vehicle `6663015` goes from 725 to 642 HP 0.50 s after the hit. Attacker `6663022` appears in both health calls. | 4923274 shot, 4923308 component creation, 4927985 fire tick |
| [1500, Klondike](https://wotlytics.com/api/v1/replays/1500/download/) | EU `v.2.4.2.0 #1000`, exe label `2.4.2.0` | Remote vehicle `543402060` goes from 574 to 493 HP 0.50 s after the hit. Attacker `543402078` appears in both health calls. | 2983919 shot, 2983953 component creation, 2988239 fire tick |
| [1497, Prokhorovka](https://wotlytics.com/api/v1/replays/1497/download/) | EU `v.2.4.1.1 #993`, exe label `2.4.1.0` | Vehicle `549043364` loses 88, 80, 73, 65, 57, 49, 42, 34, 26, 19, 11 and 3 HP at 0.50 s intervals. The recorder later starts a fire on another vehicle, which loses HP over 14 ticks. | 3020425 component creation, 3026574 first tick, 3091428 component removal, 3092001 last tick |
| [1356, Prokhorovka](https://wotlytics.com/api/v1/replays/1356/download/) | EU `v.2.4.1.1 #993`, exe label `2.4.1.0` | The recorder's vehicle `539169059` takes a 42 HP fire tick after the ignition shot. The component appears in the same frame as the shot and is removed on the tick frame. | 4516922 shot, 4516980 component creation, 4521852 component removal, 4521994 fire tick |

The raw SHA-256 values are
`0d2932946f88e5b28db836a6faa9d99eb3c8f08a8e7acfe7582c9eae73c8d4d2` (1499),
`efc5cb46ae0af757fcc48724904675f60573fbffc88f5de7e991ed5d08d8a0a0` (1500),
`2a6c9f90618ff9be01c1ebe58234f0bd18a3a152ebd1691e0c770bc922f15096` (1497)
and `e43d0196e97e7c1fb3e8ce00d5f7c32376c80cb51ebc9b39992f48291eaf98d8` (1356).
The local compiled EU client for the current bundle reports
`v.2.4.2.0 #1000` and executable SHA-256
`0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`.
On 2026-11-26, `wg-launcher inspect` listed EU production release
`2.4.2.5524` with EN localization revision `2665505`, which also appears
in the installed client's `loc_version.xml`.

The creation samples are replay type `0x32`. They contain a four-byte length
prefix followed by 12 bytes of component creation state. Replay type
`0x37` carries buffered replication updates. At offset 4521852 its final two
bytes match the created component node `0x0ce3`. The server uses the
[Toolkit's captured component creation and unlink framing](references/wg-toolkit-rs/wg-toolkit/src/app/entity.rs)
and resolves the `Fire` component type from each installed bundle. The
[client script](references/wot-src/sources/res/scripts/client/Fire.py)
uses component lifetime for the world effect and `set_fireInfo` for driver
notifications. Replay records establish visible state and damage cadence.
A bidirectional capture would be needed to establish client extinguisher
commands and production wire ordering.

## WZ-219 infrared search and track

The WZ-219 is a released Chinese Tier XI light tank. Its Infrared Search and
Track (IRST) scans a narrowing sector and can reveal the operator to its target.
Two EU Random Battle recordings show the scanner from the driver's seat.
[Wargaming's vehicle guide](https://worldoftanks.eu/en/news/general-news/2-4-new-tier-11-tanks/)

| Download and retained sample | Client and recording | SHA-256 |
| --- | --- | --- |
| [Steppes 1743](https://wotlytics.com/api/v1/replays/1743/download/) · [sample](replay-samples/wotlytics-1743.wotreplay) | EU2, 2026-12-02, `v.2.4.2.1 #1011` | `5ed53660bd678cdda3361955ba995214976e731837bf415d4a6598bce16fb0be` |
| [Fisherman's Bay 750](https://wotlytics.com/api/v1/replays/750/download/) · [sample](replay-samples/wotlytics-750.wotreplay) | EU, 2026-09-11, `v.2.4.0.0 #944` | `14f7dd86ff6c279ced97328f74ad9b5130dafb0d731154cbfbdebd53a6a62acf` |

On Steppes, the type `0x32` record at offset 8599 registers the driver's
vehicle entity 540256517 and its `SightPointerComponent`. The current EU
definitions resolve the component type to `0x9a`. Node `0x020e` is its
status property. In type `0x37` the payload starts with a little-endian byte
count. Each whole-property update contains a big-endian node ID, update kind
zero, packed byte length, then the value. Status uses one byte each for the current and next state,
followed by two little-endian floats for the base and end times. At 32.710 s the server schedules 37 s disabled, then 3 s preparing
at 69.610 s, then marks the scanner ready at 72.610 s. These values match
the stock 40 s deployment and the three-second preparation animation.
The registered executable shares the Steppes XML label and has SHA-256
`0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`.

On Fisherman's Bay two WZ-219s fought on each team. The recording distinguishes
three observations that a bot or native HUD can receive in the driver's seat.

| Time | Type `0x37` offsets | Driver's observation |
| --- | --- | --- |
| 258.605–258.905 s | 3834273, 3839132 | `OwnVehicle.onSightPointerInSectorChanged` sets the incoming scan warning and clears it 0.3 s later. Its only argument is a boolean. |
| 796.100–801.100 s | 9633988, 9649191, 9650258, 9682699 | The driver's scanner activates for five seconds. At 797.800 s its `abilityInfo` reports a target in the sector. At 797.900 s the flag clears. Both updates give the same 12.4° angle, 445 m scan limit and stage 1. The ten-byte value contains the flag, two little-endian floats and one stage byte. When cooldown begins, all four values reset to zero. |
| 799.400 s | 9663987 | `OwnVehicle.onSightPointerVehicleDetected()` and `onSightPointerEnemySpotted(8285493)` arrive together. Only the latter identifies a vehicle. |

Reproduce the records with `cargo wot-replay records FILE OFFSETS...`, using
437074, 958422 and 996138 for the three Steppes status updates. The current
client tags `abilityInfo` with detail level `MY_VEHICLE`. Sector warnings
supply neither the other tank's ID nor its position. Both recordings are
single-seat Random Battles. They establish the observable payloads, while
delivery to a simultaneous spectator or team-mate requires another viewpoint.
[Component definition](references/wot-src/sources/res/scripts/component_defs/SightPointerComponent.def) · [HUD callbacks](references/wot-src/sources/res/scripts/client_common/OwnVehicleBase.py)

On the installed client the special-ability control calls `alternateOnState`.
The component calls its owner-only cell method `tryActivate()` from ready or
`tryDeactivate()` from active after the minimum activation time. The replay
contains the resulting server state. Neither it nor the available proxy
fixtures identifies the upstream NRL selector and method payload sent on
each keypress. The generic `NRL_MSG_TO_CELL` framing is documented by the
Toolkit. Training currently skips that element. Capturing both presses in a
Training battle would establish their encoding and confirm Training-mode
behavior. [Client input handler](references/wot-src/sources/res/scripts/client/SightPointerComponent.py) · [NRL transport](references/wg-toolkit-rs/wg-toolkit/src/app/base/element.rs) · [Server ingress](../src/shared-infrastructure/mercury/src/mercury/app/base/mod.rs)

## Strv 103B siege transitions

[Prokhorovka replay 1976](https://wotlytics.com/api/v1/replays/1976/download/)
records a Strv 103B on EU3 on 7 December 2026. Its XML label is
`v.2.4.2.1 #1011`. The [sample](replay-samples/wotlytics-1976.wotreplay)
contains 146,021 records and its SHA-256 is
`c92bef5c44cf16d9dc30271d6e7e16bbbca466e4a0a209bc9932c1354616cb5c`.

| Replay time | Owner component offset | Vehicle property offset | Mode | Owner end time / switch duration (s) |
| --- | ---: | ---: | --- | --- |
| 87.920 | 1118979 | 1119066 | Switching on (1) | 223151.5 / 2.0 |
| 89.815 | 1133340 | 1133427 | Siege (2) | −1.3 / 1.3 |
| 725.125 | 5677036 | 5677123 | Switching off (3) | 223787.59375 / 1.3 |
| 726.415 | 5687493 | 5687580 | Travel (0) | −2.0 / 2.0 |

All ten transitions pair a type-`0x37` owner component update and type-`0x07`
Vehicle property 4 for entity 554057278. The owner payload contains a present
optional dictionary followed by `status:UINT8`, `endTime:FLOAT32` and
`timeLeft:FLOAT32`. In a persistent mode, `timeLeft` is the duration of the
next switch and `endTime` is its negative. The public property carries one
state byte. The replay measures mode transitions. The equipment exception is
documented in [Wargaming’s Strv S1 guide](https://worldoftanks.eu/en/news/specials/strv-s1-october/).

From 191.470 to 191.965 s the Strv pivots in siege. Five consecutive
100 ms pose intervals change yaw by 0.017–0.062 radians and displace the
reported origin by 1.1–3.9 mm per interval. Requiring identical XYZ coordinates
would treat each pivot sample as translation. The
[stationary equipment regression](../src/battles/src/domain/vehicle/tests/spotting.rs)
exercises those poses. The replay does not disclose the production movement
threshold.

The matching installed EU client executable SHA-256 is
`0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`.
In its `scripts.pkg`, `siege_mode_control.pyc` sends
`vehicle_changeSetting(SIEGE_MODE_ENABLED, enabled)`. The client constants assign
setting 3. The Strv 103B package defines the two switch times and its siege
vehicle resource enables `isRotationStill`. Training reads this flag for
stationary concealment and equipment. Bidirectional capture of the input
and graphical verification of suspension articulation remain open.
[Battle controls](../src/battles/src/infrastructure/controls.rs) ·
[Seat and wire regression](../src/battles/src/infrastructure/projectile_tests/flight/siege.rs)

## First spotting, radio assistance and artillery draw distance

The [Nordskar EU3 download](https://wotlytics.com/api/v1/replays/1995/download/)
records a Panhard EBR 105 on 2026-12-08. The 184,958 playback records and
post-battle results are retained in the [replay](replay-samples/wotlytics-1995.wotreplay),
SHA-256 `c0d44de13b60ff83caf94d75d309a30116ffdf717b28e7c034a1431f9f2aafa9`.
The registered client and the replay share XML label `v.2.4.2.1 #1011`.
The registered executable SHA-256 was
`0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`.
On 2026-12-09 the EU production catalog and the installation's
`game_info.xml` both reported distribution version `2.4.2.5544`.

| Clock | Inflated offset | Observation from the scout's seat |
| --- | ---: | --- |
| 51.805 s | 718011 | First spotting (event 0) and detection (22) both name vehicle 19516327 with details 0 and count 1. Its Vehicle entity is created in the same frame at 718255. |
| 66.705 / 74.105 / 74.205 s | 917553 / 1019043 / 1020679 | That entity leaves, returns and generates detection (22) again. The recording contains one first-spot event for that vehicle. |
| 77.605 s | 1075295 | Radio assistance (1) for the same target has packed details `0x0007f8003600fe10`, count 1 and 27 HP. The recorder's results for this target also give 27 radio-assisted HP. |
| 88.405 s | 1233625 | A radio-assist event gives 795 HP for 19516332. Its Vehicle entity had left at 88.105 s, illustrating that the HUD notification and entity lifetime can have different timing. |

The first result block credits 15 first spots, 6,547 HP by radio and 86 HP
by tracking. The type-`0x37` stream has 15 distinct type-0 target IDs and
39 type-22 detections. In these records the battle event contains a one-byte
type, four-byte target, eight-byte details and two-byte count. The client
uses `SPOTTED` for the ribbon and `DETECTED` for radio equipment feedback.
A single replay observes one seat. The sharing and recipient exclusions are
exercised with separate spotters, shooter and victim in the server regression.
[Feedback definitions](references/wot-src/sources/res/scripts/common/BattleFeedbackCommon.py) ·
[Client handlers](references/wot-src/sources/res/scripts/client/gui/battle_control/controllers/feedback_adaptor.py) ·
[Server reproductions](../src/battles/src/infrastructure/projectile_tests/flight/spotting_feedback.rs)

Two EU recordings show radio-assisted damage credited to the recorder after
their vehicle's roster death, while their Avatar is parented to their own
wreck. In both, the assisted enemy was still a replicated Vehicle when the
HUD event arrived. The records use the same event type and damage encoding
as the Nordskar example.

| EU recording | Roster death and viewpoint | Radio assistance |
| --- | --- | --- |
| [1819 download](https://wotlytics.com/api/v1/replays/1819/download/) · [sample](replay-samples/wotlytics-1819.wotreplay), `v.2.4.2.1 #1011`, SHA-256 `14013f5338e6c88414b7048feb54805df5b5064d2e55e1f434506a88ea05b5c9` | Owner 2109627 reaches zero HP at 562.110 s (7419552). The roster names killer 2109624 at 562.210 s (7420600). After a brief teammate switch, Avatar 2109674 returns to its wreck at 565.610 s (7445409). | At 568.610 s (7467072) event 1 names 2109624 with details `0x0007f8024400fe10` and 290 HP. Its Vehicle entity leaves at 571.110 s (7484926). The two radio assists sum to the owner's 411 HP in the results. |
| [1701 download](https://wotlytics.com/api/v1/replays/1701/download/) · [sample](replay-samples/wotlytics-1701.wotreplay), `v.2.4.2.0 #1007`, SHA-256 `9b6b405e70f2f8253a6be601b659cb94c2947f74007a549cd5552dcc5e0efe0c` | Owner 560965880 reaches −29 HP at 839.115 s (7685336). The roster names killer 560965878 at 839.215 s (7687176). Avatar 560965922 remains parented to the wreck. | At 841.615 s (7710223) event 1 names 560965878 with details `0x0007f8024a00fe10` and 293 HP. Nine events sum to the result's 6,489 radio-assisted HP. |

Vehicle method 4 carries new and preceding HP. In each following type-`0x37`
roster update, the `deathInfo` fields name the owner followed by the killer.
The scout's wreck can continue to consume its own pre-death contact until
that report expires. A dead player following a teammate has the teammate's
viewpoint. The native Avatar handles private battle events only for a
dedicated observer or a player controlling their own vehicle. These samples
measure the delivered event and target entity. The precise production
server retention start and any effects of other scouts are unobserved.
[Native battle-event handler](references/wot-src/sources/res/scripts/client/Avatar.py)

The [Glacier M12 download](https://wotlytics.com/api/v1/replays/1684/download/)
also distinguishes draw distance from spotting distance. At 84.625 s the
M12 receives a type-`0x0a` position for a live enemy, entity 560188871. Its
last hull sample is 845.9 m away and its detached Avatar is 367.0 m away.
The enemy was created at offset 1163377. The test reuses all three positions,
has an allied spotter supply the contact and checks that panning onto a
second hidden enemy reveals nothing. Returning the camera to the hull
restores the first enemy to a minimap contact. The replay's SHA-256 is
`dce4903efedf270dde1c4363ee6c6ac1c2fdcb1fe27647925175352cb052311e`. [Retained Glacier recording](replay-samples/wotlytics-1684.wotreplay)

```sh
cargo wot-replay records docs/replay-samples/wotlytics-1995.wotreplay 718011 718255 917553 1019043 1020679 1075295 1233625
cargo wot-replay records docs/replay-samples/wotlytics-1684.wotreplay 1163377 1164541 1164884 1165585
```

### Borkenkäfer Laser Target Designator

The [EU2 Karelia replay](https://wotlytics.com/api/v1/replays/1506/download/)
records a leKpz Borkenkäfer on 2026-11-26, with client label
`v.2.4.2.0 #1000`. The [retained replay](replay-samples/wotlytics-1506.wotreplay)
has SHA-256 `f3eadfef8968f3b0683f7ba769f2995ffcbd254133fcac2a3bd54cfaa8e28f50`.
At offset 9631 its type-`0x32` component tree associates vehicle 545366203
with entity node `0x0c05`. The designator controller is node `0x0c32`, with
its `abilityState` property on `0x0c33`. The type-`0x37` updates encode
presence, one byte of state and two little-endian float32 server timestamps.
The remote clock origin differs from the playback clock.

| Playback | Offset | Driver observation |
| --- | ---: | --- |
| 32.235 s | 424646 | Initial cooldown (2) with a 30.0 s interval. |
| 62.135 s | 833785 | Ready (0), with both timestamps cleared. |
| 68.735 s | 915649 | Active (1). |
| 71.235 s | 955011 | Cooldown (2) with a 20.0 s interval. |
| 71.435 s | 959056 | Target marker node `0x0d48` names the recording tank as creator and carries a 12.5 s interval. |
| 91.135 s | 1233314 | Ready (0) again. |

The file contains eight marker updates of this layout with the same creator
and 12.5 s interval. A second [EU1 Prokhorovka replay](https://wotlytics.com/api/v1/replays/1572/download/)
shows the same 30 s deployment and 20 s cooldown. The installed EU vehicle
definition gives base values of 60, 25 and 10 s for deployment, cooldown and
mark duration. The vehicle's progression definitions include adjustments of
−30, −5 and +2.5 s respectively. The observed timings agree with those
adjustments. [Vehicle progression definitions](references/wot-src/sources/res/scripts/item_defs/vehicles/common/post_progression/veh_skill_configs/G188_LeKpz_Borkenkafer_modifications.xml)

The client calls its component's owner-only `tryActivate()` from the Ready
state. Training currently skips the inbound NRL component stream. The
playback records establish what the driver received. A bidirectional
capture including activation is still needed to bind that input to the
correct component instance. The marker on a spotted enemy and the team's
position-only blind-hit indicator use separate component definitions.
[Client input](references/wot-src/sources/res/scripts/client/TargetDesignatorController.py) ·
[Training ingress](../src/shared-infrastructure/mercury/src/mercury/app/base/mod.rs) ·
[Team marker](references/wot-src/sources/res/scripts/client/TargetDesignatorTeamController.py)

```sh
cargo wot-replay records docs/replay-samples/wotlytics-1506.wotreplay 9631 424646 833785 915649 955011 959056 1233314
```

## Mines visibility lifecycle from 2026-11-27

The [Mines replay](replay-samples/mines-2026-11-27.wotreplay) is the
user-supplied EU1 recording `20261127_0901_china-Ch52_WZ_122_6_F3_10_hills.wotreplay`.
Its SHA-256 is
`a0088ae4d967b627ca018aea716af75d0bd740baccffd8bce5df3a9f7a3e5c74`.
Its metadata reports `2.4.2.0 #1007` and map `10_hills`. The matching
local `win64/WorldOfTanks.exe` has SHA-256
`a13b2bac5f76e5399f399f8421630730da4b02ff35f9d866f0bc36d10f8cae80`.

The playback stream has 345 type-`0x05` creation records and 217
four-byte type-`0x04` removal records. The first little-endian 32-bit
field identifies the entity in both. Entity `9028` appears at 48.17 s
(offset 709192), leaves at 61.78 s (offset 1006608), and appears again
at 74.68 s (offset 1211030). The two create payloads are 187 bytes.
These records establish observable entity lifetime. They do not expose
the reason for an individual exit, the radio graph, or raw UDP framing.

The installed bundle declares `OwnVehicle.onObservedByEnemy(INT16)`.
`OwnVehicleBase.pyc` forwards it to `Avatar.pyc`, which triggers Sixth
Sense. `constants.pyc` assigns 0 to ordinary ray detection. The roster
`position` is an X/Z pair of signed 16-bit integers. The client
`AvatarVehiclesInfoBase.pyc` forwards position updates to the
`ClientArena` minimap state. A bidirectional client capture would show
minimap transitions on the wire.

### Training client crash and Sixth Sense

The unfinished Training recording `temp.wotreplay` from 2026-11-27 (SHA-256
`13f12ce4983087f441b2edcd935381998fb935ad7204a9947dc7faaf893a7210`)
contains the raw playback stream and ends mid-record. It has 9,559 complete
records. At 128.34 s a remote ELC EVEN 90 is created. At 131.34 s the
`0x37` record at offset 346205 contains the six-byte NRL payload
`04 1e 00 02 00 00`. The client's log reports `ClientHub::processUpdateNode:
Can't find nodeID 0` in four Training runs on the same installed executable
(`2.4.2.1580 #2671428` in `game.log`).

In the official Mines replay above, the `OwnVehicle` creation at stream
offset 14961 registers method index 5 (`onObservedByEnemy`) as node `0x0303`.
The first corresponding `0x37` record is at 150.675 s (offset 2562126).
It contains four NRL bytes, `03 03 00 00`, and is followed by the `0x36`
apply record. The six subsequent calls use the same bytes. The big-endian
node ID is followed immediately by the little-endian detection reason.
An NRL method reads its declared arguments directly, as shown in the
[Toolkit NRL decoder](references/wg-toolkit-rs/wg-toolkit/src/app/nrl.rs).
The old Training payload used property framing between the node and the
arguments. It therefore supplies a reason of 512 and leaves `00 00` in
the stream for a later update to consume as node 0.

The client also logged `No such entity` for a volatile pose immediately
before a revealed vehicle's appearance became ready. The server now sends
pending reliable lifecycle messages before its unreliable poses. The
snapshot names the latest reliable sequence in its Mercury footer so a
receiver drops a pose that arrives ahead of creation or trails removal.

### Prokhorovka visibility follow-up

The local Training recording `replay_last_battle.wotreplay` from 2026-11-27
reports EU `2.4.2.0 #1007` and `05_prohorovka`. Its SHA-256 is
`67c8b4697f48fdd8667ead159c833fd0d538197f624c212cd903d095a2e95650`.
The installed x64 executable has the same SHA-256 as the Mines test above.

The AMX 12 t recorder and the ELC EVEN 90 are stationary about 305 m apart
near the end. The client's ELC entity leaves at 572.425 s (stream offset
3312770). The ELC fires at 573.925 s and reappears at 574.425 s. It leaves
again at 592.425 s, fires at 597.825 s and reappears at 598.425 s. Its last
removal at 614.425 s is about 16.6 seconds after its last shot. The timing
fits a 5 s firing penalty followed by the far visibility check and 10 s
retention. The installed vehicle definitions give the recorder 360 m base
view range and the ELC 0.388 stationary concealment and a 0.25 firing
multiplier. Under the server's formula its uncovered detection threshold
changes from about 300 m to 345 m when firing. These observations cover
the recorder's view of the ELC.

The `0x06` records contain 28 distinct native tree falls. All 28 identities
are present in the older local `#1000` extraction, including
`0x7c7a008e` at 522.825 s. Only five are present in the fresh `#1007` trunk
catalog. This points to the older bundle, whose Prokhorovka geometry has no
`foliage.bin`. Its trees can fall visually while providing zero concealment.
The fresh `#1007` extraction has 5,393 foliage placements on this map,
including the late high-crown tree `0x7c7a0019` that fell at 543.425 s.

All five ELC creations start at the same hull pose as the next recorded
position sample. The reveal at 94.915 s (offset 544987) initializes
the gun angle to `0x8025`, then a separate property sets it to `0x552a`
(offset 545148). At 598.425 s (offset 3457834), creation again uses
`0x8025` and full health before publishing `0x87ec` and 668 HP. The first
parked pose follows about 0.4 s later. Vehicle creation now carries live
angles, health and chassis state, and a reveal refreshes pose cadence
immediately. Native rendering of that change still needs verification.

## Battle HUD events in Lakeville and Live Oaks

The local EU executable selected by `cargo game-client status --json` reported
`v.2.4.2.0 #1007` and SHA-256
`0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`.
The extracted bundle reported the same version label. The rolling catalog
reported EU SD EN build `2.4.2.5534` on 2026-11-30.

The downloads were inventoried with `wot-replay summary`. Record counts include
all playback types. The associated downloads are suitable for reproducing the
byte offsets below.

| Download | Map | Client label | Records | SHA-256 |
| --- | --- | --- | ---: | --- |
| [1665](https://wotlytics.com/api/v1/replays/1665/download/) | Lakeville | EU `v.2.4.2.0 #1007` | 145,037 | `226b6418c16f0bd2c9a6cf3a9d9221e1cb7996a21630ed9e1277e2b07fe1f48a` |
| [1677](https://wotlytics.com/api/v1/replays/1677/download/) | Live Oaks | EU `v.2.4.2.0 #1007` | 88,326 | `6e428d3490fb4b22c76da59824c5e1e6553c3e7e4c0f242b03d2c67d6c74d47d` |
| [1661](https://wotlytics.com/api/v1/replays/1661/download/) | Lakeville | EU `v.2.4.1.1 #989` | 165,925 | `e9873ccf01ffe9b480896751d94fc0a391d8be80bb1d48bd202ace1a59ce60b8` |
| [1680](https://wotlytics.com/api/v1/replays/1680/download/) | Oyster Bay | EU `v.2.4.1.1 #993` | 106,739 | `0a8201add48a76ea53757b8bade5a93f8cc355a2ef678efd9f0a5b5326e728ae` |

| Replay | Clock | Inflated record offset | Observation |
| --- | ---: | ---: | --- |
| 1665 | 62.305 s | 906424 | Vehicle method 4 drops 19834830 from 80 to 0 HP, with attacker 19834839 and reason 0. |
| 1665 | 98.805 s | 1451941 | Avatar method 54 reports direct penetration with flags `0x00100010`. |
| 1665 | 137.605 s | 2027768 | The same method reports a blocked hit with flags `0x00100020`. |
| 1665 | 179.105 s | 2594961 | The same method reports ricochet and armor blocked with flags `0x00100028`. |
| 1665 | 179.805 s | 2604150 | Component event 5 records 240 HP blocked against 19834835. |
| 1665 | 336.400 s | 4448658 | Component event 10 records 269 HP received from 19834815. |
| 1677 | 64.635 s | 882453 | Component event 6 records one critical against 558297550 without a hull penetration result. |
| 1680 | 228.055 s | 2728629 | Vehicle method 4 drops 542808868 from 39 to −3 HP, with fire reason 1 and attacker 542808864. |

Type `0x08` records have a 12-byte entity-method header. In the cited
`0x37` records, the 15-byte feedback entry starts eight bytes into the payload.
It contains event type (`u8`), target (`u32`), packed details (`u64`) and count
(`u16`). Blocked and received HP occupy bits 25–40. Critical count occupies
bits 24–39. The layouts come from
[BattleFeedbackCommon](references/wot-src/sources/res/scripts/common/BattleFeedbackCommon.py).

The current `VEHICLES_INFO` definition includes `deathInfo`, `isAlive`,
`position` and `__generation`. The client batches roster changes until the
generation update, then calls the kill handler with victim, killer and reason.
A shot reason with the victim as its own killer selects the English client's
`DEATH_FROM_SHOT_ENEMY_SUICIDE` or `DEATH_FROM_SHOT_ALLY_SUICIDE` localization
for a tank lost in battle. Reason 5 selects the drowning message. See
[roster dispatch](references/wot-src/sources/res/scripts/client_common/AvatarVehiclesInfoBase.py),
[arena death handling](references/wot-src/sources/res/scripts/client_common/ClientArena.py)
and [message selection](references/wot-src/sources/res/scripts/client/gui/battle_control/controllers/msgs_ctrl.py).

The bundle declares `switchViewPointOrBindToVehicle(BOOL, OBJECT_ID)` and
`onSwitchViewpoint(OBJECT_ID, VECTOR3)`. The client view-point controller
sends the former when cycling living allies and uses the latter to change its
camera target. The regular consumables controller sends `vehicle_changeSetting`
with setting 16 and the item ID. The client's `OwnVehicle.vehicleAmmoList`
supplies equipment descriptor, quantity, stage, clock and one-based slot.
See [camera requests](references/wot-src/sources/res/scripts/client/AvatarPositionControl.py),
[consumable activation](references/wot-src/sources/res/scripts/client/gui/battle_control/controllers/consumables/equipment_ctrl.py)
and [equipment state](references/wot-src/sources/res/scripts/client_common/OwnVehicleBase.py).

The `BWWa` section from 64 installed maps declares version 3 and a 340-byte
surface row. Each row begins with two little-endian `Vector3` values
bounding a horizontal surface. Lakeville's surface is bounded by
`(-103, -6.482, -250)` and `(149, -6.482, 252)`. Prokhorovka has two rows
with different elevations. The old BigWorld
[water section definition](references/BigWorld-Engine-14.4.1/programming/bigworld/lib/compiled_space/static_scene_water_types.hpp)
establishes the section name. The current installed package establishes the layout.

These recordings show single-recipient playback, including damage and roster
inputs. Blind-hit behavior, equipment activation ordering and spectator commands
still need a matching bidirectional capture. The driver’s drowning countdown
is decoded below.

## Drowning warnings, crew loss and firing while tipped

The [archived battle mechanics article](https://web.archive.org/web/20250303052442/https://wiki.wargaming.net/en/Battle_Mechanics#Physics)
describes the warning on entering deep water, loss of a vehicle left submerged,
and the ability to roll onto a side. Four public EU Random Battles were
downloaded on 2026-12-04 and inspected with `cargo wot-replay`.

| Replay | XML client label | Records | SHA-256 |
| --- | --- | ---: | --- |
| [Mountain Pass, side recovery](https://wotlytics.com/api/v1/replays/1544/download/) · [sample](replay-samples/wotlytics-1544.wotreplay) | `v.2.4.2.0 #1007` | 225,150 | `33d279d49608ffb69bee0955b87eb7e9540a59dd541d3de7c86d1ba97e07b8d6` |
| [Abbey, recorder's Leo](https://wotlytics.com/api/v1/replays/1787/download/) · [sample](replay-samples/wotlytics-1787.wotreplay) | `v.2.4.2.1 #1011` | 112,627 | `dbd5f4d90158796e4f1039a417bd8f0ec54007afeda8efcc9b47264322f5fe55` |
| [Lakeville, allied E 25](https://wotlytics.com/api/v1/replays/1665/download/) · [sample](replay-samples/wotlytics-1665.wotreplay) | `v.2.4.2.0 #1007` | 145,037 | `226b6418c16f0bd2c9a6cf3a9d9221e1cb7996a21630ed9e1277e2b07fe1f48a` |
| [Glacier, firing vehicle in a roll](https://wotlytics.com/api/v1/replays/1725/download/) · [sample](replay-samples/wotlytics-1725.wotreplay) | `v.2.4.2.0 #1007` | 182,387 | `c79d3ba9452e5ffbbfd0f90c655b10029e906e7f1d7580d428a73a9492a0db6a` |

On Abbey the Leo (entity 542948000) drives into the water by the columns and
backs out. Type `0x37` updates to node `05fa` contain a 19-byte dictionary
value with a present flag, a one-byte warning level, a count of two and two
little-endian FLOAT64 timestamps. The recording clock and server clock have
different origins. The recorded values follow the installed
[`OwnVehicle.drownLevel` definition](references/wot-src/sources/res/scripts/component_defs/OwnVehicle.def)
and [timer handler](references/wot-src/sources/res/scripts/client_common/OwnVehicleBase.py).

| Replay clock | Inflated offset | Level | Start and deadline on server clock (s) |
| ---: | ---: | --- | --- |
| 369.375 | 4726561 | 1, caution | 48226.4, 0 |
| 372.075 | 4753478 | 2, danger | 48229.1, 48239.1 |
| 374.775 | 4779268 | 1, caution | 48231.8, 0 |
| 378.275 | 4813971 | 0, safe | 48235.3, 0 |
| 390.375 | 4930221 | 1, caution | 48247.4, 0 |
| 406.375 | 5056879 | 0, safe | 48263.4, 0 |

During the second caution interval Avatar method 37 reports three tracers
from the Leo at 394.675, 398.675 and 402.875 s, offsets 4965350, 4995749 and
5029081. The end-of-battle result records 223 HP and zero deaths for the Leo.
The installed `#1011` graphical client played the 366–379 s interval and
displayed the orange drowning icon with 00:10 at 373 s. In a second playback
the same icon appeared without a countdown at 394 s. The selected
`WorldOfTanks.exe` SHA-256 was
`0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`
and the running `win64/WorldOfTanks.exe` SHA-256 was
`19719934fe1a737ce6dca8a88f5f9dac3bb15cc899fa900f1683d1310a0fdcaf`.
[Native drowning countdown](replay-samples/wotlytics-1787-drowning.jpg) ·
[Native caution icon](replay-samples/wotlytics-1787-caution.jpg)

The Abbey Leo retains engine control during danger. Vehicle property 15
(`engineMode`) reports reverse input at 373.775 s (`03 02`, offset 4769584)
and 374.075 s (`02 02`, offset 4772613). The hull backs uphill from
−7.38 m at 373.075 s to −7.08 m at 374.575 s before the warning falls to
caution. The driver receives gear and RPM changes during that interval.
Vehicle property 5 (`isCrewActive`) stays unchanged. [Abbey replay](replay-samples/wotlytics-1787.wotreplay)

Entering water hides the flames of an existing fire while its damage can
continue. In the installed #1011 `scripts.pkg`, `Fire.onUnderWaterSwitch`
stops the local effect when submerged and plays it again after surfacing if
the vehicle is still burning. Wargaming also describes its decision to keep
entering water from extinguishing a vehicle. [Fire effect handler](references/wot-src/sources/res/scripts/client/Fire.py#L114) · [Vehicle water sensor callback](references/wot-src/sources/res/scripts/client/vehicle_systems/CompoundAppearance.py#L712) · [Wargaming’s water-effects article](https://worldoftanks.com/en/news/general-news/update-1-0-remastered-graphics-2/)

On Lakeville the recorder sees an allied E 25 (19834837) enter the lake.
At 64.105 s, Vehicle method 4 reports a drop from 830 to 770 HP with
world-collision reason 3. At 72.805 s, a roster update assigns the E 25 its own
ID as killer and reason 5. Vehicle property 5 (`isCrewActive`) becomes false
in the same frame. The last reported health remains 770, and the post-battle
result records that amount and one death. The recorder receives no fatal
`Vehicle.onHealthChanged` call for this drowning.

On Mountain Pass the Manticore recorder rolls through 151.9° at 122.920 s
and lands upright. At 122.820, 122.920 and 123.020 s, while the hull tilt
exceeds 120° and its height is dropping, Vehicle property 13 updates the
hull-relative `gunAnglesPacked` to `0x8914`, `0x8b23` and `0x8b28`.
A roof-down orientation in the air does not freeze these angles. After
displaying a build-mismatch warning, the installed
client played the 117–126 s interval. At 123 s it shows the recorder's tracks
above the hull beside the bridge, with no recovery countdown. Some surrounding
terrain failed to render after seeking. [Native airborne roll](replay-samples/wotlytics-1544-roll.jpg)

Later the Manticore observes allied tank 889280 settle on its side.
At 575.045 s the hull is tilted 90.4°. At 589.845 s it is still within
0.03 m of that position and tilted 90.0°. The next 100 ms sample shows zero
pitch and roll, displaced 1.82 m horizontally. By 593.045 s the tank has
driven another 8.3 m. These positions show the remote side recovery. The
recorder does not receive the allied driver's countdown.

On Glacier the recorder observes vehicle 542854695 descend through a roll.
At 196.305 s its hull-up vector is 88.6° from vertical. At 196.405 s Avatar
method 37 reports a tracer from that vehicle, its next position is 94.0° from
vertical and Vehicle method 1 shows shooting. The two samples drop from
31.188 m to 29.281 m elevation. Playback establishes that a moving vehicle
can shoot through a side-on orientation. It does not expose a server contact
manifold, a rejected fire command or the shooter's private HUD.

```sh
cargo wot-replay records docs/replay-samples/wotlytics-1787.wotreplay 4726561 4753478 4779268 4813971 4930221 4965350 4995749 5029081 5056879
cargo wot-replay records docs/replay-samples/wotlytics-1665.wotreplay 936057 1069612 1070876
cargo wot-replay records docs/replay-samples/wotlytics-1544.wotreplay 1810694 1812674 1812757 1814419 1814476 7426520 7543176 7544264 7570126
cargo wot-replay records docs/replay-samples/wotlytics-1725.wotreplay 2879688 2880378 2881211 2881268
```

These captures establish the driver's warning clock, a teammate's view of
drowning and a shot during a roll. The precise water sensors, rejected shot
commands and classic roof-down destruction still need a matching live capture.

### Live local Training battles on Lakeville

On 2026-12-04 the installed EU `#1011` graphical client connected to the
loopback server at commit `0fa289b`. A disposable T1 Cunningham driver and
one stationary opposing Leichttraktor entered Lakeville Standard Battle through
Admin. The client recorded each battle from the driver’s seat using 12-byte
playback record headers. The executable hashes match the Abbey playback above.

The first run used the default ten-second drowning timer. After driving off
the northern shore, the driver had 90 of 250 HP remaining. At 78.185 s,
`OwnVehicle.drownLevel` publishes DANGER with server-clock bounds 84.8083
and 94.8083 s (inflated offset 225714). At 88.185 s the client receives SAFE
at offset 262785, the owner health row with 90 HP and reason 5 at 262836,
a self-attributed roster death at 263013 and `Vehicle.isCrewActive = false`
at 263172. The client displayed the orange timer underwater, then the defeat
screen with the same 90/250 HP. The recording contains 6,599 records and has
SHA-256 `51b5020b1f6ccc483f6a24c214cb156207d4a1f31bab806b94087af2cade2d34`.
[Driver recording](replay-samples/local-lakeville-drowning.wotreplay) ·
[Countdown at 00:08](replay-samples/local-lakeville-drowning.jpg) ·
[Defeat and remaining HP](replay-samples/local-lakeville-drowning-defeat.jpg)

In the second run, the T1 fired from the dry shoreline at 34.910 s. Avatar
method 37 records the launch at offset 113594. The tank then rolled upside
down against the rocky bank. At 60.510 s the driver received `Avatar.isGunLocked = true` at offset 191808 and `OwnVehicle.fixAngles` at 191833. The green
recovery countdown began at 64.810 s (204756). Pressing the same trigger
with a ready gun showed “Unable to Fire.” at 00:03 and left the ammunition
at 239. The position remained unsuitable for righting the tank. The replay
records level 3 (blocked) at 79.810 s (246855). Fall damage was disabled for
this run. The recording contains 7,547 records and has SHA-256
`674418250f1ba48cca0a96ebb9b60dd4427813d9386f836d480018eefc5b7912`.
[Driver recording](replay-samples/local-lakeville-roof.wotreplay) ·
[Upside-down trigger rejection](replay-samples/local-lakeville-roof-trigger.jpg)

The third run disabled fall damage and extended the drowning timer to 35 s.
A dry-shore launch at 28.735 s (96921) reduced the shell count from 240 to
239. The T1 entered deep water at 39.830 s (132513) and rolled as it fell.
The hull righted itself underwater. The roof lock cleared at 42.430 s
(142536). A subsequent trigger press showed “Unable to Fire.” with 00:25
remaining, 250/250 HP and 239 rounds. The dry-shore shot is the only launch
in the recording. At 74.930 s the warning clears (238177) and the driver
receives death reason 5 with 250 HP (238228). The recording contains 5,965
records and has SHA-256
`8213ba68d4f152a042be059e4d607bf0540b8dfb3d37a1c4d8c920a603ab31a3`.
The three shots during CAUTION in the public Abbey recording above provide
the firing evidence for shallow water.
[Driver recording](replay-samples/local-lakeville-underwater-trigger.wotreplay) ·
[Submerged trigger rejection](replay-samples/local-lakeville-underwater-trigger.jpg)

## Postmortem target switches on Munich, Glacier and Pilsen

The [Munich Training recording](replay-samples/munich-spectator-2026-12-02.wotreplay)
comes from the installed client's last battle on WoT Server Public at 13:21 on
2026-12-02. Its roster matches the screenshot, including the Char Mle. 75 and
the two allied bots. Two EU2 Random Battle recordings show successful switches
after the recorder's death. All offsets below point to record headers in the
inflated stream. `cargo wot-replay summary` inventories the samples and
`cargo wot-replay positions FILE --entity AVATAR_ID` reproduces the parent
changes.

| Recording | Map resource | Client label | Records | SHA-256 |
| --- | --- | --- | ---: | --- |
| [Munich Training](replay-samples/munich-spectator-2026-12-02.wotreplay) | `17_munchen` | EU `v.2.4.2.1 #1011` | 12,090 | `056b2e157fcb761dbe3e92b30768861d40bc4586bfc9cd1112db12c27d026348` |
| [1706](https://wotlytics.com/api/v1/replays/1706/download/) | `115_sweden` | EU `v.2.4.2.0 #1007` | 157,128 | `0b5c112906979daa020ced84829821055ec6a4ad8087ffb529446d1030abd79a` |
| [1664](https://wotlytics.com/api/v1/replays/1664/download/) | `114_czech` | EU `v.2.4.2.0 #1007` | 164,807 | `fb95b070dd2663cf58d2f192774873f9ebb8daf6ca314c540918be5545b19086` |

On Munich, Vehicle method 4 drops the recorder from 310 to 0 HP at 62.510 s
(offset 287817). Avatar method 27 sends sixteen viewpoint changes between
74.910 and 96.320 s. The first names the allied 40TP (offset 320297), another
names the allied AMX 13 90 (offset 339392), and four name the recorder's wreck.
All 1,512 type `0x0A` positions of Avatar `1165926788` still have the wreck
`1165926789` as their parent. The client received a selection acknowledgement
but continued to ride its destroyed tank.

| Replay / clock | Record offsets in order | Decoded playback |
| --- | --- | --- |
| 1706 / 760.360 s | 6448266 | The recorder's SU-100M1 drops from 68 to 0 HP. |
| 1706 / 784.055 s | 6586528, 6586585, 6586642, 6586682, 6586728 | Avatar `539000461` briefly has parent 0 and the allied Steyr's world position. Avatar method 27 names the Steyr `539000422` with a zero vector. Avatar property 21 supplies remote camera data. The next Avatar pose names the Steyr as parent with a local position within 0.00004 m of zero and zero rotation. |
| 1706 / 784.055 s | 6587372 | NRL creates component type `0x33` (OwnVehicle) on the Steyr's entity node `0x0727`, which was associated with that tank at offset 6484. |
| 1706 / 784.855 and 789.555 s | 6591789, 6591829 and 6621723, 6621763 | Matching method and parent changes return to the wreck and then reattach to the Steyr. |
| 1664 / 676.495 s | 6739581, 6739695, 6739735, 6739781, 6740402 | Avatar `557107920` moves to the allied IS-7 `557107917`, receives the same camera property and attaches there. OwnVehicle is created on the IS-7's entity node `0x0b5b`. |

For these recordings, method records (`0x08`) and property records (`0x07`)
start with three little-endian 32-bit words for entity ID, method/property ID
and argument length. Method 27 carries 16 bytes total, a four-byte vehicle ID
followed by three floats. Property 21 contains a 22-byte camera sample. In order, the fields are
a FLOAT64 timestamp, a Vector3 shot point, a UINT8 zoom and a UINT8 control
mode. In 1706 the sample at 6586682 decodes to 8984.211 s, (445.954, 27.645,
164.092), zoom 12 and mode 0. In 1664 the sample at 6739735 has zoom 30 and
mode 0. The installed bundle binds these fields by name. Its label is EU
`v.2.4.2.1 #1011` and the selected executable's SHA-256 is
`0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`.

The Mercury adapter sends SetVehicle (element `0x17`, four-byte passenger ID
and four-byte parent vehicle ID) before the next Avatar pose. A zero parent
makes the pose world-relative. An attached pose uses the vehicle’s coordinate
system. The [Toolkit element definition](references/wg-toolkit-rs/wg-toolkit/src/app/client/element.rs)
gives the wire layout. The [historical BigWorld connection](references/BigWorld-Engine-14.4.1/programming/bigworld/lib/connection/server_connection.cpp)
stores the parent mapping for subsequent movement. The replays show the
resulting parent and pose transitions at the client.

The pinned client's postmortem control mode requests a target when an observer
starts without an explicit vehicle ID. Its cycling controller considers living
observable vehicles on either team for an observer seat and living allies for a
destroyed combatant. The server's preference for an ally on observer entry is a
Training rule. A dead player's follow camera accepts local rotation and zoom.
A dedicated observer can also use Space to request the driver's first-person
view. Its strategic and artillery modes detach the Avatar with
`bindToVehicle(-1)`, move the camera with `moveTo(VECTOR3)` and rebind by
vehicle ID on return. Drivers send the active camera mode, shot point, zoom and time when the
arena has observers. These source paths describe the client decisions; the
recordings show the receiving Avatar's state. In the installed `scripts.pkg`,
`scripts/client/AvatarInputHandler/control_modes.pyc` confirms the observer
entry branch. Bytecode offsets 699–720 call `__switch()` when the supplied
vehicle ID is None. The packaged `aih_constants.pyc` and
`avatar_components/AvatarObserver.pyc` confirm the first-person mode indices. Observer entry and actual button
presses still need a matching bidirectional capture.
[PostmortemControlMode](references/wot-src/sources/res/scripts/client/AvatarInputHandler/control_modes.py),
[viewpoint selection](references/wot-src/sources/res/scripts/client/gui/battle_control/controllers/view_points_ctrl.py),
[camera sender](references/wot-src/sources/res/scripts/client/AvatarInputHandler/remote_camera_sender.py),
[observer input](references/wot-src/sources/res/scripts/client/AvatarInputHandler/__init__.py),
[observer state](references/wot-src/sources/res/scripts/client/avatar_components/AvatarObserver.py).

In the same installed `scripts.pkg`, `aih_constants.pyc` loads ARCADE,
STRATEGIC, ARTY and SNIPER at bytecode offsets 153, 159, 165 and 171 before
storing `CTRL_MODES` at 279. Strategic mode therefore has index 1. In
`remote_camera_sender.pyc` the sender reads `getShotPoint` at 349, `getZoom`
at 361 and `BigWorld.serverTime` at 409. The packaged strategic camera selects
`StrategicAimingSystemRemote` for an observer. The bot connector chooses zoom
byte 40 for its synthetic camera. The native aiming system owns the zoom scale.
The server regression checks the bytes received by the following Avatar and
the first-person toggle. A graphical SPG observer capture is still pending.
[Strategic camera](references/wot-src/sources/res/scripts/client/AvatarInputHandler/DynamicCameras/StrategicCamera.py),
[control mode enumeration](references/wot-src/sources/res/scripts/client/aih_constants.py).

The roster client dispatches `isAlive` and `isAvatarReady` independently.
Its row combines the two into separate status bits. The samples above
establish death and camera changes; historical readiness across a network
disconnect is the server's display rule.
[Roster dispatch](references/wot-src/sources/res/scripts/client_common/AvatarVehiclesInfoBase.py),
[vehicle status](references/wot-src/sources/res/scripts/client/gui/battle_control/arena_info/arena_vos.py).

## Critical effects and material codes seen by the victim

In the [Overlord recorder’s replay](replay-samples/wotlytics-1808.wotreplay),
a track hit at 204.660 s gives the driver a type-`0x37` hit direction
at offset 2811370 with 0 HP, critical mask `0x10` and the blocked flag
clear. Vehicle method 10 at 2811498 carries segment effect 6 and
material effect 0. The effects and material codes occupy the low byte of
the packed segment and the low nibble of its packed parameters
respectively. The damage field measures hull HP loss. The critical mask
uses separate bits for damaged devices, destroyed devices and crew roles.
[Critical mask parser](references/wot-src/sources/res/scripts/client/gui/shared/crits_mask_parser.py),
[ordered device and crew role lists](references/wot-src/sources/res/scripts/common/items/vehicles.py),
[effect codes](references/wot-src/sources/res/scripts/common/constants.py)

Two victim-view recordings give the following comparisons. The offsets are
headers in the inflated stream. In each type-`0x37` record the 21-byte hit
direction starts at payload offset 7.

| Replay and XML label | Clock | Hit direction offset and critical mask | Vehicle method 10 offset and effects |
| --- | ---: | --- | --- |
| [1817](https://wotlytics.com/api/v1/replays/1817/download/), `v.2.4.2.1 #1011`, SHA-256 `ab0ff2cc393836f1fcacab5f30f9727224d597fbe47e1613c4be4ca43302d17d` | 141.210 s | 1834559, `0x10` (track damaged), 186 HP | 1834772, chassis segment 6, material 0 |
| Same recording | 256.310 s | 3192643, `0x80000` (gun destroyed), 0 HP | 3192775, hull segment 5, material 0, shield flag set |
| [1709](https://wotlytics.com/api/v1/replays/1709/download/), `v.2.4.2.0 #1007`, SHA-256 `725db65c87bf4d79c0567859e375ebee0d6912a795410a5bb175df23d659f392` | 111.910 s | 1498779, `0x10000000` (loader injured), 424 HP | 1499116, turret segment 5, material 4 |

The component holding the hit point can differ from the damaged internal
module or crew role. Multiple simultaneous criticals can also contribute
to one direction mask. These captures establish the field combinations
shown above. They do not determine the prioritization of every simultaneous
critical by the production server.

## Direct-fire HE through cover and identified HESH rounds

These public EU recordings report `v.2.4.2.1 #1011`. The registered
`WorldOfTanks.exe` SHA-256 was
`0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`.
Record offsets are relative to the inflated playback stream.

| Map and recording | Viewpoint | Records | SHA-256 |
| --- | --- | ---: | --- |
| [Himmelsdorf 1745](https://wotlytics.com/api/v1/replays/1745/download/) · [sample](replay-samples/wotlytics-1745.wotreplay) | IS-4 observing an Object 268 | 174,399 | `ae22e2c76d92c0119fd786d568686bd02515d5a865706d805f95b27bb1a177e0` |
| [Nebelburg 1746](https://wotlytics.com/api/v1/replays/1746/download/) · [sample](replay-samples/wotlytics-1746.wotreplay) | Ares 90 observing an FV4005 | 146,055 | `fc00498557fa1de44dcc89658cc40c5759f98dc6efbe3a0d1be7a6ce5ea6c041` |
| [Cliff 1780](https://wotlytics.com/api/v1/replays/1780/download/) · [sample](replay-samples/wotlytics-1780.wotreplay) | FV215b (183) firing HESH | 172,816 | `0c39d78886abae61c87dd139f3cfe873d5ab394270c50b30af5cc3be78ce2735` |
| [Paris 1818](https://wotlytics.com/api/v1/replays/1818/download/) | FV4005 firing HESH | 86,785 | `fd935f741a334848ce37fae7e14a0ca59f1ece62b1f47dc0b5c19ac57955a603` |

**HE through metal cover.** At 202.210 s on Himmelsdorf, the Object 268 fired
152 mm HE shot 22305436. The equipped M-64 gun's only HE round in the
current catalog is `_152mm_53_OF_551M_268`. The tracer crosses fragile
`0x7d7c00b7` 64.51 m from the muzzle. Its type-`0x24` change at the
same playback time ends in `00 b7 01`, the matching index and
shot-destruction flag. At 202.310 s, method 28 stops the same tracer at
(−188.898, 2.169, −171.664), another 32.84 m along its path. The T-100 LT's
method 10 has two hull points with segment effects 3 and 4 and params
`0x0005f013` on both. Method 4 reports 461 → 137 HP. The observing IS-4
receives the public tracer, destruction, hit and health changes. Its
recording covers neither combatant's private HUD.

**Scenery surrounding a ground burst.** The FV4005 on Nebelburg fired 183 mm
shot 29385450 at 35.145 s. At 35.745 s method 67 places the explosion on
the ground at (245.895, 7.882, 248.725). Its nine references name items
`0e`, `24`, `56`, `21`, `5f`, `57`, `23`, `54` and `55` of chunk
`0x8181`. Every reference carries the collision face's material 73.
At the same timestamp nine type-`0x24` updates change their durable scenery
state. Item `0e` is a falling column. The other eight are fragiles. The
nearest vertices of those intact collision meshes are all within 5.05 m
of the endpoint, the scenery radius of both HE rounds available to the
FV4005. The Ares 90's viewpoint identifies the HE family. Only the shooter's
ammunition distinguishes the two rounds. The command regression fires the
compatible HESH, matches the terrain endpoint within 0.15 m and checks
all nine references. At inflated offset 1268482 the `fallenColumns` append ends
in `00 0e 14`. The placement pivot is (243.740, 7.729, 244.895).
The horizontal direction from the explosion to the pivot gives −2.629 rad
and encodes as `0x14`, including zero initial speed. The shell's forward
direction would give `0x94`. The regression checks the recorded fall byte
in the area update delivered to both participants. The client decodes each reference as a chunk, item
and material before synchronizing the explosion with the independent
scenery state changes. [Native reference decoder](references/wot-src/sources/res/scripts/common/helpers_common.py#L148)
[Client scenery synchronization](references/wot-src/sources/res/scripts/client/AreaDestructibles.py#L319)

**HESH penetration from the shooter's seat.** The FV215b (183)'s L4 gun can
load both `_183mm_HESH` and `_183mm_HE_Mk1`. Both have tracer kind 1,
the same caliber, muzzle speed and damage. Their nominal penetration is
230 mm and 92 mm respectively. At 237.500 s on Cliff, the firing client's
type-`0x37` ammunition update records seven rounds remaining of `0x525a`,
the HESH shell. At 238.000 s, method 28 stops shot 23818464 on the
WZ-113G FT. The shooter's method 54 returns `0x0010a010`, including
main armor pierced by the projectile, main armor pierced by the explosion
and a device pierced by the explosion. Method 10 carries one hull point
with segment effect 4, params `0x00072514` and 1,771 damage. Method 4
reports 1,860 → 89 HP. Native playback shows the FV215b’s damage counter
move from 2,901 to 4,672 and its selected HESH count from eight to seven.
At 11:32 the HUD identifies the WZ-113G FT and shows 1,771 damage.
[Native shooter HUD](replay-samples/wotlytics-1780-hesh-hit.jpg)

On Paris, the FV4005's ammunition update identifies
its HESH Mk. 1 as `0x7f05a`. At 156.460 s its shot 4891127 kills an
Emil II for 1,430 HP. Method 54 returns `0x0010ad11` and method 10 carries
one chassis point with effect 5. These captures distinguish the two
vehicles' HESH rounds from their other HE rounds using the shooter's
ammunition rather than the shared tracer family.

**Screen impact without hull damage.** On Mines, an observing Vz. 71 Tesák
records another FV4005 firing 183 mm HE. At 159.110 s shot 4483806 stops
on a Type 71. Method 10 carries only a gun point, resisted effect 3, zero HP
and `lastMaterialIsShield=1`. The round's exact HE variant and the private
shooter result are unavailable from this seat. A controlled shot with the
FV4005 HESH checks both a resistant screen at the recorded gun contact and a
thin screen with no hull behind it. Each costs zero hull HP. The first stops
the tracer there and the second lets it continue. The tracer, stop and gun
impact are at 3009412, 3013131 and 3013706. SHA-256
`96aa67f584725dcfdcb59b2fe00b255f8459d75f93478ec2a19842626eecbfbb`.
[Mines 1748](https://wotlytics.com/api/v1/replays/1748/download/)

```sh
cargo wot-replay records docs/replay-samples/wotlytics-1745.wotreplay 3916474 3917880 3918448 3919717 3919817
cargo wot-replay records docs/replay-samples/wotlytics-1746.wotreplay 1260267 1268106 1268482 1268507 1268533 1268559 1268585 1268611 1268637 1268663 1268689
cargo wot-replay records docs/replay-samples/wotlytics-1780.wotreplay 3265361 3265492 3271746 3271786 3272040 3272097 3272181
cargo wot-replay records .local/replays/1818.wotreplay 2339071 2339202 2342254 2342294 2342866 2342950
```

The shot-command regressions load the gun's compatible shell from the EU
catalog and mount the struck hull mesh at its published position and
orientation. They use the recorded launch velocity and gravity on the
extracted map. On Himmelsdorf the moving T-100 LT is held at its 202.310 s
pose. The shell destroys the recorded metal fragment, spalls the tank and
stops within 1.2 m of the observed endpoint. On Cliff, HESH pierces
the WZ-113G FT within 0.1 m of the observed endpoint. Substituting
the same gun's ordinary HE produces nonpenetrating spall at that plate.
Both tests check the separate shooter result, victim indicator and
public hit points. Combat RNG is disabled for these comparisons.
[Shot-command tests](../src/battles/src/infrastructure/projectile_tests/flight/replay_shots/high_explosive.rs)

## HE non-penetration and ricochet feedback

Three EU recordings of `v.2.4.2.0 #1007` show different views of HE
strikes. The registered EU installation reports the later XML label
`v.2.4.2.1 #1011` and executable SHA-256
`0d7d61866dfe8f884a76f31a6c91308662b27e0ff09f14f08647234048c939f6`.
Record counts below come from `cargo wot-replay summary`.

| Replay | Map | Records | SHA-256 |
| --- | --- | ---: | --- |
| [1664](https://wotlytics.com/api/v1/replays/1664/download/) | Pilsen | 164,807 | `fb95b070dd2663cf58d2f192774873f9ebb8daf6ca314c540918be5545b19086` |
| [1665](https://wotlytics.com/api/v1/replays/1665/download/) | Lakeville | 145,037 | `226b6418c16f0bd2c9a6cf3a9d9221e1cb7996a21630ed9e1277e2b07fe1f48a` |
| [1706](https://wotlytics.com/api/v1/replays/1706/download/) | Glacier | 157,128 | `0b5c112906979daa020ced84829821055ec6a4ad8087ffb529446d1030abd79a` |

| Recorder's view | Shot and target | Evidence in the inflated playback stream |
| --- | --- | --- |
| Pilsen, third vehicle | At 734.795 s a Manticore (557107913, team 2) struck a living IS-7 (557107917, team 1) with 105 mm HE. | Tracer 160256388 at 7093025 has kind 1 and ricochet byte 0. Method 28 at 7093700 stops it. Method 10 at 7094279 has one gun point, segment `0x3531d85729ca0303` (effect 3), params `0x00041a13`, damage 0, and `lastMaterialIsShield=1`. The IS-7 fires again at 754.495 s. The Jagdpanzer E 100 recorder had neither participant's private feedback for this shot. |
| Lakeville, shooter | At 475.595 s the Vz. 44-1 (19834813, team 2) fired 105 mm HE at the Super Hellcat (19834824, team 1). | Avatar method 37 at 5668758 gives shot 178219577, shell kind 1, legacy/prefab 31/1 and ricochet byte 0. Method 28 at 5668832 stops that shot. Method 54 at 5668872 returns flags `0x00102020` for the target. Vehicle method 10 at 5669486 carries two hull points with the same coordinates, segment effect codes 3 and 4, and params `0x00041a13` on both. Method 4 at 5669586 reports 800 → 564 HP. |
| Lakeville, shooter | At 179.005 s the same tank fired 105 mm APCR at King Tiger (Captured) (19834835, team 1). | Tracer 177893945 at 2593187 has shell kind 4 and ricochet byte 0. The turret impact at 2594056 has segment effect 1, params `0x00041a42` and zero damage. At 179.105 s, method 37 at 2594847 reuses the shot ID with ricochet byte 1 and a new velocity. The shooter's method 54 at 2594961 returns `0x00100028`. |
| Glacier, victim | At 678.165 s the SU-100M1 (539000431, team 2) took a 149.1 mm HE hit from an O-I (539000413, team 1). | Shot 4178164 launches at 5945246 and stops at 5948350. Vehicle method 10 at 5948610 has hull segment effects 3 and 4 with params `0x0005d313`. Method 4 at 5948722 reports 737 → 624 HP. At 5948479 the victim's type-`0x37` payload contains `VEHICLE_HIT_DIRECTION` at byte 7 with damage 113, critical mask 0, `isBlocked=false` and `isShellHE=true`. Event 10 in the same record gives received damage 113, shell class 5 and shot reason 0. |
| Glacier, victim | At 693.765 s a separate 155 mm HE shell exploded on scenery and affected the same SU-100M1. | Avatar method 67 at 6044664 explodes shot 4190452. The victim's type-`0x37` record at 6044822 carries 0 HP, critical mask `0x10`, `isBlocked=false` and `isShellHE=true`, followed by received-critical event 9. There is no tanking event 5 for this attacker at the impact. This example measures splash. |

For the Lakeville HE shell, `0x00102020` combines direct projectile,
positive-damage-factor armor resisted the projectile, and positive-damage-factor
armor pierced by explosion. The ricochet bit (`0x8`) is clear. The paired
resisted and damaging hit points, received HP loss and shooter's event 7 agree.
The APCR comparison has both the ricochet bit and a recorded reflected tracer.
In these type-`0x08` records the header carries entity, method and argument size
as little-endian `u32` values. Each method-10 hit point carries network ID
(`u32`), segment (`u64`) and params (`u32`). The segment low byte is the
client's effect code. Params also carry a hit-effect code, so recording both
fields matters when multiple points share a contact.
[Client effect and flag definitions](references/wot-src/sources/res/scripts/common/constants.py#L1331),
[hit-point decoding](references/wot-src/sources/res/scripts/client/VehicleEffects.py),
[direction fields](references/wot-src/sources/res/scripts/entity_defs/alias.xml#L2209),
[feedback packing](references/wot-src/sources/res/scripts/common/BattleFeedbackCommon.py)

The retained Prokhorovka sample records a separate compound HE hit. At
690.840 s, LT-432 entity 553323838 fires 85 mm HE shot 195334571, hits
enemy 553323833 and deals 89 HP. The method-54 result at 5431542 is
`0x0010a120`, which also sets device-pierced bits for the projectile
(`0x100`) and explosion (`0x8000`). Method 10 at 5431994 carries a gun
point with segment effect 0 and a hull point with segment effect 4.
The result describes the whole incident. It does not identify a device by
name. [Retained replay 1344](replay-samples/wotlytics-1344.wotreplay)

The shooter and victim samples show that HE can damage a tank after
failing to penetrate its main armor. The IS-7’s screen stopped an HE
round for zero damage. Its owner’s directional indicator is outside that
recorder’s viewpoint. Wargaming defines damage blocked by armor for AP,
APCR and HEAT rounds and documents that HE cannot ricochet.
[Vehicle statistics](https://developers.wargaming.net/reference/eu/wot/tanks/stats/?r_realm=eu)
and [HE shell behavior](https://wargaming.net/support/en/products/wot/article/15053/).
Matching outgoing commands and both recipients' private
feedback to a single impact requires a bidirectional capture.

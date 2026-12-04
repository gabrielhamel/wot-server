# QuickyBaby

QuickyBaby is a standalone gRPC bot connector. It registers one display name
and coordinates its seats by battle and team. Each tank steers, aims and
fires from its own observations. It resolves the selected arena ID to its bounds, spawns and geometry, and the equipped module IDs to gun limits, mount offsets, track width and shell definitions, using the packaged client resource bundle through [Game Resources](../../src/resources/README.md).

The published image includes the full bundle. For a native installation, place the
complete extracted `resources/` directory beside `bot-quickybaby`. It can then
start from any working directory with just the endpoint.

```sh
/path/to/bot-quickybaby --endpoint http://wot-server:20018
```

For a source checkout, select the bundle explicitly.

```sh
cargo run --locked -p bot-quickybaby -- --resource-dir /path/to/resources
```

Select **QuickyBaby** under **Behavior** in Admin → Battles. Use `--endpoint`
to connect to a different server, or `--name` to change the dropdown label.
See the [bot control guide](../../docs/bot-control.md) for the stream contract.

## Container

Tagged releases publish the ARM64 connector to
`ghcr.io/gabrielhamel/wot-bot-quickybaby` with `latest` and release-specific
tags. The container carries the same tested resource bundle as the server.
Run it on a Docker network that can resolve the server address.

```sh
docker run --rm --network wot ghcr.io/gabrielhamel/wot-bot-quickybaby:latest \
  --endpoint http://wot-server:20018
```

See the [release container guide](../../docs/container.md#quickybaby-image)
for publication.

## Architecture and telemetry

The domain owns pursuit, steering and firing decisions. The application
keeps one controller per seat, applies the chosen settings and schedules
commands. The infrastructure adapters load local geometry, mounted armor and ammunition, open the gRPC
stream and export telemetry. The shared [bot protocol](../../src/bot-protocol/README.md)
defines the connector boundary.

Set `OTEL_EXPORTER_OTLP_ENDPOINT` to send traces, logs and metrics to the same
collector as the server. QuickyBaby defaults to `wot-bot-quickybaby` as its
telemetry service name. See the [telemetry guide](../../docs/telemetry.md#trace-structure)
for command traces and metrics.

| Term | Meaning |
| --- | --- |
| Connector | A QuickyBaby process registered with the server over gRPC. |
| Seat | An assigned vehicle in a battle with its own controller state. |
| Contact | An enemy vehicle observed through spotting or the minimap. |
| Waypoint | A patrol or last-known position the controller drives toward. |

## Tuning

QuickyBaby reads its AI settings at startup and uses them for every seat that
the process controls. Run separate instances with distinct `--name` values
to make multiple presets available in the same server. For example:

```sh
cargo run --locked -p bot-quickybaby -- \
  --resource-dir /path/to/resources --name "QuickyBaby wide patrol" --waypoint-metres 8
```

Run with `--help` to see the full list of flags and defaults.

| Flag | Default | What it controls |
| --- | ---: | --- |
| `--ally-distance-metres` | 65 | Mobile bots regroup when the nearest living ally is farther away |
| `--pursuit-metres` | 300 | Maximum distance to pursue an enemy the bot cannot engage from its current position |
| `--he-penetration-chance` | 0.8 | Minimum estimated penetration probability to prefer HE over another available shell (strictly greater) |
| `--probe-metres` | 10 | Obstacle lookahead in metres |
| `--max-grade` | 0.65 | Maximum terrain grade, measured as rise per metre |
| `--waypoint-metres` | 5 | Arrival distance in metres for patrol waypoints and last known enemy positions |
| `--stuck-ticks` | 30 | Time without movement before reversing, in 100 ms ticks |
| `--reverse-ticks` | 12 | Reverse attempt duration in 100 ms ticks |
| `--focus-ticks` | 200 | Time without pursuit progress before switching targets, in 100 ms ticks |
| `--progress-metres` | 1 | Distance in metres that counts as progress |
| `--steering-radians` | 0.16 | Steering alignment tolerance in radians |
| `--fire-alignment-radians` | 0.004 | Gun alignment tolerance before firing, in radians. The comparison allows at least half the native gun-angle step on each axis |
| `--fire-speed-mps` | 0.35 | Maximum hull speed before firing, in metres per second |
| `--fire-turn-radians-per-second` | 0.08 | Maximum hull turn rate before firing, in radians per second |

For setups previously tuned in the dashboard, pass the corresponding flags
when starting the connector. The dashboard drops obsolete overrides when
restoring saved battle setups. The gRPC `BattleStarted` message no longer
carries a `bot_parameters` field. Update QuickyBaby to apply custom values
through the startup flags.

## Behavior

Mobile bots regroup with the nearest living ally, including human teammates.
Once separated, they close to half the regroup distance before resuming pursuit
or patrol. Living seats on the same team and in the same battle contribute
focus votes when their teammate can see them or has them on the minimap.
Only enemies already reported to the deciding seat can receive a vote.
Each seat ranks known enemies by their reported
HP. On equal HP it prefers the enemy visible to more friendly seats, then the
enemy already targeted by more seats, then the lower vehicle ID. A bot can
turn and fire from its current position or close on a target within its
configured pursuit distance. It reconsiders the target as health and sightings
change. A mobile bot can pursue a last known position until it arrives or
stops making progress. Without a contact it searches toward the opposing
spawn and then patrols.

When cover hides a visible target's centre, the connector checks sampled points
on the rendered model for an exposed plate within range.

Steering probes local scenery, visible vehicles, arena boundaries and terrain
grade. A mobile bot drives straight through crushable scenery on its route.
If it pushes against a fragment without making enough progress, it reverses
and looks for a detour. Solid foundations and nearby vehicles still block the
route. Each seat tracks the native scenery destruction it has observed. It can stall
in enclosed terrain or on routes that require a long detour. The bot reads the fitted gun’s shot definitions from the local client resources
and matches them to the shell IDs in its ammunition inventory. Each match supplies
the effective range, muzzle velocity and gravity used for aiming. It waits for
its selected shell to load and for the gun and hull to settle before firing.
It also checks its shot path against visible teammates, using each ally’s
locally estimated dimensions and hull and turret centres for clearance.

For a known enemy behind destructible cover, the bot checks the full game
trajectory against local map geometry. Unconfirmed fragments use full catalog durability. It prefers a round that can break the cover and still damage the
enemy. It reads the shoot-through HP limit and estimates the penetration
cost from the shell override or the catalog’s default material at nominal
penetration. The HE threshold accounts for this cost across multiple fragments.
When a round will stop in the cover, the bot can fire to remove it and
reassess on the next shot. Solid scenery or terrain behind the destructible
blocks that shot.

For a visible target, QuickyBaby loads the public chassis, hull, turret and gun
meshes. When both tracks are intact, it prefers a path that can damage both
a track and vehicle HP. It can spend one round on a track-only opportunity,
then prioritizes HP damage after the shot acknowledgement or a visible track break.

The bot prefers HE when the estimated chance of penetrating an exposed HP-bearing
plate exceeds its threshold, 80% by default. It requires the complete mounted
model and accounts for penetration lost through cover. Stock roll bounds can
establish a definite result. For a threshold inside those bounds, an explicit
uniform stock roll gives an estimate. With insufficient evidence, the bot
prioritizes available AP or APCR by estimated penetration and rated penetration
at range. An HE-only gun can still use its ammunition. The estimate describes
an aimed path through the game model and excludes gun dispersion.

SPGs hold position even when separated from their team. They can turn the hull
to bring a target into the gun's traverse limits. They use the equipped shell’s
game trajectory to test the arc against terrain and scenery. A currently
spotted enemy outside draw distance can be engaged at its reported minimap
position using local terrain height. A lost contact supplies no firing point.
An observer following the SPG can press Space to watch its native strategic
view at the chosen aim point.

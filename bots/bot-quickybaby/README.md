# QuickyBaby

QuickyBaby is a standalone gRPC bot connector. It registers one display name
and maintains independent pursuit, navigation and aiming state for every
assigned tank. It loads terrain and static scenery from the same extracted
resource bundle used by the server, through the [Game Resources map reader](../../src/resources/README.md).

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

The previous `ghcr.io/gabrielhamel/wot-server:bot-quickybaby-latest` tag
remains available as an alias. See the [release container guide](../../docs/container.md#quickybaby-image)
for publication.

## Architecture and telemetry

The domain owns pursuit, steering and firing decisions. The application
keeps one controller per seat, applies the chosen settings and schedules
commands. The infrastructure adapters load local map geometry, open the gRPC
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
| `--probe-metres` | 10 | Obstacle lookahead in metres |
| `--max-grade` | 0.65 | Maximum terrain grade, measured as rise per metre |
| `--waypoint-metres` | 5 | Arrival distance in metres for patrol waypoints and last known enemy positions |
| `--stuck-ticks` | 30 | Time without movement before reversing, in 100 ms ticks |
| `--reverse-ticks` | 12 | Reverse attempt duration in 100 ms ticks |
| `--focus-ticks` | 200 | Time without pursuit progress before switching targets, in 100 ms ticks |
| `--progress-metres` | 1 | Distance in metres that counts as progress |
| `--steering-radians` | 0.16 | Steering alignment tolerance in radians |
| `--fire-alignment-radians` | 0.004 | Gun alignment tolerance before firing, in radians |
| `--fire-speed-mps` | 0.35 | Maximum hull speed before firing, in metres per second |
| `--fire-turn-radians-per-second` | 0.08 | Maximum hull turn rate before firing, in radians per second |

For setups previously tuned in the dashboard, pass the corresponding flags
when starting the connector. The dashboard drops obsolete overrides when
restoring saved battle setups. The gRPC `BattleStarted` message no longer
carries a `bot_parameters` field. Update QuickyBaby to apply custom values
through the startup flags.

## Behavior

QuickyBaby searches toward the opposing spawn, then patrols when it has no
contact. It acquires the nearest live enemy it knows about through the battle's
spotting rules and keeps that target through reloads and temporary loss of
contact. It pursues the last known position and looks for a new target if it
arrives without regaining contact, the pursuit stalls, or the target is
eliminated.

Steering probes local scenery, visible vehicles, arena boundaries and terrain
grade. The bot tries alternate headings or reverses when blocked. It can stall
in enclosed terrain or on routes that require a long detour. It uses the
fitted gun's range, turret limits, ammunition and reload timing. It checks for
clear terrain and scenery before braking, then fires at the visible target's
current position after the gun and hull settle.

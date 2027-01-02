# Native battle client

`wot-client` runs one UDP session per participant. It accepts a temporary
login issued for a seat. The connector owns assignment and cancellation.
Client instances share read-only script definitions and a bounded cache of
vehicle data from the local resource bundle. Every session has its own socket,
cipher, channel, entity selection and replica.

| Module | Responsibility |
| --- | --- |
| [Application](src/application.rs) | Open the session, send `setClientReady` after the Avatar, vehicle and HUD arrive, dispatch commands and receive post-round traffic until the entity reset, and handle cancellation or timeout. |
| [Connection](src/infrastructure/connection.rs) | Hand off from LoginApp to BaseApp, authenticate and enable entities. Exchange encrypted [Mercury](../../src/shared-infrastructure/mercury/) packets and maintain ACKs and retransmissions. |
| [Replication](src/infrastructure/replication.rs) | Decode entity creation, properties, poses, method calls and NRL component updates against the bundle. |
| [Native stream](src/native.rs) | Preserve each accepted bundle, its original packets and ordered engine elements, property slots and method arguments. |
| [NRL](src/nrl.rs) | Report node creation, HUD changes, field patches, method calls and unlink operations with the index of the applying element. |
| [Loadout](src/loadout.rs) | Resolve vehicle descriptors, track identifiers and gun pitch limits using [Game Resources](../../src/resources/). |
| [Controls](src/infrastructure/controls.rs) | Encode driving, aiming, firing, settings, battle chat, map pings, gun markers and observer controls using the active Avatar and Vehicle method tables. |
| [Domain](src/domain.rs) | Local observations and actions for an in-process controller. |

A **seat** is identified by its arena and native vehicle entity ID.
An **observation** is a local interpretation of received packets.
An **action** requests native entity methods or an engine element. Stationary
participants complete the same login, readiness and network maintenance
without issuing driving commands.

## Diagnosing admission

Follow the two `client.handshake` spans under `client.session`. The
`login_app` stage requests admission and records the numeric reply code.
The `base_app` stage uses the address returned by LoginApp and completes
when the client receives its session key. Check `server.address`,
`server.port`, `output.attempts` and `output.outcome` on each stage.
A timeout means five attempts elapsed without a reply. Cancellation
records the number of attempts made before the session stopped.

## Reading a session

Use `Client::run_native` with a bounded channel of `NativeBundle` for the
complete battle stream. `packets()` borrows the decrypted datagrams in
each accepted bundle after transport ordering and deduplication. Login
credentials and ticket exchanges are outside this stream. Treat the raw
packets as private session data and keep them out of telemetry.

`elements` preserves order and repetitions, including native events a graphical
client might hide. Entity calls retain the actual target ID and typed arguments.
Creation includes both the Avatar cell and its static components. Use the
`nrl` changes to follow dynamic components, including the roster, driver and
spectator HUDs, fire, gun marker and Sixth Sense. Each change identifies the
create or apply element that made it visible. A late update for an unlinked
node remains available as unknown data. No state carries across sessions.

`observations` provides the smaller projection consumed by `Client::run`.
It includes the period clock in server seconds and the numeric round winner
and reason. The driver's HUD keeps gun cooldown and magazine refill in
separate timer slots, in that order. A controller that needs individual effects, full ammo rows,
consumables or camera bindings should read the corresponding native changes.
Both paths use the same commands and readiness checks. Drain the bounded
receiver continuously. If a send stalls for two seconds the session fails.

Use `Action::ConfirmVehicleSeason` with the compact vehicle type from the
roster and the map's `ArenaSeason`. Read the matching `onCmdResponse`
from the native stream. `Action::KillCamSimulationData` toggles the Avatar's
own preference and returns a property update only when it changes.

Use `Action::chat`, `Action::ping` or `Action::messenger` with a request ID
to correlate responses in the native stream. `Action::RemoteCameraAt` takes
a camera timestamp in server seconds. `Action::ChangeSetting` and the
typed setting helpers share the Avatar method. A controller chooses its
actions and cadence independently of the graphical client's UI.

`Action::DriveFlags` preserves all 128 combinations of the seven movement
bits accepted by Battles. Use `Action::Drive` for ordinary driving.
`Action::Engine` exposes the [11 additional engine elements](src/infrastructure/controls/engine.rs)
that BaseApp reads and skips. The caller supplies the body and chooses
delivery through the bundle. Fixed sizes are enforced by the types and
the two variable bodies are limited to 65,535 bytes each. Neither session
mode invents these samples or infers when the graphical client sends them.

Single commands use reliable delivery. `Action::bundle(commands, reliable)`
groups one or more actions in order under one session key. For example, put
`Action::Engine(EngineElement::SendToCell)` before `Action::Fire` to send
the marker and the shot together. A bundle can also select unreliable
delivery for a single camera sample. Empty or nested groups and groups
over the element limit are rejected. An oversized payload or fragment
count discards the entire group before any datagram is sent.

Run `cargo test -p wot-client` for the local encrypted UDP handshake and
descriptor tests. With `WOT_RESOURCE_DIR` pointing at the extracted bundle,
run `cargo test -p wot-client -- --ignored` to check the native method tables,
local gun geometry, entity replication, component lifetimes and scenery.
See [bot control](../../docs/bot-control.md) for wire validation limits.

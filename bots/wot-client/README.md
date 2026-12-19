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
| [Loadout](src/loadout.rs) | Resolve vehicle descriptors, track identifiers and gun pitch limits using [Game Resources](../../src/resources/). |
| [Controls](src/infrastructure/controls.rs) | Encode driving, aiming, firing, settings, gun markers and observer controls using the active Avatar and Vehicle method tables. |
| [Domain](src/domain.rs) | Local observations and actions for an in-process controller. |

A **seat** is identified by its arena and native vehicle entity ID.
An **observation** is a local interpretation of received packets.
An **action** requests one or more native entity methods. Stationary
participants complete the same login, readiness and network maintenance
without issuing driving commands.

The server sends its regular player traffic, including events a graphical
client might choose to hide. This library consumes those packets and
projects the fields needed by its controllers. It does not reproduce
rendering, UI policies or the entire game client's behavior.

Run `cargo test -p wot-client` for the local encrypted UDP handshake and
descriptor tests. With `WOT_RESOURCE_DIR` pointing at the extracted bundle,
run `cargo test -p wot-client -- --ignored` to check the native method tables, local gun geometry, entity replication and scenery.

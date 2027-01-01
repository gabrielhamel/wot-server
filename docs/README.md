# Documentation

Start with the [server guide](server.md) to run the PostgreSQL login/garage milestone.
The [WG Toolkit research reference](wg-toolkit/README.md) records earlier protocol
findings and emulator behavior. The [server guide](server.md#protocol-implementation)
maps the implementation maintained here.

The [research references](references/README.md) guide describes the four pinned
Git submodules and their setup. All `docs/references/` paths in these guides are
relative to the repository root.

The C++ BigWorld engine source is available at
`docs/references/BigWorld-Engine-14.4.1` as a reference for networking
and game code. Version 14.4.1 is an older engine version; Wargaming may have
evolved its implementation since. Findings from this source describe that
version unless confirmed against the supplied World of Tanks client or the
existing reverse-engineering work in `wg-toolkit-rs`. Its availability does not
establish compatibility with the current client.

| Topic | Guide |
| --- | --- |
| Contribution scope, manual verification, and regression tests | [Contributing](../CONTRIBUTING.md) |
| Docker startup and game server-list setup | [Docker quickstart](docker-quickstart.md) |
| Discovering, installing and updating the compiled research client | [Game client setup](game-client.md) |
| Preparing runtime game data | [Resource extraction](resources.md) |
| Publishing and running the Docker image | [Container image](container.md) |
| Required operation spans, SQL tracing, queue propagation and verification | [Telemetry](telemetry.md) |
| Complete span attribute inventory, meanings and emission conditions | [Span attributes](telemetry-attributes.md) |
| Running the server, database and client configuration | [Server guide](server.md) |
| Managing players and garages, granting items and launching Training battles | [Player Administration dashboard](admin.md) |
| Researching, buying and selling tanks, and buying garage slots | [Tank progression](vehicles.md) |
| Researching, buying and installing tank modules | [Module progression](modules.md) |
| Loading, unloading and buying tank shells | [Garage ammunition](ammunition.md) |
| Shopping from the player dashboard or in-game garage | [Store](store.md) |
| Official EU Store categories and regular prices | [Store catalog](store-eu-catalog.md) |
| Unimplemented Store offers and account products | [Missing Store features](store-missing-features.md) |
| Buying, mounting and demounting equipment | [Garage equipment](equipment.md) |
| Buying and mounting consumables and setting auto-resupply | [Garage consumables](consumables.md) |
| Seasonal camouflage, paint, decals, inscriptions, effects and 3D attachments | [Garage camouflage and exterior customization](camouflage.md) |
| Buying and mounting equipment and crew directives | [Garage directives](directives.md) |
| Arena lifecycle, round state and battle ownership | [Battles](../src/battles/README.md) |
| Connector registration, temporary seats and native Mercury clients | [Bot control](bot-control.md) |
| Hosted lobbies, invitations, rosters and team readiness | [Training Rooms](../src/training-rooms/README.md) |
| World of Tanks gameplay rules and current server coverage | [Battle mechanics](battle-mechanics.md) |
| Vehicle ramming damage, contact armor and loadout modifiers | [Vehicle ramming](ramming.md) |
| Post-battle scores, private reports and garage retrieval | [Native post-battle reports](battle-results-wire.md) |
| Inspecting official-client battle recordings and measuring movement | [Battle replay research](battle-replays.md) |
| Managing crew, perks, training and barracks | [Garage crew](crew.md) |
| Viewing and selling unmounted stock | [Garage Depot](depot.md) |
| Contacts, player search and private conversations | [Social protocol](social.md) |
| Safe Rust and client-packet resilience findings | [Resilience audit](resilience-audit.md) |
| Installed game configuration and live garage validation | [Client validation](client-validation.md) |
| Protocol and resource changes between client releases | [Client breaking changes](client-breaking-changes.md) |
| Offline executable mapping and current findings | [Binary mapping](binary-mapping.md) |
| Implemented context relationships | [Context map](../CONTEXT_MAP.md) |
| Context responsibilities, published contracts and storage ownership | [Bounded contexts](bounded-contexts.md) |
| Mapper verification and external-client checks | [Testing](testing.md) |
| Packages, dependencies and responsibility ownership | [Workspace map](wg-toolkit/workspace.md) |
| Networking, script ABI, entities and replication | [Protocol model](wg-toolkit/protocol.md) |
| Login, hangar, account commands and battle transitions | [Session flows](wg-toolkit/session-flows.md) |
| Physics, weapons, maps and resource formats | [Gameplay and data](wg-toolkit/gameplay.md) |
| Gaps, proposed contexts and implementation milestones | [Reproduction plan](wg-toolkit/reproduction-plan.md) |
| Commands, test results and research caveats | [Verification](wg-toolkit/verification.md) |
| Every tracked Rust source file | [Source inventory](wg-toolkit/source-inventory.md) |
| IDs/methods derived from the supplied client resources | [Dispatch snapshot](wg-toolkit/dispatch-snapshot.md) |

Architecture rules and documentation maintenance requirements are in
[AGENTS.md](../AGENTS.md). The toolkit map records its audit baseline; its future
contexts remain planning material. The runtime contexts are Accounts, Social,
Player Sessions, Battles, and Player Administration. Each has its own Rust
library crate under `src/`, alongside the shared libraries and web workspace.
Binary Mapping and Resource Extraction run offline as workspace packages under
`tools/`.

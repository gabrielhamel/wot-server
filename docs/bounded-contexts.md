# Bounded contexts

## Naming and ubiquitous language

A bounded context defines where a model and its vocabulary have a consistent
meaning. Start by identifying the decisions the context owns and the terms used
by the people who work with those decisions. Choose a name that makes those
responsibilities recognizable to a player, operator, or domain specialist.

- Name the responsibility. **Battle Allocation** describes deciding which
  players enter which battle. A queue or worker is one way to carry out that decision.
- Check that the name survives an implementation change. **Social** still
  describes contacts and private conversations if the chat protocol changes.
  Protocols, transports, databases, UI frameworks, and architecture patterns
  belong in the names of adapters or in the context's implementation guide.
- Write one sentence describing what the context owns. Check that the name,
  glossary, and public contracts describe the same responsibility. If that
  sentence needs unrelated responsibilities, review the boundary before renaming.
- Distinguish player and operator contexts from supporting tools. A technical
  discipline can have its own vocabulary and model. Use that vocabulary for a
  tool's scope and label its role in the map.

## Rust workspace layout

Each server bounded context belongs in its own Rust library crate and Cargo
workspace member. A library owns its domain model, use cases, adapters, and
published contract. Context libraries, their shared dependencies, and the web
workspace live under `src/`. The server binary composes the libraries and
supplies their runtime dependencies through the [server runtime library](../src/server-runtime/README.md).
The library owns composition and keeps adapters and presentation in their
respective layers. The shared browser build and test workspace lives in
`src/server-runtime/src/infrastructure/web/`. Browser pages stay in their owning
contexts’ presentation layers.

Within a crate, layers can sit at the source root or inside a module named
for a responsibility the context owns. Moving files within the crate
preserves its published contract and transaction boundaries.
See the [directory guidelines](../AGENTS.md#directory-organization) and the
[layout assessment and implemented refactors](bounded-context-layouts.md).

A crate boundary lets Rust enforce visibility across contexts and lets Cargo
check or test one context with its declared dependencies. Workspace-wide
builds still compile the full dependency graph. For example, run
`cargo test -p wot-battles` to test Battles and compile its dependencies.

## Where shared code goes

Put a domain value in [Shared Kernel](../src/shared-kernel/README.md) when
multiple contexts need the same meaning and invariants. Keep the model small
and review changes with its consumers. A context's published contract stays
with its owner. The map shows the extracted kernel and its consumers using
[upstream and downstream relationships](https://contextmapper.org/docs/ar-extract-shared-kernel/).

Put reusable infrastructure in [Platform](../src/shared-infrastructure/README.md) when it
works independently of a domain context. Infrastructure specific to a workflow
stays with that workflow. Offline tools with their own inputs, outputs, and
research vocabulary remain explicit boundaries.

## Published contracts

Publish a contract at the owning context's entry point for every interaction
with another context. Document what each operation accepts, what it returns,
and who owns its invariants. The owner runs the command and commits its changes.
Consumers receive a result or read projection and adapt it to their own
language. Server composition creates the adapters and injects the services.

Expose the owning context's contract through its library's public API. Across
contexts, depend only on the published operations and their input and result
types. Keep internal modules, helpers, repositories, database handles, and
persistence models private to the crate. Keep Cargo dependencies acyclic. If a
context needs behavior that would introduce a cycle, define a port in the
context that needs it and wire its implementation in server composition.

Accounts, Social and Player Administration PostgreSQL factories expose opaque services and embedded
migrations to server composition. Player Sessions accepts a Battles adapter
binding supplied by the composition root after the shared BaseApp is ready.
Rust doctests check that private context types and modules stay inaccessible.
Fixtures that expose internals are gated behind `integration-test-support`.

Browser contexts publish their cross-context APIs through `web.ts`. The web
lint check enforces this entry point for relative imports, including dynamic
imports and TypeScript type imports. Pass context-specific behavior through the
published API, such as the dashboard's HTTP transport for the embedded Store.

The following workflows show where the implementing context makes its decision
and what its callers must supply.

| Workflow | Decision owner | Caller or adapter responsibility |
| --- | --- | --- |
| [Send battle chat](../src/battles/src/chat/domain.rs) | Battles derives the audience from the sender’s team, tactical unit and the arena’s global-chat setting. | The [Mercury adapter](../src/battles/src/chat/infrastructure/decode.rs) translates the native selector into a requested channel and carries the request ID through to the reply. |
| [Join a Training Room](../src/training-rooms/src/application/mod.rs) | The registry admits a member to one room. Joining that room again preserves the member’s seat and readiness. Closing the room releases its members. | Player Sessions translates the result to the native join response and publishes the room state. |
| [Launch a hosted training round](../src/training-rooms/src/domain/round.rs) | Training Rooms authorizes host-only roster, settings, invitation and kick commands, confirms the team and seat of each entrant, invalidates the confirmation when settings or the assigned roster change, and commits the room's transition into battle. | Player Sessions resolves live participants and loadouts, correlates the Battles preparation ID, checks session identity and garage revision, and collects transferred and failed admissions for both launch paths. The dashboard supplies each player as an observer, an owned vehicle with optional edits, or a custom vehicle. Battles validates the total duration across all round phases. |
| [Buy a Store offer](../src/accounts/src/offer_fulfillment/domain.rs) | Store sets bond vehicle terms and gold prices for selected crew skins and validates the quote. The Accounts garage checks ownership, collector research, garage capacity, item limits and affordability. It uses one eligibility decision for both display and purchase and reports a revision conflict whether detected during planning or commit. | Server composition supplies Store's terms to the Accounts catalog factory. Native garage purchases use resource prices. Player Sessions authenticates native entry, coordinates garage writes and delivers the committed result. |
| [Save a battle setup](../src/player-administration/src/battle_setup/domain.rs) | Player Administration owns per-administrator names, configuration snapshots and history of successful dashboard launches. | Player Sessions publishes duration and parameter checks for drafts and returns the roster names and handoff outcome on launch. |
| [Finish a round](../src/battles/src/domain/round.rs) | Battles' round model decides the result from elapsed time or the surviving teams and the cause of the check. A departure can yield a technical result while simultaneous lethal ramming can yield a draw. | The simulation applies events in order. The wire adapter translates the recorded result for the native client. |
| [Sell a garage vehicle](../src/accounts/src/domain/vehicle_sales.rs) | The Accounts garage model settles proceeds and demount fees and decides which fittings the player keeps and whether crew move to barracks or leave the roster. | The Accounts resource adapter resolves sale facts about the vehicle and its items. Player Sessions submits the revision-checked command and delivers the result. |
| [Use a crew book](../src/accounts/src/domain/crew_books.rs) | Garage checks eligibility for every recipient, awards training XP and consumes depot stock together. | The Accounts catalog adapter supplies book and vehicle facts. The revision-checked garage transaction persists the result. |
| [Grant currency](../src/accounts/src/application/grants.rs) | Accounts commits the balance and revision together. For a keyed grant it stores the operation receipt in that transaction and recognizes matching retries. | Player Administration authenticates the operator and passes the grant operation ID through Player Sessions. Player Sessions encodes the committed currency and absolute balance for the native garage. A replay returns the original grant revision and the current garage. |
| [Grant a depot item or special recruit](../src/accounts/src/application/grants.rs) | Garage changes the granted depot stock entry and its revision together. The crew roster rejects duplicate special recruits and enforces barracks capacity. | The Accounts resource adapter supplies eligible item, recruit and compatible vehicle facts. |
| [Update a block list](../src/social/src/application/mod.rs) | Social validates the selected players and applies the contact transitions in a single transaction. | Player Sessions parses the XMPP identifiers and sends the acknowledgement and block-list push after commit. |
| [Edit a legacy contact](../src/social/src/application/mod.rs) | Social returns the result of the committed contact edit. | Player Sessions acknowledges the edit and uses Social’s roster query for full roster reads. |
| [Change a friendship](../src/social/src/domain/friendship.rs) | Social decides how legacy and XMPP commands affect both directed roster entries. Both use the same roster capacity and preserve each command’s friendship semantics. | PostgreSQL holds the participant locks through commit. XMPP builds roster pushes and presence from the committed states and pre-resolved player names. |
| [Open or send private chat](../src/social/src/application/mod.rs) | Social owns the bilateral ignore decision. A recipient-directed send validates the message, checks the pair under lock and commits both recent windows and the message together. | Player Sessions adapts XMPP and legacy commands. Legacy checks Social for private-chat eligibility and verifies that the participants still have live sessions before delivery. |
| [Read private chat history](../src/social/src/infrastructure/conversations.rs) | Social reads retained messages under the same bilateral block rule. History reads preserve saved conversations and the windows restored at login. | Player Sessions applies the requested XMPP limit and sends the final history marker, including for an empty response. |

Social resolves account identities through Accounts' `PlayerDirectory`.
Accounts publishes Garage reads and writes separately from identity and
access operations. The two models share a schema so account and starter
garage provisioning remains atomic.

## PostgreSQL ownership and migrations

The server shares one PostgreSQL database and connection pool. Each persistent
context owns one schema and its own SQLx migration history. Define the context's
starting schema in one initial migration under its `infrastructure/migrations/`
directory. Add subsequent schema changes as new migrations. Keep runtime queries
schema-qualified. Contexts that hold state in memory need no schema.

Keep foreign keys, joins, views, and triggers within one context. Persist a
reference to another context as a scalar ID. Resolve or validate it through
the owner's published contract, and account for missing identities in the
consuming context. Calls that need another context's database access run
outside the caller's database transaction so both can use a single connection.

Accounts, Social and Player Administration track migrations in their own schemas. Applied context
migrations retain their checksums. See the [server guide](server.md#running)
for database setup.

## Review of the current names

The [context map](../CONTEXT_MAP.md) uses the names found in the code today.

| Current name | Assessment |
| --- | --- |
| Accounts | Familiar domain language for identity and account ownership. The context also owns much of the garage and progression. Revisit that boundary if those rules grow into a separate model. |
| Social | Owns contacts, private chat eligibility, durable conversations and retained history. |
| Player Sessions | Names the lifecycle it owns, from admission and handoff to disconnection. Mercury, XMPP, and garage command translation are responsibilities of its adapters. |
| Battles | Owns the live arena, participants, round progression and combat simulation. |
| Training Rooms | Owns hosted rooms, invitations, membership, confirmation of entrants and their room state through the round. |
| Store | Owns the storefront, bond vehicle and selected crew skin pricing, and quote validation for both channels. |
| Player Administration | Names the operator workflow for provisioning players, inspecting garages, granting resources or vehicles, and managing saved battle setups and launch history. |
| Shared Kernel | Names the small domain model maintained for use across contexts. It currently defines the local account ID. |
| Platform | Names the shared technical services used by the runtime contexts. It currently provides codecs and trace adapters. |
| Resource Extraction | Clear name for an offline compatibility tool that publishes a resource bundle for the runtime. Its language comes from the tool's users. |
| Binary Mapping | Clear name for the offline research workflow that maps executable structures and preserves the evidence for those mappings. |
| Game Client | The external system on the map. Its name identifies the integration partner. |

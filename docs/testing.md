# Testing

Pull requests run Rust formatting, Clippy, workspace tests, and the shared
web UI build and tests. Both Rust jobs cache Cargo downloads and compiled
dependencies between runs. The default Rust and browser tests run without a
game installation. The required `E2E Tests` job prepares a bundle from the
current EU client and runs the integration groups and end-to-end journeys.
Container builds and publishing run when a Git tag is created. See the
[container guide](container.md).

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --locked --doc --workspace
cargo test --workspace --all-targets --features integration-test-support
```

The server doctests check that Rust rejects access to private context APIs.
Integration tests import contracts and fixture helpers directly from the
crates that own them. The `integration-test-support` feature enables the
fixtures used by storage and protocol tests. Build the production binary
with the default features.

The integration suite builds a synthetic, rebased AMD64 PE in memory, invokes
the real CLI and compiles its generated Rust. It verifies initializer ordering
that differs from function address order, range expansion, callback branch
execution and refusal of unsupported calls, RTTI/vtable extraction, malformed
inputs and output overwrite rejection. Fixtures contain no game binary bytes.

To validate the supplied client explicitly:

```sh
WOT_GAME_DIR=/path/to/game cargo test -p wot-binary-map --test supplied_client -- --ignored
```

This opt-in test checks the documented executable hash, interface sizes and
ranges and the recorded toolkit movement callback lengths. It also compares two
runs for determinism and compiles generated Rust. It is not run in CI because
the game executable is an external input. See [findings](binary-mapping.md) for
version boundaries and expected evidence.

Context maps use `cargo context-maps` with Java 17+ and
Graphviz on PATH. The renderer validates CML, checks the pinned Context Mapper
archive's SHA-256, normalizes randomized graph attributes and publishes SVGs
only after all models render. The workflow regenerates them on `main`.

## Where a test belongs

Choose the smallest test that can observe the failure. A rule needs one set of
boundary cases. Repeat a case across layers when the outer layer can fail
independently, such as a rejected command that must leave the session usable.

| What could break? | Where to test it | Example |
| --- | --- | --- |
| A decision given known inputs | Domain unit test with explicit data and time | [Slot price and limit](../src/accounts/src/domain/vehicles/tests.rs) |
| State changes across decisions | Application test in the owning crate | [Revision after unloading or repeating a loadout](../src/accounts/src/application/ammunition_tests.rs) |
| Coordination, physics or packet handling using local inputs | Default Rust tests with deterministic fixtures or a loopback peer | [Solo queue deadline and fallback seats](../src/player-sessions/src/infrastructure/gateway/random_roster.rs), [battle fixture](../src/battles/src/infrastructure/test_arena.rs), [transport recovery](../tests/transport_resilience.rs) |
| Authored prices, models, map geometry or command definitions | Resource integration | [Catalog and equipment](../tests/catalog.rs), [native command encoding](../bots/wot-client/src/infrastructure/controls/tests.rs) |
| Atomic writes, migration, race or rollback | PostgreSQL integration | [Concurrent grants](../src/accounts/src/infrastructure/postgres/grant_receipts.rs) |
| Service response after an injected failure or a race | HTTP or session integration | [Stale garage recovery](../tests/support/session_flow.rs) |
| Browser interaction, request payload and trace parent | Page test with Testing Library and MSW | [Browser workspace](../src/server-runtime/src/infrastructure/web/) |
| Multiple live peers, reconnect, service handoff or a child process | End-to-end journey | [Garage login](../tests/garage.rs), [multiplayer queue](../tests/support/random_battle_flow.rs) |

Keep the default suite independent of the client bundle and PostgreSQL. When
adding a fixture-dependent test, select it in the [native runner](../tools/wot-e2e/src/suite.rs)
and check that the corresponding suite runs it. The runner skips the Battles performance
measurements named `measure_*`. The executable mapping and package extraction
checks require a full client installation and remain opt-in.

## Writing a Screenplay test

Start with the role whose behavior the test exercises. Give that **actor** an
**ability**, such as a garage connection, a loaded magazine or access to a
rendered page. A **task** changes state or performs an interaction. A
**question** reads an observation. Keep the expected outcome in the test so
the reader can see what distinguishes success from failure.

In the [ammunition tests](../src/battles/src/domain/ammunition.rs), firing
leaves two rounds in the magazine. Advancing the clock by five seconds restores
the third round. The same tasks exercise different guns and reload times.

```rust
let mut loader = Actor::named("Loader")
    .who_can(Ammunition::new(vec![(10, 1)], gun.capacity, true));

assert!(loader.attempts_to(fire(&gun, now)).is_ok());
assert_eq!(loader.asks(loaded_rounds(10)), 2);
assert!(loader.attempts_to(advance_to(&gun, now + Duration::from_secs(5))));
assert_eq!(loader.asks(loaded_rounds(10)), 3);
```

The [Rust actor](../tools/wot-screenplay/src/lib.rs) is a development dependency.
Tasks take a mutable reference to the ability and questions take a shared one.
Both can return values, including borrowed results and errors. Use
`attempts_to_async` and `asks_async` for operations that await I/O. For a
single-input decoder, give the actor the decoder and call `reads(payload)`.
Compile-fail doctests still exercise the compiler directly.

Keep tasks beside the tests that share them. Compose existing steps when a
workflow repeats. For example, [entering the garage](../tests/support/player_actions.rs)
combines requesting a ticket with handing it to BaseApp. A test that needs
to make a grant during handoff can perform the two tasks separately. Give
concurrent players their own actors and keep trace and persistence checks
at the point where the result becomes observable.

The [QuickyBaby trace fixture](../bots/bot-quickybaby/src/infrastructure/telemetry/capture.rs)
keeps a no-op dispatcher registered alongside its thread-local subscriber.
This keeps a shared trace point such as `bot.decide` active even if a parallel
test without tracing reaches it first. Only the observing test exports spans.

In Battles, the [telemetry analyst](../src/battles/src/infrastructure/test_telemetry.rs)
keeps the test subscriber active. Drain queued deliveries and release pending
commands before asking for `finished_spans`. A parent span can stay open
until the last child is released.

The [browser actor](../src/server-runtime/src/infrastructure/web/test/screenplay.ts)
performs tasks in order. The [browser interactions](../src/server-runtime/src/infrastructure/web/test/browser.ts)
use Testing Library controls. Compose them with `sequence` for actions such
as [granting a resource](../src/player-administration/src/presentation/web/grants.web.test.tsx).

```ts
await operator.attemptsTo(openGarage("Demo Commander"), grantResource(25));
expect(await operator.asks(message("Could not reach the server."))).toBeVisible();
```

## Browser pages

Rust builds of the server need Node.js and npm for the web bundle. To run
the browser checks independently, use Node 22.22.2 or a newer supported
release from the repository root:

```sh
cargo web-build
npm run check --workspace src/server-runtime/src/infrastructure/web
npm run test --workspace src/server-runtime/src/infrastructure/web
```

Vite+ runs formatting and lint checks and executes the Testing Library suites.
TypeScript runs in strict mode. Update formatting with
`npm run format --workspace src/server-runtime/src/infrastructure/web`. The tests render the real administration
and Store pages, use the accessible controls, and intercept HTTP at the
network boundary with MSW. They cover admin sign-in, player creation, garage
grants, Store catalog and checkout, stale offer recovery and browser exception
privacy. Trace assertions match the propagated `traceparent` to the exported
client span and its operation parent. The Rust HTTP tests check that the
exported server span continues that remote parent into downstream work.

The registration form and Accounts exercise the same email examples. To change
the fixture or run both validators, see [registration email validation](../src/player-administration/README.md#registration-email-validation).

## Focused workflow tests

Run the following checks from the repository root without a resource bundle or database.

```sh
cargo test --locked -p wot-training-rooms --lib application::tests
cargo test --locked -p wot-battles --lib chat::
cargo test --locked -p wot-accounts --lib offer_fulfillment::application::tests
cargo test --locked -p wot-accounts --lib previous_crew
cargo test --locked -p wot-accounts --lib -- domain::vehicles domain::modules domain::ammunition application::ammunition_tests
cargo test --locked -p wot-social --lib domain::
cargo test --locked -p wot-accounts --lib domain::crew_conversion::tests
cargo test --locked -p wot-player-sessions --lib domain::tests
cargo test --locked -p wot-player-sessions --lib credentials::tests
cargo test --locked -p wot-player-sessions --lib unknown_and_duplicate_preparation_results
cargo test --locked -p wot-player-sessions --lib currency_updates_encode_the_committed_balance_and_revisions
```

The Training Rooms cases retry a join after consuming the invitation and verify
that assigned seats, readiness and team confirmations survive. They also check
one-room membership across leave, kick and host closure. The Battles cases check
which recipients retain chat history, when a sender can send again, how Mercury
encodes live messages and history, and how it handles invalid selectors,
oversized messages and malformed ping coordinates. The Accounts checkout cases
exercise a purchase, an outdated revision and insufficient funds using an
in-memory catalog. The Player Sessions cases check that login requires a
well-formed username envelope with basic authentication.

The Player Sessions preparation test injects request IDs and
checks that unmatched or repeated IDs leave other dashboard replies pending.
The dashboard battle regression pauses owned-vehicle projection, completes a
garage request for a different player, and changes the selected garage before
releasing the worker. The stale handoff is rejected. It also stops the worker with two dashboard requests
and a native Training Room round pending. It checks both HTTP failures, the
release of the dashboard seats and the host's ability to confirm a team again.

The crew conversion tests exercise the barracks XP cutoff, per-member XP
rounding and national book payouts. A missing book or a full depot entry must
leave both the roster and depot intact.
The currency update test checks the native stat name, absolute balance and both
garage revisions for each of the five grantable currencies.

For a focused PostgreSQL run, set `WOT_TEST_DATABASE_URL` to a development
database. This example needs only PostgreSQL. Substitute another test name from
the table and set `WOT_RESOURCE_DIR` to a full extracted client bundle for native
garage workflows.

```sh
cargo test --locked --features integration-test-support --test garage \
  social_flow::friendship_acknowledgement_uses_the_committed_roster -- --ignored --exact
```

To check history persistence with PostgreSQL, run
`cargo test --locked -p wot-player-administration --lib battle_history_preserves_launches_across_restarts -- --ignored`.
The [repository test](../src/player-administration/src/battle_setup/infrastructure/tests.rs)
reopens the database, retries an acknowledged write, reuses an arena ID and
loads 31 launches across two pages. It checks owner isolation on both reads.
The [HTTP workflow](../tests/support/admin_battle_library.rs) races two saves,
checks authentication and ownership, and follows the trace to PostgreSQL.

To check grant receipt storage using only PostgreSQL, run
`cargo test --locked -p wot-accounts --lib grant_receipts_serialize_retries_and_roll_back_stale_operations -- --ignored`.
The case races two submissions, checks a conflicting operation ID and verifies
that a stale revision rolls back the receipt so the caller can retry.

| Garage test | What to verify |
| --- | --- |
| `social_flow::friendship_acknowledgement_uses_the_committed_roster` | Acceptance returns both names and committed states through a later directory failure. A repeated acceptance returns the same roster, and removal still succeeds by ID during a directory outage. |
| `store_flow::store_purchase_updates_the_garage_and_rejects_replay` | A repeat or empty native preference write preserves the quoted revision. A checkout that loses the revision race and a later submission with that stale revision both return `Stale`. Gold and Premium expiry retain their pre-purchase values. |
| `grants_flow::admin_grants_reach_live_garage_and_survive_reconnect` | A concurrent garage write wins the revision race. The grant reports `Busy` and credits no gold. |
| `session_flow::replayed_grants_recover_stale_garages_and_tickets` | A grant commits before the gateway receives its result. Retrying refreshes a pending handoff or reconnects a synchronized garage behind the durable revision. A later retry on a current garage preserves the connection. |
| `session_flow::overlapping_logins_refresh_only_the_account_whose_garage_changed` | Two players log in while a grant commits to one account. The granted player receives the new revision after two snapshot reads and the other player needs one read. Both login replies retain their authentication trace. |
| `session_flow::settings_diff_with_a_stale_base_recovers_the_committed_garage` | The settings write commits. The stale session receives no incremental update or success reply, the trace records failed delivery, and reconnect loads both saved preferences at the committed revision. |
| `session_flow::unchanged_settings_with_a_stale_garage_recover_the_current_revision` | Repeating a persisted preference from a stale garage leaves the database revision intact and triggers a fresh garage sync. |
| `session_flow::settings_projection_failure_recovers_the_committed_garage` | A missing vehicle catalog entry prevents garage projection after a settings commit. The trace reports the committed revision and failed delivery. Restoring the vehicle entry lets a fresh session load that revision. |

With the same PostgreSQL and resource fixtures, run the grant HTTP regression.
It drops a successful response and retries the operation, then issues a second
grant. Replaying the first returns its original revision and the updated garage.
Changing the amount under a committed key returns a conflict.

```sh
cargo test --locked --features integration-test-support --test admin_traces \
  exports_admin_http_access_lifecycle -- --ignored --exact
```

The plaintext login rejects a malformed username envelope before any account
lookup. It then checks a wrong password, a successful login, automatic routing,
inventory isolation and the response when Training Rooms are disabled. The
encrypted journey covers the full garage, XMPP and Training flows.
The repeat module installation checks the native success reply at the same
revision and the absence of a commit span. The XMPP acceptance checks that
both roster pushes are delivered while a subsequent directory lookup fails.
The encrypted case also checks that Training Room registry decisions and
native create or join responses share the incoming command trace. A server
statistics request checks the live player count and verifies that the response
stays in the same trace without a database read.

## E2E Tests

The [PR check](../.github/workflows/ci.yml), [latest client workflow](../.github/workflows/latest-client-e2e.yml)
and [release publishing](../.github/workflows/container.yml) run all four groups
by default. Use `--suite` locally to run just one group.

| Suite | Coverage | Inputs |
| --- | --- | --- |
| `resources` | Catalog, battle simulation, map replays, native encoding and bot behavior | Extracted bundle |
| `database` | Schema setup, battle history, grant receipts, contact commits and SQL error traces | Temporary PostgreSQL |
| `services` | Authenticated admin HTTP, session replacement, stale revisions and delivery failure | Bundle and temporary PostgreSQL |
| `e2e` | Encrypted and plaintext login, Store, grants, shared web listener, dashboard battle and multiplayer queue | Bundle, temporary PostgreSQL and the built QuickyBaby executable |

```sh
cargo e2e test --suite resources --resources /path/to/resources
cargo e2e test --suite database
cargo e2e test --suite services --resources /path/to/resources
cargo e2e test --suite e2e --resources /path/to/resources
```

The [runner](../tools/wot-e2e/src/suite.rs) requests only the fixtures used by
each group. The resource group works without Docker. The database group works
without a game installation. Database-backed groups share a fresh container
bound to a dynamic loopback port when run together. The two admin HTTP tests
run in separate processes to isolate process-wide tracing.

The [build step](../tools/wot-e2e/src/suite/build.rs) batches the selected
library and server test targets. Only the server test build enables
`integration-test-support`. Cargo supplies the executable paths and package
directories. A selection that matches no tests fails the run. Publishing
runs the driver and the selected suites from the same release checkout.

The encrypted garage journey runs alongside the other journeys with an
isolated database and trace collector. The catalog checks share an immutable
catalog. Each scenario starts from a fresh account. Projectile tests share
immutable map inputs while each battle starts with fresh state.

One [Rapier acceptance scenario](../src/battles/src/infrastructure/rapier_scenarios/acceptance/obstacle_climb.rs)
drives three vehicles through the normal command and position delivery paths.
It checks a low wall crossing, a stop at a tall wall, and a ditch exit supported
by the track ends. Each driver's exported trace connects its observed contact
or climb to the replicated pose.

The [Player Sessions connector cases](../src/player-sessions/src/application/connectors.rs)
check registration, capacity, cancellations, scoped failures and reconnection.
The [HTTP registration test](../tests/support/admin_battle_flow.rs) starts
the management listener on all IPv4 interfaces and checks that a registered
connector appears in the choices. The packaged QuickyBaby test connects by
hostname to exercise HTTP discovery without certificates.
The [QuickyBaby session test](../bots/bot-quickybaby/src/infrastructure/session/tests.rs)
uses a loopback gRPC server and a UDP listener. It rejects a malformed
assignment before login, observes separate UDP sockets for two valid assignments
on the same registration, fails one handshake and cancels the other. It checks
the assignment error status and each session's trace parents.

With `WOT_RESOURCE_DIR` set, run
`cargo test --locked -p wot-client -p bot-quickybaby -- --include-ignored`.
The [native stream tests](../bots/wot-client/src/infrastructure/replication/tests/native.rs)
check the target, slot, argument values and decrypted packet bytes for the
battle methods emitted by Battles. The [command tests](../bots/wot-client/src/infrastructure/controls/tests.rs)
decode Base and Cell requests against the same bundle and cover the movement
bit mask. The [engine tests](../bots/wot-client/src/infrastructure/controls/engine.rs)
check the IDs and lengths of the 11 opaque BaseApp elements. The admin
scenario groups a cell marker with a gun marker request. It also checks
that a group containing an oversized element cannot send an earlier
`leaveArena` command. The [HUD tests](../bots/wot-client/src/infrastructure/replication/components.rs)
distinguish gun cooldown from magazine refill.
The [component tests](../bots/wot-client/src/infrastructure/replication/nodes/tests.rs)
check application order, spectator isolation, late updates and unlinking.

The [garage test peer](../tests/support/garage_peer.rs) resends unacknowledged
reliable Mercury packets every 300 ms for up to 10 seconds while waiting for
the server. A loopback test discards the first encrypted `EnableEntities`
packet, verifies the retry has the same sequence and payload, and checks that
the server's acknowledgment stops retransmission.

The [garage sync helper](../tests/support/equipment_flow.rs) clears old fragments
and the completed response for each request ID before reusing it. After a
battle, this makes the test wait for Player Sessions to synchronize the
returning garage before the next dashboard launch. The admin battle E2E also
reuses the ID after a settings change and checks for the saved value.

The [Random Battle E2E](../tests/support/random_battle_flow.rs) sends the native
Battle button commands from an encrypted garage. It checks refusal of an
unowned tank, cancellation, queue statistics and the oldest player's 30-second
deadline. A [default test](../src/player-sessions/src/infrastructure/gateway/random_roster.rs)
advances time across the deadline for a solo player and checks 29 stationary
assignments. The native match puts two humans on opposite teams and assigns
28 seats to one registered
connector. All 28 clients enter over Mercury and report their own vehicle ID
and 30-second countdown before the fixture stops the connector clients. Each garage peer checks that
a native snapshot acknowledges its `setClientReady` command. The match checks the
15-a-side roster, disabled global chat, the request-to-handoff trace and
the 30-second prebattle countdown with
Training Rooms disabled. The test traces all 30 deliveries back to the final
native ready command and checks the parent of each temporary login. It decodes the starting
dog tag on the driver's tank and each allied Vehicle, and checks that the
Avatar rides the tank at its spawn during the countdown.

The [post-battle checks](../tests/support/battle_results_flow.rs) take both
human seats through combat and a departure. They decode the winner's
Avatar report, compare it to the garage download, verify the personal
notification, check balances and the stable revision after a repeat read,
and request a missing report before a successful one. They reconnect from
a new encrypted session and compare revision, stats and inventory. Both
drivers must see identical public rows, including all 28 controller names.
The admin Training launch also checks both allies' reports when the
configured results period is zero. The encrypted Training workflow checks the two distinct private reports, including
the early return, and zero rewards. Both use the current extracted result
schemas. Regenerate older bundles with the updated extractor.

The admin battle E2E stages QuickyBaby beside the server's full resource bundle.
It launches the executable from an empty working directory with only
`--endpoint`, assigns three seats across two teams on one map and checks that
each sends drive commands after a single map load. The decision traces verify
that the two allied seats see each other and the opposing seat has no connector
teammate. A [local OTLP collector](../tests/support/quickybaby_trace.rs)
verifies the registration log and command metrics. It checks trace parents
across gRPC registration and assignment and from each decision through the
controller queue to the native `vehicle_moveWith` send.

Resource-backed projectile tests verify that an unspotted shooter’s exact tracer
origin and identity stay hidden while the victim still receives damage feedback.
The Game Resources appearance tests vary private engine, fuel tank, radio and
equipment and verify that the five public model identifiers stay identical.

The resource suite loads the stock T1 Cunningham armor model in QuickyBaby and
checks exposed hull and track shots. A [firing fixture](../bots/bot-quickybaby/src/infrastructure/arena/firing.rs)
feeds local client observations to two allied seats. It gives them a nearby
full-health enemy and a more distant low-health enemy. The wounded enemy starts
beyond both guns’ catalog ranges. Both seats resolve their gun geometry and shell ballistics
from their equipped module IDs. After the enemy moves within reach, the fixture
checks ordinary and strategic aim at that enemy and waits for loaded ammunition
before firing. Resource-backed observer tests check native strategic camera
delivery and the return to the follow camera on detach. The
[cover fixture](../bots/bot-quickybaby/src/infrastructure/arena/cover.rs)
uses flat terrain and synthetic rounds in the default suite. It checks that a
permanent wall behind a breakable blocks fire, then exercises
a clearing shot and a follow-up against
the exposed enemy after the seat observes a native break. Server projectile
tests also cover a round that destroys the fragment and hits the enemy during
the same flight. Map tests exercise solid geometry behind destructibles and
the Munich replay approach to crushable scenery.

The E2E tool builds the connector and supplies its path in `WOT_QUICKYBABY_BIN`.
Set that variable to an absolute executable path when running these garage tests directly.

At the start of each native CI run, `wg-launcher` updates the installed EU production
SD English client. The runner uses the full version from `version.xml`,
including the build number, and the resource layout revision to find its
bundle under `extracted-client/`. A cache miss runs the checked-out extractor.
The directory is published only after its manifest matches the client version.
Extraction and client updates share a lock. The run summary reports the version,
executable SHA-256, and whether the bundle was created or reused. Increase the
[layout revision](../tools/wot-e2e/src/resources.rs) when extraction changes the
bundle for an existing client build.

All PR, daily, and release E2E jobs and image publishing use the dedicated
Talos runner. They share the client at `/cache/wot/eu-sd-en`, the versioned
bundles, the native Cargo registry and the Rust toolchains under `/cache/wot`.
Each job builds into a fresh Cargo target directory under `RUNNER_TEMP`.
Cargo checks local crate freshness using file timestamps, so a shared target
directory can reuse compiled crates from another checkout with the same package
version. The E2E tool builds in a separate subdirectory so its artifacts stay
isolated from the server test binaries.

The [native setup](../.github/actions/setup-native-e2e/action.yml) selects
up to four Cargo build jobs from the runner container’s cgroup v2 limits,
allowing one CPU and 2 GiB per job. It defaults to two jobs if the limits
are unavailable. A runner with two CPUs and 5 GiB uses two jobs. Four CPUs
and 8 GiB allow four. The workflow does not change the runner allocation.

For same-repository PRs, the [CI workflow](../.github/workflows/ci.yml)
uses a 4 GiB sccache directory at `/cache/wot/sccache-pr` for registry
dependencies. Workspace crates, including embedded migrations and web assets,
always build in the fresh target. Each job uses its own compiler cache server
socket and reports statistics at shutdown. Fork PRs, daily runs and release
publishing do not enable this cache.

The daily workflow runs at 08:00 Europe/Paris and can also run
from the Actions tab.
On the default branch it checks for a matching [release image](container.md)
and publishes it if missing. The repository's `DISCORD_WEBHOOK_URL` Actions
secret reports E2E or publishing failures and successful new publications.
An existing image produces no Discord notification.

The admin battle E2E case starts before any player logs into the game.
It rejects empty and one-sided rosters. A connector reports failure after
receiving a LoginApp ticket. The test checks the HTTP 409, the BaseApp stage
in the launch trace and rejection of the cancelled ticket. The same connector
then retries against a Stationary bot. It checks zero garage transfers, both temporary sessions,
the countdown, active play, victory after the connector leaves and release
of both seats. The launch trace links the HTTP response to the gateway,
bot invitations, arena activation and the history write. The test reads the
recorded setup, checks connector names and parameter defaults, and verifies
that rejected launches have no history write. Closing the history pool later
in the test exercises the retry and the successful launch response with
`history_saved` set to false. Stationary clients can hold the launch trace open
while they disconnect. After gateway shutdown the test waits for the observer
battle's launch span and its HTTP parent, then checks that only this battle
had a failed history write and that both insert attempts reported errors.

The same case then drives a mixed dashboard launch through PostgreSQL,
the gateway and an encrypted Mercury peer. It checks stationary
bot replication in Everyone visible and Arcade, the default Rapier solver,
equipped and overridden HP, perk scaling at partial
efficiency, and ammunition projected into the arena loadout. The player
enters in a catalog tank they do not own, drives and fires it, then returns
to their existing garage. Both teams continue playing after that last garage
participant leaves. A native client selects the server marker and sends team
chat. The test checks its acknowledgement and echo, opposing-team isolation,
the result after the opponent leaves and the order of the final reset.
A second launch changes the modules and HP of an owned tank and verifies that
the native vehicle carries its saved 3D style. Its temporary teammate continues
to drive when the garage driver leaves while another player is still connected.

An assigned peer uses a one-time invitation to join through LoginApp and
BaseApp. It enters the arena directly, skips the garage and receives the same
roster as the player. The test closes the management stream, verifies a second
login with the invitation fails, then drives, aims and fires over the existing
Mercury connection. Both peers observe the movement, shot and tracer. Another
launch compares ally position frames and checks that the hidden enemy is absent.
The test covers empty connector discovery, unavailable connectors, late
registration and removal after disconnect. A refused assignment cancels the
invitation, rejects its credentials and frees the same connector for a retry.

A separate battle runs a slow Mercury peer that stops reading while submitting
up to 600 commands per second. The test compares native pose cadence and
average worker tick timing before and during the load.

The garage still reports the original modules and ammunition afterward. It also checks
the overridden countdown in a decoded native period update, the garage
return, and the exported HTTP-to-arena trace for rejected loadouts, rejected
Gameplay settings, and the effective settings after launch.

Three Mercury peers enter a custom battle with global chat disabled. A pair
of allies exchange team text, tactical-unit text, a ground marker, and a help
command. The opposing seat shares their numeric unit designation and receives
none of those messages. Its global send returns the native refusal. A native
Training Room launch verifies that opponents receive global text by default.
Both flows check sender identity, request acknowledgments and the exported
trace through recipient delivery.

Pose cadence assertions count one frame per visible vehicle per received tick,
including each parked bot. If an unreliable snapshot is skipped, the peer
restarts its consecutive-tick window within the receive deadline.

The observer launch checks initial focus on an allied bot, switching between
two allies, and returning to the observer's own vehicle. The Mercury peer
checks the detach and world pose, the viewpoint callback, and the new vehicle
attachment and relative pose in order. The test also checks the command trace
through the focus decision, passenger binding and callback delivery.
In a two-player Training battle, the surviving client decodes the departing
player’s roster updates and checks that destruction preserves their ready bit.

The default suite does not require PostgreSQL or game resources. To run
all native groups locally, extract an installed client and let the tool start
and clean up PostgreSQL.

```sh
cargo run --locked -p wot-extract -- /path/to/game --output /path/to/resources
cargo e2e test --resources /path/to/resources
```

With `wg-launcher` on `PATH`, `cargo e2e prepare --cache-root /path/to/cache`
manages an EU SD client and prints the bundle path to pass to `test`.

Run the admin HTTP tests in separate processes because the access lifecycle
test installs a process-wide tracing subscriber. These tests send requests
through the authenticated router and inspect
exported inputs, status and parent links for successful and rejected requests.
They authenticate a player created through the API, check their starter garage,
and verify that raw credentials and invalid input text stay out of spans. They
also exercise concurrent first-admin setup, case-sensitive credentials,
60-day session persistence across router and database-pool restarts, role
changes, concurrent demotion, revocation, expiration and sign-out. The access
lifecycle test uses a temporary PostgreSQL database.

When invoking a test harness directly with Cargo, set `WOT_TEST_DATABASE_URL`
to a disposable development database. The login journeys create temporary
accounts and remove them after their network workers stop. The encrypted
garage journey uses the client's basic-login JSON envelope and verifies Account/showGUI, owned tank
cache isolation, all three resource streams, committed settings/revisions, explicit
unsupported-command failure, duplicate-login refusal and disconnect/reconnect with
capacity reclamation. A fresh connection pool also reads committed preferences.

The suite verifies Training Room creation for Studzianki, the host roster, the owned-vehicle
ready response, the bonus type and roster limits used by the native client,
switching to Observer and back, moving a player into an occupied team and
emptying the original team, room settings, and voice-chat changes. Two peers check the shared list
and player counts, the invitation-only lock, public joining, guest leave,
host deletion and cleanup on host session replacement. The bootstrap asserts
the Description field's enable flag, and a guest sees the description on
creation, in live edits and on the next list refresh. Both peers open the
Training text channel and exchange messages. The test verifies that leaving
or deleting the room closes the channel and that a former member cannot
send or receive room messages. A third peer verifies that a batched invitation
reaches both recipients, that an invited player can join a closed room, and that
decline and room deletion invalidate invitations. The host can exclude a
guest from an assigned team, updating the player count and closing the
guest's chat. Guests cannot exclude other players and hosts cannot exclude
themselves. The test also checks trace parent links for successful and rejected requests. The plaintext
journey exercises the unavailable response with Training Rooms disabled.

Two encrypted peers exercise the native Start Battle command sequence,
including failed guest and unready-team attempts, team unlock, handoff on the
same channels, a common space with distinct team vehicles, readiness and
countdown, and return to the garage after leaving. The suite pauses one
player's arena encoding and waits for the other player to receive their arena
bootstrap. It also pauses one player's Account encoding and verifies that
another player in the same round-return batch gets to the garage first. A resource-backed test checks a single
round-return batch with entered and loading players and rejects a stale entry
completion. The suite checks exported
online player and running battle counts before, during and after the battle,
along with tick duration and delay samples. A unit test checks the skipped-tick
counter at the 100 ms deadline boundary. A third peer connects
during the round and receives the invitation sent while offline. That peer
finds the same room in discovery and joins through both the invitation and
the public list. Both joins verify that in-battle roster entries have vehicle
descriptors. A guest leaves before the host's reset and receives the original
room roster on the first garage sync, with a fresh Account entity and a
renderable entry for the host still in the arena. The end-of-round check
verifies both outcome messages, coasting poses before reset and the host's
return to the original room. The suite also fires a clear shot, checks its
resource-derived tracer
range and verifies the absence of impact messages through its travel time.
The returned Account
requests a fresh chat token and the XMPP connection retrieves its roster.
The suite verifies elevated spawns
and movement, an immediate transport acknowledgement, stationary Avatar poses
accepted after the control handoff, and the committed ready flag for both
roster rows. Each peer requires the sequence footer on unreliable channel
datagrams and ignores stale unreliable sequences. The test checks that both
clients' cell creation and control handoff deliveries share the original host
request trace. It also checks that a rejected drive command retains its Mercury
request parent and that battle entry, decoded controls, shots and removal use
the participant ID assigned to the corresponding session. Each peer checks its own initial Vehicle pose against its cell creation and
confirms that the distant enemy sends no Vehicle creation or live poses.
The test verifies reverse steering, client acknowledgements and tick advancement.
It exercises vehicle-targeted aiming, rejects cross-player targeting, and
fires a blind shot. The shooter sees the tracer stop at the impact point and
receives no damage log, shot result, or ground explosion. The victim receives
impact, health, hit-direction and damage-log updates. The test verifies the
penetrating hull segment and its direction in the local frame, the damage
fraction, the projectile's world travel yaw and the received damage-log AP type.
It checks the recipient counts and exported parent spans, verifies that the
stop is sent after the scheduled flight time and that an immediate second shot
is rejected during reload. The victim decodes the target's persistent sticker property and verifies the
geometry and shell effect parameters. The exported
delivery spans carry the original shot parent across the wait for contact.
The same peers exercise [garage ammunition](ammunition.md): rejected requests
followed by valid unload/reload/purchase, depot conservation/deletions, balances,
receipts, idempotency and identical cache after reconnect. A fresh pool confirms
stored loadouts, competing commits share a revision guard, and lost ownership
rolls back the account write. Domain tests cover alternate prices, insufficient
funds and overflow without needing game assets.

The same peers exercise [module progression](modules.md): rejected indices and
counts followed by valid research, shop desync, buy/install, depot swaps, restart
persistence and competing revision-checked commits. Domain tests cover research
prerequisites, XP accounting and atomic turret/gun replacement.

The same peers exercise [tank research and buying](vehicles.md): reject malformed
and unresearched purchases, research the Pz. II, buy with crew and shells, verify
immediate inventory additions and prevent duplicate purchases. Reconnect,
fresh-pool reads and a fresh catalog restore the purchased tank.

The same test target exercises [admin grants](admin.md#grants) with an offline
grant, a grant during BaseApp handoff, all four live balance deltas, and a tank
grant racing a slot purchase. It checks inventory, ammunition, crew, duplicate
rejection and the full snapshot after reconnect.

The [crew flow](crew.md) exercises hiring, unloading and returning crew, ordered
role changes and retraining, major and bonus perks, free XP, crew books, passport
edits, skin stock and outfits, barracks expansion, dismissal, restoration and
undertrained conversion. It checks the cache after reconnect and covers invalid
group sizes, incompatible roles, stale shop revisions and unavailable stock.
The ISU-130 flow verifies Accelerate Crew Training on and off, repeat requests,
rejected toggles, incremental settings and the saved setting after reconnect.
Accounts domain tests exercise XP routing with and without acceleration.

The [equipment flow](equipment.md) covers Standard and Improved purchases,
Bounty and Experimental depot mounting, paid demounting, insufficient funds,
and balances and mounted equipment after reconnect.

The [Depot flow](depot.md) checks the enable flag, stock from unloading shells,
demounting equipment and buying consumables, and single and mixed bulk sales.
It verifies stale-shop and invalid-request handling, atomic rejection when
duplicate lines exceed stock, matching sale prices, cache deletions and
persistence across reconnect.

The [consumables flow](consumables.md) checks purchase receipts, Depot-first
Apply, compatibility, slot gaps, free reordering and remounting, directive
coexistence, atomic combined Auto Fill and the saved auto-resupply preference.
It checks the full cache again after reconnect.

The [directive flow](directives.md) covers native Apply and Buy More requests,
credit and bond charges, stock reuse, removal, auto-resupply settings, and
cache persistence across reconnect. It rejects invalid layouts, non-directives,
unavailable purchases, unsupported vehicles and stale shop revisions.

The same peers exercise XMPP authentication, Contacts search, friendships,
block lists, private messages, offline persistence, history, reconnect,
retention and malformed XML recovery. The garage also checks that unsupported
chat commands fail explicitly. See [Social verification](social.md#verification).

Start the release binary with the arguments in the [server guide](server.md)
to validate the database, resources, schema binding and sockets. Stop with
Ctrl-C after the ready log. The [client validation record](client-validation.md)
documents earlier native garage walkthroughs. The protocol test also checks
revision acknowledgement after a full cache.

Startup tests cover required arguments, defaults and overrides, invalid
values, key reuse and console log filtering. Endpoint checks verify that
wildcard listeners advertise a concrete route-selected IPv4 address and actual
port. Local clients bypass explicit public overrides when BaseApp
listens on wildcard or loopback. Remote players retain the override, including
its separately configured port. Temporary seats use the direct endpoint on
the same network. A silent UDP listener exercises all five BaseApp attempts
and checks the exported timeout alongside the accepted LoginApp reply.
The garage integration tests bind BaseApp to `0.0.0.0:0` without reserving a port
ahead of time. Plaintext login checks automatic routing; encrypted login configures
an unreachable public override and verifies the local handoff still reaches the garage.

`tests/rsa_login.rs` requires no database or game assets. It sends a login encrypted
with a different RSA key, checks `InvalidData`, then verifies that the same LoginApp
accepts a valid encrypted request. It guards against packet-triggered server panics.

`tests/transport_resilience.rs` exercises malformed packets and subsequent valid
traffic, all encrypted padding values, fragment consistency/expiry, global and
per-channel capacity, reliable-send backpressure, login rate limiting, hostile
pickle shapes and 5000 generated packets. See the [resilience report](resilience-audit.md)
for the server-owned transport bounds and the scope of verification.

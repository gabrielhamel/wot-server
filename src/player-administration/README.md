# Player Administration

The `wot-player-administration` library publishes its HTTP router and settings through `wot_player_administration::contract`.

Player Administration serves the web panel for player registration, sign-in
and a view of the signed-in player's garage with access to the Store when enabled.
Administrators share those views and get an Admin section for finding and provisioning
players, managing roles, inspecting garages, and granting currency, vehicles, cosmetics, crew books, Improved Equipment, Bounty Equipment or Experimental Equipment. [Accounts](../accounts/README.md)
owns player identities, roles, dashboard session records and garage state.
Player Administration uses the published account and catalog data and submits
grants through [Player Sessions](../player-sessions/README.md) to coordinate
with live game sessions. It authenticates dashboard Store requests and delegates
checkout to [Store](../store/README.md). The Battles page collects the
operator's map, duration, teams, vehicles and overrides using the entrant and
duration limits supplied by Player Sessions. Each team needs a combat
vehicle and both teams can consist entirely of bots. The HTTP adapter
translates each player selection into an observer seat, an owned tank with
optional edits, or a custom tank. It rejects conflicting choices before
submitting the typed Training battle launch to Player Sessions. If Battles rejects a
combination of parameter values, the HTTP response includes an `errors` entry for
each affected field. The dashboard opens the parameter controls and marks those fields.
Player Sessions resolves ready garage players and hands them off to
the arena prepared by Battles. The shared tank configuration form
uses Accounts options for owned tanks, custom player tanks and bots. Each bot seat carries the chosen behavior into the launch request.
The dashboard distinguishes connector availability from a failed game connection.
Both return HTTP 409 with the affected bot number and keep the setup available for retry.

| Layer | Responsibilities |
| --- | --- |
| `application/mod.rs` | Dashboard session status, sign-in, lookup and revocation, with session secret generation and hashing. |
| `application/admin-contracts.ts` | Browser contracts for player accounts, dashboard sessions, garages, catalogs and grants. |
| `infrastructure/admin-api.ts` | React Admin authentication, data providers and Store requests. Dashboard adapters share the HTTP client in `infrastructure/admin-request.ts`. |
| `presentation/` | HTTP routes, session cookies, JSON contracts and status mapping. |
| `presentation/web/` | First-administrator setup, player registration and confirmation, sign-in, player garage and Store navigation, role controls and grant forms. |

Battle setup has its own internal module. Its application layer prepares
the roster for both named saves and launches. The editor and roster use
the same gun and ammunition rules for owned tanks, custom player tanks and
bots. A saved shell that the selected gun can no longer use, or a load beyond
its capacity, is replaced by the gun's default rounds. Unspecified ammunition
on custom tanks stays unspecified so Accounts can apply the stock load.
The HTTP handlers translate the operator’s selections into Player Sessions commands.
The dashboard router mounts these handlers behind the shared administrator
authentication middleware. [Loadout rule](src/battle_setup/application/battle-weapon-loadout.ts) ·
[Roster preparation](src/battle_setup/application/battle-roster.ts) ·
[Restore a setup](src/battle_setup/application/restore-battle.ts) ·
[Browser API](src/battle_setup/infrastructure/battle-api.ts) ·
[HTTP handlers](src/battle_setup/presentation/mod.rs) ·
[Battle setup page](src/battle_setup/presentation/web/battle-setup.tsx)

| Term | Meaning |
| --- | --- |
| Administrator | Player account whose database role authorizes player management and grants. |
| First administrator | Account created by the setup form when the database has no players. |
| Self-service registration | Player account creation enabled once an administrator exists. The email is the sign-in name and the username is the in-game display name. |
| Player record | Account ID, game login, display name and role returned by the admin API. |
| Battle setup | An administrator-selected map, duration and roster of players and bots. Each selected player enters as an observer, in an owned vehicle with optional edits, or in a custom vehicle. The editor retains the previous choices when switching vehicle pickers. |
| Saved battle | A named configuration owned by the administrator who saved it. A draft can contain offline players or an unfinished roster. |
| Battle history | The administrator’s successful dashboard launches in reverse order. Each entry holds the requested roster and full settings, including defaults. |
| Grant | Administrator-authorized addition of currency, inventory stock, a special recruit or a permanently owned tank. |
| Grant operation ID | Identifies one intended grant across retries. The dashboard sends it with the player and grant details. Accounts records it when the grant commits. |

The [admin guide](../../docs/admin.md) describes configuration and the HTTP
contract.

Player Administration continues the browser trace through HTTP handlers,
Accounts operations and PostgreSQL. The grant, Store and battle queues preserve the HTTP parent
through gateway execution and response. See the [telemetry contract](../../docs/telemetry.md).

Player Administration uses the Accounts contract for player access, garage
inspection and grant catalogs. The Player Sessions contract coordinates grant
delivery. Administration supplies the embedded Store with its
dashboard HTTP transport, including the request paths and write header. Player
Administration owns the `player_administration` PostgreSQL schema. The runtime
wires its `postgres::battle_library` factory to the shared pool and runs the
[embedded migrations](src/infrastructure/migrations). Each read and write uses
the administrator ID from the authenticated dashboard session.

The [battle setup rules](src/battle_setup/domain.rs) check names, seats and
settings. The [library](src/battle_setup/application/mod.rs) saves drafts and
records successful starts. The [HTTP handlers](src/battle_setup/presentation/library.rs)
serve summaries and individual snapshots through the
[PostgreSQL adapter](src/battle_setup/infrastructure/mod.rs). Each launch
gets a distinct retry key because arena IDs can repeat after restart.

## Registration email validation

Accounts decides which sign-in email addresses it accepts for self-service
registration, managed player creation and first-administrator setup. The
dashboard mirrors that rule to give feedback before submission. For example,
`first_last@example.test` is valid, while an underscore in the domain is
invalid. [Accounts validation](../accounts/src/domain/players.rs) ·
[Dashboard validation](src/presentation/web/account-credential-rules.ts)

When the rule changes, add accepted and rejected addresses to the shared
fixture. The Accounts test passes them through `NewPlayer::from_registration`.
The browser test enters the same addresses into the registration form, then
registers and signs in with an underscore address through mocked HTTP endpoints.
[Shared email examples](../../tests/fixtures/registration-emails.json) ·
[Registration workflow test](src/presentation/web/admin.web.test.tsx)

Run both checks from the repository root.

```sh
cargo test -p wot-accounts --lib registration_email_contract
npm run test --workspace wot-server-web -- --run -t 'registers a player and opens their read-only garage'
```

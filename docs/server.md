# Running the server

The `wot-server` binary runs a LoginApp and BaseApp in one process. PostgreSQL is
mandatory. The binary can also serve the [HTTP API and dashboard](admin.md).
Startup reads an [extracted resource bundle](resources.md), validates Account
binding and applies embedded migrations without creating accounts or inventory.
Offline binary mapping remains available as a separate development tool.

## Running

Generate a bundle with [wot-extract](resources.md). From the repository root,
start the server with the resource directory, PostgreSQL connection URL and RSA
private key path. A source build requires Node.js and npm to build the
dashboard and Store bundle. This example uses the local Compose database.

```sh
export WOT_DATABASE_URL='postgresql://wot_server:local-development@127.0.0.1:54329/wot_server'
mkdir -p .local
cargo run --release -- --resource-dir resources --private-key .local/login.pem
```

Run the built binary with the same arguments.

```sh
./target/release/wot-server --resource-dir resources --private-key .local/login.pem
```

Relative paths resolve from the working directory. Supply the PostgreSQL URL
with `WOT_DATABASE_URL` to keep it out of process arguments, or pass
`--database-url` to override it. Run `wot-server --help` for the complete flag list.

| Option | Default / meaning |
| --- | --- |
| `--resource-dir` | Required. Directory containing the generated bundle manifest and `res/`. |
| `--database-url` | Required unless `WOT_DATABASE_URL` is set. PostgreSQL connection URL. |
| `--private-key` | Required. Path to the RSA login key. Its public key is exported alongside it with a `.pubkey` extension. |
| `--login-bind` | `0.0.0.0:20016` UDP. |
| `--base-bind` | `0.0.0.0:20017` UDP for BaseApp and TCP for native XMPP. Port zero selects a port available on both transports. |
| `--bot-bind` | `127.0.0.1:20018` TCP for [connector management](bot-control.md#remote-connectors). Plaintext HTTP/2. Bind only on trusted networks. |
| `--advertised-base` | Override the automatic BaseApp route for remote players, for example with `192.168.1.10:20017`. Temporary bot sessions always use the direct route. |
| `--db-connections` | `16` maximum PostgreSQL connections, allowed range 1–256. |
| `--max-clients` | `256` admitted clients and pending handoffs, including reserved temporary seats. Allowed range 1–256. Random Battles need at least 30 slots. |
| `--max-pending` | `32` pending login requests, allowed range 1–256. |
| `--disable-training-room` | Hide the Training Room card and disable room creation. With arena definitions available, both are enabled by default. |
| `--periphery-id` | `250`. Match the `periphery_id` on the clients' server-list entry for Training Room invitations. |
| `--log-level` | `debug`. Also accepts `error`, `warn`, `info`, and `trace`. |
| `--web-bind` | `0.0.0.0:8080` for the shared HTTP listener. |
| `--web-ui-dir` | The dashboard and Store are embedded by Cargo. Pass a directory to serve a separate build. |
| `--secure-cookies` | Mark admin session cookies Secure when serving the dashboard over HTTPS. |
| `--disable-admin` | Disable the [dashboard and admin API](admin.md). |
| `--disable-store` | Disable the in-game [Store](store.md#configuration) and its HTTP routes. |
| `--store-origin` | Automatically selects loopback or a private IPv4 address for local and LAN clients. Pass an explicit origin for a proxy, port mapping or public HTTPS access. |

When BaseApp listens on all interfaces or loopback, a localhost client always
receives `127.0.0.1` and the actual bound BaseApp port, even when `--advertised-base`
is configured. This avoids sending local sessions through the router's public
address. Remote players receive the explicit destination when configured, or the
route-selected interface address otherwise. A concrete non-loopback BaseApp bind
does not support this loopback shortcut. Client server-list entries on other
machines must point to this computer's reachable address on port 20016.
[Bot connectors](bot-control.md#remote-connectors) need direct UDP access
to both game listeners even when a public player address is configured.

PostgreSQL is a separate service; start the existing Compose instance with
`docker compose up -d --wait` if stopped. Embedded migrations run automatically,
but startup never creates accounts or vehicles. Existing accounts and inventory
remain untouched. Create player accounts and their starter garages through
the [dashboard or admin API](admin.md). Integration tests create their own
temporary accounts.
Passwords use salted Argon2id hashes. The Compose DB port is bound to loopback.
The PostgreSQL volume survives `docker compose down`. The `--volumes` flag
deletes it. Ctrl-C gracefully stops the gateway.

The server uses one PostgreSQL database and one connection pool.
[Accounts](../src/accounts/README.md), [Social](../src/social/README.md) and
[Player Administration](../src/player-administration/README.md) each own an
embedded SQLx migration set. The `accounts`, `social` and `player_administration`
schemas each contain a separate `_sqlx_migrations` table. Start new installations
with an empty database. The server role needs permission to create schemas
when initializing each context. Accounts requires a complete crew roster
for every player and an ammunition layout for each owned vehicle. SQLx stops
startup if these columns contain null values. Snapshot reads also require a
complete progression record. See [Accounts storage](../src/accounts/README.md).

Player Administration stores named setups and launch history by administrator
account ID. Social stores numeric player IDs and
resolves them through the Accounts directory API. Social omits missing accounts
from roster and conversation responses.

### Logging and telemetry

The console defaults to `debug` on stderr, including protocol method names and
transfer sizes. Pass `--log-level info` for startup and session events with less
detail or `--log-level trace` for packet diagnostics.

To export logs, traces and metrics, set the collector's OTLP/HTTP base URL.

```sh
OTEL_EXPORTER_OTLP_ENDPOINT=http://localhost:4318 ./target/release/wot-server \
  --resource-dir resources --private-key .local/login.pem --log-level info
```

Use the ingestion endpoint, not the Grafana URL. The server uses
[OTLP over HTTP with protobuf](https://opentelemetry.io/docs/specs/otel/protocol/exporter/)
and defaults to the service name `wot-server`; set `OTEL_SERVICE_NAME` to
override it. The exporter appends the signal paths and supports standard OTLP
headers and timeouts. With the endpoint unset, the server does not export.

The collector receives server events and spans at `info` and above,
independently of the console level. Traces cover resource loading, database
startup and the [layered request workflows](telemetry.md). Metrics cover uptime,
online players, running battles, battle tick health, PostgreSQL operations and
connection pool occupancy. See the [metrics reference](telemetry.md#server-metrics).
Exports run in the background with bounded
queues. Collector outages do not stop the game server, but telemetry can be
lost. On SIGINT or SIGTERM, the server shuts down and flushes pending exports.

Telemetry resources include `service.version`, set to the exact Git tag by
the release image workflow. Local Cargo builds use the package version unless
`WOT_SERVER_VERSION` is supplied at build time. Release images also include
`wot.game.build_version` from the bundled version as formatted for the image tag.
`wot.game.version` comes from the loaded bundle's `game_version`, copied from
the source client's `version.xml`.
These resource attributes accompany logs, traces and metrics.

Authentication spans include `outcome`, `network.protocol.name`,
`wot.client.protocol_version`, the optional `wot.client.resource_digest`,
and `wot.client.language` from the login context when present.
Successful authentication adds the local account ID as `user.id` and the
available player display name as `user.name`. An unavailable or empty display
name is omitted. Email-shaped logins in the current request populate `user.email`;
this identifies the supplied login and does not establish email ownership.
Other requests omit email when it is absent from their payload. Telemetry never
queries the database solely to obtain a name or email.
Account IDs and email addresses are span attributes, so operators can search
individual player traces. They are not added to metric labels.

Game command spans retain their parent through worker execution and queued
completion handling. Child spans identify context, selected inputs,
domain decisions, database commands and response outcomes. XMPP traces retain
the same parent through application services, repositories and outgoing
delivery. The [telemetry contract](telemetry.md) defines the required hierarchy,
fields and verification for contributions.

The login packet does not provide a confirmed client release version or a
persistent installation ID. The protocol number and resource digest describe
what the peer sent, and the account ID identifies the authenticated player.
The decompiled reference at
`docs/references/wot-src/sources/res/scripts/client/connection_mgr.py:192`
constructs a context with `lang_id` and `publication`. Its applicability to
the latest client remains a research question. The
[client validation record](client-validation.md) identifies the executable
used for earlier observations.

## Server source layout

[Server composition](../src/server-runtime/src/lib.rs) handles startup, dependency wiring,
and graceful shutdown. [Server infrastructure](../src/server-runtime/src/infrastructure)
contains command-line configuration, PostgreSQL connection and migration orchestration,
login key storage, console and OTLP export, browser telemetry ingestion, and
static UI serving. Server-side [browser routes and page middleware](../src/server-runtime/src/presentation/web.rs)
and [client-side route composition](../src/server-runtime/src/presentation/web/main.tsx)
live in presentation. The
[web workspace](../src/server-runtime/src/infrastructure/web/package.json) bundles the browser application.

## Protocol implementation

The server owns its [Mercury adapter](../src/shared-infrastructure/mercury/src/mercury) for
UDP packet and bundle framing, LoginApp RSA, BaseApp Blowfish and dynamic
entity dispatch. [Player Sessions](../src/player-sessions/README.md) binds
Account RPCs for the garage. [Battles](../src/battles/README.md) binds arena
entities and controls through its arena delivery port. The Mercury adapter
maps participant IDs to live BaseApp connections and translates incoming
methods into typed battle commands. Dedicated in-process tasks load arena
geometry and prepare launches independently of the battle tick. Each task
has its own bounded Rust request and output queues. Battles returns an opaque
preparation ID that the gateway uses to find the pending launch. The gateway
revalidates the roster before the arena handoff and owns UDP delivery.
Both adapters validate their method tables and creation layout
against the configured bundle. The [shared codecs](../src/shared-infrastructure/mercury/src/client_formats/README.md)
read packed resources and serialize Python values for Player Sessions and Accounts.

A standalone checkout builds with `cargo build --locked`. See the
[resilience report](resilience-audit.md) for packet limits and regression
coverage, and [third-party notices](../THIRD_PARTY_NOTICES.md) for provenance.

## Connecting the game

Close the game and run the offline `wot-server-list insert` command against its
installation directory. By default it adds **WoT Local** at `127.0.0.1:20016`.

```sh
cargo run --locked -p wot-server-list -- insert --game-dir '/path/to/World_of_Tanks_EU'
```

The tool reads and writes the game's Packed XML `res/scripts_config.xml`.
It preserves existing hosts and rejects any periphery ID already present.
Run `insert --help` for these options.

| Option | Purpose | Default |
| --- | --- | --- |
| `--address <IP:PORT>` | Login server's IPv4 address and UDP port. Use a reachable address for clients on another computer. | `127.0.0.1:20016` |
| `--name` | Server name shown in the game. | `WoT Local` |
| `--short-name` | Unique short name in the game server list. | `WOTLOCAL` |
| `--key-name` | Public key filename referenced in the game's `res` folder. | `loginapp_wot_server_<PERIPHERY_ID>.pubkey` |
| `--periphery-id` | Unique entry ID. Use the same value on the server for Training Room invitations. | `250` |

Manually copy the exported public key into the game's `res` folder using the
configured filename. Use `list` to see the existing entries and their IDs.
Use `delete` with the ID of the entry you want to remove. The public key file
stays in the `res` folder.

```sh
cargo run --locked -p wot-server-list -- list --game-dir '/path/to/World_of_Tanks_EU'
cargo run --locked -p wot-server-list -- delete --game-dir '/path/to/World_of_Tanks_EU' --periphery-id 250
```

RSA-encrypted login is enabled by default. Startup reuses the configured
`--private-key` file and exports its matching public key alongside it with a
`.pubkey` extension. If the file is absent, the server generates a 2048-bit
PKCS#8 key with owner-only permissions on Unix. Keep the key in a persistent
location such as `.local/login.pem` to preserve the game client's matching
public key across builds and deployments.

To generate the pair before starting the server, give `wot-login-key` a base
filename and output directory. It adds `.pem` for the private key and `.pubkey`
for the public key. It asks for confirmation if either destination file exists.

```sh
cargo run --locked -p wot-login-key -- --name training --output .local/keys/
```

The [validated client entry](client-validation.md) references a file in the
client's `res/` directory that must match the exported public key. The existing
configured installation already has the matching key. If you generate a new
key, replace the public key file in each client using the same filename. BaseApp traffic
uses the client's negotiated Blowfish key. Use
username/password login for an existing account; official Wargaming launcher/SSO
tokens are not local database credentials.

### Reconnecting and replacing a session

Sign in again after a client crash or to move the same account to another
machine. After successful authentication, the server retires the old garage
session or unused handoff ticket. Outstanding account writes finish before the
replacement reads its garage state. The server continues to retire clients
that stop sending traffic after two minutes, even if they never sign in again.

If the old client has an Account entity, the server attempts to send the
account replacement notice before removing its UDP peer. This uses
`Account.onKickedFromServer(STRING, UINT8, UINT32)` from the versioned
`scripts/entity_defs/Account.def` in the resource bundle. In the pinned
decompiled client, `Account.py` forwards the notice to
`connection_mgr.py`, which disconnects the client and reports the reason.
`constants.ACCOUNT_KICK_REASONS.LOGIN_TO_OTHER_GAME` is 1 in that reference.

## Runtime contract

1. Login requires a JSON username envelope with `login` and
   `"auth_method": "basic"`. The gateway rejects malformed envelopes before
   validating the username and password asynchronously against PostgreSQL.
2. A random one-use handoff ticket binds the account and negotiated cipher to the
   source IP, expires after 30 seconds and is installed before login success.
3. BaseApp consumes the ticket, negotiates the session and announces 10 Hz updates.
4. After `enableEntities`, it creates Account and sends `showGUI` with the actual
   database ID. No networked garage space or Vehicle entity is required.
5. `CMD_SYNC_DATA` (100), `CMD_SYNC_SHOP` (300) and `CMD_SYNC_DOSSIERS` (600)
   return zlib-compressed Python pickle resources, correlated to request IDs.
   Resource descriptions contain `(compressed length, signed CRC32)`.
   For an initial or stale revision, `CMD_SYNC_DATA` sends the full garage cache.
   A request at the current revision receives `onCmdResponseExt`.
6. Integer preference writes (1600) merge the settings, advance the revision
   and read the updated account snapshot in one transaction. When the live
   garage matches the diff's base revision, the gateway queues `Account.update`
   before the success receipt. If it cannot prepare or queue the committed
   diff, or the base revision differs, it disconnects the session. Reconnecting
   loads the saved settings and revision.

Shop prices are loaded once from resources and shared; account projections are
prepared outside the UDP loop and shared by reference during sync. Argon2 work and compression use Tokio's blocking
pool. SQLx uses a shared asynchronous connection pool. Password jobs, result
queues, handoffs and admitted clients have explicit bounds. Each account has
its own snapshot and entity. A newer admission for the same account follows
the [session replacement policy](#reconnecting-and-replacing-a-session).
Disconnect messages and silent client expiry reclaim capacity.

Atomic JSONB merge and revision increments prevent concurrent preference writes
from losing unrelated keys. Reads use a repeatable-read transaction to keep
balances, ownership, settings, progression and ammunition coherent. Player
creation persists the account and its starter garage in one transaction.
Migrations are embedded and tracked by SQLx; no separate migration CLI is required.

## Evidence and limits

The [live validation record](client-validation.md) documents earlier client
walkthroughs, including login and garage rendering. The
[client breaking changes](client-breaking-changes.md) record ABI changes
observed across client updates. See the [testing guide](testing.md) for the
current automated checks.

Supporting sources:

- Toolkit `wg-toolkit-wot/src/base/{mod,account,shop}.rs`: working prototype bootstrap,
  payload shape, command responses and resource streams.
- Toolkit `wg-toolkit-wot/src/wot/{schema,items,item_defs,item_prices}.rs`: schemas,
  descriptors and installed catalog readers. Adaptations here remove battle-only
  resource/physics loading and replace global account constants with snapshots.
- `docs/references/wot-src/sources/res/scripts/client/gui/Scaleform/daapi/view/login/login_modes/credentials_mode.py`
  and `common/external_strings_utils.py`: production basic login validates an email-shaped identifier.
- `docs/references/wot-src/sources/res/scripts/client/connection_mgr.py` (15, 170–190): basic/token
  method names and JSON login envelope; `client_common/pwd_token.py`: English
  passwords pass through, while the CN/VN paths transform them (not supported).
- `docs/references/wot-src/sources/res/scripts/client/Account.py`: `onBecomePlayer` (248) and
  `onStreamComplete` (424); `account_helpers/AccountSyncData.py` (150) requests full sync;
  `account_helpers/SyncController.py` decompresses/unpickles the resource.
- `docs/references/wot-src/sources/res/scripts/client/gui/ClientHangarSpace.py`: local space and
  `HangarVehicle` creation. Its decompiled tree reports `v.2.4.1.1 #993`, EU;
  treat it as corroboration, not proof of executable build identity.
- `docs/references/BigWorld-Engine-14.4.1/programming/bigworld/lib/connection/baseapp_ext_interface.hpp`
  and `common_client_interface.hpp`: historical connection framing references.
  Modern framing and method order come from the toolkit and installed resource
  model, not an assumption that the old engine's ABI still matches.

Vehicle ownership, balances, preferences and ammunition are durable. The shell
panel can load/unload, reorder and buy missing shells using shared depot stock;
see [garage ammunition](ammunition.md). Tank modules can be researched, bought,
installed and swapped from the shared depot. See [module progression](modules.md).
Equipment can be bought from the shop, mounted from the depot, or bought and
mounted together from the equipment panel. See [garage equipment](equipment.md).
[Garage consumables](consumables.md) covers purchases, slot changes, combined
Auto Fill and the consumable auto-resupply preference.
[Garage directives](directives.md) covers buying, mounting and removing crew
and equipment directives, and storing the auto-resupply setting.
The [Garage Depot](depot.md) displays shared stock and supports single and bulk
sales of unmounted equipment, modules, shells and consumables.
Tank research, permanent vehicle purchases and sales, and garage slot purchases are covered in
[tank progression](vehicles.md). The [crew guide](crew.md) covers hiring,
assignments, barracks, retraining, perks and the related shop operations.
Stock modules come from the extracted vehicle definitions. The garage Battle
button enters the [Random Battle queue](battle-mechanics.md#random-battles).
Player Sessions hands the matched roster to Battles for arena entry.
Contacts search, durable directed friends/ignored users, presence, offline private
messages and retained history use the native XMPP TCP endpoint authenticated through
the game connection; see [social protocol](social.md).
Dossiers are empty; external web-service token payloads are placeholders; type-1 XMPP tokens are game-session credentials; two optional UI
initialization commands are acknowledged without gameplay effects. Unsupported
commands in the bound subset receive an explicit failure. Unbound telemetry and
unknown methods may be ignored by the server.

The runtime supports multiple active clients by multiplexing UDP events and using
bounded asynchronous database work. It has not been load-tested for production
capacity. Large resource writes still use synchronous UDP sends.
Transport budgets and login rate limits are implemented; fair resource scheduling,
SSO, further operational hardening and
cross-platform real-client validation remain future work. External DB mutations
are observed on next login; new catalog keys require restarting the server.

Native chat uses TCP on the BaseApp port as well as UDP. Forward/allow both
transports for remote clients; see [native chat endpoint](social.md#native-endpoint-and-authentication).

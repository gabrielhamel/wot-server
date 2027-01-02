# Telemetry contract

Telemetry is required for server behavior. Every changed workflow must be
understandable through its trace, including its context transitions,
input, database work, result and response. Production sends traces to the
configured OTLP collector. See the [server guide](server.md#logging-and-telemetry)
for endpoint configuration, resource attributes and console filtering. The
server includes each runtime library’s Rust tracing target in its console and
OTLP filters. The E2E trace capture uses the same target allowlist.

## Server metrics

The server exports these OpenTelemetry metrics through the configured OTLP
collector. Each series describes one server process.

| Metric                                | Type      | Unit        | Measurement                                                                                                                                                               |
| ------------------------------------- | --------- | ----------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `wot.server.uptime`                   | Gauge     | Seconds     | Time since telemetry started.                                                                                                                                             |
| `wot.players.online`                  | Gauge     | Players     | Persistent account sessions across the garage and battles, using the same count as in-game server stats.                              |
| `wot.battle.temporary_sessions` | Gauge | Sessions | Active temporary arena sessions. Reservations and login tickets are excluded. |
| `wot.battles.running`                 | Gauge     | Battles     | Activated arenas with participants, from loading through the departure of the last participant, including countdown and results.                                          |
| `wot.battle.tick.duration`            | Histogram | Seconds     | Time for the worker to advance all active arenas and enqueue their outputs, including waits for output capacity.                                                          |
| `wot.battle.tick.delay`               | Histogram | Seconds     | Time between the scheduled tick deadline and the worker starting arena processing.                                                                                        |
| `wot.battle.tick.skipped`             | Counter   | Ticks       | Number of subsequent deadlines the worker discarded when a tick started at least one full interval late. The interval is 100 ms.                                          |
| `wot.mercury.ack.rtt`                 | Histogram | Seconds     | Time from the first successful UDP send of a reliable packet to processing its first matching ACK.                                                                        |
| `wot.mercury.retransmissions`        | Counter   | Packets     | Reliable retransmission attempts, labeled by socket outcome.                                                                                                               |
| `wot.mercury.retry.exhaustion`       | Counter   | Packets     | Reliable packets discarded after the retry deadline, by listener and session stage.                                                                                       |
| `wot.mercury.outbox.age`              | Histogram | Seconds     | Age of the oldest queued element at a BaseApp outbox flush attempt, by outcome.                                                                                            |
| `wot.mercury.packet.rejections`      | Counter   | Packets     | Rejected Mercury packets, including rejected piggybacks and dropped fragments, by listener, session stage and reason.                                                      |
| `wot.db.operation.duration`           | Histogram | Seconds     | Elapsed time of each completed PostgreSQL operation observed by the shared adapter, including transaction boundaries. Sample counts give operation and error totals.      |
| `wot.db.pool.connections`             | Gauge     | Connections | SQLx pool occupancy by `state`, reported as `idle` or `non_idle`. The latter is the pool size minus idle connections and can include connections being opened or checked. |
| `wot.db.pool.capacity`                | Gauge     | Connections | Configured maximum size of the shared SQLx pool.                                                                                                                          |

The gateway refreshes both count gauges on its own loop. The battle worker
samples duration and delay when at least one arena is active at the start of
its tick. Both histograms use buckets around the 100 ms interval. The worker
preserves the originating span with each queued command and delivery. Arena
preparation and its terrain and obstacle loads run in the Training Room or admin launch trace.
Player Sessions retains the launch span until it acknowledges activation or
rejects preparation. A worker result without a pending launch emits a warning
with its preparation ID. The simulation scheduler measures its own tick timings
independently of the preparation task. Mercury
delivery spans and position snapshot socket outcomes are recorded in the
gateway when it drains the queue. See the [metric instruments](../src/player-sessions/src/infrastructure/gateway/metrics.rs)
and [battle scheduler](../src/battles/src/infrastructure/worker.rs).

The [Mercury receive check](../src/shared-infrastructure/mercury/src/mercury/net/proto.rs)
counts each packet rejected for a last-reliable-sequence mismatch once in
`wot.mercury.packet.rejections`. Its reason identifies whether the sender is
ahead or behind the receiver in Mercury's wrapping sequence space. This Mimir
query shows the number of drops in each direction over five minutes.

```promql
sum by (reason) (increase(wot_mercury_packet_rejections{job="wot-server",reason=~"last_reliable_sequence_(ahead|behind)"}[5m]))
```

The [Mercury transport instruments](../src/shared-infrastructure/mercury/src/mercury/net/telemetry.rs)
report ACK RTT as seen by the server. This includes time spent scheduling the
client ACK and waiting for the server to process it. Single and cumulative
ACKs use the `ack.kind` label. A cumulative ACK records one sample per newly
acknowledged, eligible packet. A packet scheduled for a retry is excluded
because the ACK cannot identify which transmission it acknowledges. Client
frame stalls and client-side jitter require client measurements.

BaseApp refreshes session activity when it accepts a Mercury packet from
an established client. Single and cumulative ACKs refresh the timer even
when the packet contains no game messages. After 120 seconds without accepted
traffic, BaseApp emits `mercury.idle_disconnect` with the session ID, arena
state, elapsed idle time and configured threshold.

The BaseApp outbox reports `outcome` as `sent`, `socket_error`, or
`backpressured` after a flush attempt. A blocked attempt preserves the original
queue timestamp. This measures the reliable UDP outbox. Arena position
snapshots take the immediate socket path, and battle worker delivery queues
have separate telemetry. Retransmissions report `sent` or `socket_error` for
each attempted UDP write. Retry exhaustion reports expiry at the retry
deadline.

Packet rejections classify packet size, decryption, footer decoding, protocol
limits, channel validation, and dropped fragments by a fixed `reason`.
`listener` is `base` or `login`. `session.stage` is `established` if the
sender has a registered BaseApp session at the time of observation, or
`unestablished` otherwise. The receive protocol handles duplicate reliable
packets without counting them as rejections.

Each listener and session stage emits at most one reject burst span per
five-second observation window, on the eighth reject. The span describes the
triggering packet. Retry exhaustion emits a span on the first expiry per
five-second window. Both counters continue counting after a diagnostic is
sampled. The process-local session ID is trace-only and applicable to the
triggering session; a burst may combine rejections from multiple peers. See
[transport diagnostic spans](telemetry-attributes.md#transport-diagnostic-spans).

Example Mimir queries for the transport panels:

```promql
histogram_quantile(0.95, sum by (le, ack_kind) (rate(wot_mercury_ack_rtt_bucket{job="wot-server"}[5m])))
histogram_quantile(0.95, sum by (le, outcome) (rate(wot_mercury_outbox_age_bucket{job="wot-server"}[5m])))
sum by (outcome) (increase(wot_mercury_retransmissions{job="wot-server"}[5m]))
sum by (session_stage) (increase(wot_mercury_retry_exhaustion{job="wot-server"}[5m]))
sum by (listener, session_stage, reason) (increase(wot_mercury_packet_rejections{job="wot-server"}[5m]))
```

PostgreSQL operation timing starts when the adapter polls the SQLx future, so
it includes pool acquisition time for operations that acquire a connection.
The histogram uses `ddd.bounded_context.name`, `db.operation.name` (allowlisted
SQL verbs with an `OTHER` fallback), and `outcome` (`success` or `error`). SQL
text, bind parameters and error messages are absent from metric attributes.
Pool gauges sample the shared pool at collection time. The server registers
these metrics after connecting and applying migrations. See the
[PostgreSQL instruments](../src/shared-infrastructure/src/infrastructure/observability/database_metrics.rs).

## Arena messenger

`battles.messenger` follows a native Avatar request through its recipient
decision. Predefined commands add a `battles.tactical_ping` span for target
validation and fan-out. Native deliveries and correlated acknowledgements
retain the originating trace. Text is represented by UTF-8 byte length.
[Messenger trace fields](telemetry-attributes.md#arena-messenger)

## Trace structure

Each game command, XMPP stanza, admin request and Store request starts an operation trace.
Spans below it represent meaningful boundaries and decisions in the owning
bounded context. The custom attribute `ddd.bounded_context.name` identifies
`player_sessions`, `accounts`, `social`, `player_administration`, `battles`,
`store`, `training_rooms`, or `server`
(server composition).
Omit architecture
layer segments (presentation, application, domain, infrastructure) from span names.
Name spans after the operation and meaningful subsystem instead.

Player Sessions traces use `player_sessions` as their context value and span
prefix. Historical traces may use `access` or `client_gateway`.
Player Administration traces use the context value `player_administration`
in place of `admin`. The `admin.*`, `game.command`, and `xmpp.request`
operation names remain stable.

A successful login that replaces an active session keeps the old client's kick
notice and the replacement client's login reply under the same authentication
trace. A login that waits for a pending account write records
`waiting_for_write` on its initial admission span and resumes within the
same authentication trace. An overlapping write for that account can trigger
another garage snapshot read in the trace. Unrelated accounts complete their
own writes independently.

    game.authenticate
      player_sessions.admit                     [replaced]
        player_sessions.replace_session
          mercury.response                      [onKickedFromServer, sent]
        mercury.login.response                  [success, sent]

At startup, `player_sessions.bind_base_sockets` records the requested BaseApp
port, the port bound for both BaseApp UDP and native XMPP TCP and the number
of automatic port retries after TCP collisions. A fixed port collision fails
startup.

When a garage client enables entities, `player_sessions.enable` records the
Account version field name, static component count, Training Room visibility
and Description field availability for the queued Account creation. Its
`player_sessions.encode_garage` child times Account encoding on the blocking
pool. A separate `mercury.response` child of the enable span records delivery
of `showGUI`. The enable span stays open through encoding and gateway
completion.

The shared web listener composes the admin and Store APIs. Page shells and
shared assets emit `web.ui.request` with their matched route, HTTP status and
asset source. They preserve a valid sampled W3C trace parent when supplied.
Admin and Store API requests keep their own request spans.

Dashboard battle launches keep the browser parent through authentication,
`admin.start_battle`, the gateway request and the arena worker. An invalid combination of seat fields ends at `admin.start_battle` with `invalid_player_loadout`. Both launch paths count successful garage transfers.
A bot-only dashboard launch records `launched` with zero requested players
and zero transfers. The arena worker counts all participants. If players
were selected and every transfer fails, the dashboard records
`preparation_failed`. A confirmed Training Room starts the arena, records `launched_partial` and queues the departures. Accounts records
the catalog vehicle for each custom player or bot seat, its loadout
counts, lowest configured perk efficiency and requested HP. Dashboard roster
projection runs on the bounded preparation worker under the gateway launch span. The projection
records the final HP and loaded rounds. The shared options lookup records
stock HP, shell type count and ammunition capacity. Custom player projections
carry the selected account ID. The dashboard launch spans count player seats
with custom loadouts, owned tank overrides or a tactical unit assignment separately. A
separate authenticated lookup traces the selected account and inventory ID
when prefilling an owned loadout. Accounts records the number of supplied
module edits and the result of the temporary projection.
Opening Battles traces both library lists, current options and automatic
restoration under `web.admin.open_battle_setup`. Explicit loads, saves and
launches group their catalog reads and HTTP calls under the corresponding
browser workflows. Each client HTTP span parents `admin.http.request`.
The authenticated library operations `admin.save_battle_setup`,
`admin.list_battle_setups` and `admin.load_battle_setup` parent the
`postgresql.query` spans. A duplicate save is a conflict. An inaccessible or
absent setup is a miss.

After Player Sessions confirms a launch, `admin.start_battle` parents
`admin.record_battle_start`. The latter follows the history insert through
a bounded task and one retry using the same launch key. Both SQL attempts
share the same operation parent. A failed write marks the history operation
as an error and sets `output.history_saved=false` on the successful launch.
Rejected launches never reach the history operation. The library records
IDs, counts and outcomes. It omits names, launch keys and serialized setups.

The browser, HTTP handler and gateway record the count of requested battle
parameter overrides. Arena preparation records the effective loading,
countdown and results durations, the health switches, and the regeneration
delay. It shares the launch trace with native client entry. The launch response records the allocated battle ID and count
of client handoffs queued.

The dashboard launch trace carries the connector seat count through the
browser, HTTP handler and gateway. Battles traces the full roster as ordinary
participants. [Player Sessions](../src/player-sessions/src/infrastructure/connectors/mod.rs)
accepts a W3C parent on gRPC registration. The connector’s `bot.register`
parents `player_sessions.bot.register`. A duplicate display name returns
`ALREADY_EXISTS` with `output.outcome=duplicate_name`.
`player_sessions.bot.connect` covers the management stream lifetime.

For each [temporary login](../src/player-sessions/src/infrastructure/gateway/temporary.rs),
`player_sessions.bot.assign` parents `game.authenticate`,
`player_sessions.bot.accept_ticket` and `player_sessions.enable`.
`temporary_admission` means LoginApp issued a ticket. BaseApp checks that
the ticket comes from the same IP and records `peer_mismatch` on a mismatch.
After the client enables entities, the gateway reports `awaiting_arena`.
The assignment records the participant ID, the one-based bot slot across
both teams and whether an external connector handles the seat. For dashboard
launches, the slot matches the number in the bot's battle name and in admission
errors. The temporary username, password, ticket, keys and assignment
payload stay out of telemetry. An external assignment carries the W3C parent to `bot.connect`,
which starts a `bot.participant` task. A stationary client runs directly
under the assignment. In either case `client.session` spans the Mercury
session and adds the arena and vehicle IDs on entry. `input.native_stream`
identifies delivery of complete bundles. Chat traces include the numeric
action and request ID. Message text, packet bytes and credentials stay local.

When a dashboard start returns HTTP 409, `bot_connector_unavailable` means
the connector was unavailable before invitation. `bot_admission_failed`
means a reserved seat failed to join. Check `output.stage` on the failed
assignment for the step the gateway was waiting for. The two
[`client.handshake` spans](../bots/wot-client/src/infrastructure/connection.rs)
under `client.session` show the actual LoginApp and BaseApp destinations and
how many attempts each took. A BaseApp timeout after an accepted LoginApp
reply points to the second UDP exchange. Only a matching ticket received
by the server produces an `accept_ticket` span. The absence of that span
alone cannot identify where a packet was lost.

QuickyBaby exports OTLP traces, logs and metrics as `wot-bot-quickybaby` by
default. Set `OTEL_EXPORTER_OTLP_ENDPOINT` on both processes. In Tempo, search
for `{ resource.service.name = "wot-bot-quickybaby" && name = "client.command" }`.
Follow `bot.decide` → `bot.command.send` → `client.command` to distinguish a
local queue rejection from a successful native UDP send. Explicit command
groups have an ordered `client.command.encode` child for each attempted
action. Check the parent for the send outcome because encoding can still
fail on a later action in the group. The native wire
format carries no trace headers or command receipts. Server-side handling
uses the ordinary game command trace. Correlate the arena ID, vehicle entity,
method and tick with the client trace. See the [cross-process trace test](../tests/support/quickybaby_trace.rs)
and [bot control guide](bot-control.md).

The decision span records the vehicle role and, when a shot is chosen, its
shell and intended effect. A qualifying local armor estimate adds its conditional
penetration probability. One `bot.load_map` span covers the local geometry load
shared by seats on an active map variant. `bot.load_visible_model` identifies
the public parts used for a model lookup. `bot.load_ammunition` reports the
number of stocked shell types with usable local ballistics and whether the
mounted parts supplied the gun geometry.

`battles.scenery` traces native destruction delivery to every entered client.
QuickyBaby records counts of decoded object and part pairs and newly remembered
pairs on `bot.observe_scenery` for each seat. Decisions report whether the tank
is driving through a destructible and how many fragments the chosen shell
meets. A shot spent removing cover carries the intent `clear_cover`.

| QuickyBaby metric | Unit | Meaning |
| --- | --- | --- |
| `wot.bot.registrations` | attempts | Registration attempts by `outcome` (`registered` or `failed`). |
| `wot.bot.active_seats` | seats | Active arena seats in the process. Each seat is removed when its native session ends. |
| `wot.bot.decision.duration` | seconds | Controller evaluation duration for each processed pose, with buckets from 0.1 ms through 1 s. |
| `wot.bot.commands` | commands | Local enqueue attempts by `outcome` (`queued`, `queue_full` or `queue_closed`). The `reason` label identifies the action. |
| `wot.bot.connections` | connections | Registered streams currently open. |
| `wot.bot.connection.events` | events | Registration, shutdown, unexpected EOF, and connection failures by bounded reason, including gRPC status categories. |

Managed player creation traces the input lengths and validation outcome
through `admin.players.create` and `accounts.registration.validate`. An accepted
request continues through account provisioning and its SQL transaction.
The browser sends the generated password to the creation API and the server
stores its hash. Neither the password nor the hash is a trace attribute.

Admin grants retain the browser trace parent through authentication, the
grant queue, Accounts planning, the PostgreSQL write and garage delivery.
The new grant paths record the style, skin or recruit catalog ID. Successful
style planning records the resulting total copies, and special-recruit planning
records the new crew member inventory ID.

`player_sessions.settings.response` distinguishes a changed preference from an unchanged
one and records the revision returned by Accounts. A changed write retains its committed
revision even when projection or delivery fails. The transaction and response share the
original game command trace.

A Store checkout joins the HTTP request to the account transaction and garage
delivery even though they run on separate workers.

    store.http.request                            [POST /api/shop/orders, 200]
      store.purchase_request
        store.resolve_quote                       [quoted]
        player_sessions.store.purchase
          accounts.store.plan_purchase
            accounts.equipment.buy
          accounts.garage.commit_progression
            accounts.save_progression
              accounts.postgres.save_progression
                postgresql.query                  [BEGIN / UPDATE / COMMIT]
          player_sessions.store.complete_purchase
            player_sessions.publish_account_change
              mercury.response                    [update, sent]

A stale quote produces HTTP 409 with `output.outcome=stale` and no account
write. Store tokens and authorization headers are excluded from traces.

Experimental Equipment disassembly traces carry either Depot sale line counts or
the mounted equipment change through `accounts.progression.plan_progression`.
Each priced disassembly records the descriptor, quantity, per-item payout and
proposed Components balance. The same game command trace includes the
revision-checked database write and the Mercury cache update and reply.
Rejected requests report the failure and leave the account revision unchanged.

Equipment upgrades record whether the native feature flag was advertised on
`player_sessions.enable`. Upgrade decisions record the source descriptor,
catalog price in credits or Components, and upgraded descriptor. Mounted decisions also record the
owned vehicle ID and slot. Successful decisions and rejections retain the
game command parent through the SQL transaction when applicable and the
Mercury response.

An online XMPP private message follows this hierarchy. Repository operations
can contain several query and transaction spans.

    xmpp.request                              [player_sessions]
      player_sessions.xmpp.handle              [player_sessions]
        social.send_private_message               [social]
          social.conversations.send_private_message
            accounts.directory.find               [resolve the two players]
            postgresql.query                      [BEGIN]
            social.conversations.lock_pair
            social.conversations.retain_recent    [once per participant]
            postgresql.query                      [append, retention, windows, COMMIT]
        player_sessions.enqueue                [player_sessions]
          xmpp.response                       [player_sessions]

A successful send records the committed message ID. An invalid body returns a rejection before opening a database transaction.

The response may run on the recipient's connection task. It carries the
originating request's parent through the bounded output queue. The enqueue span
records whether the recipient is offline, the stanza was queued, or the queue
was unavailable. Offline
delivery is stored by the original request. A later history replay belongs
to the recipient's history or presence request. An XMPP history IQ calls
`social.history` and `social.conversations.history`. The read checks the pair
under `social.conversations.lock_pair` before returning retained messages or an
empty list. Its XMPP response belongs to the same request trace.

Mercury starts `game.command` before decoding a base method for the player's
entity. The root records the method and request IDs available at each decoding
stage. Use its dispatch outcome to identify unknown methods, invalid wire
data or missing entities. The `player_sessions.commands.command` span records
decoded scalar arguments and sizes. Its children show the operation that
actually ran. For example, command 501 returns the current in-memory count.

    game.command                                  [command 501]
      player_sessions.commands.command
        player_sessions.server_stats              [online count]
          mercury.response                        [receiveServerStats, sent]

Across client protocols, unimplemented operations set their operation span
status to `Error`, record `output.outcome=unimplemented`, and emit an
error-level diagnostic event. This applies to account commands, exposed
Mercury base methods, Mercury chat actions, and XMPP IQ operations or stanza
types. Failure replies remain in the originating trace. Fire-and-forget
requests emit the same error telemetry.

Use `{ resource.service.name = "wot-server" && status = error && span.output.outcome = "unimplemented" }`
in Tempo to find these operations. Mercury decode and dispatch failures set
the `game.command` root to `Error` with their own outcome.

Training Room discovery records the total room count, rooms returned and
players in those rooms. It records `listed` when the page contains rooms,
`empty` when it contains zero, and `invalid_request` for a malformed or
unsupported request. A valid request uses the garage resource stream. A
rejected request sends a command error.

    game.command                                  [command 520]
      player_sessions.commands.command
        player_sessions.list_training_rooms       [listed, 1 room, 2 players]
          mercury.response.resource
            mercury.response                      [onCmdResponse, sent]

Training Room creation records the requested arena, duration, open flag and
comment length. The join and room updates retain the original game-command
parent. A rejection sends `onPrebattleJoinFailure` under the same operation.
The subsequent ready command traces the owned-vehicle descriptor projection
and sends the roster update and command response under its own trace. An Observer
request carries reserved inventory value `-5000`, records `observer`, and uses the
cached catalog descriptor. Returning to Player traces the owned-vehicle lookup again.

    game.command                                  [accountPrebattle_createTraining]
      player_sessions.commands.command
        player_sessions.create_training_room      [created, room ID]
          mercury.response                        [onPrebattleJoined, sent]
          mercury.response                        [updatePrebattle, sent]

A public join records the requested room and cluster and the resulting
membership count. A rejected join sends `onPrebattleJoinFailure`. A guest
leaving records `left` and sends the updated roster to the remaining players.
Host leave records `deleted` and links the room removal, guest notifications,
host notification and command acknowledgement under the same command.

    game.command                                  [command 401]
      player_sessions.commands.command
        player_sessions.leave_training_room       [deleted, room ID]
          player_sessions.remove_training_member  [deleted, 0 players]
            training_rooms.leave                  [deleted, 0 players]
            mercury.response                      [guest onPrebattleLeft, sent]
          mercury.response                        [host onPrebattleLeft, sent]
          mercury.response                        [onCmdResponse, sent]

Training Room roster assignment records the requested player entity, slot and
group. A team swap records the previous and resulting slots. A valid request,
including an unchanged assignment or swap, sends a full roster and a command
acknowledgement under the originating trace. Invalid requests and full
destination rosters send a failed acknowledgement. The gateway calls `training_rooms.authorize_host` before assigning or swapping seats, changing settings, inviting or kicking. The room records `authorized` or `host_required`. Assignment records `roster_full` when the destination is at capacity.

Each Modify Room command and voice-chat mode change retains its own `game.command`
trace. The decoded command span carries the numeric input or the comment's byte length. The
`player_sessions.change_training_setting` span links the room update and
acknowledgement and records the result. Room comment text stays out of traces.

Excluding a guest records the target Account entity ID and room. The
exclusion trace includes roster removal for the remaining players, the
guest's kick notice and chat close, and the host's command acknowledgement.

**Start Battle** records the host's two team confirmations and the selected
room and arena. The launch request retains its trace across the bounded worker that
projects the native roster, arena preparation and the participants' `EnableEntities` acknowledgments.

```text
game.command                                      [doCmdInt3, 411]
  player_sessions.commands.command
    player_sessions.start_training_battle
      training_rooms.set_team_ready               [round_ready]
      player_sessions.prepare_training_battle
        accounts.battle_vehicle                   [for each combat vehicle, outfit byte count]
          accounts.battle_mobility                 [equipment and supply counts, collision bounds, effective profile and crew hit chance factor]
        battles.prepare                           [records arena settings, allocates battle ID and counts outfits]
          battles.load_terrain                     [when terrain is loaded]
          battles.load_obstacles                  [when obstacle collision is loaded]
          battles.enter                            [one per participant handoff]
            battles.encode_entry                   [parallel per-player encoding]
            mercury.arena_delivery                 [arena elements and delivery]
      mercury.response                            [onCmdResponse]
      training_rooms.commit_round                 [started, entrant count]
      player_sessions.handoff_to_arena            [per admission, successful or failed delivery]
```

Both launch paths trace `battles.prepare` with the combined round phases. An excessive duration records `invalid_round_length` before arena allocation. For each attempted handoff, `player_sessions.handoff_to_arena` records the prepared admission generation, garage entity and delivery outcome. Native and dashboard launch spans report how many admissions transferred. A partial launch records `launched_partial` and failed delivery records an error on the handoff span.

Avatar commands record the player's account and entity ID. The readiness
command that starts the countdown also parents the period broadcast.
Arena cell commands trace the wire element and target entity IDs, the method,
and the argument byte count. The decoded battle control stays in the same
trace and records the gateway-local participant ID. Arena entry and participant
removal use that same identifier. A movement command parents the first changed
position snapshot. Aim commands retain their spans through the turret traverse
to the requested aim, with a child span for each resulting angle or server
marker update. Enabling the marker parents its first delivery. The marker
replicates to the owner and the packed angle replicates to viewers of the
vehicle. Position replication records the tick and counts the recipients and
successful socket writes of its per-viewer snapshots. `mercury.arena_snapshot`
records the peer, wire tick, sequence number and delivery outcome. The driving
command also parents the driver's `hull_aim` update and any changed `engine_mode`,
`wheels_scroll` and `steering_angles` deliveries to battle peers. The driver
update records the gear, relative RPM and whether the gear changed. When it
changes, the same span covers both Avatar properties, with RPM queued first.
The delivered count includes the driver only after both required writes
succeed. After a failed queue write, the next tick compares against the last
successfully queued gear.

`battles.hull_physics` times the shared arena step and records the requested simulation interval, participating hulls
and fixed step count. A drive or aim command can parent the shared step. Each hull's
`battles.world_motion` follows its own command or the available command of a
tank that pushed it. It records support, contact, displacement, pitch, roll
and fracture before pose and scenery delivery. The span identifies wrecks and
records the largest vehicle impulse directed into a breakable surface during
the tick. For a dynamic hull, the same
span reports its final sideways and vertical speeds, whether it uses the
mesh-derived hull collider, how many tracks have
support, whether the suspension constrains tilt and whether the turret touched
a surface during the tick. It records the peak number of stations using track
or wheel surface contacts, the combined hard/medium/soft mask of surfaces that
carried a suspension load, whether a driven track engaged a solid lip or incline,
whether Space braking reduced lateral response, and the count of collision
rebound corrections. After track damage, the existing
`output.drive.speed_mps` and yaw-rate fields show the braking response under
the held drive command. The broken-track acceptance case verifies the stopped
pose delivery retains that command's trace. These can be read alongside
the total and post-solve fracture counts to check for a kick when an
obstacle gives way. The world-motion span also counts drive-through fragile
fractures, and the battle preparation span records the selected durability limit.
For a tipped vehicle in an active round, the span also records whether its
support, sliding speed and rotation speed allow it to settle for recovery.
Upright placement during a physics step records `output.outcome=recovered`. Its pose
delivery follows the world-motion span. The driver's `battles.overturn_recovery`
span records side warnings, countdown start, cancellation, blocked placement, recovery or
synchronization on entry. It carries the HUD state, countdown duration when
applicable, enqueue count and delivery outcome. If placement awaits unresolved
vehicle contacts, the motion span describes the solved pose at contact. A
damaging ram parents the HUD cancellation, while a harmless contact allows
the HUD to report recovery on that tick. With auto-flip disabled, a supported
roof can start a fatal countdown. At expiry `battles.overturn_destruction`
records the vehicle, attacker, countdown duration and `destroyed` outcome in
the originating motion trace. Death delivery and round resolution follow that
span.
`battles.fixed_aim` follows motion into or out of supported roof contact, or
arena entry when a driver attaches to a vehicle resting on its roof. It records whether
aim was fixed or released and counts deliveries to the driver and following spectators. A failed enqueue
marks the span as an error. Aim commands with a supported roof record `vehicle_overturned`.

`battles.fall_damage` retains the takeoff motion trace while the vehicle is
airborne. The span records downward speed, airtime, HP, the module selected
by the landing, crew injuries and the recipient count. The world-collision replication and any resulting elimination retain
that parent through delivery. Outcomes include `no_damage`, `damaged`,
`destroyed` and `delivery_failed`.

`battles.ramming` follows the world-motion span of the vehicle with the greater
velocity toward the other. An impact records the vehicle IDs, closing speed,
whether either vehicle was a wreck, the friendly fire setting, sampled armor,
modeled energy, both HP losses, module damage counts and crew injuries. A sustained pressure interval also records the vertical support impulse in kN·s. Damage events, visible health,
driver HUD, collision effect and any resulting elimination retain that parent
through the delivery queue. A round decided by simultaneous lethal impacts links
its period span to the other lethal impacts in that physics step. A round decided by
simultaneous fire deaths likewise links its result to all lethal fire ticks in that batch. The ramming
span counts intended and successfully queued recipients. Outcomes are `allied_contact`, `no_damage`, `damaged` and
`delivery_failed`. A failed enqueue marks the span as an error and disconnects
the affected peer. Loadout projection records the outgoing, incoming, suspension and armor ramming modifiers,
and arena preparation records the two effective damage settings.

A `battles.ramming_feedback` span starts as a child of the first eligible
impact for a seat, opponent and direction. It stays open through the native
damage-log wait and the outgoing delivery. Entries due for one recipient
share a delivery parent with links to the other entries in that batch. The
span records summed HP and native hit count on delivery, and the outcome on
a view reset, arena closure or delivery failure.


`battles.scenery` follows the world-motion or shot span for each nonempty batch
of newly broken fragments. It counts fragments with native identities, changed
chunks, numbered tree and column falls, projectile references and queued peer deliveries.
Map collision loading counts numbered trunks available for contact. An arena element
delivery retains this span as its parent through the gateway. A batch without
native identities records `no_native_identity`. A queue error marks the span
as failed and disconnects the affected peer.

`battles.prepare` records the effective friendly fire switch and turret rotation
speed multiplier. Loadout projection records fitted aim time, the three motion coefficients and both
equipment dispersion factors. Preparation records radial standard deviation, bullseye radius and retention,
and injured gunner efficiency selected for this battle. A successful `battles.shot`
records the pre-shot dispersion and the actual angular deviation at launch.
With Combat RNG disabled both measurements are zero. A rejected reload records
its outcome before sampling. The owner gun-marker replication records its current
dispersion as bloom changes. On a shoot command, `battles.shot` records whether the
roof is down and supported by terrain, scenery or another vehicle. That contact rejects the command
with `vehicle_overturned` before ammunition is consumed. A submerged muzzle
records `barrel_under_water` on both the control and shot spans. The owner's
`battles.gun_lock` span records the requested lock or release and the delivery
result under movement or arena entry. A shell stopped by
a wreck or a protected teammate records `vehicle_contact` as its terminal event,
the target entity ID, zero direct damage and the outcome `wreck_impact` or
`friendly_fire_disabled`. The shot and explosion spans carry the friendly fire
setting through impact delivery.

Shots retain their parent through target selection, ground and obstacle
intersection, the wait for the tracer's flight, and the impact and health
deliveries. The same span parents immediate muzzle delivery and each SPG tracer first sent during flight
and records the shell kind, caliber, launch velocity, gravity, tracer recipient
count, effective range and scheduled flight time. Each delayed `battles.artillery_tracer` records the recipient, flight distance, remaining range and delivery outcome under the originating shot. The explosion span records
the direct blast target, when present, and whether the shell carries stun.
It counts the scenery parts broken by the detonation. Its `battles.scenery`
child records how many chunk properties it delivered and how many references
the client can use to synchronize the scene explosion.
Obstacle contacts record both the raw collision material and the material used
to select the impact effect. An intact carriage and its damaged mesh report
distinct raw kinds and use the same authored metal effect.
A nonpenetrating HE hit that causes hull HP loss records `spall` for direct
spall or fragments and `direct_blast` for artillery blast against the struck
plate. The shot span reports that HP loss once and records the visible target's
final direct-result flags, including any stun that began or extended. The shot
span parents one shooter callback containing the direct result and all visible
external blast results for that detonation. The explosion span counts those
targets and parents each victim’s blast direction, damage and stun updates.
An extended stun deadline keeps the explosion span as its parent through
the stun property update and expiry. A stun that changes vision also feeds
the next `battles.spotting` update. The update counts successful HUD range
changes when stun begins, weakens, expires or is cleared by a first aid kit.
Explosion resolution and
vehicle fire and track repair ticks retain the shot parent. The impact records
ignition, the source module and successful replication enqueues. Each fire
tick records the attacker, remaining ticks, HP lost and whether the fire
ended. A round ending with a live fire emits `battles.stop_vehicle_fire`
under the original shot. Both spans count recipients and mark failed
deliveries as errors. When HP loss schedules recovery, `battles.regenerate_health`
follows the shot, explosion, or fire tick and stays open through the damage-free
delay and health delivery. The span records restored hull HP and recipients,
or why the pending recovery was cancelled. Explosion spans include tree, vehicle,
stun and fire cleanup counts. The child
`battles.resolve_armor` records the selected material and part index, nominal
and effective thickness, remaining penetration, damage before capping to
remaining HP, and the penetration outcome. For resolved explosive contacts it also records whether the shell detonated inside the target and whether its blast or spall reached an eligible modeled device before the module hit roll. A shot retains its span through
flight and records cumulative simulated flight time and its terminal event,
including range expiry. It counts pierced scenery fragments, records the latest
fragment's penetration cost in millimetres and parents the eventual vehicle or scene delivery. A terminal SPG hit records how many opposing seats received the minimap marker, including recipients outside tracer range.
It also records the reflected tracer's range when a
ricochet continues. Armor decisions and delivery stay under the shot span. An impact that
adds a persistent penetration or resisted mark records the retained sticker
count and parents a `battles.damage_stickers` span per recipient.
Track impacts record calculated HP per side on `battles.resolve_armor` and
state transitions on `battles.shot`.
Each broken side retains the shot span that started or most recently restarted its repair. The
`battles.repair_track` child records the repaired vehicle, side, outcome and
client deliveries, and marks failed deliveries as errors.
Engine and fuel tank state transitions are recorded on `battles.shot`.
Automatic recovery emits `battles.repair_device` under the shot that broke
that module. The span records the module, repair outcome and owner delivery
count. A failed delivery marks the span as an error.
Scene impacts record distance along the ray and parent the `explodeProjectile`
deliveries. Obstacle impacts include the raw collision material kind. The same shot parents
the shooter-only result, the victim-only direction and the private damage
feedback for each. When the direction update is queued for the victim, the
shot records its yaw, blocked flag, critical flags and displayed damage amount.
A protected ally's AP block can produce a blocked direction with the shell's
nominal damage and zero applied HP. The same impact emits no blocked-damage
event. An HE armor or screen stop with zero HP and no critical damage produces
only the impact effect and shooter result. The reload
initiator parents the simulation tick deliveries as the gun cooldown and
magazine refill complete. Unsupported methods emit an error span.
Target ownership, invalid input, inactive rounds, and reloading are distinct
outcomes.

Battle preparation traces the map geometry and the number of height tiles,
driving surface tiles and obstacle instances loaded from the extracted resource bundle. A native `setClientReady`
command parents the nested roster update and generation commit for each
recipient. When the last participant becomes ready, that command also parents
`battles.period` with `output.phase=countdown`. Each participant's reliable
`updateArena` delivery is a child of that period span. Battle preparation
records the selected dog-tag background and engraving IDs used in Vehicle creation.
Departure records the retained roster readiness on
`battles.remove_participant`. Arena transport
acknowledgements record socket delivery and the transport sequence number,
with no game payload.
Each arena entry records the viewer’s customization display preference and the
Avatar control mode, and parents delivery of the
control handoff to the client.

Training Room invitations record recipient counts and the optional message's
byte length. Immediate delivery stays in the invite command trace. Delivery
on garage sync links that trace to the original command for each pending
invitation. A returning participant's first garage sync also traces the room
roster, including how many members are still in battle, chat membership and
the fresh Account entity through
`player_sessions.restore_training_room`. Accept, decline and room cleanup trace
the resulting invitation state. Invitation text and recipient lists stay out
of spans.

`battles.period` records the winner, finish reason and delivery count at the
transition to the finished phase. The reliable outcome messages, coast-down
pose replication and scheduled return to the garage retain that trace.
`battles.close_round` counts the roster and remaining
sessions in the return batch. It parents each `player_sessions.return_from_battle`
reset. A temporary return retains the span until reliable delivery completes
(`temporary_closed`), the client disconnects (`temporary_disconnected`) or
the deadline expires (`reset_timeout`, error). For a garage return,
the next `player_sessions.enable` uses that reset as its parent and retains it
through Account encoding, creation and `showGUI` delivery. An early exit keeps
the same garage trace under its `leaveArena` command.

    game.command                                  [accountPrebattle_sendPrebattleInvites]
      player_sessions.commands.command
        player_sessions.send_training_invites      [sent, 2 recipients]
          player_sessions.publish_training_invite  [active]
            mercury.response                      [update, sent]
          player_sessions.publish_training_invite  [active]
            mercury.response                      [update, sent]

Training text chat opens and closes under the room membership trace.
`player_sessions.training_chat_command` records the BW_CHAT2 request ID,
action and size of the first string argument in bytes. Exhausting the session
request budget records `rate_limited`. An unsupported action records
`unimplemented`, sets error status and sends a failure reply in the same trace.
Action 129 dispatches a broadcast. The child span records the room, delivery
count or rejection reason, including a send cooldown. The acknowledgement and
each outgoing message retain the command trace. Chat text stays out of spans.

    game.command                                  [messenger_onActionByClient_chat2]
      player_sessions.commands.command
        player_sessions.training_chat_command    [dispatched, action 129]
          player_sessions.broadcast_training_chat [broadcast, 2 recipients]
            mercury.response                      [chat message to sender, sent]
            mercury.response                      [chat message to guest, sent]
            mercury.response                      [request acknowledgement, sent]

A committed research command follows this path. Intermediate Accounts and
Player Sessions spans retain their own bounded context.

    game.command                                  [command 201]
      player_sessions.commands.command
        player_sessions.gateway.change_progression
          accounts.progression.plan_progression   [research]
            accounts.modules.research
          accounts.progression.progression_diff
          accounts.prepare
            accounts.project_garage
            accounts.encode_garage
          accounts.garage.commit_progression
            accounts.save_progression
              accounts.postgres.save_progression
                postgresql.query                  [BEGIN / UPDATE / COMMIT]
          player_sessions.gateway.progression_response
            mercury.response                      [update, sent]
            mercury.response                      [onCmdResponseExt, code 0, sent]

Settings and ammunition use the same trace across their workers and
completions. Invalid, stale-shop, busy and unchanged requests can return
before any SQL runs. Queued crew commands retain their request parent while
waiting for earlier writes.

Each Mercury client method response in a traced operation retains its span in
the outbox until the bundle is sent, fails to send, or is discarded. A bundle
can contain replies from independent requests. Each reply keeps its own trace
and receives the bundle's send outcome. `sent` means the local UDP write
succeeded. Reliable ACKs and retransmissions run independently. Resource
streams write their fragments inside `mercury.response.resource`.

Login admission carries the authentication trace through SQL, garage cache
preparation and the login response queue. The `mercury.login.response` span
records the LoginApp protocol code and the UDP send outcome. The later BaseApp
handshake uses a separate protocol exchange.

Admin grants carry the HTTP request parent into the gateway's bounded
queue. The admin session check and handler are siblings under the HTTP root.
The session check traces database authorization, and the grant handler traces
inventory processing. A keyed grant traces the receipt lookup. For a fresh
grant, the receipt and garage writes share a PostgreSQL transaction. A
matching retry records the original committed revision and `already_applied`
delivery. The trace for that retry ends at the response without publishing a
second garage update. The caller-supplied key stays out of telemetry.
If the cached revision predates the durable account, the completion records
the cache refresh or reconnect in `output.cache_recovery`.
Browser session status, sign-in, sign-out, first-admin
setup, player registration, username availability, the personal garage and
role changes propagate the same W3C parent through HTTP and SQL. Input lengths,
account IDs, role choices, availability and outcomes are allowlisted. Passwords,
email values, player-entered registration usernames and cookie secrets stay out
of these spans.
Ammunition and progression completions retain the command parent across worker and delivery queues. Both record the write outcome and the delivery outcome, including an error status when storage fails and the client receives a failure reply. For a module fit, `accounts.modules.equip` records `unchanged`, `installed`,
`weapon_changed` or `rejected`. A fit that leaves the garage unchanged sends
a success response at the existing revision. Remembered crew returns record the target vehicle, eligible seat count on success, and the roster decision before persistence. Crew retraining records its course, target specialization and decision below the progression planner. Crew qualification changes record the requested role, target specialization, member ID and roster decision under the same planner. Vehicle row writes in a general progression transaction identify an acquisition, sale or change of ammunition. A garage-slot purchase requires only the conditional account update.

A Premium purchase traces a single revision-checked UPDATE for gold and the entitlement expiry. Accelerated crew training records the elite status and the roster decision before a changed selection is persisted.

A currency-only grant records a revision-checked UPDATE for the selected balance. A depot grant updates the single stock entry and revision. Both commit on a match and roll back a stale revision. For a special recruit, `accounts.grants.add_special_recruit` parents the roster decision `accounts.crew.grant_special_recruit`, which records ownership, compatibility and capacity outcomes. Undertrained crew conversion records the roster size, the number converted on success and the outcome under `accounts.crew.convert_undertrained`. Crew-book use traces eligibility and the number of recipients through `accounts.crew.use_book`. A rejection precedes persistence.

A connected player's garage update has a Mercury response span under the grant
completion. Grants and Store gold purchases of eligible `private` and
`testTank` vehicles use the same traces as other vehicle acquisitions. Catalog
initialization records accepted and rejected variant counts and a diagnostic
with the vehicle ID and key when the stock definitions fail validation.

Exterior traces record the shop revision, target inventory ID, outfit
count and encoded byte length. The Accounts decision records the action and
new units purchased. Personal number digits stay out of telemetry. Repeating a layout records an unchanged result with
no PostgreSQL write. A successful PostgreSQL commit is followed by a
progression completion that records the cache and response enqueue result.

Spans describe actual calls and work. An operation using only cached state
can have fewer children. Pure accessors and mechanical helpers do not need
spans. Cross-context calls retain their own context attributes.

## Attributes and outcomes

Use tracing::instrument with skip_all and an explicit field allowlist.
The [span attribute reference](telemetry-attributes.md) records every declared
span field, its meaning and emission conditions, along with library metadata
and resource attributes. Update it in the same change whenever fields or their
semantics change.
Include account IDs, command/request IDs, revisions, scalar command arguments,
enum choices, pagination, item counts, payload byte lengths, message
recipients and stanza IDs where relevant. Record output counts, response
codes, persistence outcomes and delivery information. Bound client-supplied
strings before attaching them. Keep player identity out of metric labels.

XMPP spans include stanza name, bounded stanza ID, input bytes, body size
and destination account ID. Mercury dispatch records command IDs, correlation
IDs, scalar arguments and array lengths. Responses include byte lengths or
business outcomes where available. HTTP traces include method, path and
response status. Business layer spans select the IDs, counts and values
relevant to their operation.

The root `admin.http.request` span carries route-specific inputs so a trace
can be filtered without opening child spans. The player list exports supplied
numeric pagination parameters. Garage routes export the parsed account ID,
and grants export their kind with the currency and amount, vehicle type, or
item and quantity. The root records crew book, Improved Equipment, Bounty Equipment and Experimental Equipment
descriptors in `input.item` and copies in `input.count`. Accounts records the
resulting depot stock or balance after validation. The grant handler records
the committed revision and delivery result.
Player creation exports the UTF-8 lengths of the login and display name.
Handlers record these fields after authentication and typed decoding, before
business validation where applicable. A rejected query or JSON body can still
be debugged using the status and available size metadata. The raw query, raw
JSON and credential headers are excluded.

Passwords, hashes, auth tokens, private keys, database connection credentials
and complete authentication envelopes are excluded. Message content and
binary data are represented by sizes and identifiers. User identity
attributes follow the [server guide](server.md#logging-and-telemetry). Emit
user.name from an available, nonempty player display name, never by copying an
email login. Emit user.email only when supplied by the current payload. Omit
unavailable attributes and never query the database solely for telemetry enrichment.

Failed operations emit diagnostic error events inside their span. The
OpenTelemetry layer uses these events to mark error status. Expected business
rejections, stale revisions and unchanged results remain distinguishable
through completion outcome attributes. A handled failure remains visible
even when writing its protocol error response succeeds.

## PostgreSQL

The [Platform database tracing adapter](../src/shared-infrastructure/src/infrastructure/observability.rs)
awaits application-issued queries and explicit transaction boundaries inside
`postgresql.query` spans. It records the context of the caller.

| Attribute                | Meaning                                               |
| ------------------------ | ----------------------------------------------------- |
| ddd.bounded_context.name | Owning context                                        |
| db.system.name           | postgresql                                            |
| db.operation.name        | SQL operation such as SELECT, UPDATE, BEGIN or COMMIT |
| db.query.text            | Complete SQL command with parameter placeholders      |
| error.type               | Error type when execution fails                       |
| OpenTelemetry status     | Error when execution fails                            |

Driver-managed migration internals and implicit rollback on a dropped
transaction are represented by the enclosing repository operation and its
error. Explicit transaction boundaries receive query spans.

Duration covers the awaited operation, including pool acquisition when
execution uses the pool. BEGIN and COMMIT receive separate spans. SQL text
is the same string passed to SQLx. Bind values stay separate from the
statement, preserving the full command without serializing credentials or
large data fields.

## Propagation and verification

Use instrument(span) or in_current_span() on async futures. Wrap blocking
closures with observability::in_current_span. Carry a cloned parent in queue
envelopes and enter it around synchronous completion handling. Entered span
guards must not cross an await. Long-lived socket and gateway loops must
not accumulate independent requests into a single trace.

When the game session ends and revokes the chat credential, the XMPP
connection closes with `output.outcome=disconnected` and
`output.disconnect.reason=session_revoked`. The connection span stays open
through offline presence cleanup. XMPP connection failures set error status.

An XMPP nickname search links `player_sessions.xmpp.iq`, `social.search`
and `accounts.directory.search` to the database query. The trace records
the prefix length in bytes and the result count. It omits the search text.

An XMPP block or unblock request calls `social.update_block_list` once.
The service resolves the players before opening the Social transaction.
`social.contacts.decide` records the action and outcome for each pair under
the roster locks. A single commit or rollback covers the batch. The IQ
handler records the batch outcome. A malformed JID is rejected before the
Social call.

A native friendship request links `xmpp.request`, `player_sessions.xmpp.handle`, `social.friendship` and the locked PostgreSQL operation. The `social.friendships.decide` span records the outcome. A changed pair adds a save span for each directed state that changed. Repeated and blocked requests complete without contact writes. XMPP encodes the committed states and available player names directly from the Social result. Delivery stays under the originating request.

The telemetry capture helper under tests/support inspects exported spans
from normal garage and XMPP flows. Regression coverage verifies same-trace
ancestry through application, domain and repository work, complete SQL text,
UDP socket sends, XMPP delivery and database failure status. It checks that
the server stats trace contains its memory read and UDP send, and that invalid
or unchanged ammunition layouts perform no SQL. The PostgreSQL test checks
exported operation outcomes and pool gauges across checkout, return, and pool
closure. The server telemetry test checks OTLP resource export through the
server executable.

Contributions must extend these checks for changed workflows. The PR must
record the request-to-response trace shape and verification results,
including relevant errors and rejections. See the
[testing guide](testing.md) for the opt-in PostgreSQL setup.

## Browser traces

The admin dashboard and Store export service `wot-server-web`. Each tracked
workflow starts an operation span and passes its context explicitly to the
HTTP client span across asynchronous calls. The client sends W3C
`traceparent` on same-origin API requests. Admin and Store HTTP middleware
extracts a valid, sampled parent before entering the request span. Missing,
malformed, duplicate and unsampled headers start an independent server
trace. Baggage and tracestate are ignored. Queue, database and delivery spans
then use the same trace ID through the existing Rust propagation.

Store purchase planning records Garage eligibility on the Accounts span after
the revision check. The HTTP span reports the same reason for an ineligible
purchase. A native vehicle sale records the selected inventory ID, item counts
and crew disposition on `accounts.vehicles.settle_sale`, below the progression
planner. A rejected settlement ends before the database commit.

The expected sequence for a purchase is `web.store.purchase` →
`web.http.request` → `store.http.request` → Store use case → SQL and garage
delivery. Dashboard checkout follows the same sequence through
`admin.http.request`, with session lookup before the Store request. The
dashboard transport creates the child `web.http.request` span in
`player_administration` and preserves the parent operation in `store`.
Dashboard catalog reads continue through `store.catalog_request` and
`store.dashboard_account` to the Accounts snapshot and catalog projection.
A grant follows the equivalent path through `web.admin.grant` and
`admin.http.request`. Registration follows `web.panel.register` →
`web.http.request` → `admin.http.request` → `web_panel.registration.create` →
Accounts validation and provisioning spans, including the SQL transaction.
Registration validation failures record the rejected field as a bounded
outcome on the handler span and return HTTP 422.
First-admin setup follows `web.admin.bootstrap` → `web.http.request` →
`admin.http.request` → `admin.players.bootstrap` → `accounts.bootstrap.validate`.
It traces the submitted email and display-name byte lengths. Accepted requests
provision the administrator in Accounts. Invalid fields return HTTP 422 with
a bounded handler outcome before credential hashing or account creation.
Expected browser cancellations, rejections and conflicts
record an outcome. Unexpected HTTP, network and decoding failures record
error status and a diagnostic event. Window errors, failed resources,
unhandled rejections and React error callbacks record `web.exception`
spans. The browser omits exception messages, raw stacks, credentials,
headers and free-form response text.

When serving the browser assets, opt in with both environment variables:

| Variable                     | Value                                                                                                                                       |
| ---------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------- |
| `WOT_WEB_TELEMETRY_ORIGIN`   | Exact browser origin, such as `https://wot.example.com`.                                                                                    |
| `WOT_WEB_TELEMETRY_ENDPOINT` | Complete, fixed OTLP/HTTP protobuf trace endpoint inside the deployment, such as `http://alloy.telemetry.svc.cluster.local:4318/v1/traces`. |

The browser discovers the same-origin `/api/web/telemetry` endpoint before
enabling tracing. The relay accepts protobuf POSTs from the configured
origin. The dashboard and Store use `Referrer-Policy: no-referrer`, which can
serialize the origin of these same-origin POSTs as `null`. For requests with
a null or missing origin, the relay requires browser Fetch Metadata
`Sec-Fetch-Site: same-origin` and the configured public host and port in the
request authority. Reverse
proxies must preserve the public host and port. The relay applies a 32 KiB
request limit, 24 spans per batch, four concurrent forwards and 30 batches
per ten-second window per server replica. Collector calls have a
two-second deadline. The relay assigns browser service identity and forwards
to the same trace pipeline as the server. Keep collector ingress private and
preserve `traceparent` when proxying the admin and Store APIs. Browser spans
are untrusted client reports. The browser normally starts exporting buffered
spans after 500 ms, splits batches that exceed the relay's byte limit, and
attempts a best-effort flush on page exit. It reports final export failures
in the browser console with only the span count.

Use `browser.telemetry.ingest` to see whether an upload reached the server and
whether it was rejected locally or failed while forwarding to the collector.
The relay records its HTTP status, the collector status when available, and a
bounded outcome. Successful forwarding acknowledges delivery to the collector.
Browser and server spans can arrive at Tempo separately.

In Tempo, search for `{ resource.service.name = "wot-server-web" }` and open
a grant or purchase trace. Check that the browser HTTP span is the direct
parent of the Rust HTTP span, and that the trace contains the relevant SQL
and delivery spans. See the [browser attribute inventory](telemetry-attributes.md#browser-spans).

## Request source IP

Request roots (`admin.http.request`, `web.ui.request`, `game.authenticate`, `game.command`, and
`xmpp.request`) expose `client.address` for searching by caller IP and
`network.peer.address` for the immediate socket peer. Source ports are separate
attributes; a forwarded HTTP caller has no `client.port` because the proxy
header supplies only an IP. Child operations keep their existing trace ancestry.
See the [attribute reference](telemetry-attributes.md#source-addresses).

For HTTP behind a reverse proxy, set `WOT_ADMIN_TRUSTED_PROXY_IPS` to a
comma-separated list of exact IPv4/IPv6 proxy socket addresses. The default
(empty/unset) trusts no forwarding headers. Invalid configuration fails startup.
Only a single valid IP in a single `X-Forwarded-For` header is accepted from a
trusted peer. Missing, malformed, repeated, oversized, or comma-separated values
fall back to that peer's socket address. Raw header text is never exported.
`Forwarded` and `X-Real-IP` are ignored. The trusted edge proxy must overwrite
`X-Forwarded-For` from its accepted socket, rather than forwarding visitor input.
Do not trust a broad subnet or a shared gateway used by untrusted clients.

Caddy can use `header_up X-Forwarded-For {remote_host}` inside `reverse_proxy`.
Keep Caddy's incoming proxy trust disabled when it is the public edge. The
[official Caddy documentation](https://caddyserver.com/docs/caddyfile/directives/reverse_proxy#defaults)
describes its default header protection. Configure the server with the address
it actually sees from Caddy after Kubernetes routing, which can be the node's
CNI bridge IP when Caddy uses host networking.

Mercury and XMPP always use the socket source and do not parse proxy headers.
Preserve source IPs through router forwarding and Kubernetes: host-port DNAT
must avoid external SNAT; NodePort/LoadBalancer Services need
[`externalTrafficPolicy: Local`](https://kubernetes.io/docs/tutorials/services/source-ip/).
An upstream NAT that replaces the source limits visibility to that NAT address.
After deployment, compare request roots with the known caller address, including
a dashboard request with a forged forwarding header and an external game login,
command, and XMPP stanza. Local NAT-loopback tests alone cannot establish public
source preservation.


### Spotting

The Accounts loadout span records the moving and stationary concealment fractions
and fitted view range before the arena applies seasonal hull camouflage and stationary
equipment. The spotting tick counts initial and changed view-range HUD updates.

A camera movement that changes the vehicle draw origin carries its trace
into the next visibility update and the resulting entity delivery.
First spots and personal acquisitions are counted separately.
`battles.spotting_assist` joins the damage operation to each eligible HUD
enqueue. It records the actual HP loss, number of source spotters and
successful recipients. A failed enqueue marks the span as an error and
disconnects the affected seat.

`battles.spotting` covers one arena tick's detection checks, direct allied radio links,
visibility transitions and Sixth Sense scheduling. Movement and successful
shot spans are carried into the tick. The pass counts newly firing vehicles whose
concealment is checked immediately. The first causal input parents the
operation and additional inputs are linked. Ordered visibility messages
capture the operation span through Mercury delivery. Pure timer ticks have
their own trace. Sixth Sense holds the detection span until its delay ends
and parents `battles.sixth_sense` to it. The alert span parents the owner
delivery. Delivery failure records error status and disconnects the affected
session. Arena preparation records the number of loaded foliage placements
and tree trunks through `battles.load_obstacles`. Invalid map data fails
preparation and records an error on the load span.

### Battle feedback and departure

Projectile and explosion spans retain their cause through health, private damage
feedback and roster delivery. A lethal event opens `battles.vehicle_death` under
the shot, explosion, ram, fall, fire, drowning or team departure operation. It records how many
native module-repair timers were cancelled. Its `battles.clear_vehicle_hazards`
child records the vehicle’s previous drowning, overturn, fire and stun state
and counts the clients needing and receiving hazard updates. Fatal health
delivery follows the countdown clears under the death span. A parked
spectator’s final HUD update and automatic refocus share the death trace.
`battles.remove_participant`
keeps the active session count. When the last combatant on a team leaves,
`battles.abandon_team` records the affected team and destroyed vehicle count.
`battles.siege_state` traces the driver's switch countdown and the public
state of each visible vehicle. Both the start and the completion are children
of the originating `battles.control` request for setting 3. The recipient
count measures successful public Vehicle property updates. Delivery failures
mark the state span as an error.

`game.cell_command` for `setSendKillCamSimulationData` parents
`battles.control`. An accepted change queues the owner's Avatar property
under `battles.replication` with `input.replication.kind=kill_cam_preference`.
Follow `mercury.arena_delivery` for the socket outcome. An unchanged preference
or an invalid byte ends at the control decision.

An Avatar `doCmdInt2` starts a `game.command` with both request and command IDs.
Follow `battles.avatar_command` on the simulation worker to see whether the
vehicle type and map season matched. A requested reply continues through
`mercury.response` for `onCmdResponse`. An unsupported command records an
error even when no response was requested. The [native seat test](../tests/support/admin_battle_flow.rs)
checks a rejected season followed by a successful confirmation.

`battles.spectator_focus` traces a manual selection under `battles.control`,
initial observer focus under Avatar readiness, and replacement under the death
or removal that displaced the target. It records the target, trigger and
outcome. Queued entity creation, Avatar attachment, viewpoint and HUD delivery
retain that parent. First-person requests record the requested state and target.
Driver camera input records mode, zoom and the number of followers queued for
a sample. A dedicated observer’s manual detach and world-space camera movements
record the followed vehicle ID on `battles.control`. Detaching twice records
`unchanged`, moving a bound camera records `camera_attached`, and an invalid
position records `invalid_camera`. The driver's departure span counts observers
returned to follow view and parents the camera reset and reattachment deliveries.
While a spectator follows a parked tank, `battles.parked_vehicle_hud` records
changes to the selected vehicle’s HUD and their delivery to the spectator.
A collision that injures crew or damages a module parents that HUD delivery
under `battles.ramming` or `battles.fall_damage`. The next spotting update
compares against the delivered condition and sends any new repair timers.
Auto-aim commands record the requested target and magnetic flag. An accepted
lock retains a `battles.auto_aim` span until release, replacement or loss.
The `battles.auto_aim_lost` child records the reason and the owning client's
callback delivery.

`battles.activate_consumable` records manual and automatic activation outcomes.
The cooldown completion uses `battles.consumable_ready` as a child of activation.
`battles.drowning` uses the movement span when available and remains open until
the vehicle surfaces, drowns, is otherwise destroyed or the round ends. The
`battles.drowning_warning` child records the new warning level and its arena
time whenever a driver or follower receives a transition. Entry synchronization
uses the same operation under the entry trace. `battles.vehicle_death` carries
the credited attacker and reason at expiry.

## Post-battle scores and payout

At the round decision, `battles.publish_results` records aggregate enemy
damage, kills, winner, reason and combat duration. Its queued parent reaches
`player_sessions.queue_battle_results` and one
`player_sessions.prepare_battle_report` for each recipient. For a permanent
seat, `accounts.battle.settle` holds the account snapshot, eligible
`accounts.battle.apply`, `player_sessions.encode_battle_results` and
`accounts.postgres.save_battle` with its transaction. A stale revision
can produce a second plan within the same settlement. The delivery span
stays open for the results period until `player_sessions.avatar_report`
sends the bytes or the seat departs. A delivery failure leaves a committed
report available in the garage.

A subsequent `game.command` enters `player_sessions.commands.command` and
`player_sessions.request_battle_report` for a read, acknowledgement or
service channel refresh. The same trace covers the queue, the account
lookup and the Mercury reply. For `chatCommandFromClient`, identify the
history request by action 22 and its signed 64-bit request ID. Invalid
arguments end before the read. An empty inbox or an already delivered result
queues no response. A new notification continues through
`player_sessions.notify_battle_result` to `mercury.response` for `onChatAction`.
The service channel can also receive a live
notification under the settlement trace if a driver is back in the garage.
Only identifiers, counts, outcomes and byte lengths describe the payloads.
See the [wire contract](battle-results-wire.md) and
[trace assertions](../tests/support/battle_results_flow.rs).

## Random Battle matchmaking

A native `game.command` for command 700 starts
`player_sessions.enqueue_random_battle`. The admission checks the owned vehicle
and enqueues `onEnqueued` or `onEnqueueFailure` on Mercury. Each admitted
player has a `player_sessions.wait_for_random_battle` span covering their wait
and any outstanding preparation. Queue statistics use a separate
`player_sessions.random_queue_info` request trace. Native cancellation uses
`player_sessions.dequeue_random_battle` with a link to the wait span.
[Queue adapter](../src/player-sessions/src/infrastructure/gateway/random_queue.rs)

At the deadline, `player_sessions.match_random_battle` is a child of the
oldest selected player's wait and links the other selected players' waits.
Its `player_sessions.start_random_battle` child covers preparation through
handoff. It counts reserved connector seats. Each temporary login carries
a child `player_sessions.bot.assign` span. The bounded preparation worker
carries the launch span into
`player_sessions.form_random_battle` and `battles.prepare`. The gateway
resumes the launch span for the handoff and outgoing arena creation delivery.
A stale preparation or busy worker leaves the ticket available for a later
attempt. A terminal preparation failure closes affected tickets and sends the
native queue cancellation callback. [Launch](../src/player-sessions/src/infrastructure/gateway/random_battle.rs) · [Roster](../src/player-sessions/src/infrastructure/gateway/random_roster.rs) · [Preparation worker](../src/battles/src/infrastructure/preparation.rs)

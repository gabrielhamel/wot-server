# Span attribute reference

This is the inventory of fields explicitly declared by server and browser spans,
including the OpenTelemetry control fields described below. It documents
current instrumentation, rather than promising that every field appears on
every span. See the [telemetry contract](telemetry.md) for tracing requirements
and [server configuration](server.md#logging-and-telemetry) for export setup.

## Source addresses

| Attribute | Meaning and emission |
| --- | --- |
| `client.address` | Caller IP without port on `admin.http.request`, `game.authenticate`, `game.command`, `xmpp.request`, and `web.ui.request`. Store API requests record their immediate network peer. Admin HTTP and shared UI requests use a valid single `X-Forwarded-For` IP only from a configured trusted peer; otherwise the socket IP. Omitted only when an HTTP request has no socket metadata (for example, an in-process router call). |
| `client.port` | Caller source port, in TCP/UDP port units, on the same roots when the socket identifies the caller. Omitted for forwarded HTTP callers because the header supplies no source port. |
| `network.peer.address` | Immediate socket peer IP without port on those roots, `store.http.request`, `web.ui.request` and `mercury.arena_snapshot`. Remains the proxy address for forwarded HTTP requests. |
| `network.peer.port` | Immediate socket peer TCP/UDP port on those roots, `store.http.request`, `web.ui.request` and `mercury.arena_snapshot`. |
| `input.web.asset_source` | Static UI asset source on `web.ui.request`. `bundle` means embedded in the server executable and `directory` means a configured filesystem override. |
| `network.transport` | `tcp` for HTTP/XMPP and `udp` for Mercury on those roots and `store.http.request` or `web.ui.request` as applicable. |

Supporting sources: [Admin HTTP middleware](../src/player-administration/src/presentation/mod.rs),
[Store API middleware](../src/store/src/presentation/store/mod.rs),
[Web UI middleware](../src/server-runtime/src/presentation/web.rs),
[HTTP address validation](../src/shared-infrastructure/src/infrastructure/http.rs),
[Mercury gateway](../src/player-sessions/src/infrastructure/gateway/mod.rs), and
[XMPP listener](../src/player-sessions/src/infrastructure/xmpp/mod.rs).
Child spans retain the causal parent rather than copying its source attributes.

## Reading attributes

- `input.*` describes the data seen by that operation; rejected requests can
  contain invalid values. `output.*` describes the recorded result, with delivery
  limitations noted below. A child span does not automatically inherit its
  parent's attributes; follow the trace ancestry to find them.
- Fields declared as `tracing::field::Empty` appear only once recorded. Optional
  values are omitted when absent. Early decode, validation, or authentication
  failures can therefore produce spans with fewer attributes.
- `*.bytes` and `messaging.message.body.size` use bytes (UTF-8 for text).
  `*.count` and other counts use entries/items, not bytes. IDs are local to their
  described entity; collectors may display numeric IDs as strings.
- Debug-form enums and grant descriptions are diagnostic Rust representations,
  not a stable wire serialization. Do not parse them as protocol data.
- Names and email addresses are recorded only when available as described below.
  No database queries are added solely to enrich telemetry. Credentials, password
  hashes, tokens, message bodies and raw authentication envelopes are excluded.
- Architecture layer segments in span names are intentionally absent.
  Source-location metadata from the tracing library is separate.

Each attribute links to an emitting source file. Shared keys can have different
meanings on different operations; those differences are listed explicitly.

## Identity, context and client

| Attribute | Meaning and emission |
| --- | --- |
| [`ddd.bounded_context.name`](../src/player-sessions/src/application/grants.rs) | Custom DDD attribute naming the owning context. Values include `player_sessions`, `accounts`, `battles`, `social`, `player_administration`, `store`, `training_rooms`, `bot_controller` and `server`. |
| [`user.id`](../src/player-sessions/src/application/mod.rs) | Local account ID when known: authenticated login, session, account operation, authenticated XMPP handler, or Store request authorized by a live garage or dashboard session. It identifies the affected account, not necessarily an admin caller. Login records it only after authentication succeeds. |
| [`user.name`](../src/player-sessions/src/infrastructure/gateway/mod.rs) | Nonempty player display name from the account snapshot already returned by successful game authentication. Never copied from the login email; omitted if unavailable. No extra database query. |
| [`user.email`](../src/player-sessions/src/infrastructure/gateway/mod.rs) | Email-shaped login supplied by the current game authentication payload, recorded after authentication succeeds. Requires nonempty local part, a dot in the domain, and no whitespace; this is a shape check, not proof of ownership. Omitted for non-email logins and requests without an email payload. |
| [`network.protocol.name`](../src/player-sessions/src/infrastructure/gateway/mod.rs) | `mercury` for game authentication/commands, `xmpp` for incoming XMPP requests. |
| [`output.store.host`](../src/player-sessions/src/infrastructure/gateway/garage_bootstrap.rs) | Exact Store hostname or IP included in the client browser allowlist when the Account entity is created. Omitted when the Store is disabled or no origin is available for that client. |
| [`output.training_room.visible`](../src/player-sessions/src/infrastructure/gateway/garage_bootstrap.rs) | Boolean Training Room visibility flag on `player_sessions.enable` after the Account settings are encoded. |
| [`output.account.version_property`](../src/player-sessions/src/infrastructure/gateway/garage_bootstrap.rs) | Account version field name from the bundle on `player_sessions.enable` after Account creation is queued. |
| [`output.account.static_components_count`](../src/player-sessions/src/infrastructure/gateway/garage_bootstrap.rs) | Number of static Account components in the queued `CreateBasePlayer` message, recorded on `player_sessions.enable`. |
| [`output.account.settings_count`](../src/player-sessions/src/infrastructure/gateway/garage_bootstrap.rs) | Number of top-level entries in the `initialServerSettings` dictionary passed to Account encoding, recorded on `player_sessions.encode_garage`. |
| [`output.training_room.description_enabled`](../src/player-sessions/src/infrastructure/gateway/garage_bootstrap.rs) | Boolean Description field enable flag for Create Room and Modify Room on `player_sessions.enable` after the Account settings are encoded. |
| [`rpc.method`](../src/shared-infrastructure/mercury/src/mercury/app/base/mod.rs) | Known incoming entity method on `game.command` or outbound entity method on `mercury.response`. |
| [`wot.client.protocol_version`](../src/player-sessions/src/infrastructure/gateway/mod.rs) | Protocol number supplied by the game login request; not a confirmed game release version. |
| [`wot.client.resource_digest`](../src/player-sessions/src/infrastructure/gateway/mod.rs) | Optional login digest encoded as hexadecimal. Omitted when the request does not supply a digest. |
| [`wot.client.language`](../src/player-sessions/src/infrastructure/gateway/mod.rs) | Login context `lang_id`, when valid JSON provides a string of at most 32 bytes; otherwise omitted. |
| [`outcome`](../src/player-sessions/src/infrastructure/gateway/mod.rs) | Game authentication records `authenticated`, `rejected` or `error`. A snapshot refresh that cannot obtain a worker records `refresh_busy`. Other early exits record `invalid_username`, `malformed_request`, `rate_limited`, `admission_unavailable`, `admission_expired` or `completion_unavailable`. |

## HTTP and XMPP

| Attribute | Meaning and emission |
| --- | --- |
| [`http.request.method`](../src/player-administration/src/presentation/mod.rs) | HTTP method on the root admin API, Store API or web UI request span. |
| [`url.path`](../src/player-administration/src/presentation/mod.rs) | Admin request URI path, excluding its query string. |
| [`http.route`](../src/player-administration/src/presentation/mod.rs) | Matched route template on the root HTTP span when available, with path parameters left as placeholders. Store request handlers also record the matched route. |
| [`input.query.bytes`](../src/player-administration/src/presentation/mod.rs) | Length in bytes of the encoded URI query, when present. Query text is excluded. |
| [`input.content_length`](../src/player-administration/src/presentation/mod.rs) | Declared body length in bytes when a valid nonnegative `Content-Length` fits in a signed 64-bit integer. This is request metadata and does not count bytes read. |
| [`http.response.status_code`](../src/player-administration/src/presentation/mod.rs) | HTTP response status after the admin API, Store API or web UI handler returns. |
| [`input.channel`](../src/store/src/presentation/store/mod.rs) | Store request credential channel, `garage` or `dashboard`, on the catalog and purchase handler spans. |
| [`input.session.present`](../src/player-administration/src/application/mod.rs) | Whether the HTTP adapter supplied a well-formed session secret to dashboard authentication or sign-out. |
| [`input.session.lifetime_seconds`](../src/accounts/src/infrastructure/player_access.rs) | Configured admin session lifetime in seconds when a session is opened. |
| [`input.role`](../src/player-administration/src/presentation/access.rs) | Requested account role (`player` or `admin`) on a role change. Bootstrap records `admin`. |
| [`input.id.bytes`](../src/player-administration/src/presentation/garage.rs) | Byte length of the admin account-ID path parameter before parsing. |
| [`input.page`](../src/player-administration/src/presentation/players.rs) | Requested player-list page after query decoding. The root span records supplied values only. The list operation records default `1` when omitted. |
| [`input.per_page`](../src/player-administration/src/presentation/players.rs) | Requested player-list page size after query decoding. The root span records supplied values only. The list operation records default `25` when omitted. |
| [`input.offset`](../src/accounts/src/application/players.rs) | Validated zero-based pagination offset passed to the player repository. |
| [`input.limit`](../src/accounts/src/application/players.rs) | Validated maximum player rows requested by pagination. |
| [`input.grant`](../src/player-sessions/src/application/grants.rs) | Debug representation of the parsed `PlayerGrant` containing the selected currency and amount, vehicle type descriptor, depot or cosmetic item ID and count, and target inventory ID for stat trackers. Recorded after HTTP decoding and on the Player Sessions and Accounts grant spans. |
| [`input.grant.kind`](../src/player-administration/src/presentation/garage.rs) | Decoded grant kind on the root HTTP span, one of `currency`, `vehicle`, `crew_book`, `improved_equipment`, `bounty_equipment`, `experimental_equipment`, `attachment`, `stat_tracker`, `style2d`, `style3d`, `crew_skin`, or `special_recruit`. |
| [`input.grant.currency`](../src/player-administration/src/presentation/garage.rs) | Decoded currency on the root HTTP span for currency grants only. One of `credits`, `gold`, `bonds`, `free_xp`, or `equipment_components`. |
| [`xmpp.stanza.name`](../src/player-sessions/src/infrastructure/xmpp/protocol.rs) | Parsed XML element local name on `player_sessions.xmpp.handle`; unavailable if XML parsing fails. |
| [`xmpp.stanza.id`](../src/player-sessions/src/infrastructure/xmpp/protocol.rs) | Optional XML stanza `id` when at most 128 bytes; omitted when absent or longer. |
| [`input.xmpp.query`](../src/player-sessions/src/infrastructure/xmpp/protocol.rs) | Category of an unimplemented IQ query on `player_sessions.xmpp.iq`: `filter_roster`, `blocking`, `storage` or `unknown`. |
| [`messaging.destination.id`](../src/player-sessions/src/infrastructure/xmpp/protocol.rs) | Resolved recipient account ID on an XMPP private-message handler; recorded after recipient resolution. |
| [`messaging.message.body.size`](../src/player-sessions/src/infrastructure/xmpp/protocol.rs) | UTF-8 byte length of the private-message body. The body text is not recorded. |
| [`input.bytes`](../src/player-sessions/src/infrastructure/xmpp/mod.rs) | Incoming XMPP stanza byte length on `xmpp.request`. On `game.command`, undecoded argument bytes for an unknown Mercury method. |
| [`input.stanza.bytes`](../src/player-sessions/src/infrastructure/xmpp/mod.rs) | XMPP stanza byte length on handling or push operations. |
| [`input.available`](../src/player-sessions/src/infrastructure/xmpp/mod.rs) | Presence availability boolean requested by `player_sessions.presence`. |
| [`output.disconnect.reason`](../src/player-sessions/src/infrastructure/xmpp/mod.rs) | Reason for a normal XMPP connection close on `player_sessions.serve`. One of `session_revoked` when the game credential is no longer valid, `peer_closed` when the peer ends the stream or reaches EOF, `server_shutdown`, or `outbound_closed`. Omitted on failure. |

## Dispatch, social operations and identifiers

| Attribute | Meaning and emission |
| --- | --- |
| [`input.client.address`](../src/player-sessions/src/infrastructure/gateway/mod.rs) | Client socket address (IP and port) for connection, gateway enable or [Training chat dispatch](../src/player-sessions/src/infrastructure/gateway/training/chat.rs). |
| [`input.port`](../src/player-sessions/src/infrastructure/gateway/sockets.rs) | Configured BaseApp and native XMPP port number. Zero requests automatic assignment. |
| [`output.port`](../src/player-sessions/src/infrastructure/gateway/sockets.rs) | Shared port number once both BaseApp UDP and native XMPP TCP sockets are bound. |
| [`output.bind_retries.count`](../src/player-sessions/src/infrastructure/gateway/sockets.rs) | Number of automatic port selections retried because the TCP port was in use. |
| [`input.request_id`](../src/player-sessions/src/infrastructure/gateway/ammunition.rs) | Correlation ID for a decoded Mercury command or BW_CHAT2 request. Operation, resource, LoginApp reply and garage completion spans also record this ID. Mercury client method spans record it for `onCmdResponse`, `onCmdResponseExt`, `onTokenReceived` and `onChatAction`. The latter carries the signed 64-bit service request ID (−1 for a live push) and the [numeric chat action](../src/shared-infrastructure/mercury/src/mercury/app/entity.rs) in `input.action`. Omitted when the operation has no decoded correlation ID. |
| [`input.command_id`](../src/player-sessions/src/infrastructure/gateway/commands.rs) | Decoded Account command number or `chatCommandFromClient` action index on `game.command` and `player_sessions.commands.command`. For [Avatar base calls](../src/battles/src/infrastructure/mercury.rs), `game.command` records the signed 16-bit `doCmdInt2` command number and `input.request_id`. |
| [`input.method_id`](../src/shared-infrastructure/mercury/src/mercury/app/base/mod.rs) | Numeric exposed Mercury method ID after wire decoding. |
| [`input.entity_id`](../src/shared-infrastructure/mercury/src/mercury/app/base/mod.rs) | Protocol entity ID of the player's target entity. |
| [`input.string.bytes`](../src/player-sessions/src/infrastructure/gateway/commands.rs) | Byte length of the `doCmdStr` argument, Training Room creation description, or Training Room invitation message. The text stays out of telemetry. |
| [`input.arena_type_id`](../src/player-sessions/src/infrastructure/gateway/training.rs) | Client-supplied arena type ID on Training Room creation, or the server-selected arena on battle preparation, obstacle loading and entry. |
| [`input.dog_tag.background_id`, `input.dog_tag.engraving_id`](../src/battles/src/infrastructure/mod.rs) | Unitless component IDs from the bundle's starting dog tag. `battles.prepare` records them once the battle wire definitions are available. |
| [`input.round_length.seconds`](../src/player-sessions/src/infrastructure/gateway/training.rs) | Requested duration in seconds on Training Room creation, dashboard battle launch and battle preparation. |
| [`input.room.open_flag`](../src/player-sessions/src/infrastructure/gateway/training.rs) | Wire privacy flag on Training Room creation. `0` denotes invite-only and `1` denotes open. |
| [`input.room.id`](../src/player-sessions/src/infrastructure/gateway/training.rs) | Training Room ID supplied by the client on join or decline, or set by the server for invitation delivery, channel membership and Training launch preparation. |
| [`input.battle.id`](../src/battles/src/infrastructure/mod.rs) | Server-assigned battle ID on activation, arena entry and encoding, period and readiness broadcasts, vehicle controls, shots, fire ticks, [round closure](../src/battles/src/infrastructure/worker.rs) and cleanup, and non-track device repairs. |
| [`input.players.count`, `output.players.count`](../src/battles/src/infrastructure/worker.rs) | On `battles.close_round`, the full roster count and the number of sessions still present for the return batch, respectively. |
| [`output.outcome`](../src/battles/src/infrastructure/mod.rs) | Arena entry records `entered`, `stale`, `loading_expired`, `entry_queue_full`, `encoding_failed` or `delivery_failed`. Arena and garage encoding record `encoded` or `encoding_failed`. Round closure records `return_queued`, `no_participants` or `delivery_failed`. [Entity enablement](../src/player-sessions/src/infrastructure/gateway/garage_bootstrap.rs) records `arena_entry_queued`, `already_enabled`, `garage_created`, `stale`, `battle_queue_unavailable` or `bootstrap_failed`. |
| [`input.participant.id`](../src/battles/src/infrastructure/mod.rs) | Numeric admission generation scoped to the gateway. Recorded on arena entry and encoding, participant removal, [garage return](../src/player-sessions/src/infrastructure/gateway/battles.rs), [entity enablement and garage encoding](../src/player-sessions/src/infrastructure/gateway/garage_bootstrap.rs), and on [decoded vehicle controls](../src/battles/src/infrastructure/controls.rs), [shots](../src/battles/src/infrastructure/projectiles.rs), and [damage sticker deliveries](../src/battles/src/infrastructure/wire/controls.rs). |
| [`output.battle.id`](../src/battles/src/infrastructure/mod.rs) | Battle ID allocated during preparation, returned from a dashboard launch or resolved on participant removal. |
| [`input.cluster.id`](../src/player-sessions/src/infrastructure/gateway/training.rs) | Cluster supplied on Training Room join or decline, or configured periphery on invitation delivery. Public room-list joins use `0`. |
| [`input.invitation`](../src/player-sessions/src/infrastructure/gateway/training.rs) | True when the join request accepts an invitation. |
| [`input.recipients.count`](../src/player-sessions/src/infrastructure/gateway/training/invites.rs) | Number of requested recipient IDs before deduplication. The IDs stay out of telemetry. |
| [`input.invite.state`](../src/player-sessions/src/infrastructure/gateway/training/invites.rs) | Native invitation state sent in the update. `1` active, `2` accepted, `3` declined, `4` expired. |
| [`input.player_entity_id`](../src/player-sessions/src/infrastructure/gateway/training.rs) | Target Account entity ID on a Training Room roster assignment or exclusion. |
| [`input.roster.slot`](../src/player-sessions/src/infrastructure/gateway/training.rs) | Requested roster slot on assignment. Team 1 and Team 2 use `1` and `2`. Their unassigned slots use `17` and `18`. |
| [`input.roster.group`](../src/player-sessions/src/infrastructure/gateway/training.rs) | Requested player group on roster assignment. Training Rooms accept group `0`. |
| [`input.team`](../src/player-sessions/src/infrastructure/gateway/training/start.rs) | Team number from a Start Battle confirmation or the server-assigned team on arena entry. |
| [`output.avatar_control`](../src/battles/src/infrastructure/mod.rs) | `server` once the Avatar control handoff is queued during arena entry. The child Mercury delivery span records the send outcome. |
| [`input.force`](../src/player-sessions/src/infrastructure/gateway/training/start.rs) | Native team-ready flag supplied with command `411`. Values `0` and `1` are accepted. |
| [`input.ready`](../src/battles/src/infrastructure/mod.rs) | True for a team confirmation and false for a team unlock. On arena roster updates, true on the Avatar's first ready confirmation. |
| [`output.roster.ready`](../src/battles/src/infrastructure/mod.rs) | Whether the departing participant reached Avatar readiness during this arena. The roster retains this value for the rest of the battle. |
| [`input.element_id`](../src/shared-infrastructure/mercury/src/mercury/app/base/mod.rs) | One-byte Mercury element ID on arena delivery and incoming cell commands. |
| [`input.drive.flags`](../src/battles/src/infrastructure/controls.rs) | Native movement bitmask supplied by the player. The high bit is reserved and rejected. The accepted mask is also recorded on Rapier hull readback. |
| [`input.physics.tick_seconds`](../src/battles/src/infrastructure/motion.rs) | Duration in simulation seconds requested from the Rapier arena for this tick. |
| [`output.physics.substeps`](../src/battles/src/infrastructure/motion.rs) | Number of fixed 1/60 s steps for participating hulls in this Rapier arena tick. |
| [`input.recovery.state`](../src/battles/src/infrastructure/wire/controls.rs) | Owner HUD state on an overturn update or reattachment, one of `safe`, `on_side`, `countdown` or `blocked`. |
| [`input.recovery.duration_seconds`](../src/battles/src/infrastructure/wire/controls.rs) | Duration in seconds between the authoritative start and deadline of a recovery or destruction countdown. An untimed side warning omits it. The [overturn destruction span](../src/battles/src/infrastructure/hazards.rs) records the expired duration. |
| [`output.world.grounded`](../src/battles/src/infrastructure/motion.rs) | Whether the running gear found drive support on the last Rapier step for this hull. |
| [`output.world.supported_tracks`](../src/battles/src/infrastructure/physics/tracks.rs) | Number of tracks with suspension support on the last simulated step, from zero to two. |
| [`output.world.surface_mask`](../src/battles/src/infrastructure/physics/tracks.rs) | Unitless bit mask of driving surfaces that carried positive suspension load in a force calculation during this tick. Hard = 1, medium = 2, soft = 4. Zero includes airborne hulls and sleeping hulls that skipped force calculation. |
| [`output.world.running_gear_contacts`](../src/battles/src/infrastructure/physics/tracks.rs) | Peak number of stations using track or wheel surface contact when their downward probes missed, from zero to six in one physics tick. |
| [`output.world.rebound_corrections`](../src/battles/src/infrastructure/physics/collision_response.rs) | Number of corrections to collision-induced rebound for this hull during the physics tick. |
| [`output.world.brake_drift`](../src/battles/src/infrastructure/physics/tracks.rs) | True when braking reduced lateral response on a loaded surface during any substep of the current tick. |
| [`output.world.climbing`](../src/battles/src/infrastructure/physics/tracks/climbing.rs) | True when a driven track used a reachable lip or incline on solid scenery as assisted suspension support during this tick. |
| [`output.world.planted`](../src/battles/src/infrastructure/physics/tracks.rs) | True when the support footprint constrains the hull's attitude on the last simulated step. |
| [`output.world.recovery_eligible`](../src/battles/src/infrastructure/motion.rs) | Whether a tipped hull in an active round can settle for recovery on the last simulated step, based on its linear and angular speeds and support from one track or hull or turret contact with the world. Omitted for upright hulls and inactive rounds. |
| [`output.world.scenery_contact`](../src/battles/src/infrastructure/motion.rs) | Whether scenery constrained this vehicle's movement or rotation on a world-motion event. |
| [`output.world.uses_hull_mesh`](../src/battles/src/infrastructure/physics.rs) | True when movement uses a compound collider built from the hull mesh and running gear. False for fallback bounds. |
| [`output.world.turret_contact`](../src/battles/src/infrastructure/physics/contacts.rs) | True when the equipped turret collider has an active Rapier contact during any substep in this tick, including contact with the ground or another vehicle. |
| [`output.world.peer_traction`](../src/battles/src/infrastructure/physics/vehicle_traction.rs) | True on a world-motion span if powered running gear requested traction on a supporting vehicle during the tick. |
| [`output.world.scenery_support`](../src/battles/src/infrastructure/motion.rs) | Whether the hull's destination support comes from scenery geometry on a world-motion event. |
| [`output.world.fragments_destroyed`](../src/battles/src/infrastructure/motion.rs) | Number of scenery fragments destroyed by this hull during the tick, including impacts and pressure transmitted from another tank. |
| [`output.world.post_solve_fractures`](../src/battles/src/infrastructure/physics/contacts.rs) | Number of scenery fragments destroyed by this hull after the solver ran during this tick, including any dependent fragments. |
| [`output.world.light_fragile_fractures`](../src/battles/src/infrastructure/motion/scenery.rs) | Number of low-durability fragile props this hull destroyed in the scenery sweep without contact forces during the current tick. |
| [`input.battle.scenery.light_fragile_max_health`](../src/battles/src/infrastructure/mod.rs) | Maximum placed durability of drive-through fragile scenery in the prepared battle. Zero disables drive-through. |
| [`input.vehicle.wreck`](../src/battles/src/infrastructure/motion.rs) | True when the vehicle has zero HP on a world motion update. |
| [`output.world.scenery_push_impulse_ns`](../src/battles/src/infrastructure/motion.rs) | Peak horizontal impulse from other vehicles directed into a contacted breakable surface during this tick, in newton-seconds. |
| [`output.world.scenery_speed_scale`](../src/battles/src/infrastructure/motion.rs) | Unitless retained longitudinal speed multiplier after breaking scenery during this tick. One indicates full retention. |
| [`output.obstacle.fragment_destroyed`](../src/battles/src/infrastructure/projectiles.rs) | Whether a projectile impact depleted a scenery fragment's health. Omitted for static scenery and terrain. |
| [`output.obstacle.penetration_loss_mm`](../src/battles/src/infrastructure/projectiles.rs) | Penetration spent at the most recently crossed scenery fragment, in millimetres. Emitted on a successful pass through destructible cover, including a zero-cost shell override. |
| [`input.scenery.source`](../src/battles/src/infrastructure/scenery/mod.rs) | Cause of a nonempty fracture batch, `contact` or `shot`. |
| [`input.scenery.fragments.count`](../src/battles/src/infrastructure/scenery/mod.rs) | Newly broken fragments in this batch, including cascade dependencies. |
| [`output.scenery.fragments.count`](../src/battles/src/infrastructure/scenery/mod.rs) | Newly broken fragments recorded with a native chunk and object identity. |
| [`output.scenery.columns.count`](../src/battles/src/infrastructure/scenery/mod.rs) | Number of native column fall records added by this fracture batch. |
| [`output.scenery.trees.count`](../src/battles/src/infrastructure/scenery/mod.rs) | Number of native tree fall records added by this fracture batch. |
| [`output.scenery.chunks.count`](../src/battles/src/infrastructure/scenery/mod.rs) | Native chunk controllers changed by the fracture batch. |
| [`output.scenery.explosion_refs.count`](../src/battles/src/infrastructure/scenery/mod.rs) | References included in the projectile impact for client effect timing. Zero for drive contact. |
| [`output.scenery.deliveries.count`](../src/battles/src/infrastructure/scenery/mod.rs) | Number of chunk updates queued successfully across all entered viewers. |
| [`output.scenery.snapshot_chunks.count`](../src/battles/src/infrastructure/mod.rs) | Number of broken-object chunk snapshots queued on successful arena entry. |
| [`output.world.vehicle_contacts`](../src/battles/src/infrastructure/motion.rs) | Distinct tank pairs that applied a correction to this vehicle during the tick. |
| [`input.fall.airtime_seconds`](../src/battles/src/infrastructure/physics/landing.rs) | Time without support, in seconds, before the qualifying landing. |
| [`input.fall.descent_mps`](../src/battles/src/infrastructure/physics.rs) | Positive downward speed in m/s before suspension and rigid-body contact resolution. |
| [`input.fall.contact_module`](../src/battles/src/domain/falling.rs) | Module selected by the landing point and face. Values are `TrackLeft`, `TrackRight`, `Engine` or `Gun`. |
| [`input.ramming.first_vehicle`](../src/battles/src/infrastructure/ramming.rs), `input.ramming.second_vehicle` | Native vehicle entity IDs for the two sides of a ramming contact. Ordered by arena participant ID. |
| [`input.ramming.closing_speed_mps`](../src/battles/src/infrastructure/physics/impacts.rs) | Pre-solve relative velocity toward the other vehicle along the contact normal, in metres per second. |
| [`input.ramming.pressure_impulse_kns`](../src/battles/src/infrastructure/physics/impacts.rs) | Accumulated vertical support impulse in kilonewton-seconds for a sustained vehicle pressure interval. Absent for the initial impact. |
| [`input.ramming.allied`](../src/battles/src/infrastructure/ramming.rs) | True for a same-team contact. Friendly fire controls teammate damage. |
| [`input.ramming.first_wreck`](../src/battles/src/infrastructure/ramming.rs), `input.ramming.second_wreck` | Whether each vehicle was already destroyed for this ramming impact. |
| [`input.ramming.first_armor_mm`](../src/battles/src/domain/armor/impact.rs), `input.ramming.second_armor_mm` | Nominal structural and screen thickness in millimetres. Recorded for each side when armor absorption could affect the result. Zero means no eligible plate was found. |
| [`input.ramming.first_dealt_multiplier`](../src/battles/src/infrastructure/ramming.rs), `input.ramming.first_received_multiplier`, `input.ramming.second_dealt_multiplier`, `input.ramming.second_received_multiplier` | Dimensionless effective outgoing and incoming factors on the two colliding loadouts. |
| [`input.ramming.dealt_multiplier`](../src/accounts/src/infrastructure/client/custom_battle_loadout.rs), `input.ramming.received_multiplier` | Optional Admin loadout overrides. |
| [`output.ramming.dealt_multiplier`](../src/accounts/src/infrastructure/client/custom_battle_loadout.rs), `output.ramming.received_multiplier` | Effective damage multipliers on a successfully projected loadout with Admin overrides and crew bonuses applied. |
| [`output.ramming.energy_kj`](../src/battles/src/domain/ramming.rs) | Modeled combined impact energy in kilojoules, before mass sharing, armor and modifiers. |
| [`input.feedback.other_vehicle`](../src/battles/src/infrastructure/ramming/feedback.rs), `input.feedback.received` | On a ramming HUD group, the arena entity ID of the contact partner and the direction relative to the recipient's feedback vehicle. `input.participant.id` identifies the recipient seat. |
| [`output.feedback.damage_hp`](../src/battles/src/infrastructure/ramming/feedback.rs), `output.feedback.count` | Summed vehicle HP and number of damaging contacts for one attempted native damage-log delivery. Both fit unsigned 16-bit fields. |
| [`output.ramming.first_damage_hp`](../src/battles/src/infrastructure/ramming.rs), `output.ramming.second_damage_hp` | HP lost by each side of a ramming contact after armor, loadout modifiers and remaining health. |
| [`output.world.displacement_metres`](../src/battles/src/infrastructure/motion.rs) | Horizontal distance after contact resolution, in metres, on a world-motion event. |
| [`output.world.roll_radians`](../src/battles/src/infrastructure/motion.rs) | Resulting hull roll, in radians, on a world-motion event. |
| [`output.world.pitch_radians`](../src/battles/src/infrastructure/motion.rs) | Final replicated hull pitch in radians on a Rapier world-motion span. Positive points the nose down. |
| [`output.world.lateral_speed_mps`](../src/battles/src/infrastructure/physics.rs) | Signed centre-of-mass speed along the hull's local right axis, in m/s, at the end of a Rapier tick for an enabled dynamic hull. |
| [`output.world.vertical_speed_mps`](../src/battles/src/infrastructure/physics.rs) | Signed centre-of-mass speed along the world's up axis, in m/s, at the end of a Rapier tick for an enabled dynamic hull. |
| [`input.mobility.equipment_count`](../src/accounts/src/infrastructure/client/battle_mobility.rs) | Number of mounted optional devices in the projected Training loadout. |
| [`input.mobility.consumable_count`](../src/accounts/src/infrastructure/client/battle_mobility.rs) | Number of mounted consumables in the projected Training loadout. |
| [`input.mobility.directive_id`](../src/accounts/src/infrastructure/client/battle_mobility.rs) | Installed directive compact descriptor, when present. |
| [`output.mobility.collision_bounds_available`](../src/accounts/src/infrastructure/client/battle_mobility.rs) | Whether the equipped chassis and hull have a Havok-derived contact envelope. False when Training falls back to track dimensions. |
| [`output.mobility.turret_bounds_available`](../src/accounts/src/infrastructure/client/battle_mobility.rs) | Whether the equipped turret supplied model-local collision bounds when Accounts projected the battle loadout. |
| [`output.ramming.damage_dealt_factor`](../src/accounts/src/infrastructure/client/battle_mobility.rs), `output.ramming.damage_received_factor` | Dimensionless outgoing and incoming HP damage multipliers from the projected driver's Controlled Impact training. Default 1. |
| [`output.ramming.suspension_damage_received_factor`](../src/accounts/src/infrastructure/client/battle_mobility.rs) | Dimensionless incoming suspension damage multiplier on the projected driver's loadout. Controlled Impact supplies its trained value. Default 1. |
| [`output.ramming.armor_protection_factor`](../src/accounts/src/infrastructure/client/battle_mobility.rs) | Dimensionless armor absorption multiplier from mounted equipment, including the effective Spall Liner slot bonus. Default 1. |
| [`output.crew.hit_chance_factor`](../src/accounts/src/infrastructure/client/battle_mobility.rs) | Effective multiplier on crew hit chances when the Accounts battle profile is prepared. Includes mounted equipment and its slot bonus. Default 1. |
| [`output.mobility.equipment_mass_kg`](../src/accounts/src/infrastructure/client/battle_mobility.rs) | Mounted optional-device mass from the bundle, in kilograms. |
| [`output.mobility.power_watts_per_kg`](../src/accounts/src/infrastructure/client/battle_mobility.rs) | Effective engine power per kilogram used by Training movement. |
| [`output.mobility.forward_speed_mps`](../src/accounts/src/infrastructure/client/battle_mobility.rs) | Effective forward powered speed limit in metres per second before downhill movement. |
| [`output.mobility.reverse_speed_mps`](../src/accounts/src/infrastructure/client/battle_mobility.rs) | Effective reverse powered speed limit as a positive magnitude in metres per second. |
| [`output.mobility.hull_traverse_rad_per_second`](../src/accounts/src/infrastructure/client/battle_mobility.rs) | Loadout-adjusted nominal hull traverse before ground resistance and the chassis ceiling, in radians per second. |
| [`input.ammunition.setting`](../src/battles/src/infrastructure/controls.rs) | Native ammunition setting code `0`, `1`, `17` or `18` on a decoded shell selection or reload command. |
| [`input.siege.state`](../src/battles/src/infrastructure/siege.rs) | Native mode on a hydraulic siege state publication. Travel is 0, entering is 1, siege is 2 and leaving is 3. |
| [`input.kill_cam.enabled`](../src/battles/src/infrastructure/controls.rs) | Requested boolean on `battles.control` for `setSendKillCamSimulationData`. Absent for any byte other than 0 or 1 (`invalid_setting_value`). A valid value yields `accepted`, `unchanged`, `entity_unavailable` or `delivery_failed`. |
| [`battles.avatar_command`](../src/battles/src/infrastructure/avatar_requests.rs) | `input.battle.id` and `input.participant.id` identify the seat. `input.request_id` and `input.command_id` carry the native signed 16-bit IDs. Only command 121 adds `input.vehicle_type_id` (compact descriptor) and `input.season` (1 winter, 2 summer, 4 desert or a rejected code). `output.outcome` is `confirmed`, `wrong_vehicle`, `wrong_season` or `unimplemented`. `output.delivery` is `queued`, `enqueue_failed` or `not_requested`. The last omits `output.response_code` (0 success, −2 invalid argument, −1 unsupported). |
| [`input.vehicle.setting`](../src/battles/src/infrastructure/controls.rs) | Unsigned native setting code on a decoded `vehicle_changeSetting` call, including unsupported codes. |
| [`input.ammunition.shell`](../src/battles/src/infrastructure/controls.rs) | Requested signed shell compact descriptor on shell selection, or current shell compact descriptor on a [shot attempt](../src/battles/src/infrastructure/projectiles.rs). |
| [`input.shell.kind`](../src/battles/src/infrastructure/projectiles.rs) | Client shell kind index of a fired shell. |
| [`input.shell.caliber_mm`](../src/battles/src/infrastructure/projectiles.rs) | Effect caliber in millimetres on the shot span, or physical shell caliber on the armor resolution span. |
| [`input.shell.damage`](../src/battles/src/infrastructure/projectiles.rs) | Nominal hit points for the fired shell before capping by the target's remaining health. Omitted on rejected shots. |
| [`input.aim.kind`](../src/battles/src/infrastructure/controls.rs) | Aim representation on an aim command, `world_point` or `hull_angles`. |
| [`input.vehicle.roof_ground_contact`](../src/battles/src/infrastructure/projectiles.rs) | On a shot attempt with a shooter present and queue space available, true when the vehicle is roof-down and its hull or turret has a supporting contact with terrain, scenery or a vehicle. |
| [`input.aim.locked`](../src/battles/src/infrastructure/wire/controls.rs) | Whether a fixed aim update holds the turret and gun angles, or a `battles.gun_lock` update locks the driver’s trigger. False releases the corresponding lock. |
| [`output.gun.aiming_time_seconds`](../src/accounts/src/infrastructure/client/battle_mobility.rs) | Time constant in seconds for the gun's projected recovery after mounted equipment is applied. |
| [`output.gun.dispersion_movement`, `output.gun.dispersion_hull_rotation`, `output.gun.dispersion_turret_rotation`](../src/accounts/src/infrastructure/client/battle_mobility.rs) | Movement bloom per m/s, and hull and turret bloom per rad/s, on loadout projection. Includes applicable crew training. |
| [`output.gun.dispersion_multiplier`, `output.gun.dispersion_additive_multiplier`](../src/accounts/src/infrastructure/client/battle_mobility.rs) | Dimensionless loadout factors for total spread and for the movement, rotation and firing penalties, respectively. |
| [`input.gun.dispersion_radians`](../src/battles/src/domain/vehicle.rs) | Effective client dispersion angle immediately before a successful launch, or the current angle on owner gun-marker replication. The native reticle multiplies it by range to obtain its radius. Zero with Combat RNG off. |
| [`output.shot.deviation_radians`](../src/battles/src/domain/vehicle.rs) | Angle in radians between the center gun direction and the actual initial shell direction, recorded only after a successful shot. |
| [`input.battle.shot_radial_standard_deviation`, `input.battle.shot_bullseye_radius_fraction`, `input.battle.shot_bullseye_retention`](../src/battles/src/infrastructure/mod.rs) | Dispersion settings at arena preparation. The first two use fractions of the reticle radius. Retention is the probability of keeping a bullseye draw in that region. |
| [`input.battle.injured_gunner_efficiency`](../src/battles/src/infrastructure/mod.rs) | Dimensionless efficiency assigned to an injured gunner seat, recorded at arena preparation. |
| [`input.aim.server_marker`](../src/battles/src/infrastructure/controls.rs) | Boolean supplied by the Avatar's server reticle setting command. |
| [`input.replication.kind`](../src/battles/src/infrastructure/controls.rs) | Arena delivery kind, including `kill_cam_preference` (owner-only Avatar property), `position`, `hull_aim` (driver orientation, track motion and engine audio), `engine_mode`, `wheels_scroll`, `steering_angles`, `gun_angles`, `gun_marker`, `targeting_info` and `ammunition`. |
| [`input.engine.gear`](../src/battles/src/infrastructure/controls.rs) | Driver gear on a `hull_aim` update, from 0 (neutral) to 4. |
| [`input.engine.relative_rpm`](../src/battles/src/infrastructure/controls.rs) | Unitless driver RPM on a `hull_aim` update, before packing it into the protocol's 0–1.2 range. |
| [`input.engine.gear_changed`](../src/battles/src/infrastructure/controls.rs) | True when the driver update also carries a gear change. |
| [`input.arena.tick`](../src/battles/src/infrastructure/mod.rs) | Full arena tick count for a drive replication, spotting pass or Sixth Sense alert. One unit is 100 ms. |
| [`input.arena.tick`](../src/shared-infrastructure/mercury/src/mercury/app/base/mod.rs) | Low 8 bits of the arena tick written into the snapshot's TickSync element. One unit is 100 ms. |
| [`input.geometry`](../src/battles/src/infrastructure/terrain.rs) | Bundle geometry path when loading terrain or obstacles for the selected arena. |
| [`input.roster.row`](../src/battles/src/infrastructure/mod.rs) | Zero-based row index when updating a player's ready state in the arena roster. |
| [`input.players.count`](../src/battles/src/infrastructure/mod.rs) | Requested connected player count on dashboard battle launch, total roster size during preparation and activation, or current participant count on a period transition. |
| [`input.cache.bytes`](../src/player-sessions/src/infrastructure/gateway/commands.rs) | Cached shop length in bytes reported by the client. |
| [`input.cache.crc`](../src/player-sessions/src/infrastructure/gateway/commands.rs) | Signed CRC32 of the shop cache reported by the client. |
| [`input.token_type`](../src/player-sessions/src/infrastructure/gateway/commands.rs) | Numeric token kind from the Mercury request. Credential material stays out of telemetry. |
| [`input.arg0`](../src/player-sessions/src/infrastructure/gateway/commands.rs) | First decoded scalar argument on supported scalar command forms; absent for array-only forms. |
| [`input.arg1`](../src/player-sessions/src/infrastructure/gateway/commands.rs) | Second decoded scalar argument, when the command form supplies it. |
| [`input.arg2`](../src/player-sessions/src/infrastructure/gateway/commands.rs) | Third decoded scalar argument, when the command form supplies it. |
| [`input.arg3`](../src/player-sessions/src/infrastructure/gateway/commands.rs) | Fourth decoded scalar argument, when the command form supplies it. |
| [`input.chat.joining`](../src/player-sessions/src/infrastructure/gateway/training/chat.rs) | True when opening the Training channel for a member, false when closing it. |
| [`input.args.count`](../src/player-sessions/src/infrastructure/gateway/commands.rs) | Number of wire method arguments on `game.command`; number of integers on decoded array commands, Training Room listing, settings and ammunition spans. Array contents stay out of telemetry. |
| [`input.customization.display_type`](../src/battles/src/infrastructure/mod.rs) | Viewer preference sent to their Avatar at arena entry. Values are 0 for historical, 1 to include non-historical styles and 2 for all styles. |
| [`input.outfits.count`](../src/player-sessions/src/infrastructure/gateway/cosmetics.rs) | Number of outfit descriptors in a decoded array command, including empty descriptors, or participants with a nonempty outfit on arena preparation. |
| [`input.outfit.bytes`](../src/player-sessions/src/infrastructure/gateway/cosmetics.rs) | Total length in bytes of all outfit descriptors passed to the Exterior adapter. Descriptor contents are omitted. |
| [`input.shop_revision`](../src/player-sessions/src/infrastructure/gateway/cosmetics.rs) | Requested shop revision on a cosmetic purchase or apply command, or on progression and ammunition dispatch when supplied. |
| [`input.has_command`](../src/player-sessions/src/infrastructure/gateway/progression.rs) | Whether progression dispatch received a parsed progression command. |
| [`input.id`](../src/player-sessions/src/application/mod.rs) | Operation-specific ID: account ID for account snapshot/settings and Social player lookup; target account for XMPP pushes/presence; crew member ID for crew dismissal/restoration; conversation ID for `social.conversations.load`. Interpret with the span name. |
| [`input.account_id`](../src/player-sessions/src/application/grants.rs) | Target account ID on grants, garage reads or role changes. The HTTP root records the validated ID. |
| [`input.owner`](../src/player-sessions/src/infrastructure/xmpp/protocol.rs) | Account owning a social operation, roster, friendship, or private conversation; authenticated account for XMPP roster/IQ operations. |
| [`input.peer`](../src/player-sessions/src/infrastructure/xmpp/protocol.rs) | Other account in a friendship or private-conversation operation. |
| [`input.player`](../src/social/src/application/mod.rs) | Account whose presence observers are being queried. |
| [`input.first`](../src/social/src/infrastructure/conversations.rs) | First account ID used to acquire a private-conversation pair lock. |
| [`input.second`](../src/social/src/infrastructure/conversations.rs) | Second account ID used to acquire a private-conversation pair lock. |
| [`input.conversation`](../src/social/src/infrastructure/conversations.rs) | Private-conversation ID on `social.conversations.retain_recent` when updating a participant's recent list. |
| [`social.history`](../src/social/src/application/mod.rs) and [`social.conversations.history`](../src/social/src/infrastructure/conversations.rs) | Both record the requesting and peer account IDs in `input.owner` and `input.peer`. The service records the number of retained messages returned in `output.count`. The repository records `loaded`, `empty` or `blocked` in `output.outcome` after the read commits. |
| [`social.update_block_list`](../src/social/src/application/mod.rs) and [`social.contacts.change_block_list`](../src/social/src/infrastructure/mod.rs) | `input.owner` is the account ID, `input.peers.count` counts requested entries including duplicates, and `input.action` is `Block` or `Unblock`. The service records `output.outcome` for the whole request. On commit, `output.changed.count` counts changed contact pairs, including zero on a repeated request. |
| [`social.contacts.decide`](../src/social/src/domain/contacts.rs) | `input.change` is `Block` or `Unblock`. On `Block`, `input.roster.other_contacts` counts the owner’s directed roster entries excluding the target peer. `output.outcome` records `changed`, `unchanged` or `contact_limit`. |
| [`social.friendship`](../src/social/src/application/mod.rs) and [`social.friendships.decide`](../src/social/src/domain/friendship.rs) | `input.action` names the requested transition. The service records both account IDs. `output.outcome` records `changed`, `unchanged`, `blocked`, `contact_limit` or `request_limit`. The service also records `invalid_participants`, `unknown_player` or `failed` when the transaction cannot supply a decision. |
| [`input.action`](../src/player-sessions/src/infrastructure/gateway/training/chat.rs) | Numeric BW_CHAT2 action on `player_sessions.training_chat_command`. Social operations record a friendship action (`Save`, `Request`, `Accept`, `Decline`, `Cancel`, `Remove`) or block-list action (`Block`, `Unblock`). |
| [`input.prefix.bytes`](../src/social/src/application/mod.rs) | UTF-8 byte length of the nickname prefix on `social.search` and [`accounts.directory.search`](../src/accounts/src/infrastructure/directory.rs). The prefix text is omitted. |
| [`social.send_private_message`](../src/social/src/application/mod.rs) | Sender and recipient account IDs in `input.owner` and `input.peer`, and UTF-8 length in `input.text.bytes`. A commit records `output.outcome=committed` and the stored message ID in `output.message.id`. Other `output.outcome` values are `invalid_body`, `invalid_recipient`, `blocked`, `conversation_limit` and `failed`. |
| [`input.text.bytes`](../src/social/src/application/mod.rs) | Byte length of a private message passed to Social or the first string argument on [Training chat dispatch and broadcast](../src/player-sessions/src/infrastructure/gateway/training/chat.rs). Message text is omitted. |

## Account, inventory and progression inputs

| Attribute | Meaning and emission |
| --- | --- |
| [`input.email.bytes`](../src/player-administration/src/presentation/registration.rs) | UTF-8 byte length of the submitted email on the HTTP request, handler and Accounts validation for registration, managed player creation and [first-admin setup](../src/player-administration/src/presentation/players.rs). Managed player creation and setup receive the email in the request's `username` field. |
| [`output.registration_open`](../src/accounts/src/infrastructure/players.rs) | Boolean indicating whether an administrator exists. Emitted on the Accounts registration status span and signed-out session status. |
| [`output.username.available`](../src/player-administration/src/presentation/registration.rs) | Boolean availability of the submitted in-game username after a case-insensitive check. |
| [`output.vehicle_count`](../src/player-administration/src/presentation/garage.rs) | Number of owned tanks returned by the personal garage handler. |
| [`input.username.bytes`](../src/player-sessions/src/application/mod.rs) | UTF-8 byte length of the account login for authentication, credentials lookup, or player creation. The root HTTP span records the length after decoding sign-in, player creation or first-admin setup JSON. On registration HTTP handlers and validation it is the UTF-8 byte length of the proposed in-game username. |
| [`input.display_name.bytes`](../src/accounts/src/application/players.rs) | UTF-8 byte length of a player-creation display name, recorded after decoding/normalization at the relevant operation. The root HTTP span records the decoded length before validation. [First-admin validation](../src/accounts/src/domain/players.rs) also records the submitted length. |
| [`input.algorithm`](../src/accounts/src/application/players.rs) | Password algorithm on `accounts.players.hash_password` and `accounts.verify_password`, currently `argon2id`. Password and hash are omitted. |
| [`input.previous_revision`](../src/accounts/src/application/garage.rs) | Expected persisted revision for a Store quote, an optimistic account write or its client diff. A stale database revision prevents the proposed write. |
| [`input.revision`](../src/accounts/src/application/mod.rs) | Revision of the input snapshot used for catalog preparation or mutation planning. On the Store purchase span, the submitted quote revision. On garage sync, the revision requested by the client. |
| [`input.changes.count`](../src/player-sessions/src/application/mod.rs) | Number of incoming account-setting changes in the Player Sessions settings use case or completion, after deduplication by key. |
| [`input.settings.count`](../src/accounts/src/application/mod.rs) | Number of settings entries passed to account persistence. |
| [`accounts.crew.convert_undertrained`](../src/accounts/src/domain/crew_conversion.rs) | `input.roster.count` counts all roster members before conversion. Success records the number removed in `output.converted.count`. `output.outcome` records `converted`, `unchanged` or `rejected`. |
| [`accounts.crew.return_previous`](../src/accounts/src/domain/crew.rs) | `input.inventory_id` identifies the target garage vehicle. On success, `output.recipients.count` counts eligible remembered seats, including members already seated. `output.outcome` records `returned`, `unchanged` or `rejected`. |
| [`accounts.crew.retrain`](../src/accounts/src/domain/crew.rs) | `input.member` is the crew member inventory ID. `input.specialization` is the target vehicle type ID within its nation. `input.course` is `Free`, `Credits` or `Gold`. The roster records `output.outcome` as `retrained`, `unchanged` or `rejected`. |
| [`accounts.crew.change_role`](../src/accounts/src/domain/crew.rs) | `input.member` is the crew member inventory ID, `input.role` the requested primary qualification, and `input.specialization` the target vehicle type ID within its nation. The roster records `changed`, `unchanged` or `rejected` in `output.outcome`. |
| [Garage command completion](../src/player-sessions/src/infrastructure/gateway/garage_response.rs) | Ammunition and progression responses record `output.outcome` as `committed`, `unchanged`, `rejected`, `stale` or `error`. `output.delivery` is `queued`, `unavailable` or `failed`. A failed write or failed reply sets the operation status to error. |
| [`accounts.postgres.save_settings`](../src/accounts/src/infrastructure/postgres.rs) | `output.outcome` records `unchanged` or `committed` after the transaction succeeds. `output.revision` is the observed or newly committed garage revision. |
| [`player_sessions.settings.response`](../src/player-sessions/src/infrastructure/gateway/settings.rs) | `output.outcome` distinguishes a committed write, an unchanged preference and a persistence error. `output.revision` is the account revision observed by the transaction and is absent on persistence errors. `output.delivery` is `queued`, `unavailable` or `failed`. For a connected session, a stale client revision or a failed projection after commit records `committed` and `failed`. Reconnecting reads the durable settings once the garage can be projected. |
| [`input.inventory_id`](../src/accounts/src/application/mod.rs) | Vehicle inventory ID for ammunition planning, module mounting, equipment application, consumables, outfit changes, a bound stat tracker grant or Training Room readiness. Training Room readiness uses `-5000` for the observer. For a standalone cosmetic purchase the value can be zero for unbound stock. Distinct from a vehicle type descriptor. |
| [`input.operation`](../src/accounts/src/domain/cosmetics.rs) | Exterior action on the ownership decision span, `buy` or `apply`. On progression planning, a server-defined operation label such as `research`, `buy_vehicle`, `crew`, `disassemble_equipment` or `upgrade_equipment`. Admin access uses `status` for session checks and `post` for the required write header check. |
| [`input.items.count`](../src/accounts/src/domain/cosmetics.rs) | Number of purchase lines or requested placements across the supplied seasons. Each painted region counts as one placement. A style counts once in the common outfit. |
| [`input.vehicle`](../src/accounts/src/domain/directives.rs) | Owned vehicle inventory ID targeted by directive installation. |
| [`input.vehicle_type`](../src/accounts/src/domain/crew.rs) | Vehicle type descriptor used to route battle experience to its crew. Also the numeric catalog vehicle descriptor for a bound stat tracker grant or vehicle-specific outfit change, and on the root HTTP span for a decoded vehicle grant. |
| [`input.catalog_key.bytes`](../src/accounts/src/domain/vehicles.rs) | Byte length of the vehicle catalog key checked for duplicate ownership and garage capacity. |
| [`input.collection`](../src/accounts/src/infrastructure/postgres.rs) | Collection being read: `vehicles`, `attachments`, `stat_trackers`, `styles_2d`, `styles_3d`, `crew_skins`, `special_recruits`, `crew_books`, `improved_equipment`, `bounty_equipment` or `experimental_equipment` on the admin catalog span, `account_vehicles` on account catalog-key collection (which queries `owned_vehicles`), `accounts` when checking first-admin eligibility, or `web_sessions` when finding or closing a web session. |
| [`input.lines`](../src/accounts/src/domain/depot.rs) | Number of priced rows in the Depot sale or disassembly batch, including repeated descriptors. |
| [`input.equipment_change`](../src/accounts/src/domain/equipment.rs) | Bounded representation of a mounted equipment change, with up to four descriptors for an Apply, slot and payment flag for a slot change, or the descriptor to disassemble. |
| [`input.price.credits`, `input.price.components`](../src/accounts/src/domain/equipment.rs) | Catalog price for a Bounty or Experimental Equipment upgrade, recorded in credits or Components after resolving the source descriptor. |
| [`input.components.per_item`](../src/accounts/src/domain/equipment.rs) | Catalog payout per Experimental Equipment copy, in Components. |
| [`input.count`](../src/accounts/src/domain/consumables.rs) | Requested purchase quantity, equipment charge quantity, cost multiplier, or copies in a 2D or 3D style, crew skin, crew book, or equipment grant. Depot grants record it in the HTTP root and Accounts depot operation. Disassembly records the number of copies in each priced line. |
| [`input.item`](../src/accounts/src/domain/consumables.rs) | Compact item descriptor for a module, equipment, consumable, or directive involved in the operation. Depot grants record the compact descriptor in the Accounts depot operation. The admin HTTP span records the catalog ID for styles, crew skins, and special recruits, or the compact descriptor for equipment and crew books. Experimental Equipment disassembly records the descriptor being converted. Equipment upgrades record the source descriptor, read from the slot for mounted upgrades. Store orders record the submitted item descriptor or negative Premium Account package duration in days. |
| [`input.price.currency`, `input.price.amount`](../src/store/src/application/mod.rs) | Submitted Store quote currency (`credits`, `gold` or `bonds`) and integer amount. Store compares both with the published offer. Accounts charges its accepted price. |
| [`input.duration.days`, `input.price.gold`](../src/accounts/src/domain/premium.rs) | Requested Premium Account days and the server price in gold. Only recognized durations record a gold price. |
| [`output.premium.expires_at`](../src/accounts/src/domain/premium.rs) | Expiration after a successful extension, in UTC Unix seconds. |
| [`input.premium.expires_at`](../src/player-sessions/src/infrastructure/gateway/premium.rs) | Expired entitlement timestamp in UTC Unix seconds when the gateway sends an inactivity update. |
| [`input.style_id`](../src/accounts/src/domain/cosmetics.rs) | Client style definition ID when a Store purchase or admin grant adds a style to the account or an outfit change requests a style in the common outfit. Omitted for outfit changes without a style ID. |
| [`input.index`](../src/accounts/src/domain/modules.rs) | Zero-based index into a vehicle module research plan. |
| [`input.gun`](../src/accounts/src/domain/modules.rs) | Gun descriptor supplied with a module equip request. |
| [`input.buy`](../src/accounts/src/domain/modules.rs) | Whether module equip may buy the requested module rather than requiring depot stock. |
| [`accounts.modules.equip`](../src/accounts/src/domain/modules.rs) | `output.outcome` records `unchanged` for the current fit, `weapon_changed` for a new gun or turret, `installed` for another module change, or `rejected` if validation fails. |
| [`input.researched`](../src/accounts/src/domain/vehicles.rs) | Whether the vehicle purchase rule received a researched vehicle. |
| [`input.gold`](../src/accounts/src/domain/vehicles.rs) | Gold component of a proposed vehicle/item cost before charging; not the account balance. |
| [`input.credits`](../src/accounts/src/domain/vehicles.rs) | Credit component of a proposed vehicle/item cost before charging; not the account balance. |
| [`input.attachment_id`](../src/accounts/src/domain/cosmetics.rs) | Numeric catalog ID of the granted 3D attachment. Recorded on the root HTTP span after decoding and on the account operation. |
| [`input.stat_tracker_id`](../src/accounts/src/domain/cosmetics.rs) | Numeric catalog ID of the granted tracker. Recorded on the root HTTP span and on the account grant operation. |
| [`accounts.postgres.save_progression`](../src/accounts/src/infrastructure/postgres.rs) | `output.outcome=committed` after the transaction commits, `stale` after rolling back a revision conflict, or `failed` after rolling back a currency or Premium purchase update error. |
| [`input.amount`](../src/accounts/src/domain/grants.rs) | Requested amount of currency or number of cosmetic copies in a grant, before count and ownership checks. Also recorded on the root HTTP span after decoding the grant. |
| [`input.currency`](../src/accounts/src/domain/grants.rs) | Parsed currency variant on the Accounts balance grant operation. |
| [`input.slots`](../src/accounts/src/domain/consumables.rs) | Current garage slot balance on `accounts.vehicles.buy_vehicle_slot`; available consumable-slot count on consumable purchase/fill operations. |
| [`input.requested.count`](../src/accounts/src/domain/ammunition.rs) | Number of requested shell selections passed to ammunition planning or validation. |
| [`input.depot.count`](../src/accounts/src/domain/ammunition.rs) | Number of distinct shell types in the depot passed to ammunition validation; not total shell units. |
| [`input.stock.shell_types`](../src/accounts/src/domain/depot.rs) | Number of distinct shell types currently held in depot stock at the start of a depot sale. |
| [`input.stock.fitting_types`](../src/accounts/src/domain/depot.rs) | Number of distinct fitting/item descriptors currently held in depot stock at the start of a depot sale. |
| [`input.vehicle_count`](../src/accounts/src/infrastructure/players.rs) | Number of vehicles persisted during starter garage creation or projected for the account cache. On [variant validation](../src/accounts/src/infrastructure/client/vehicle_defs.rs), the number of vehicle definitions screened for catalog eligibility. |
| [`output.accepted_count`, `output.rejected_count`](../src/accounts/src/infrastructure/client/vehicle_defs.rs) | Counts of otherwise eligible private or test vehicle variants that pass or fail validation of their stock garage and battle definitions. |
| [`vehicle.id`, `vehicle.key`](../src/accounts/src/infrastructure/client/vehicle_defs.rs) | Vehicle compact descriptor ID and nation-qualified catalog key on a variant validation rejection diagnostic. |
| [`input.starter.credits`, `input.starter.gold`](../src/accounts/src/infrastructure/players.rs) | Initial balances in credits and gold offered by `accounts.players.provision`, including attempts that end in conflict. |

## Account battle settlement

Each operation records the affected account in `user.id`. Arena-specific
operations also record the unique numeric `input.arena.id`. Reports and
notification bodies stay out of telemetry.

| Operation | Fields and emission |
| --- | --- |
| [`accounts.battle.settle`](../src/accounts/src/application/garage/battle.rs) | `input.eligible` indicates an eligible garage vehicle. `output.attempts` counts up to four attempts including retries after stale revisions and transient database failures. `output.outcome` is `committed`, `replayed`, `stale` on a final revision conflict or `failed` on a terminal attempt error. A saved or replayed report records its detail size in `output.bytes`. A garage change or a recovered garage snapshot adds its `output.revision`. |
| [`accounts.battle.apply`](../src/accounts/src/domain/battle.rs) | On each eligible proposal, `input.vehicle_type` and `input.inventory_id` identify the vehicle type and instance. `input.victory` is the win flag. `input.combat_xp` and `input.credits` are base awards. `input.achievement_xp` counts Courageous Resistance XP included in Combat XP. `input.health_lost` counts hull HP charged for repair. `input.damaged_modules.count`, `input.shell_types.count` and `input.consumables.count` count service entries. |
| [`accounts.battle.apply` outputs](../src/accounts/src/domain/battle.rs) | Successful plans record booleans `output.first_victory` and `output.premium`, awarded XP in `output.combat_xp` and `output.free_xp`, gross credits in `output.credits`, service charges in credits in `output.expenses` and directive charges in bonds in `output.bonds_spent`. Commit status comes from the write span. |
| [`accounts.postgres.save_battle`](../src/accounts/src/infrastructure/postgres/battle_reports.rs) | `input.bytes` is the proposed detail size. A progression proposal includes `input.previous_revision`. `output.outcome` distinguishes a new `committed` result, `replayed` receipt, `stale` proposal or `failed` transaction. |
| [`accounts.battle.report`](../src/accounts/src/infrastructure/postgres/battle_reports.rs) | `output.outcome` is `found` with `output.bytes` for available details, or `missing` if unavailable to the account. |
| [`accounts.battle.unread`](../src/accounts/src/infrastructure/postgres/battle_reports.rs) | `output.count` counts pending notifications returned for the account, up to 10. |
| [`accounts.battle.acknowledge`](../src/accounts/src/infrastructure/postgres/battle_reports.rs) | `output.outcome` is `acknowledged` when the pending flag clears and `unchanged` otherwise. |

## Crew inputs

| Attribute | Meaning and emission |
| --- | --- |
| [`input.roster.count`](../src/accounts/src/domain/crew.rs) | Crew member count before inserting a member into the roster. |
| [`input.berths`](../src/accounts/src/domain/crew.rs) | Barracks berth capacity passed to crew capacity validation. |
| [`input.at`](../src/accounts/src/domain/crew.rs) | Unix timestamp in seconds used for crew dismissal or restoration eligibility. |
| [`input.slot`](../src/accounts/src/domain/crew.rs) | Optional zero-based crew seat index for assignment. An absent index represents vehicle-wide unassignment and is omitted from exported attributes. Mounted equipment upgrades use the zero-based equipment slot. |
| [`accounts.crew.use_book`](../src/accounts/src/domain/crew_books.rs) | Account ID and display name, book descriptor in `input.item`, book quantity in `input.count`, and optional vehicle inventory ID and crew member ID in `input.inventory_id` and `input.member`. `output.outcome` is `trained` or `rejected`. Success records the number of training recipients in `output.recipients.count`. |
| [`input.member`](../src/accounts/src/domain/crew.rs) | Optional crew member ID to assign. Omitted when absent (unassignment). |
| [`input.accelerated_training`](../src/accounts/src/domain/crew.rs) | Whether accelerated crew training is enabled when distributing battle XP, or the requested boolean on a training mode change. |
| [`accounts.crew.set_accelerated_training`](../src/accounts/src/domain/crew.rs) | Owned vehicle ID in `input.inventory_id`, requested `input.accelerated_training`, and the resolved boolean `input.vehicle.elite`. The roster records `changed`, `unchanged` or `not_elite` in `output.outcome`. |
| [`input.combat_xp`](../src/accounts/src/domain/crew.rs) | Combat XP awarded by the battle, used for accelerated-training routing. |
| [`input.crew_xp`](../src/accounts/src/domain/crew.rs) | Crew XP awarded by the battle before per-member routing. |
| [`input.crew_xp_factor`](../src/accounts/src/domain/crew.rs) | Vehicle multiplier applied to each participating member's Crew XP after accelerated-training routing. |
| [`input.packs`](../src/accounts/src/domain/crew.rs) | Number of barracks expansion packs requested. |
| [`input.requested`](../src/accounts/src/domain/crew.rs) | Amount of free XP requested for crew training. |
| [`input.course`](../src/accounts/src/domain/crew.rs) | Perk-reset course code: `0` free (80% reuse), `1` credits (90%), `2` gold (100%), `4` 100,000 credits (100%); other codes are rejected. |
| [`input.role`](../src/accounts/src/domain/crew.rs) | Crew role code used to validate learned perks. |
| [`input.bonus`](../src/accounts/src/domain/crew.rs) | Whether the learned perks are bonus perks rather than the main perk set. |
| [`input.reuse_percent`](../src/accounts/src/domain/crew.rs) | Requested percentage of allocated perk XP to refund on reset; calculation caps it at 100. |

## Results and delivery

| Attribute | Meaning and emission |
| --- | --- |
| [`output.outfit.bytes`](../src/accounts/src/infrastructure/client/mod.rs) | Total encoded outfit bytes across winter, summer and desert on successful battle loadout projection. Zero for a vehicle with no appearance overrides. |
| [`output.outfits.locked_count`](../src/accounts/src/infrastructure/client/mod.rs) | Number of owned vehicles with a catalog-defined locked style in a successful garage projection. |
| [`output.bytes`](../src/player-sessions/src/infrastructure/gateway/commands.rs) | Byte length of an encoded outgoing XMPP stanza, compressed garage cache, Mercury resource response or available Training Room observer or combat vehicle descriptor. Excludes transport framing. |
| [`output.recipients.count`](../src/player-sessions/src/infrastructure/gateway/training/chat.rs) | Number of queued Training channel messages, including the sender, or invitations enqueued immediately for recipients with active garages. For arena readiness updates, counts the recipients queued for delivery. For position snapshots, counts the clients targeted by the socket writes. |
| [`output.invites.queued_count`](../src/player-sessions/src/infrastructure/gateway/training/invites.rs) | Number of new invitations awaiting a garage sync after recipient deduplication. |
| [`output.invites.delivered_count`](../src/player-sessions/src/infrastructure/gateway/training/invites.rs) | Number of active invitations enqueued for the recipient on garage sync. |
| [`output.delivered.count`](../src/battles/src/infrastructure/delivery.rs) | Number of successful socket writes for an arena position snapshot, or zero when the output queue is full. Hull orientation, chassis animation, gun angles, fixed aim, server marker, ammunition, overturn recovery and arena period replication count successful enqueues to the gateway, where Mercury traces actual delivery. |
| [`output.rooms.count`](../src/player-sessions/src/infrastructure/gateway/commands.rs) | Number of Training Rooms returned by a successful list request. Omitted on rejection or a failed send. |
| [`output.rooms.total`](../src/player-sessions/src/infrastructure/gateway/commands.rs) | Total discoverable rooms in the list response before paging. Omitted on rejection or a failed send. |
| [`output.players.count`](../src/player-sessions/src/infrastructure/gateway/training.rs) | Count of players in returned rooms on listing, or membership count on successful join, restoration or removal. A deleted room has zero players. |
| [`output.players.in_battle.count`](../src/player-sessions/src/infrastructure/gateway/training.rs) | Number of members still in the arena in the roster prepared for a returning player. |
| [`output.room.id`](../src/player-sessions/src/infrastructure/gateway/training.rs) | Server-assigned Training Room ID when a creation, settings change, assignment, team swap, readiness, leave, exclusion, membership cleanup or chat broadcast operation has a room. |
| [`output.roster.previous_slot`](../src/player-sessions/src/infrastructure/gateway/training.rs) | Target player's prior slot on assignment or the host's prior slot on team swap. |
| [`output.roster.slot`](../src/player-sessions/src/infrastructure/gateway/training.rs) | Host's resulting roster slot on a valid team swap. |
| [`output.count`](../src/social/src/application/mod.rs) | Number of returned Social search results, roster entries, pending inbound requests, presence observers, or restored private conversations, depending on the operation. |
| [`output.unlocked_vehicle_count`](../src/accounts/src/infrastructure/client/vehicle_defs.rs) | Number of gold vehicle descriptors purchasable through the native shop and projected in the Tech Tree economics unlock set during garage sync. |
| [`output.offers.count`](../src/accounts/src/offer_fulfillment/infrastructure.rs) | Number of offers included in a Store catalog response. |
| [`output.arena_type_id`](../src/player-sessions/src/infrastructure/gateway/training/start.rs) | Arena type selected in the room when the host confirms or unlocks a team. |
| [`input.aim.magnetic`](../src/battles/src/infrastructure/controls.rs) | Boolean magnetic flag from the native auto-aim request. The lock uses the tracked vehicle pose. |
| [`input.aim.loss_reason`](../src/battles/src/infrastructure/auto_aim.rs) | Invalid target, unreachable target or kill attribution on the lock-loss update. |
| [`input.shell.max_distance_metres`](../src/battles/src/infrastructure/projectiles.rs) | Equipped shell's effective travel limit in metres for the fired shell. |
| [`input.shell.velocity_mps`](../src/battles/src/infrastructure/projectiles.rs) | Shell launch and tracer velocity magnitude in metres per second. |
| [`input.shell.gravity_mps2`](../src/battles/src/infrastructure/projectiles.rs) | Equipped shell's downward projectile acceleration in metres per second squared, after the resource speed factor. Recorded for both direct fire and artillery. |
| [`input.shot.id`, `input.shell.travelled_metres`, `input.shell.remaining_metres`](../src/battles/src/infrastructure/projectiles/artillery_tracers.rs) | On an in-flight `battles.artillery_tracer` delivery, the arena shot ID and the distance flown and remaining at the transmitted sample in metres. The span also records the recipient participant ID, source vehicle entity ID, instantaneous speed in m/s and delivery outcome. |
| [`output.tracer.recipients`](../src/battles/src/infrastructure/projectiles.rs) | Number of distinct recipients sent the current tracer leg, updated as an SPG shell enters additional recipients’ views. |
| [`output.projectile.screens_pierced`](../src/battles/src/infrastructure/projectiles.rs) | Number of screen-only vehicle contacts through which the shell continued. |
| [`output.devices.damaged`](../src/battles/src/infrastructure/projectiles.rs) | Number of device or crew strikes applied at the resolved projectile hit, ram or landing. |
| [`output.devices.destroyed`](../src/battles/src/infrastructure/projectiles.rs) | Number of devices or crew hit regions reduced to zero health at contact. |
| [`output.tracks.left_damage_hp`](../src/battles/src/domain/armor.rs), `output.tracks.right_damage_hp` | Calculated track damage in HP by side on `battles.resolve_armor`, before capping to the current track HP. Omitted for sides without a strike. |
| [`output.engine.damage_hp`](../src/battles/src/domain/armor.rs), `output.fuel.damage_hp` | Calculated module damage in HP before capping to current HP. Omitted for modules without a strike. |
| [`output.tracks.hit_count`](../src/battles/src/infrastructure/projectiles.rs) | Count of track sides damaged or whose repair countdown was restarted by the contact. |
| [`output.tracks.left`](../src/battles/src/infrastructure/projectiles.rs), `output.tracks.right` | Track state on impact. Values are `damaged`, `broken` and `repair_restarted`. |
| [`input.track.side`](../src/battles/src/infrastructure/vehicle_damage.rs) | Side being automatically repaired, `left` or `right`. The span also records `input.entity_id` for the repaired vehicle. |
| [`output.outcome`](../src/battles/src/infrastructure/vehicle_damage.rs), `output.recipients` | Automatic track repair result (`repaired_critical` or `repaired`) and recipient count for successful repair deliveries. |
| [`output.engine.state`](../src/battles/src/infrastructure/projectiles.rs), `output.fuel.state` | Module transitions on the shot span. Values are `damaged` and `broken`. Omitted when module HP changes within the same HUD state. |
| [`input.device`](../src/battles/src/infrastructure/vehicle_damage.rs) | Module restored on `battles.repair_device`, either `engine` or `fuel_tank`. The span records the target entity, repair outcome and successful owner deliveries. |
| [`output.crew.injured`](../src/battles/src/infrastructure/projectiles.rs) | Number of crew injured by the resolved projectile hit, ram or landing. |
| [`output.fire.started`](../src/battles/src/infrastructure/projectiles.rs) | Whether the impact started a vehicle fire. |
| [`output.fire.origin`](../src/battles/src/infrastructure/projectiles.rs) | Ignition source on a shot that starts a fire. Either `engine` or `fuel_tank`. |
| [`output.fire.ended`](../src/battles/src/infrastructure/vehicle_damage.rs) | Whether the damage tick ended the fire through burnout or loss of all hull HP. On a shot, whether the hit destroyed a burning vehicle. |
| [`output.fire.recipients`](../src/battles/src/infrastructure/vehicle_damage.rs) | Number of entered clients successfully queued ignition replication. Omitted if the shot started no fire. |
| [`output.fire.snapshot_count`](../src/battles/src/infrastructure/mod.rs) | Number of already active fires queued for the player on arena entry. |
| [`input.fire.attacker_id`](../src/battles/src/infrastructure/vehicle_damage.rs), `input.fire.origin` | Original attacker vehicle entity ID and ignition source on fire ticks and round-end cleanup. |
| [`input.fire.ticks_remaining`](../src/battles/src/infrastructure/vehicle_damage.rs) | Fire tick count remaining before applying this tick. Includes the current tick. |
| [`output.damage`](../src/battles/src/infrastructure/vehicle_damage.rs), `output.recipients` | Actual hull HP lost on a fire tick and number of clients queued the full tick update. Round-end cleanup counts successful unlink enqueues in `output.recipients` and reports `round_finished` in `output.outcome`. |
| [`output.ammo_rack.detonated`](../src/battles/src/infrastructure/projectiles.rs) | Whether the strike destroyed an ammunition rack while rounds were aboard. |
| [`input.projectile.distance_metres`](../src/battles/src/infrastructure/explosions.rs) | Projectile distance travelled to detonation, in metres. |
| [`input.explosion.vehicle_splash`](../src/battles/src/infrastructure/explosions.rs) | Whether the detonation can apply external artillery splash. |
| [`input.explosion.direct_target_entity_id`](../src/battles/src/infrastructure/explosions.rs) | Arena entity ID of the vehicle receiving direct blast effects. Recorded for a protected teammate or a resolved direct armor hit. |
| [`input.explosion.has_stun`](../src/battles/src/infrastructure/explosions.rs) | Whether the fitted shell supplies a stun profile, recorded on each explosion. |
| [`output.explosion.fragments`](../src/battles/src/infrastructure/explosions.rs) | Count of discrete scenery parts broken by the detonation, including trunks, falling columns, fragiles and cascaded structure modules. Emitted when an explosive shell resolves. |
| [`output.explosion.trees`](../src/battles/src/infrastructure/explosions.rs) | Trunks broken by the detonation. |
| [`output.explosion.targets`](../src/battles/src/infrastructure/explosions.rs) | Count of vehicles whose HP, module/crew condition or stun deadline changed. |
| [`output.explosion.critical_hits`](../src/battles/src/infrastructure/explosions.rs) | Count of module and crew hits applied by the blast across affected vehicles, including hits with zero hull HP loss. |
| [`output.explosion.shooter_results`](../src/battles/src/infrastructure/explosions.rs) | Count of visible direct and external targets included in the shooter’s collective hit result after evaluating vehicle blast effects. |
| [`output.explosion.stunned`](../src/battles/src/infrastructure/explosions.rs) | Number of new or extended stun deadlines. |
| [`output.devices.repaired`](../src/battles/src/infrastructure/vehicle_damage.rs) | Number of devices outside the track, engine and fuel tank HUD updates restored to their passive repair threshold on `battles.repair_devices`. |
| [`output.explosion.fires_started`](../src/battles/src/infrastructure/explosions.rs) | Vehicles ignited by blast module damage while still alive, before automatic extinguisher activation. |
| [`output.explosion.fires_ended`](../src/battles/src/infrastructure/explosions.rs) | Number of burning vehicles destroyed by blast damage. |
| [`output.shot.direct_hit_flags`](../src/battles/src/infrastructure/projectiles.rs) | Native shooter-result bitmask for a visible direct contact, recorded before delivery. Includes separate blocked-device and blocked-screen bits, the applied stun flag when the deadline begins or extends, and the dead-before-attack flag with the resolved contact flags for modeled wreck armor. Omitted on a self-hit or a contact hidden from the shooter. |
| [`output.shot.id`](../src/battles/src/infrastructure/projectiles.rs) | Arena-local sequence number assigned after firing and retained by a reflected tracer, omitted on rejection. |
| [`output.projectile.flight_seconds`](../src/battles/src/infrastructure/projectiles/flight.rs) | Simulated seconds from launch to the last contact or terminal flight event, including continued flight after a penetration or ricochet. |
| [`output.artillery_marker.recipients`](../src/battles/src/infrastructure/projectiles.rs) | Count of opposing seats successfully queued the enemy artillery minimap impact at a terminal SPG contact. Includes recipients outside tracer range. Omitted on ordinary shots, range expiry and intermediate contacts. |
| [`output.projectile.termination`](../src/battles/src/infrastructure/projectiles/flight.rs) | Terminal flight event. Values are `vehicle_contact`, `scene_contact`, `range_expired`, `stationary_projectile`, `flight_limit`, `round_inactive` and `armor_unavailable`. The last impact outcome remains available on the shot span. |
| [`output.damage_stickers.count`](../src/battles/src/infrastructure/projectiles.rs) | Number of retained damage stickers on the target when the hit adds a new sticker. |
| [`input.damage_stickers.count`](../src/battles/src/infrastructure/wire/controls.rs) | Number of stickers in the full Vehicle damage sticker property sent to one participant. |
| [`output.hit_direction.radians`](../src/battles/src/infrastructure/projectiles.rs) | Incoming projectile's world travel yaw in radians, recorded when the victim's indicator is queued. |
| [`output.hit_direction.blocked`](../src/battles/src/infrastructure/projectiles.rs) | Blocked flag sent to the victim. True for an AP, APCR or HEAT ricochet, armor block or screen stop with zero hull HP loss and zero device or crew damage, including a protected ally’s blocked direction. HE damage or critical indicators carry false. Recorded when the indicator is queued. |
| [`output.hit_direction.critical_flags`](../src/battles/src/infrastructure/projectiles.rs) | Raw value sent in the victim direction indicator. Device type selects bits 0–11 for a critical or 12–23 for a destruction. Bits 24–28 identify injured crew roles. Recorded when the direct-hit indicator is queued. |
| [`output.hit_direction.damage`](../src/battles/src/infrastructure/projectiles.rs) | Indicator amount in HP, recorded when the victim's indicator is queued. Uses nominal shell damage for blocked indicators and actual HP loss for other indicators. |
| [`output.damage_log.shell_type`](../src/battles/src/infrastructure/projectiles.rs) | Client damage-log shell type ID for a vehicle hit when known. |
| [`output.scene_impact.distance_metres`](../src/battles/src/infrastructure/projectiles/flight.rs) | Cumulative distance in metres from the muzzle to a ground or obstacle impact. |
| [`output.obstacle.material_kind`](../src/battles/src/infrastructure/projectiles.rs) | Raw client material kind of the hit obstacle collision triangle, including 0 when the triangle carries no material. |
| [`output.obstacle.impact_material_kind`](../src/battles/src/infrastructure/projectiles/flight.rs) | Client material kind used to select the obstacle's impact effect. Uses the authored destructible surface when available and the triangle's raw kind otherwise. Emitted on obstacle contact. |
| [`output.target.entity_id`](../src/battles/src/infrastructure/projectiles.rs) | Vehicle entity struck by a shot, recorded for vehicle hits. |
| [`input.target.entity_id`](../src/battles/src/domain/armor.rs), [auto-aim](../src/battles/src/infrastructure/auto_aim.rs) | Arena vehicle entity ID examined by the armor resolver, or associated with a native auto-aim request, lock or loss. |
| [`input.shell.range_metres`](../src/battles/src/domain/armor.rs) | Remaining projectile range in metres when resolving against the selected target. |
| [`output.part.index`](../src/battles/src/domain/armor.rs) | Client component index of the terminal contact, with chassis 0, hull 1, turret 2 and gun 3. Omitted on miss. |
| [`output.material.kind`](../src/battles/src/domain/armor.rs) | Collision material ID of the terminal contact. Omitted on miss. |
| [`output.plate.thickness_mm`](../src/battles/src/domain/armor.rs) | Nominal thickness in millimetres of the terminal armor plate. Omitted on miss. |
| [`output.plate.effective_mm`](../src/battles/src/domain/armor.rs) | Armor thickness in millimetres after applying incidence and normalization. On ricochet it records the nominal thickness before normalization. |
| [`output.penetration.remaining_mm`](../src/battles/src/domain/armor.rs) | Rolled penetration remaining in millimetres at the terminal contact, after the plate's cost if penetrated. |
| [`output.explosion.internal_detonation`](../src/battles/src/domain/armor.rs) | Boolean on a resolved explosive armor contact. True when the shell penetrated main armor and has a positive detonation radius. |
| [`output.explosion.device_reached`](../src/battles/src/domain/armor/blast.rs) | Boolean on a resolved explosive armor contact. True when the blast or spall reached an eligible device with positive calculated damage, before the chance roll. |
| [`output.obstacles_pierced.count`](../src/battles/src/infrastructure/projectiles.rs) | Number of destructible fragments broken and passed through by the projectile, recorded after the first successful continuation. |
| [`output.projectile.ricocheted`](../src/battles/src/infrastructure/projectiles.rs) | True if the shot continues along the reflected ray. |
| [`output.projectile.ricochet_range_metres`](../src/battles/src/infrastructure/projectiles.rs) | Maximum remaining flight in metres from the reflected tracer's origin, recorded when a ricochet continues. |
| [`output.damage`](../src/battles/src/infrastructure/projectiles.rs) | Hit points actually removed by the shot, or uncapped damage on the armor resolution span. Omitted on miss. |
| [`output.outcome`](../src/battles/src/infrastructure/controls.rs) | Cell controls and [shot resolution](../src/battles/src/infrastructure/projectiles.rs) record `accepted`, `shell_selected`, `shell_queued`, `shell_change_started`, `reload_started`, `magazine_full`, `manual_reload_unavailable`, `launched`, `projectile_queue_full`, `target_unavailable`, `wreck_impact`, `friendly_fire_disabled`, `penetrated`, `armor_blocked`, `ricochet`, `screen_penetrated`, `screen_blocked`, `spall`, `direct_blast`, `ground_impact`, `obstacle_impact`, `obstacle_penetrated`, `miss`, `reloading`, `empty`, `invalid_flags`, `invalid_aim`, `shell_unavailable`, `shell_damage_unavailable`, `shell_range_unavailable`, `shell_ballistics_unavailable`, `round_inactive`, `vehicle_unavailable`, `vehicle_overturned`, `barrel_under_water`, `gun_disabled`, `unimplemented` or `delivery_failed`. Missing or invalid loaded-shell damage, range or ballistics sets error status. Mercury records `entity_unavailable` for a target outside the session's control and `wire_decode_failed` for invalid framing or argument data. |
| [`output.obstacles.instances`](../src/resources/src/maps/collision.rs) | Number of collision instances loaded for the selected gameplay mode, including numbered tree trunks. Zero when the bundle has no obstacle collision for the map. |
| [`output.obstacles.trees`](../src/resources/src/maps/collision/trees.rs) | Number of numbered tree trunks loaded from the map tree file. Omitted when the map has no tree file. |
| [`output.terrain.tiles`](../src/resources/src/maps/terrain.rs), `output.terrain.surface_tiles` | Number of decoded outdoor height tiles and driving surface tiles for the selected arena. |
| [`output.drive.speed_mps`](../src/battles/src/infrastructure/motion.rs) | Signed speed in metres per second at the end of the arena tick. Negative means reverse. |
| [`output.drive.yaw_rate_rad_per_second`](../src/battles/src/infrastructure/motion.rs) | Signed yaw rate in radians per second at the end of the arena tick. Positive turns right. |
| [`output.battle.winner_team`](../src/battles/src/infrastructure/mod.rs) | Team 1 or 2, or 0 for a draw, when publishing the finished phase. |
| [`output.battle.finish_reason`](../src/battles/src/infrastructure/mod.rs) | Client finish reason at the finished phase. Training emits 1 for elimination, 3 for time limit or 5 for technical end. |
| [`output.phase`](../src/battles/src/infrastructure/mod.rs) | New round phase when publishing a transition. Values are `countdown`, `battle` and `finished`. |
| [`output.view_range_metres`](../src/accounts/src/infrastructure/client/mod.rs), `output.still_concealment`, `output.moving_concealment` | Accounts records view range in metres with permanent equipment and crew skills, plus the two crew-adjusted base concealment fractions, when preparing a vehicle with spotting resources. |
| [`output.view_range_updates.count`](../src/battles/src/infrastructure/spotting.rs) | Number of initial and changed view ranges published to living drivers on the spotting tick. Following clients receive the same HUD update. |
| [`output.crew.count`](../src/accounts/src/infrastructure/client/mod.rs) | Number of crew seats in the catalog vehicle prepared for the arena. |
| [`output.outcome`](../src/battles/src/infrastructure/motion.rs) | World motion records `contact`, `scenery_destroyed`, `supported`, `airborne`, or `recovered` on the hull world-motion span. |
| [`output.outcome`](../src/battles/src/infrastructure/wire/controls.rs) | Overturn notices report `started`, `cancelled`, `blocked`, `recovered`, `synchronized`, or `delivery_failed` on the driver update. |
| [`output.outcome`](../src/battles/src/infrastructure/scenery/mod.rs) | Scenery replication records `published`, `no_native_identity` or `delivery_failed`. |
| [`output.outcome`](../src/player-sessions/src/infrastructure/gateway/training/start.rs) | Team commands record `team_ready`, `team_unlocked`, `launched`, `invalid_arguments`, `room_unavailable`, `not_host`, `battle_in_progress`, `team_not_ready`, `roster_or_map_unavailable`, `preparation_in_progress` (a pending launch or the pending launch limit), `preparation_stale` (the roster, settings or readiness changed), `preparation_failed` or `battle_queue_unavailable`. |
| [`output.outcome`](../src/battles/src/infrastructure/mod.rs) | Loadout projection can reject with `vehicle_unavailable`, `health_unavailable` or `performance_unavailable`. Preparation records `arena_unavailable`, `invalid_roster` or `prepared`. The worker records `activated` after registering the prepared arena. Entry records `entered` or `delivery_failed`. Avatar readiness records `ready` or `already_ready`. |
| [`output.outcome`](../src/player-sessions/src/infrastructure/gateway/battles.rs) | Garage return records `garage_reset`, `handoff_aborted` or `return_failed`. Battle command submission records `battle_queue_unavailable` and error status when the queue is full or closed. Vehicle controls received outside the arena record `arena_unavailable`. |
| [`preparation_id`](../src/player-sessions/src/infrastructure/gateway/battles.rs) | The warning for an unmatched arena preparation result records the opaque ID issued by Battles, including on repeated delivery after the launch completed. |
| [`output.outcome`](../src/player-sessions/src/infrastructure/gateway/admission.rs) | Login admission records `admitted`, `replaced`, `superseded`, `waiting_for_write`, `refreshing_snapshot`, `expired`, `full`, `destination_unavailable`, or `reply_unavailable`. |
| [`output.outcome`](../src/player-sessions/src/infrastructure/xmpp/mod.rs) | XMPP connection spans record `disconnected` on normal closure or `failed` on error. XMPP stanza spans record `handled`, `rate_limited` or `failed`. |
| [`output.outcome`](../src/player-administration/src/presentation/players.rs) | First-admin setup records `created`, `setup_closed` when setup is unavailable, or the provisioning error outcome. Field validation records `invalid_email`, `invalid_display_name` or `invalid_password`. |
| [`output.outcome`](../src/accounts/src/infrastructure/players.rs) | Account provisioning records `created` after commit or `conflict` after rolling back an existing username or a first-admin setup that is closed. |
| [`output.delivery`](../src/player-sessions/src/infrastructure/gateway/admission.rs) | Session replacement notice was `sent` to the old UDP peer, `unavailable` because it had no Account entity, or `failed` during enqueue or send. |
| [`output.outcome`](../src/store/src/presentation/store/mod.rs) | Store request result such as `success`, `stale`, `busy`, `unauthorized`, `insufficient_funds`, `research_required` or `failed`. The [dashboard catalog load](../src/player-sessions/src/infrastructure/gateway/store.rs) records `success`, `busy` or `failed`. |
| [`output.delivery`](../src/player-sessions/src/infrastructure/gateway/account_updates.rs) | Account update `queued` on the live garage connection or `next_sync` when recovered from persisted state on a later sync. |
| [`output.delivery`](../src/player-sessions/src/infrastructure/gateway/commands.rs) | `mercury.response.resource` records `sent` after writing the resource header and every fragment to the socket. |
| [`output.outcome`](../src/player-sessions/src/infrastructure/gateway/commands.rs) | Mercury dispatch records `dispatched`, `wire_decode_failed`, `decode_failed`, `unknown_method`, `entity_unavailable`, `dispatch_failed` or `unimplemented` on the root. The root uses `unimplemented` for exposed base methods without a server handler. Unimplemented account commands record `unimplemented` and error status on the decoded command span, including fire-and-forget requests. Compatibility paths record `ignored` or `acknowledged_without_change`. Garage and shop sync record `up_to_date`, `cache_hit` or `stream` as applicable. |
| [`output.outcome`](../src/player-sessions/src/infrastructure/gateway/training/chat.rs) | `player_sessions.training_chat_command` records `dispatched` after the broadcast handler returns, `rate_limited` on an exhausted session request budget or `unimplemented` with error status for an unsupported action. |
| [`output.outcome`](../src/player-sessions/src/infrastructure/xmpp/protocol.rs) | Unimplemented XMPP IQ operations and unrecognized stanza types record `unimplemented` and error status on `player_sessions.xmpp.iq` and `player_sessions.xmpp.handle`, respectively. |
| [`output.outcome`](../src/player-sessions/src/infrastructure/gateway/commands.rs) | Training Room listing records `listed` after sending a populated page, `empty` after sending a zero-room page, or `invalid_request` for malformed or unsupported queries. |
| [`output.outcome`](../src/player-sessions/src/infrastructure/gateway/training.rs) | Room restoration records `restored`, `no_membership` or `already_in_room` on initial garage sync. |
| [`output.outcome`](../src/player-sessions/src/infrastructure/gateway/training/invites.rs) | Invitation batches record `sent`, `queued`, `no_recipients`, `invalid_request`, `host_required`, `rate_limited` or `delivery_failed`. |
| [`output.outcome`](../src/player-sessions/src/infrastructure/gateway/training.rs) | Training Room creation records `created`, `already_hosting`, `already_in_room`, `invalid_request` or `unavailable`. Join records `joined`, `already_joined`, `already_in_room`, `invitation_only`, `invitation_unavailable`, `room_full`, `room_unavailable` or `invalid_request`. Settings changes, assignment and team swaps record `changed`, `assigned` or `swapped` on mutation, and `unchanged`, `invalid_request`, `room_unavailable` or `host_required` otherwise. Assignment also records `roster_full` when the destination has reached its advertised limit. Readiness records `ready`, `observer`, `not_ready`, `room_unavailable` or `vehicle_unavailable`. Leave and membership cleanup record `deleted` for a host, `left` for a guest, or `already_left`. |
| [`output.outcome`](../src/player-sessions/src/infrastructure/gateway/training.rs) | Exclusion records `kicked`, `room_unavailable`, `host_required`, `invalid_target` or `invalid_request`. |
| [`output.outcome`](../src/player-sessions/src/infrastructure/gateway/training/invites.rs) | Invite send records `sent`, `no_recipients`, `delivery_failed`, `invalid_request`, `host_required` or `rate_limited`. Decline records `declined`, `invitation_unavailable` or `invalid_request`. |
| [`output.outcome`](../src/player-sessions/src/infrastructure/gateway/training/chat.rs) | `player_sessions.broadcast_training_chat` records `broadcast` or `delivery_failed` after enqueueing, and `not_in_room`, `invalid_message` or `rate_limited` (send cooldown) on rejection. |
| [`output.outcome`](../src/player-sessions/src/infrastructure/gateway/ammunition.rs) | Garage completions record `committed`, `unchanged`, `rejected`, `stale` or `error`. The Exterior decision records `changed`, `unchanged` or `rejected`. Mutation dispatch records `invalid_request`, `stale_shop`, `busy`, `queued` or `started` as applicable. |
| [`output.outcome`](../src/player-administration/src/presentation/access.rs) | Admin session checks, write-header checks and credential verification record `authorized` or `rejected`. Session status records `setup_required`, `signed_out`, or `authenticated`. Registration and provisioning record `created`, `duplicate_login`, `duplicate_username`, `registration_closed`, `conflict` or `failed`. The [registration handlers](../src/player-administration/src/presentation/registration.rs) also record `invalid_email`, `invalid_username`, `invalid_password`, or `password_mismatch` for HTTP 422. Role changes record `updated`, `unchanged`, `actor_not_admin`, `own_role`, `player_not_found`, `email_required`, or `last_admin`. |
| [`output.session_count`](../src/accounts/src/infrastructure/player_access.rs) | Number of sessions removed by a sign-out request with a well-formed cookie. |
| [`output.delivery`](../src/player-sessions/src/infrastructure/gateway/progression.rs) | Garage completion reports response enqueue (`queued`), absent session or entity (`unavailable`), or failure to enqueue (`failed`). XMPP enqueue reports `queued`, `offline` or `enqueue_failed`. |
| [`output.delivery`](../src/shared-infrastructure/mercury/src/mercury/app/outbox.rs) | Mercury transport records `sent` on a successful socket write, `send_failed` on write failure, `enqueue_failed` on method encoding or enqueue failure, or `discarded` on removal of an unsent bundle. Login responses record `sent` or `send_failed`. |
| [`output.delivery`](../src/shared-infrastructure/mercury/src/mercury/app/base/mod.rs) | `mercury.arena_snapshot` records `sent` after the socket write, `backpressured` when the pending reliable bundle must wait for send capacity, or `failed` when session lookup or delivery fails. |
| [`output.packet.sequence`](../src/shared-infrastructure/mercury/src/mercury/app/base/mod.rs) | First 28-bit unreliable Mercury sequence number of a sent arena snapshot. |
| [`output.response_code`](../src/shared-infrastructure/mercury/src/mercury/app/entity.rs) | On-wire result from `onCmdResponse`, `onCmdResponseExt`, or the LoginApp reply. |
| [`output.players.online`](../src/player-sessions/src/infrastructure/gateway/commands.rs) | Number of current gateway sessions returned as cluster and region CCU by command 501. |
| [`output.revision`](../src/player-sessions/src/infrastructure/gateway/commands.rs) | Current in-memory garage revision returned by the sync check. Grant planning records the planned revision. The HTTP grant handler records the grant’s original committed revision, including on replay. The native settings completion records the committed revision. |
| [`output.delivery`](../src/player-administration/src/presentation/garage.rs) | Successful HTTP grant reports `queued_for_garage`, `on_next_sync` or `already_applied` when Accounts finds a matching receipt. |
| [`player_sessions.gateway.grant_response`](../src/player-sessions/src/infrastructure/gateway/grants.rs) | `output.outcome` records `committed`, `replayed`, `operation_conflict`, `stale`, `rejected`, `not_found` or `error`. `output.success` is true on commit and replay. If an older cached revision triggered replay recovery, `output.cache_recovery` records `reconnect` for a synchronized garage, `session_refreshed` for a session waiting for its next garage sync, `ticket_refreshed` for a handoff, or `unneeded` if the stale cache was gone at completion. |
| [`output.item`](../src/accounts/src/domain/equipment.rs) | Compact descriptor of the upgraded device after successful planning. |
| [`output.equipment_upgrades.enabled`](../src/player-sessions/src/infrastructure/gateway/garage_bootstrap.rs) | Whether the Account bootstrap advertised the shared equipment upgrade flag `isTrophyDevicesEnabled`. |
| [`output.components.received`, `output.components.balance`](../src/accounts/src/domain/equipment.rs) | Components awarded for the priced line and resulting planned balance, in Components. Recorded after the line passes balance checks. A later line or an unsuccessful transaction can still reject the batch. |
| [`output.balance`](../src/accounts/src/domain/grants.rs) | Resulting balance in units of the selected currency on successful Accounts grant planning. |
| [`output.items.count`](../src/player-administration/src/presentation/garage.rs) | Number of grantable styles, crew skins, recruit groups, attachments, stat trackers, crew books or equipment entries returned by the admin catalog endpoint. The recruits endpoint counts groups across countries. |
| [`output.member`](../src/accounts/src/application/grants.rs) | Account-local crew member inventory ID assigned by successful special-recruit grant planning. |
| [`output.owned.count`](../src/accounts/src/domain/cosmetics.rs) | Total copies of the granted cosmetic including fitted copies, or depot stock of the granted crew skin, crew book or equipment item, after successful planning. |
| [`output.purchases.count`](../src/accounts/src/domain/cosmetics.rs) | Number of cosmetic units to purchase after using owned stock. For paint, a region uses the number of units specified by the catalog. Zero for a successful change that spends only owned stock or leaves the layout as it was. |
| [`output.stanza_count`](../src/player-sessions/src/infrastructure/xmpp/mod.rs) | Number of immediate replies returned by the XMPP handler, recorded before writing them. Does not count separate queued pushes or prove all writes succeeded. |
| [`output.success`](../src/player-sessions/src/infrastructure/gateway/grants.rs) | Whether an admin-grant completion contains an `Ok` result. Recipient delivery is recorded separately. |
| [`output.outcome`](../src/player-sessions/src/infrastructure/gateway/grants.rs) | On `player_sessions.gateway.grant`, `queued` when the account write and worker slot are reserved or `busy` when either is unavailable. |

## Startup, database and OpenTelemetry controls

| Attribute | Meaning and emission |
| --- | --- |
| [`input.resource_dir`](../src/server-runtime/src/lib.rs) | Configured extracted server resource-bundle path loaded at startup. |
| [`input.pool.max_connections`](../src/server-runtime/src/infrastructure/database.rs) | Configured maximum PostgreSQL pool connections on `server.connect_database`. |
| [`input.schema`](../src/server-runtime/src/infrastructure/database.rs) | Owning PostgreSQL schema selected for a context's embedded migrations. |
| [`input.ids.count`](../src/accounts/src/infrastructure/directory.rs) | Number of account IDs supplied to the published directory lookup. |
| [`db.system.name`](../src/shared-infrastructure/src/infrastructure/observability.rs) | Database system, always `postgresql` in the shared database tracing adapter. |
| [`db.operation.name`](../src/shared-infrastructure/src/infrastructure/observability.rs) | First SQL statement token, such as `SELECT`, `UPDATE`, `BEGIN`, or `COMMIT`; falls back to `QUERY` for an empty statement. |
| [`db.query.text`](../src/shared-infrastructure/src/infrastructure/observability.rs) | Complete executed SQL statement with parameter placeholders. Bind values are not interpolated or serialized. |
| [`error.type`](../src/shared-infrastructure/src/infrastructure/observability.rs) | Rust error type name when a database operation fails; omitted on success. |
| [`otel.kind`](../src/shared-infrastructure/src/infrastructure/observability.rs) | Tracing bridge control field set to `client` for PostgreSQL operations. Exported as the intrinsic span kind, not an ordinary attribute. |
| [`otel.status_code`](../src/shared-infrastructure/src/infrastructure/observability.rs) | Tracing bridge control field set to `ERROR` on failures such as database errors, rejected Exterior decisions, malformed progression input, Mercury decode and dispatch failures, XMPP request failures, and unimplemented game and chat operations. Exported as intrinsic span status. Diagnostic error events can also mark spans as failed. |

## Transport diagnostic spans

The [transport telemetry](../src/shared-infrastructure/mercury/src/mercury/net/telemetry.rs)
exports sampled `mercury.packet_reject_burst` and `mercury.retry_exhausted`
roots with error status and a warning event. They describe socket-level
observations without an incoming command parent. BaseApp also emits
`mercury.idle_disconnect` as a root with error status and a warning event
when it disconnects an expired session.

| Attribute | Meaning and emission |
| --- | --- |
| `mercury.listener` | `base` for BaseApp or `login` for LoginApp on either diagnostic. |
| `mercury.session.stage` | `established` when the diagnostic's peer is registered with BaseApp, otherwise `unestablished`. |
| `mercury.session.id` | Process-local numeric ID for an established BaseApp session. Transport diagnostics and the [BaseApp command and arena snapshot spans](../src/shared-infrastructure/mercury/src/mercury/app/base/mod.rs) use the same ID. Unestablished diagnostics omit it. |
| `input.bytes` | Bytes observed for the reject burst's triggering packet. Includes the UDP datagram bytes for size and decryption failures, or the decoded Mercury packet bytes for protocol failures. An oversized datagram may fill the bounded receive buffer. |
| `input.packet.sequence` | Outbound reliable Mercury sequence number on retry exhaustion. |
| `output.reason` | Fixed rejection reason for the reject burst's triggering packet. |
| `output.rejections.count` | Number of rejections in the current listener and session-stage observation window when the burst span is emitted. |
| `output.retries.scheduled_count` | Number of times the expired packet was selected for retransmission. Socket send outcomes are counted separately. |
| `output.packet.age_ms` | Milliseconds from the initial send preparation until retry exhaustion. |
| [`input.arena.active`](../src/shared-infrastructure/mercury/src/mercury/app/base/mod.rs) | Whether the expired session had an arena vehicle assigned. |
| [`input.idle.elapsed_ms`](../src/shared-infrastructure/mercury/src/mercury/app/base/mod.rs), `input.idle.timeout_ms` | Time since the session's last accepted packet and the configured idle threshold, in milliseconds, on idle disconnect. |
| `output.outcome` | `rejected` on a reject burst, `retry_exhausted` when a reliable packet missed its acknowledgement deadline, or `disconnected` after idle expiry. |

## Metadata added by the tracing library

[Logging initialization](../src/server-runtime/src/infrastructure/logging.rs) uses the defaults of the
`tracing-opentelemetry` version pinned in [Cargo.lock](../Cargo.lock) (currently
0.34.0). Its span metadata is independent of the explicit field inventory above.
Source locations describe where a span is created, not a distributed stack trace.
Thread metadata describes the creating thread; async work can later move threads.

| Attribute | Meaning and emission |
| --- | --- |
| `code.file.path` | Source file containing the span declaration, when available. |
| `code.module.name` | Rust module path containing the span declaration, when available. |
| `code.line.number` | Source line containing the span declaration, when available. |
| `thread.id` | Tracing library's process-local numeric ID for the creating thread; not an OS thread identifier. |
| `thread.name` | Creating thread's name, when the thread has one. |
| `target` | Tracing target, normally the emitting Rust module path. |
| `busy_ns` | Accumulated time in nanoseconds while the tracing span was entered, attached when it closes. |
| `idle_ns` | Accumulated time in nanoseconds while the tracing span was not entered, attached when it closes. |
| `exception.message` | Error description when a typed error is recorded on the span and mapped by the bridge. Error events can carry it on the event instead. |
| `exception.stacktrace` | Typed error's source-chain descriptions when the bridge maps a span error; despite the name, this is not a captured call stack. |

Span `level` is disabled by the current bridge defaults. Diagnostic events can
have their own level, target, source metadata, error description and event-specific
fields; those event fields are not ordinary attributes of the enclosing span.
Trace ID, span ID, parent span ID, span name, kind, status, timestamps, events and
links are intrinsic OpenTelemetry span fields, not entries in its attribute map.
In particular, the `otel.*` fields above configure kind/status and are consumed
by the bridge.

## Resource attributes accompanying spans

These describe the exporting process/resource, not individual operations. The
same resource accompanies logs and metrics. Source:
[telemetry initialization](../src/server-runtime/src/infrastructure/telemetry.rs).

| Attribute | Meaning and emission |
| --- | --- |
| `service.name` | Nonempty `OTEL_SERVICE_NAME`, otherwise the Cargo package name (`wot-server`). |
| `service.version` | Nonempty build-time `WOT_SERVER_VERSION`, otherwise the Cargo package version; release builds supply the release tag. |
| `wot.game.build_version` | Nonempty build-time `WOT_GAME_VERSION`. Release images use the bundled client version as formatted for the image tag. Omitted when not supplied. |
| `wot.game.version` | Game version from the required manifest field. Omitted during startup if the bundle cannot be opened. |
| `telemetry.sdk.name` | SDK name supplied by the OpenTelemetry resource detector. |
| `telemetry.sdk.language` | SDK language supplied by the resource detector (`rust`). |
| `telemetry.sdk.version` | OpenTelemetry SDK version supplied by the resource detector. |

`Resource::builder()` also runs the SDK's environment resource detector.
`OTEL_RESOURCE_ATTRIBUTES` can therefore add arbitrary resource keys; those
operator-defined keys are outside the fixed server inventory. Explicit resource
attributes above override detector values with the same keys. A collector or
backend may add further metadata after export.

## Maintaining this reference

When adding, renaming, removing, or changing the meaning of a span field, update
its entry and emitting-source link here in the same change. Record units,
operation-specific meanings, optionality, and enum outcomes. Update the metadata
section when changing tracing bridge configuration or dependency behavior, and
the resource section when changing SDK resource initialization.

To audit coverage, inspect `#[tracing::instrument(... fields(...))]`,
`tracing::*_span!`/`tracing::span!` declarations, and subsequent `Span::record`
calls under `src/`; event/log fields are a separate inventory. The regression
capture in [tests/support/telemetry_capture.rs](../tests/support/telemetry_capture.rs)
checks representative exported fields and parent links through real entry points.


### Admin battle setup

| Attribute | Meaning |
| --- | --- |
| [`input.arena_type_id`](../src/player-administration/src/battle_setup/presentation/mod.rs), `input.round_length.seconds` | Selected arena variant and requested duration in seconds on dashboard launch. |
| [`input.battle.parameters.count`](../src/player-administration/src/battle_setup/presentation/mod.rs) | Count of explicitly submitted numeric battle parameter overrides. Recorded in the browser, HTTP handler and gateway. |
| [`input.battle.load_timeout.seconds`](../src/battles/src/infrastructure/mod.rs), `input.battle.countdown.seconds`, `input.battle.results.seconds` | Effective arena phase durations in whole seconds, including defaults, recorded on battle preparation. |
| [`input.battle.spotting_system`](../src/battles/src/infrastructure/spotting.rs) | Effective spotting mode, `arcade` or `everyone_visible`, on battle preparation and each spotting pass. |
| [`input.battle.horsepower_multiplier`](../src/battles/src/infrastructure/mod.rs), `input.battle.weight_multiplier` | Effective dimensionless multipliers on battle preparation, including defaults. |
| [`input.battle.turret_rotation_speed_multiplier`](../src/battles/src/infrastructure/mod.rs) | Dimensionless scale on fitted horizontal turret traverse, recorded on battle preparation. |
| [`input.battle.auto_flip_enabled`, `input.battle.overturn_destruction_time_seconds`](../src/battles/src/infrastructure/mod.rs) | Effective automatic righting switch and the continuous roof-down time in seconds before destruction with that switch off. Recorded at arena preparation. |
| [`input.battle.global_chat_enabled`](../src/battles/src/infrastructure/mod.rs) | Whether both teams may use global text chat, recorded at arena preparation. |
| [`input.battle.friendly_fire`](../src/battles/src/infrastructure/mod.rs) | Whether the arena permits damage between teammates. Recorded on preparation, [shots](../src/battles/src/infrastructure/projectiles.rs), [explosions](../src/battles/src/infrastructure/explosions.rs) and [ramming](../src/battles/src/infrastructure/ramming.rs). |
| [`input.battle.hull_rotation_speed_multiplier`](../src/battles/src/infrastructure/mod.rs), `input.battle.reload_time_multiplier` | Effective dimensionless multipliers for base chassis traverse and fitted gun reload durations, recorded on battle preparation. |
| [`input.battle.shell_velocity_multiplier`](../src/battles/src/infrastructure/mod.rs) | Effective dimensionless shell launch velocity multiplier, recorded on battle preparation. Each shot records the resulting speed in `input.shell.velocity_mps`. |
| [`input.battle.disable_module_damage`](../src/battles/src/infrastructure/mod.rs) | Whether the battle suppresses module damage, recorded on battle preparation. |
| [`input.battle.speed_limit_enabled`](../src/battles/src/infrastructure/mod.rs) | Whether vehicle speed limits are enabled on battle preparation. |
| [`input.battle.unlimited_ammo`](../src/battles/src/infrastructure/projectiles.rs) | Effective unlimited-ammo switch on battle preparation and shot handling. |
| [`input.battle.max_hp`](../src/battles/src/infrastructure/mod.rs), `input.battle.regeneration` | Effective health switches on battle preparation. |
| [`input.battle.regeneration_delay_seconds`](../src/battles/src/infrastructure/vehicle_damage.rs) | Effective delay in whole seconds on preparation and when damage schedules hull recovery. |
| [`input.health.current`](../src/battles/src/infrastructure/vehicle_damage.rs), `input.health.maximum`, `output.health.restored` | Remaining and maximum hull HP when recovery is scheduled, and the HP restored on completion. Recovery retains its damage span as parent. |
| [`output.recipients.count`](../src/battles/src/infrastructure/vehicle_damage.rs), `output.outcome` | Successful recovery deliveries and the recovery outcome: `restored`, `delivery_failed`, `reset`, `destroyed`, or `round_finished`. |
| [`input.battle.fall.module_damage_multiplier`](../src/battles/src/infrastructure/mod.rs), `input.battle.fall.crew_injury_threshold_percent`, `input.battle.fall.injured_crew_traverse_multiplier` | Effective landing settings for module damage, crew injury threshold as a percentage of maximum HP and powered traverse scale after injury. |
| [`input.battle.fall.minimum_airtime_seconds`](../src/battles/src/infrastructure/mod.rs), `input.battle.fall.safe_speed_mps`, `input.battle.fall.damage_scale` | Effective preparation settings for minimum unsupported time in seconds, safe downward speed in m/s and fall damage scaling as percent of maximum HP per squared m/s. |
| [`input.battle.ramming.module_damage_multiplier`](../src/battles/src/infrastructure/mod.rs), `input.battle.ramming.injured_crew_traverse_multiplier` | Dimensionless module damage scale and powered traverse scale after a ramming crew injury, recorded on battle preparation. |
| [`input.battle.ramming.crew_injury_threshold_percent`](../src/battles/src/infrastructure/mod.rs) | Required HP loss for healthy crew to be injured, as a percentage of maximum HP, recorded on battle preparation. |
| [`input.battle.pressure.interval_steps`](../src/battles/src/infrastructure/mod.rs) | Effective number of 60 Hz physics steps per pressure damage interval, recorded at arena preparation. |
| [`input.battle.pressure.damage_per_kns`](../src/battles/src/infrastructure/mod.rs) | Effective HP lost per kilonewton-second of vertical support impulse between stacked vehicles, recorded at arena preparation. |
| [`input.battle.pressure.minimum_vertical_normal`](../src/battles/src/infrastructure/mod.rs) | Effective minimum absolute vertical component of a unit contact normal eligible for pressure, recorded at arena preparation. |
| [`input.battle.ramming.damage_per_kilojoule`](../src/battles/src/infrastructure/mod.rs), `input.battle.ramming.armor_absorption_per_mm` | Effective launch settings in HP per kilojoule of a vehicle's impact energy share and HP absorbed per millimetre of contact armor, including defaults. |
| [`input.battle.combat_rng`](../src/battles/src/domain/armor.rs) | Whether combat rolls are randomized, recorded on battle preparation, shot handling and armor resolution. |
| [`input.battle.brake_drift_grip_scale`](../src/battles/src/infrastructure/mod.rs) | Effective unitless multiplier for lateral response during brake drift. Recorded on battle preparation, including defaults. |
| [`input.battle.track_step_height_scale`](../src/battles/src/infrastructure/mod.rs), `input.battle.fallback_track_height_metres` | Effective maximum climb height as a multiple of running gear height and fallback track height in metres. Recorded on battle preparation, including defaults. |
| [`input.battle.gravity.mps2`](../src/battles/src/infrastructure/mod.rs), `input.battle.suspension.frequency.hz`, `input.battle.suspension.damping_ratio` | Effective signed gravity in metres per second squared, suspension frequency in hertz and dimensionless damping ratio. Recorded on battle preparation, including defaults. |
| [`input.sessions.count`](../src/player-sessions/src/infrastructure/gateway/admin_battles.rs) | Number of admitted sessions inspected for available players. |
| [`input.arena_type_id`, `input.players.count`, `input.bots.count`](../src/player-administration/src/battle_setup/presentation/web/battle-setup.tsx) | Map ID and seat counts on browser capture, save and launch and on the server’s named save and start recording. Explicit browser loads carry both counts from the selected summary. |
| [`input.collection`, `input.page`](../src/player-administration/src/battle_setup/presentation/library.rs) | Library list and detail spans identify `saved` or `history`. List operations record a one-based page number. The browser’s opening workflow requests page 1. |
| [`input.setup.id`, `output.setup.id`](../src/player-administration/src/battle_setup/infrastructure/battle-api.ts) | Entry ID requested on detail lookup or returned on named save. Browser IDs are decimal strings. The HTTP handler records the numeric value. |
| [`output.setups.count`, `output.setups.total`](../src/player-administration/src/battle_setup/presentation/library.rs) | On successful library list operations, number of summaries returned on this page and total for this administrator and collection. Browser detail reads record `output.players.count` and `output.bots.count` for the retrieved roster. |
| [`user.id`, `input.battle.id`](../src/player-administration/src/battle_setup/application/mod.rs) | Authenticated administrator ID on server library, launch and history operations. Recording a successful start also includes the runtime arena ID. |
| [`output.history_saved`](../src/player-administration/src/battle_setup/presentation/mod.rs) | Boolean on successful browser and HTTP launch spans. True when the server confirmed persistence, false when the battle started but persistence could not be confirmed. |
| [`output.outcome`](../src/player-administration/src/battle_setup/presentation/library.rs) | Library calls report `saved`, `listed`, `loaded`, `not_found`, `conflict`, `invalid_page`, `invalid_payload`, `invalid_setup` or `failed`. [History recording](../src/player-administration/src/battle_setup/application/mod.rs) reports `recorded` or `failed`. |
| [`input.bots.count`](../src/player-sessions/src/infrastructure/gateway/admin_battles.rs), `input.players.count` | Number of bot and connected-player seats requested on launch. Emitted by the browser, HTTP handler and gateway. |
| [`input.bots.connector_count`](../src/player-sessions/src/infrastructure/gateway/admin_battles.rs) | Number of connector-assigned seats requested on dashboard launch. Emitted by the browser, HTTP handler and gateway. |
| [`output.outcome`](../src/player-sessions/src/application/admin_battles.rs) | On `player_sessions.start_admin_battle` and [`admin.start_battle`](../src/player-administration/src/battle_setup/presentation/mod.rs), `bot_connector_unavailable` indicates an unavailable connector before invitation. `bot_admission_failed` indicates a failed attempt to admit a reserved seat. Both return HTTP 409. |
| [`output.bots.connector_count`](../src/player-administration/src/battle_setup/presentation/mod.rs) | Active connector count on a successful admin discovery request. Also recorded by the browser. |
| [`input.players.custom_loadout_count`](../src/player-administration/src/battle_setup/presentation/mod.rs) | Count of connected-player seats assigned custom loadouts on dashboard launch. Emitted by the browser, HTTP handler and gateway. |
| [`input.players.tactical_unit_member_count`](../src/player-administration/src/battle_setup/presentation/mod.rs) | Number of player seats assigned to a tactical unit across both teams in a dashboard launch request. The [browser](../src/player-administration/src/battle_setup/infrastructure/battle-api.ts), HTTP handler and [gateway](../src/player-sessions/src/infrastructure/gateway/admin_battles.rs) count every assigned seat, including players who share a unit number. |
| [`input.players.owned_override_count`](../src/player-administration/src/battle_setup/presentation/mod.rs) | Number of owned vehicles with battle-only edits on the dashboard launch. Emitted by the browser, HTTP handler and gateway. |
| [`input.modules.count`](../src/accounts/src/infrastructure/client/custom_battle_loadout.rs) | Number of explicit module edits in the supplied loadout. |
| [`output.modules.count`](../src/accounts/src/infrastructure/client/custom_battle_loadout.rs), `output.weapon_configurations.count` | Number of compatible module options and supported turret/gun combinations on a successful loadout lookup. |
| [`input.loadout.edited`](../src/accounts/src/infrastructure/client/battle_readiness.rs) | True when a supplied owned-vehicle loadout will be overlaid after readiness checks. |
| [`output.maps.count`](../src/player-sessions/src/infrastructure/gateway/admin_battles.rs), `output.players.count`, `output.vehicles.count` | Counts of available map variants, connected players and catalog vehicles for custom loadouts on successful options requests. The vehicle count is recorded by the HTTP handler. |
| [`output.max_entrants`](../src/player-sessions/src/infrastructure/gateway/admin_battles.rs), `output.round_length.min.seconds`, `output.round_length.max.seconds`, `output.round_length.step.seconds`, `output.round_length.default.seconds` | Dashboard roster cap, including players and bots, and the published duration bounds, increment and initial value in seconds on `player_sessions.admin_battle_options`. |
| [`input.equipment.count`](../src/accounts/src/infrastructure/client/custom_battle_loadout.rs), `input.consumables.count`, `input.crew.count` | Counts of submitted equipment slots, consumable slots and crew seats on a custom battle vehicle projection. Includes explicit empty slots. The vehicle type descriptor is recorded as `input.vehicle_type`. |
| [`output.equipment.count`](../src/accounts/src/infrastructure/client/custom_battle_loadout.rs), `output.consumables.count`, `output.crew.count` | Compatible item counts and number of crew seats on a successful catalog or owned loadout options lookup. |
| [`input.crew.perk_efficiency_min`](../src/accounts/src/infrastructure/client/custom_battle_loadout.rs) | Lowest explicitly supplied perk efficiency in whole percent on a custom battle vehicle projection, omitted when the request supplies no seat overrides. |
| [`input.vehicle.hit_points`](../src/accounts/src/infrastructure/client/custom_battle_loadout.rs) | Requested starting and maximum HP for a custom battle vehicle, omitted when using equipped HP. |
| [`output.vehicle.hit_points`](../src/accounts/src/infrastructure/client/custom_battle_loadout.rs) | Stock HP for a catalog lookup, equipped HP for an owned lookup, or final starting and maximum HP after projection. |
| [`input.ammunition.types`](../src/accounts/src/infrastructure/client/custom_battle_loadout.rs), `output.ammunition.types`, `output.ammunition.capacity`, `output.ammunition.rounds` | Number of explicitly supplied shell types on a custom battle vehicle projection when a custom loadout is supplied, compatible shell type count and capacity in rounds on a successful options lookup, and total rounds on successful projection. Type counts include entries with zero rounds. |
| [`output.vehicle.health_factor`](../src/accounts/src/infrastructure/client/battle_mobility.rs) | Unitless combined health multiplier from supported passive equipment, emitted on successful battle vehicle loadout projection. |
| [`output.tracks.repair_speed_factor`](../src/accounts/src/infrastructure/client/battle_mobility.rs) | Unitless loadout multiplier combining the trained Repairs perk and passive repair-speed effects. Emitted during battle vehicle projection. |
| [`player_sessions.handoff_to_arena`](../src/player-sessions/src/infrastructure/gateway/battles.rs) | `input.participant.id` identifies the prepared admission generation, `input.entity_id` its garage Account entity, and `input.room.id` its native room when present. Matched sessions supply the account in `user.id` and display name in `user.name`. `output.outcome` is `handed_off`, `stale` or `delivery_failed`. A delivery failure sets error status. Parent launch spans count successful transfers in `output.players.handoff_count`. |
| [`battles.prepare`](../src/battles/src/infrastructure/mod.rs) | `output.outcome=invalid_round_length` when the requested play time is zero or the total of loading, countdown, play and results exceeds the arena limit. An error loading or assigning the map's countdown waypoints records `prebattle_markers_unavailable` and error status. |
| [`output.players.handoff_count`](../src/player-administration/src/battle_setup/presentation/mod.rs), `output.battle.id` | Count of successful queued garage-to-arena handoffs and ID of the activated arena. A bot-only launch records zero handoffs with `launched` and a battle ID. When every selected garage transfer fails, the gateway records zero with `preparation_failed` and no battle ID. |
| [`output.battle.invalid_fields.count`](../src/player-administration/src/battle_setup/presentation/mod.rs) | Number of known fields identified by Battles when `admin.start_battle` rejects parameter values. An unknown parameter yields zero. |
| [`output.outcome`](../src/player-administration/src/battle_setup/presentation/mod.rs) | Dashboard battle routes record `loaded`, `launched`, `launched_partial`, `invalid_payload`, `invalid_setup`, `invalid_parameters`, `player_unavailable`, `crew_incomplete`, `invalid_player_loadout`, `invalid_bot`, `vehicle_unavailable`, `loadout_failed`, `unavailable` or `preparation_failed`. Custom battle vehicle projection records `prepared`, `invalid_loadout` or `projection_failed` and includes `user.id` for a connected player. |
| [`input.inventory_id`](../src/accounts/src/infrastructure/client/battle_readiness.rs), `output.outcome` | Owned vehicle ID and result of the launch-time readiness check. Outcomes are `ready`, `crew_incomplete`, `vehicle_unavailable`, `invalid_loadout`, or `projection_failed`. |

## Store and Training Rooms decisions

| Span | Attributes and emission |
| --- | --- |
| [`store.resolve_quote`](../src/store/src/application/mod.rs) | `input.item`, account revision in `input.revision`, submitted `input.price.currency`, and `input.price.amount` in whole currency units. `output.outcome` is `quoted`, `stale` or `offer_unavailable`. |
| [`store.dashboard_account`](../src/store/src/application/mod.rs) | `user.id` is the authenticated account ID supplied for a dashboard catalog read. |
| [`accounts.store.plan_purchase`](../src/accounts/src/offer_fulfillment/application.rs) | Account ID in `user.id`, current revision in `input.revision`, submitted revision in `input.previous_revision`, offer ID in `input.item`, and the selected server offer's `input.price.currency` and `input.price.amount` in whole currency units. `output.eligibility` records `available`, `in_garage`, `research_required`, `garage_full`, `ownership_limit` or `insufficient_funds` after the account revision matches. |
| [`accounts.vehicles.buy_store_vehicle`](../src/accounts/src/domain/vehicles.rs) | `user.id`, `input.price.currency` and `input.price.amount` identify the account and accepted whole-unit price. A successful acquisition records the new vehicle’s `output.inventory_id`. |
| [`accounts.vehicles.settle_sale`](../src/accounts/src/domain/vehicle_sales.rs) | `user.id` and `input.inventory_id` identify the account and vehicle. `input.mounted_items.count` and `input.depot_items.count` count requested item rows. `input.dismiss_crew` is the requested crew disposition. `output.outcome` is `sold` or `rejected` at planning time. |
| [`accounts.progression.plan_progression`](../src/accounts/src/application/progression.rs) | Account ID in `user.id`, current revision in `input.revision`, and progression command kind in `input.operation`. |
| [`accounts.crew.grant_special_recruit`](../src/accounts/src/domain/special_recruits.rs) | `input.nation` and `input.group` identify the recruit within its nation. `input.berths` is the total barracks capacity in crew places. `output.outcome` records `granted`, `already_owned`, `no_compatible_vehicle`, `roster_limit` or `no_free_berth`. A successful grant emits its crew inventory ID in `output.member`. |
| [`accounts.grants.plan_grant`](../src/accounts/src/application/grants.rs) | Account ID in `user.id`, current revision in `input.revision`, grant type and its item or amount fields in `input.grant`, and proposed revision in `output.revision` on success. |
| [`accounts.grants.find_receipt`](../src/accounts/src/infrastructure/postgres/grant_receipts.rs) | `user.id` identifies the requested account. `output.outcome` records `missing`, `replayed` or `operation_conflict`. A matching receipt records its committed revision in `output.revision`. |
| [`accounts.postgres.save_grant`](../src/accounts/src/infrastructure/postgres/grant_receipts.rs) | `user.id` and `input.previous_revision` identify the account and base revision. `output.outcome` records `committed`, `replayed`, `operation_conflict`, `stale` or `failed`. Commit and replay both record the grant’s original `output.revision`. |
| [`accounts.crew_skins.check_purchase_limit`](../src/accounts/src/application/crew.rs) | Account ID in `user.id`, crew skin descriptor in `input.item`, and the number of copies requested in `input.count`. |
| [`training_rooms.create`](../src/training-rooms/src/application/mod.rs) | Host account in `user.id` and requested map in `input.arena_type_id`. `output.outcome` is `created`, `already_hosting`, `already_in_room` or `unavailable`. Successful requests include `output.room.id`. |
| [`training_rooms.join`](../src/training-rooms/src/application/mod.rs) | Requested `input.room.id`, requesting account in `user.id`, and boolean `input.invitation`. `output.outcome` is `joined`, `already_joined`, `already_in_room`, `room_unavailable`, `invitation_unavailable`, `invitation_only` or `room_full`. New and repeat admissions include `output.players.count`. |
| [`training_rooms.authorize_host`](../src/training-rooms/src/domain/host.rs) | Local `input.room.id`, actor account and display name in `user.id` and `user.name` when the actor is a member, and `output.outcome` of `authorized` or `host_required`. |
| [`training_rooms.change_settings`](../src/training-rooms/src/domain/host.rs) | Room, map in `input.arena_type_id` and play time in `input.round_length.seconds`. The field being edited carries its requested value, and other fields describe the current room. Outcomes are `changed`, `unchanged` and `invalid_request`. |
| [`training_rooms.swap_teams`](../src/training-rooms/src/domain/host.rs) | Local `input.room.id` and `output.outcome` of `swapped` or `unchanged`. |
| [`training_rooms.invite` and `training_rooms.kick_member`](../src/training-rooms/src/domain/host.rs) | Room and target account in `input.account_id` when resolved. Outcomes are `invited`, `ineligible`, `kicked` or `invalid_target`. The [gateway kick](../src/player-sessions/src/infrastructure/gateway/training.rs) records remaining members in `output.players.count` on success. |
| [`training_rooms.assign_roster`](../src/training-rooms/src/domain/host.rs) | Local `input.room.id` and optional `input.team` (1 or 2 for an assigned slot). `output.outcome` describes the assignment decision. |
| [`training_rooms.set_team_ready`](../src/training-rooms/src/domain/round.rs) | Local `input.room.id`, `input.team`, boolean `input.ready`, and `output.outcome` for host authorization, team confirmation, round readiness, rejection or unlock. |
| [`training_rooms.commit_round`](../src/training-rooms/src/domain/round.rs) | Local `input.room.id`, `output.outcome` (`started` or `preparation_stale`) and, on success, `output.players.count` including observers entering battle. |
| [`training_rooms.leave`](../src/training-rooms/src/application/mod.rs) | Members have a local `input.room.id`. Their departure records `left` or `deleted` in `output.outcome`, with the remaining membership in `output.players.count`. A nonmember records `already_left`. |

## Browser spans

Every browser span declares `ddd.bounded_context.name`. Browser service
resources carry `service.name` (`wot-server-web`) and `service.version` (the
serving release). Operation and transport outcomes use `output.outcome`
with `success`, `rejected`, `conflict`, `cancelled` or a bounded failure
code. On error, the exception event's `exception.type` is that failure code.
[Browser tracing](../src/shared-infrastructure/src/infrastructure/web/telemetry.ts)

| Attribute | Meaning and emission |
| --- | --- |
| `http.request.method`, `http.route` | Method and fixed route template on the browser HTTP client span. |
| `http.response.status_code` | HTTP status once a response arrives. |
| `http.request.body.size` | Serialized request payload size in UTF-8 bytes, on requests with bodies. |
| `input.page.route` | Fixed page route on browser entry-module load, `/dashboard` or `/shop`. |
| `input.page`, `input.per_page` | Requested admin list page and maximum rows per page. |
| `input.account_id` | Account identifier for an admin garage load, grant or role change. |
| `input.role` | Destination role on first-admin setup or a role change. |
| `input.catalog` | Catalog selected by the admin grant form. |
| `input.grant.kind`, `input.grant.currency`, `input.amount` | Grant type and, for a resource grant, currency and amount in units. |
| `input.vehicle_type`, `input.attachment_id`, `input.stat_tracker_id`, `input.inventory_id`, `input.item`, `input.count` | Applicable grant item IDs and cosmetic or depot grant quantity in copies. |
| `input.email.bytes`, `input.username.bytes` | UTF-8 byte lengths of the email and in-game username for self-service registration and managed player creation. First-admin setup records the email length. Username availability records the username length only. |
| `input.display_name.bytes` | UTF-8 byte length of the display name submitted during first-admin setup. |
| `output.username.available` | Boolean availability returned by the username check. |
| `output.player_count`, `output.vehicle_count`, `output.item_count` | Number of records returned by the player list, admin or personal garage, or grant catalog. |
| `output.session.status` | Admin session state returned by the status endpoint. |
| `output.delivery` | Delivery outcome returned by the admin grant API. |
| `input.item`, `input.revision`, `input.price.currency`, `input.price.amount` | Store order item ID, account revision string, price currency and integer amount. |
| `output.offer_count` | Offers returned by a Store catalog load or purchase. |
| `output.notification` | In-game Store checkout’s browser bridge outcome after a successful order. `submitted` indicates the bridge accepted the call. `bridge_unavailable` covers ordinary browsers and `submission_failed` records a synchronous bridge error. The span omits notification text. |
| `exception.source` | Fixed browser error category on a standalone exception span. |
| `exception.error_class`, `exception.asset_location` | Allowlisted built-in error class and bundled asset filename with line and column, when available. |

Supporting sources include the [browser HTTP adapter](../src/shared-infrastructure/src/infrastructure/web/http.ts),
[admin API adapter](../src/player-administration/src/infrastructure/admin-api.ts),
[Store API adapter](../src/store/src/infrastructure/store-api.ts),
[browser exception observer](../src/shared-infrastructure/src/infrastructure/web/browser-telemetry.ts),
[entry point](../src/server-runtime/src/presentation/web/main.tsx) and
[OTLP relay](../src/server-runtime/src/infrastructure/browser_telemetry.rs).

### Browser telemetry relay

`browser.telemetry.ingest` is a Rust server span for a browser OTLP POST. It
has `ddd.bounded_context.name=server` and covers forwarding through the
HTTP response. It omits browser span contents, origins and collector URLs.
[Relay implementation](../src/server-runtime/src/infrastructure/browser_telemetry.rs)

| Attribute | Meaning and emission |
| --- | --- |
| `http.request.method`, `http.route` | `POST` and the fixed `/api/web/telemetry` route. |
| `input.body.bytes` | Request body size in bytes, when the bounded body extractor succeeds. |
| `input.span_count` | Number of spans in a validated batch. |
| `http.response.status_code` | HTTP status returned to the browser. |
| `upstream.http.response.status_code` | HTTP status returned by the collector, when available. |
| `output.outcome` | `forwarded`, `origin_rejected`, `content_type_rejected`, `body_rejected`, `concurrency_limited`, `rate_limited`, `batch_rejected`, `collector_rejected`, `collector_timeout`, or `collector_unreachable`. Collector failures set span status to Error and emit a warning. |


## Spotting

| Attribute | Meaning |
| --- | --- |
| [`input.vehicles.count`](../src/battles/src/infrastructure/spotting.rs) | Number of living combat vehicles in the arena's current spotting pass. |
| [`input.spotting.fresh_shooters`](../src/battles/src/infrastructure/spotting.rs) | Count of living vehicles with fitted spotting data whose newly accepted shots trigger a visibility check in this pass. |
| [`output.pairs.count`](../src/battles/src/infrastructure/spotting.rs) | Number of directed vehicle pairs checked for sight during the tick. Includes independent visual checks for allied vehicles. |
| [`output.rays.count`](../src/battles/src/infrastructure/spotting.rs) | Number of sight segments queried during those checks. Proximity detections contribute zero. |
| [`output.radio_links.count`](../src/battles/src/infrastructure/spotting.rs) | Number of distinct directly connected pairs of living allied vehicles for this spotting tick. Excludes self-links. |
| [`output.first_detections.count`, `output.detections.count`](../src/battles/src/infrastructure/spotting.rs) | Per spotting tick, newly credited first spots and newly acquired personal enemy reports. Reacquisitions can increase the second count. |
| [`input.entity_id`, `input.target.entity_id`, `input.damage_hp`, `input.damage.reason`](../src/battles/src/infrastructure/spotting/feedback.rs) | On radio-assisted enemy damage, the attacking and damaged vehicle IDs, actual hull HP lost and native attack-reason index. |
| [`output.spotters.count`, `output.recipients`](../src/battles/src/infrastructure/spotting/feedback.rs) | Number of spotters sharing this hit and number of successful private HUD enqueues, including eligible first-person observers. |
| [`output.vehicles.entered`](../src/battles/src/infrastructure/spotting.rs) | Number of viewer-specific Vehicle creations enqueued during the tick. |
| [`output.vehicles.left`](../src/battles/src/infrastructure/spotting.rs) | Number of viewer-specific Vehicle removals enqueued during the tick. |
| [`output.alerts.count`](../src/battles/src/infrastructure/spotting.rs) | Number of successful Sixth Sense deliveries to drivers and spectators following their vehicles during the tick. The alert span identifies the vehicle that was spotted. |
| [`output.outcome`](../src/battles/src/infrastructure/spotting.rs) | Sixth Sense delivery enqueue result, `enqueued` or `delivery_failed`. |
| [`output.obstacles.foliage`](../src/resources/src/maps/collision/foliage.rs) | Number of foliage placements loaded during arena preparation. Zero for an empty foliage file. |


## Bot control

### Connector management and temporary logins

| Attributes | Emission and meaning |
| --- | --- |
| [`input.bot.display_name_bytes`](../src/player-sessions/src/infrastructure/connectors/mod.rs), `network.peer.port`, `output.bot.connector_id`, `output.outcome` | On `player_sessions.bot.register`, trimmed UTF-8 name length in bytes, TCP peer port when available, and assigned connector ID on success. Outcomes are `registered`, `duplicate_name` or `rejected`. |
| [`input.bot.connector_id`](../src/player-sessions/src/infrastructure/connectors/mod.rs), `output.outcome` | On `player_sessions.bot.connect`, connector session ID and management stream outcome, `disconnected` or `stream_failed`. |
| [`input.participant.id`](../src/player-sessions/src/infrastructure/gateway/temporary.rs), `input.remote`, `output.outcome`, `output.stage` | On `player_sessions.bot.assign`, the gateway admission generation, whether an external connector handles the seat, and the final outcome (`invited` on activation, `admission_failed` or `cancelled`). The stage records the last step reached by the gateway (`invitation`, `login_app`, `base_app`, `enable_entities` or `ready`). |
| [`input.bot.slot`](../src/player-sessions/src/infrastructure/gateway/temporary.rs) | On each `player_sessions.bot.assign` attempt, the one-based position among all bots reserved for this battle, across both teams. Dashboard launches use this number in the participant name. Random Battles number names per controller. |
| [`input.participant.id`](../src/player-sessions/src/infrastructure/gateway/temporary.rs), `output.outcome` | On `player_sessions.bot.accept_ticket`, the gateway generation for a known temporary ticket and the BaseApp decision (`accepted`, `peer_mismatch`, `inactive` or `reply_failed`). An IP mismatch leaves the ticket intact. |
| [`outcome`](../src/player-sessions/src/infrastructure/gateway/temporary.rs) | On `game.authenticate`, a temporary login reports `temporary_admission`, `rejected`, `destination_unavailable`, `ticket_unavailable` or `reply_unavailable`. Credentials, tickets and keys are omitted. |
| [`input.participant.id`](../src/player-sessions/src/infrastructure/gateway/garage_bootstrap.rs), `output.outcome` | On `player_sessions.enable`, a temporary admission reports its gateway generation and `awaiting_arena`. On [return](../src/player-sessions/src/infrastructure/gateway/battles.rs), `temporary_closed` indicates acknowledgement, `temporary_disconnected` an early disconnect, `reset_timeout` an expired two-second deadline, `return_failed` a reset send failure and `handoff_aborted` an incomplete entry. |
| [`input.bot.display_name_bytes`](../bots/bot-quickybaby/src/infrastructure/management.rs), `output.bot.connector_id`, `output.outcome`, `output.reason` | On `bot.register`, QuickyBaby name length in UTF-8 bytes, connector ID on success, and `registered` or `failed`. Failures include a bounded reason. On `bot.connection.closed`, the reason distinguishes shutdown, unexpected EOF and transport failures. |
| [`input.active_sessions`](../bots/bot-quickybaby/src/infrastructure/session.rs), `input.encrypted_login`, `output.outcome` | On `bot.connect`, the number of running client tasks before admission, whether a public key was supplied and the startup result (`started`, `duplicate`, `capacity` or `invalid_assignment`). The `bot.participant` task records encryption and ends with `closed` or `failed`. |

### Mercury client and controller

| Attributes | Emission and meaning |
| --- | --- |
| [`input.stationary`](../bots/wot-client/src/application.rs), `input.native_stream`, `input.encrypted_login`, `input.battle.id`, `input.entity_id`, `output.outcome` | On `client.session`, whether the client is stationary, exposes full native bundles or uses an encrypted login. Arena entry adds the battle and vehicle entity IDs. Outcomes are `finished`, `cancelled`, `controller_closed` or `failed`. |
| [`input.stage`, `server.address`, `server.port`](../bots/wot-client/src/infrastructure/connection.rs) | Each `client.handshake` identifies the stage (`login_app` or `base_app`), destination IP and UDP port number. |
| [`output.attempts`, `output.response_code`, `output.outcome`](../bots/wot-client/src/infrastructure/connection.rs) | On `client.handshake`, number of request attempts started (0–5), numeric LoginApp code when decoded, and `accepted`, `rejected`, `timeout`, `invalid_reply`, `failed` or `cancelled`. A timeout means five waits of 1,200 ms expired. |
| [`input.battle.id`](../bots/bot-quickybaby/src/infrastructure/arena.rs), `input.entity_id`, `input.request_id`, `input.command.kind`, `output.outcome` | On `bot.command.send`, the arena, vehicle, local request sequence, action and queue outcome (`queued`, `queue_full` or `queue_closed`). Camera actions include `bind_camera`, `move_camera` and `arcade_camera`. The sequence stays local to the controller. |
| [`input.battle.id`](../bots/wot-client/src/infrastructure/controls.rs), `input.entity_id`, `input.avatar.id`, `input.arena.tick`, `input.method`, `input.vehicle.setting`, `input.messenger.action`, `input.request_id`, `output.outcome` | On `client.command`, the arena, vehicle and Avatar entity IDs, the latest 100 ms tick and the primary native method or engine element name when encoding starts. Setting changes add the numeric setting ID. Chat adds the action code and request ID. An oversized message or engine body reports `payload_too_large` without sending. `sent` indicates a successful local send. Encoding or transport failures report `failed`. |
| [`input.kill_cam.enabled`, `input.command_id`, `input.request_id`, `input.vehicle_type_id`, `input.season`](../bots/wot-client/src/infrastructure/controls.rs) | `client.command` for a single action or `client.command.encode` for a group member records the boolean kill cam preference or the season confirmation's command (121), request ID, compact vehicle type and season code (1 winter, 2 summer or 4 desert). |
| [`input.command.count`](../bots/wot-client/src/infrastructure/controls.rs), `input.reliable` | On `client.command`, the number of logical actions and the Mercury delivery mode. Explicit groups record `input.method=bundle`. The send outcome covers the entire group. |
| [`input.command.index`](../bots/wot-client/src/infrastructure/controls.rs), `input.method`, `input.vehicle.setting`, `input.messenger.action`, `input.request_id`, `output.outcome` | On each `client.command.encode` child of an explicit group, the zero-based action index and the same method and numeric fields as for a single command. Outcomes are `encoded`, `payload_too_large` or `failed`. |
| [`input.battle.id`](../bots/bot-quickybaby/src/infrastructure/arena.rs), `input.entity_id`, `input.arena.tick`, `input.scenery.fragments.count`, `output.scenery.fragments.count` | On `bot.observe_scenery`, the arena, vehicle, 100 ms tick, count of native object and part pairs in the decoded update and count newly remembered for that seat. |
| [`input.battle.id`](../bots/bot-quickybaby/src/application/mod.rs), `input.entity_id`, `input.arena.tick`, `output.target.entity_id`, `output.outcome` | Arena, vehicle entity ID, 100 ms tick, optional target and decision outcome on a QuickyBaby update. `input.bot.teammates` counts living connector seats on the same team in this arena, with fresh observations and a visible or minimap contact for that ally on the deciding seat. When the seat picks a target, `output.bot.focused_teammates` counts those peers already targeting that vehicle. Mobile bots report `regrouping` when closing on an ally. Artillery reports `holding_artillery` while waiting for a shot. |
| [`input.bot.aim_fixed`](../bots/bot-quickybaby/src/application/mod.rs), `input.bot.gun_locked` | On a QuickyBaby decision, whether the own vehicle's native HUD fixes its aim and whether its Avatar gun lock prevents shooting. The latter is omitted when own-vehicle state is unavailable. |
| [`input.bot.artillery`](../bots/bot-quickybaby/src/application/mod.rs), `output.bot.shot_intent`, `output.shell.compact_descr`, `output.bot.penetration_chance` | On a decision, the seat’s SPG flag. A chosen shot adds its intent (track and damage, track, damage, area or clear cover) and shell compact descriptor. When available, a stock-client armor estimate adds the conditional probability of penetrating the HP-bearing plate along the selected path, from zero to one. |
| [`output.bot.crushing_scenery`](../bots/bot-quickybaby/src/application/mod.rs), `output.bot.cover_fragments` | On a decision, true while driving forward into an intact destructible. For a chosen shot, the number of distinct obstructing fragments along its trajectory, capped at nine (one beyond the shell continuation limit). |
| [`input.vehicle.nation`](../bots/bot-quickybaby/src/infrastructure/armor.rs), `input.vehicle.type_id`, `input.vehicle.chassis_id`, `input.vehicle.turret_id`, `input.vehicle.gun_id`, `output.outcome` | On `bot.load_visible_model`, the catalog IDs of the visible model and components being loaded. The outcome is `loaded` or `unavailable`. |
| [`input.battle.id`](../bots/bot-quickybaby/src/infrastructure/arena.rs), `input.entity_id`, `output.shells.count`, `output.gun_geometry`, `output.outcome` | On `bot.load_ammunition`, the arena and seat that triggered the local equipped-gun lookup. The count covers distinct available shell IDs for which the local gun catalog supplied both a valid range and a ballistic profile. It is zero when the lookup is unavailable. The boolean `output.gun_geometry` reports whether the equipped chassis, turret and gun supplied both a pivot and a muzzle offset. The outcome is `loaded` or `unavailable`. |
| [`input.arena_type_id`](../bots/bot-quickybaby/src/infrastructure/arena.rs), `output.outcome` | Arena type and result on QuickyBaby map loading. |

## Battle lifecycle and equipment

| Field | Meaning |
| --- | --- |
| [`output.properties.count`](../src/battles/src/infrastructure/wire/controls/parked.rs) | Number of changed OwnVehicle HUD properties encoded for a spectator following a parked tank. The span identifies the vehicle and its recipient. |
| [`input.spectator.target_id`](../src/battles/src/infrastructure/controls.rs) | Arena entity ID on a camera selection, focus operation, first-person request or dedicated observer manual camera movement. Zero on a selection requests the player's own vehicle. |
| [`input.spectator.reason`](../src/battles/src/infrastructure/spotting.rs) | Focus trigger, one of `requested`, `observer_ready`, `target_destroyed` or `target_removed`. The focus outcome records selection, rejection or delivery failure. |
| [`input.spectator.first_person`](../src/battles/src/infrastructure/controls.rs) | Requested first-person state on an observer camera toggle. An unavailable target camera returns `camera_unavailable`. |
| [`output.camera_resets.count`](../src/battles/src/infrastructure/observer_camera.rs) | Number of first-person observers returned to follow view during a combat driver's departure. Zero when no first-person viewers followed the driver. |
| [`input.camera.mode`, `input.camera.zoom`](../src/battles/src/infrastructure/controls.rs) | Driver camera mode index and zoom byte from a native camera sample. `output.recipients.count` counts followers queued for a validated sample. |
| [`input.equipment.id`](../src/battles/src/infrastructure/consumables.rs) | Compact item ID within the equipment type, without type or nation bits. Emitted for activation and cooldown completion. |
| [`input.equipment.automatic`](../src/battles/src/infrastructure/consumables.rs) | True for fire-triggered activation. False for a player command. |
| [`output.devices.count`](../src/battles/src/infrastructure/consumables.rs) | Number of modules or crew restored by a successful consumable activation. Extinguishing a fire or clearing only stun records zero. |
| [`output.outcome`](../src/battles/src/infrastructure/consumables.rs) | Activation records `consumable_activated`, `consumable_unavailable`, `consumable_not_ready`, `consumable_no_effect`, `vehicle_unavailable` or `delivery_failed`. The control span records `invalid_equipment_id` and `round_inactive` for pre-activation rejections. |
| [`input.drowning.level`, `input.arena.time_seconds`](../src/battles/src/infrastructure/wire/controls.rs) | Water warning sent to a driver or follower (`safe`, `caution` or `danger`) and arena-relative seconds used as the update's start time. |
| [`input.drowning.seconds`](../src/battles/src/infrastructure/drowning.rs) | Configured seconds of continuous submersion required to destroy the vehicle. `output.outcome` records `surfaced`, `destroyed`, `vehicle_destroyed` or `round_finished`. |
| [`input.attacker.entity_id`](../src/battles/src/infrastructure/vehicle_damage.rs) | Arena entity credited by the roster death update. Self-attributed environmental and abandonment deaths use the victim entity. |
| [`input.damage.reason`](../src/battles/src/infrastructure/vehicle_damage.rs) | Native attack-reason index in the roster death update. |
| [`input.entity_id`, `output.repair_countdowns.cancelled`](../src/battles/src/infrastructure/vehicle_damage.rs) | Destroyed vehicle’s arena entity ID and number of active native repair timers cancelled at death, from zero to four across both tracks, engine and fuel tank. |
| [`input.drowning.active`, `input.fire.active`, `input.stun.active`](../src/battles/src/infrastructure/hazards.rs) | Boolean flags on `battles.clear_vehicle_hazards` indicating which effects were active immediately before cleanup. |
| [`input.recovery.state`](../src/battles/src/infrastructure/hazards.rs) | Previous overturn or recovery state when the vehicle was destroyed. |
| [`output.recipients.count`, `output.delivered.count`](../src/battles/src/infrastructure/hazards.rs) | Entered clients requiring hazard updates and number for which all direct updates were successfully queued. The counts exclude additional mirrored or parked HUD deliveries. |
| [`output.vehicles.count`](../src/battles/src/infrastructure/vehicle_damage.rs) | Living combat vehicles destroyed after the last connected combatant leaves the team. |
| [`output.players.count`](../src/battles/src/infrastructure/mod.rs) | On a departure, the count of sessions still engaged in the arena. |

## Arena messenger

| Fields | Emission and units |
| --- | --- |
| `input.battle.id`, `input.participant.id`, `input.action`, `input.request_id` | Arena, session participant, native action number and request correlation on [Avatar chat handling](../src/battles/src/infrastructure/battle_chat.rs). [Mercury responses](../src/shared-infrastructure/mercury/src/mercury/app/entity.rs) record action and correlation for Account and Avatar messenger methods. |
| `input.chat.channel`, `input.text.bytes`, `output.recipients.count`, `output.outcome` | For a broadcast, the recognized channel and submitted byte count are recorded before the audience and text checks. An invalid channel selector records the byte count alone. After broadcast delivery, the count is the number of successful native enqueues. The outcome records delivery or the rejection reason. Message bodies, history and raw arguments are omitted. [Messenger handler](../src/battles/src/infrastructure/battle_chat.rs) |
| `input.battle.id`, `input.participant.id`, `input.messenger.action`, `input.request_id`, `input.ping.target_id`, `output.recipients.count`, `output.outcome` | [Tactical commands](../src/battles/src/infrastructure/tactical_pings.rs) record the inbound target, action and correlation, the number of native recipients and the validation or delivery result. The target's meaning depends on the action and can be a vehicle, cell, location marker or base identifier. |
| `input.battle.id`, `input.participant.id`, `input.team`, `input.marker.remove`, `output.markers.count` | [Prebattle waypoint delivery](../src/battles/src/infrastructure/prebattle_markers.rs) records the destination arena, seat and team, whether the markers were removed, and how many markers were queued before completion or failure. |

## Post-battle reports

The [account settlement fields](../src/accounts/src/application/garage/battle.rs)
appear with the other Accounts operations above. Delivery uses the same
positive 64-bit `input.arena.id` across contexts. Its low word is the arena
creation time in Unix seconds. `input.battle.id` is the server-local space ID.

| Operation and source | Fields and emission conditions |
| --- | --- |
| [`battles.publish_results`](../src/battles/src/infrastructure/scores.rs) | `input.battle.id`, `input.arena.id` and `input.players.count` identify the frozen roster. `output.battle.winner_team` is the native team or zero for a draw. `output.battle.finish_reason` is the native reason code. `output.battle.duration_seconds` is rounded combat time, zero before combat. `output.battle.damage_hp` and `output.battle.kills` sum damage to enemies in HP and enemies destroyed. `output.outcome` records `queued` or `delivery_failed`. |
| [`player_sessions.queue_battle_results`](../src/player-sessions/src/infrastructure/gateway/battle_results.rs) | `input.battle.id`, `input.arena.id`, `input.players.count` and `output.players.count` count roster entries before selection and reports queued. |
| [`player_sessions.prepare_battle_report`](../src/player-sessions/src/infrastructure/gateway/battle_results.rs) | `input.battle.id`, `input.arena.id`, `input.participant.id` and `user.id` identify the arena, generation and account. `output.outcome` distinguishes `streamed`, `departed`, `failed` during preparation and `delivery_failed` during transport. On a previously committed payout `output.cache_recovery` records `session_refreshed`, `ticket_refreshed`, `reconnect` or `unneeded` after [checking the current garage](../src/player-sessions/src/infrastructure/gateway/account_updates.rs). |
| [`player_sessions.encode_battle_results`](../src/player-sessions/src/infrastructure/gateway/battle_results/codec.rs) | `input.arena.id`, `input.players.count`, `user.id` and `user.name` identify the roster and recipient. `output.bytes` is the compressed report size on success. |
| [`player_sessions.avatar_report`](../src/player-sessions/src/infrastructure/gateway/battle_results.rs) | `input.request_id` is stream 100, `output.bytes` counts compressed bytes and `output.delivery` is `sent` on success. [Avatar confirmation](../src/battles/src/infrastructure/mercury.rs) records `output.outcome=battle_results_received` on the command. |
| [`player_sessions.request_battle_report`](../src/player-sessions/src/infrastructure/gateway/battle_results/notifications.rs) | `input.entity_id`, `user.id` when available and `input.request_id` identify the garage and native Account or chat request. A read or acknowledgement adds `input.arena.id`. A completed service refresh records `output.notifications.count` (new messages queued, 0–10). An empty history yields `empty` and an entirely duplicate batch yields `unchanged`. Other `output.outcome` values are `streamed`, `missing`, `acknowledged`, `unchanged`, `notified`, `busy`, `stale`, `failed` or `delivery_failed`. The [dispatcher](../src/player-sessions/src/infrastructure/gateway/commands.rs) rejects invalid parameters with `invalid_report_request`. |
| [`player_sessions.notify_battle_result`](../src/player-sessions/src/infrastructure/gateway/battle_results/notifications.rs) | `input.request_id` is the chat request or −1 on a live push. `input.entity_id`, `input.arena.id` and `input.bytes` identify the destination, arena and stored summary length in bytes. `output.delivery` distinguishes `sent` and `duplicate`. |

## Random Battle matchmaking

| Fields | Emission and units |
| --- | --- |
| `input.entity_id`, `input.args.count`, `input.inventory_id`, `user.id`, `user.name`, `output.outcome` | Admission records the native Account entity, number of integer arguments, parsed vehicle inventory ID and known garage identity. Outcomes include `enqueued`, `already_queued`, `invalid_arguments`, `player_unavailable`, `map_unavailable`, `queue_full`, a vehicle-readiness rejection or a projection or delivery failure. [Queue admission](../src/player-sessions/src/infrastructure/gateway/random_queue.rs) |
| `user.id`, `input.inventory_id`, `output.outcome` | The wait records the account and selected inventory vehicle. Its terminal outcome is `matched`, `cancelled`, `disconnected`, `handoff_failed`, `preparation_failed` or `delivery_failed`. [Queue lifetime](../src/player-sessions/src/infrastructure/gateway/random_queue.rs) |
| `input.entity_id`, `output.players.count`, `output.outcome` | A queue-info request records the receiving Account entity and the number of humans in its returned snapshot. A dequeue records the receiving entity and `dequeued` or `already_left`. Training Room join and create record `in_random_queue` when they reject a queued player. [Queue commands](../src/player-sessions/src/infrastructure/gateway/random_queue.rs) · [Training Room admission](../src/player-sessions/src/infrastructure/gateway/training.rs) |
| `input.players.count`, `output.players.count`, `output.bots.connector_count`, `output.battle.id`, `output.players.handoff_count`, `output.outcome` | The match counts selected human tickets. Its launch counts eligible humans and reserved controller seats, then records the prepared battle ID and successful human handoffs. Outcomes distinguish `launched`, `launched_partial`, `handoff_failed`, `roster_changed`, `no_ready_players`, `capacity_busy`, `worker_unavailable`, `preparation_failed` and `preparation_rejected`. [Random Battle launch](../src/player-sessions/src/infrastructure/gateway/random_battle.rs) |
| `input.arena_type_id`, `input.round_length.seconds`, `input.players.count`, `input.bots.count`, `output.battle.level`, `output.bots.unavailable_vehicle_count`, `output.outcome` | Roster preparation records map ID, round duration in seconds, and human and bot seats. It reports the highest roster tier on success and the number of distinct unprojectable vehicle candidates removed during selection. The outcome is `prepared` or `unavailable_roster`. [Roster assembly](../src/player-sessions/src/infrastructure/gateway/random_roster.rs) |

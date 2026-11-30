# Bot control

Launch a Training battle with at least one bot through
[Admin → Battles](admin.md#launch-a-training-battle). Each bot starts ready with
its configured tank. Stationary bots participate in physics, damage and team
elimination with idle controls. QuickyBaby bots run the built-in controller
during active play. See the [bot AI settings](battle-mechanics.md#bot-ai).

The live in-process entry point is
[`wot_battles::contract::bots`](../src/battles/src/contract.rs).
[`wot_server_runtime::run_with_bot_control`](../src/server-runtime/src/lib.rs)
supplies a cloneable control handle on startup. List a battle's bot seats with
`BotControl::list(battle_id)` and call `attach(battle_id, bot_id)` to claim one.
The bot ID is its vehicle entity ID in the arena. The battle ID comes from the
admin launch receipt. Battles validates both IDs and allows one controller per
bot. QuickyBaby seats are reserved by the built-in controller and attachment
returns `AlreadyControlled`. Stationary seats are available for external
control. The runtime handle is intended for trusted in-process callers.

## Session messages

| Direction | Message | Behavior |
| --- | --- | --- |
| Controller → Battles | Attach | Claims one bot seat and opens the session. |
| Battles → Controller | `Snapshot` | The first event contains the arena and map resource identifiers, current roster, round phase and deadline, own state, and the bot's current contacts and poses. |
| Controller → Battles | `BotCommand` | Submit driving, world or relative aim, hull-relative gun angles, firing, selecting or queuing ammunition, supported manual reload, gun marker visibility, or leaving the battle. |
| Battles → Controller | `CommandResult` | Echoes the request ID and reports the outcome and processing tick. Request IDs increase within each attachment. A repeated or lower ID receives `stale_request`. A fire result of `fired` acknowledges the shot. The player-visible impact and damage arrive as separate events. |
| Battles → Controller | `State` | Replaces the previous state when the roster, round, own vehicle status or contact view changes. It includes only recipient-visible contact health and minimap information. |
| Battles → Controller | `Poses` | The most recent authoritative own pose, currently visible vehicle poses and enabled server gun marker. Intermediate poses can be coalesced. |
| Battles → Controller | `Combat` | Delivers recipient-visible events such as shot, tracer, hit direction, damage, own device changes and Sixth Sense. |
| Battles → Controller | `BattleEnded` | Delivers the result and closes the stream. If the last human departs and the arena is released early, connected bots receive a technical draw. An explicit leave command delivers its result and then closes that bot's session. |

Drive holds the last accepted input until it is replaced. Queue pressure can
reject a submission synchronously. Once accepted into the worker queue, the
outcome arrives on the stream while the attachment remains active. Ordered
events use a bounded FIFO. If that FIFO fills, Battles detaches the controller
and clears held driving input on the worker. Dropping the session has the same
effect. The tank settles under normal physics. Reattaching to an available bot
starts with a fresh snapshot and a new request ID sequence.

The Rust message types use application data. A future transport adapter can
map them to a gRPC bidirectional stream.

## Map alignment and visibility

Load local map resources using `map_resource`, the arena definition's
geometry resource name, and `map_id`, which identifies the arena and gameplay
variant. Positions use the resource's world coordinate origin and are expressed
in metres as `[x, y, z]`, with `y` up and `x/z` on the ground plane. Angles
are in radians. Hull yaw is zero facing positive `z` and increases toward
positive `x`. Apply hull rotation in Y-X-Z order using yaw, pitch and roll.
Gun angles are relative to the hull. Minimap coordinates use the same
`x/z` axes, rounded to metres as in the native update. The bot uses its own
map resources to locate obstacles.

Battles builds contact lists with the same spotting and minimap projection
used for native players. The roster can identify a seat even when its location
is hidden. When a contact drops out of both contact lists, its former pose
and health are stale. The stream excludes map geometry, colliders and
navigation data.

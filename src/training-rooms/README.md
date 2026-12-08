# Training Rooms

Training Rooms owns hosted lobbies, joining and leaving, invitation eligibility,
team assignment, readiness and entry into a round. Room membership survives a round and the host's
departure closes the room. The context uses an in-memory registry and does not
persist rooms across server restarts. The registry admits each member to one room.
Repeating a join preserves the member’s seat and readiness, including after the
room has consumed the invitation.
A host who repeats creation receives the existing room, and a guest must leave
before hosting or joining a different room.

Player Sessions translates native room commands and supplies the opaque member
keys and payloads used for delivery. It authenticates the live connection,
resolves equipped vehicles through Accounts, and handles handoff and return.
The room authorizes its current host to manage seats, swap teams, change room
settings, invite accounts and remove other members who are outside the arena.
The gateway decodes setting commands and checks map availability. The host
operation validates duration and comment edits and keeps confirmed teams ready
when a setting is rejected or already has the requested value.
The gateway translates entity IDs and delivers the resulting roster, invitation
or removal. A voluntary departure or disconnect follows the registry's leave
operation and closes the room when the host leaves.
Only the host can confirm teams. Each assigned member must have a ready seat,
each team needs a vehicle, and the host must be among the entrants. When both
teams confirm, the room publishes the roster for arena preparation. Changing
settings, assignments or an assigned member’s readiness invalidates it. A team
unlock during preparation also invalidates it. Player Sessions checks the live
sessions and garage revisions again before asking the room to commit entry.
Failed or stale preparations release the confirmations so the host can retry.
Battles prepares and runs the arena. The dashboard can also launch a Training
battle directly through Player Sessions, which uses the Training Rooms duration
bounds and increment for both validation and dashboard options.

| Layer | Responsibilities |
| --- | --- |
| `domain/` | Room settings, membership, invitation limits, roster capacity, team confirmation, preparation invalidation and round entry. |
| `application/` | Allocate room IDs, enforce membership across rooms, and release membership on departure, removal or room closure. |

Clients of the library use its [published contract](src/lib.rs). The
[Player Sessions adapter](../player-sessions/src/infrastructure/gateway/training.rs)
owns wire values, routing and room updates.

| Term | Meaning |
| --- | --- |
| Training Room | A discoverable lobby that holds members and settings between rounds. |
| Host | The player who creates the room and controls its settings and roster. |
| Invitation | Permission issued by a host for an account to join a room. |
| Roster slot | A team assignment or an unassigned position associated with a team. |
| Team confirmation | A host's lock on a team whose assigned members are ready and include a combat vehicle. |

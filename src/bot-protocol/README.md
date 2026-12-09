# Bot protocol

This crate generates Rust client and server types for the published Battles
gRPC contract. Other languages can generate clients from the same
[Protobuf schema](bot.proto).

The server and connectors use the current schema together. Remove obsolete
fields outright. Their field numbers are available for reuse.

The server sends the selected arena type, own vehicle and installed item IDs,
the roster and live observations available to that player. Drawn vehicles
expose their rendered module IDs. Minimap contacts carry position and reported
HP. Enemy artillery impact events carry only horizontal minimap coordinates in metres. The seat also receives its native first-spot and spotting-assist ribbons and the scenery changes it can observe.

Connectors resolve all catalog data from local game resources. The arena ID
selects the map geometry, bounds and spawns. The vehicle, chassis, turret, gun
and shell IDs select the vehicle geometry, gun limits and shell ballistics.
An SPG can send a world-space aim point and native observer zoom byte with
`aim_strategic`. See the [bot control guide](../../docs/bot-control.md).

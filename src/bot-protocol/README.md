# Bot protocol

This crate generates Rust client and server types for the published Battles
gRPC contract. Other languages can generate clients from the same
[Protobuf schema](bot.proto).

The server and connectors use the current schema together. Remove obsolete
fields outright. Their field numbers are available for reuse.

Each seat receives its own loadout, spotted vehicles' rendered model identifiers
and poses, minimap contacts, and the native scenery destruction visible to that
seat. Public appearance identifies only nation, vehicle type, chassis, turret
and gun. The connector uses these observations and its local resource bundle
to choose tactics and ammunition. SPG seats can send a world-space aim point
and a native observer zoom byte with `aim_strategic`.
[Bot control guide](../../docs/bot-control.md)

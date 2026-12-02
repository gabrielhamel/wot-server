# Bot protocol

This crate generates Rust client and server types from
[bot.proto](bot.proto). The schema is the published Battles gRPC wire
contract. Other languages can generate clients from the same schema.
Battles maps the wire types to its own commands and observations at the
transport boundary. A seat can request armor estimates for its current visible enemy and select an equipped shell through the same stream. See the [bot control guide](../../docs/bot-control.md).

For SPG seats, `aim_strategic` carries a world-space gun aim point and a native observer zoom byte.

# Bot protocol

This crate publishes the [management stream](bot.proto) used by Player
Sessions and standalone connectors. It generates Rust gRPC client and server
types. Other languages can generate bindings from the schema.

A connector sends `Register` and receives `Registered`. Each `Connect`
invites one independent Mercury client. A connector can report `ConnectFailed`
and the server can revoke pending work with `Cancel`. Invitations are
short-lived secrets. Never log the full message.

Deployment requires matching controller and server schemas. Use
[Bot control](../../docs/bot-control.md) for the network configuration,
limits, native game protocol and cancellation lifecycle.

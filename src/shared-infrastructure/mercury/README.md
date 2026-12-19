# Mercury

The server and the [headless client](../../../bots/wot-client/) use
`wot-mercury` to encode and decode the same network messages.
[Platform](../) re-exports its API for server crates. The client can depend
directly on Mercury without linking the web server or database adapters.

| Module | Responsibility |
| --- | --- |
| [Transport](src/mercury/net/) | Packet bounds, datagram encryption, fragmentation, sequencing, acknowledgements and retries. |
| [Applications](src/mercury/app/) | LoginApp and BaseApp messages, entity dispatch and typed bindings. `base::element::ClientMethod` serializes a named method against its active Base or Cell table. |
| [Script](src/mercury/script/) | Read entity, component, property and method definitions from [Game Resources](../../resources/). |
| [Client formats](src/client_formats/) | Reusable binary I/O and bounded pickle decoding. |

A **bundle** is an ordered stream of elements carried by one or more
datagrams. A **dispatch table** maps an entity's wire identifiers to
definitions in the selected client bundle. A **channel** maintains one
peer's transport state. Sessions, permissions, arena rules and tactical
decisions belong to callers. After flushing a final reliable bundle, a caller
can use `base::App::has_pending_reliable` to wait for acknowledgements on
that specific session before releasing the channel.

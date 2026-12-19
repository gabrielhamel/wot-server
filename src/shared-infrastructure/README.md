# Platform

The `wot-platform` library publishes HTTP and tracing APIs. It re-exports
[`wot-mercury`](mercury/) so the server and headless clients share one
implementation of the game protocol and client formats.

Platform is the shared technical boundary. It supplies tracing and
client-format codecs and Mercury transport without depending on runtime domain contexts. Contexts
own their protocol policy, SQL, and trace semantics. Server composition selects
and configures the telemetry exporters. Player Sessions and Battles bind the
same native messenger argument dictionary on their Account and Avatar proxies.
The codec preserves the bytes of its two string fields so ordinary text,
compressed histories and packed map positions round-trip exactly.
[Messenger wire representation](mercury/src/mercury/app/messenger.rs)

| Layer | Responsibility |
| --- | --- |
| [Mercury](mercury/) | Bounded UDP framing, reliability, encryption, entity dispatch and LoginApp/BaseApp transport shared by Player Sessions and Battles. The ABI builder consumes ordered definitions and component metadata from [Game Resources](../resources/). Adapters register supported cell methods by entity, name and argument types. BaseApp validates them at startup and decodes only registered methods. |
| `infrastructure/http.rs` | Serve HTTP/1 with a bounded connection count and connection lifetime for the shared web listener. An authenticated handler can request a single 90-second response window. |
| `infrastructure/observability.rs` | Trace PostgreSQL operations for their owning context and propagate spans into blocking work. |
| [Telemetry](telemetry/) | Share OTLP traces, logs, metrics and W3C trace context between the server and standalone connectors. |
| `infrastructure/web/` | Typed request transport, browser exception observers, Web OpenTelemetry export and trace propagation. |
| `presentation/web/` | Shared theme for the admin and Store browser views. |
| [Client formats](mercury/src/client_formats/README.md) | Handle common Packed XML, Python pickle, and binary I/O used by Accounts and Player Sessions. |

| Term | Meaning |
| --- | --- |
| Database trace adapter | Span wrapper for SQL statements and transaction boundaries with the caller's context label. |
| Codec | Reusable implementation of a file or payload format. |

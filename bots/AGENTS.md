# Bot connectors

Each production connector has its own Cargo crate and README under `bots/`.
Apply the repository's Rust safety, Clean Architecture, documentation, and
telemetry requirements. Put behavior and decisions in the domain, per-seat
orchestration in the application, and resource, transport, configuration and
telemetry adapters in infrastructure. Treat behavior settings as connector
configuration. Use the shared bot protocol for registration and session assignment.
Route all gameplay through `wot-client` and the standard Mercury connection.
Use received game packets and local resources to construct controller inputs.
Keep live state isolated by arena and participant.

Export traces, logs and metrics through OTLP under a distinct service name.
Preserve trace context through management messages and local queues. Keep the
native Mercury packet format unchanged. Bound work and cardinality.
Use allowlisted identifiers on spans and bounded enums on metrics. Keep payloads
and credentials out of telemetry. Verify assignment, gameplay delivery and
relevant failures through the connector’s normal entry point.

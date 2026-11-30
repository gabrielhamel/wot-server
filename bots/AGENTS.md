# Bot connectors

Each production connector has its own Cargo crate and README under `bots/`.
Apply the repository's Rust safety, Clean Architecture, documentation, and
telemetry requirements. Put behavior and decisions in the domain, per-seat
orchestration in the application, and resource, transport, configuration and
telemetry adapters in infrastructure. Treat behavior settings as connector
configuration. Use published server contracts and the shared bot protocol.

Export traces, logs and metrics through OTLP under a distinct service name.
Preserve trace context through transport and queues. Bound work and cardinality.
Use allowlisted identifiers on spans and bounded enums on metrics. Keep payloads
and credentials out of telemetry. Verify successful and rejected commands
through the connector's normal entry point.

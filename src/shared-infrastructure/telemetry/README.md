# Telemetry

`wot-telemetry` supplies the OpenTelemetry exporters and W3C trace context
helpers used by the server and standalone bots. Each process owns its
subscriber, service name and instrumentation.

| Module | Responsibility |
| --- | --- |
| [OTLP](src/otlp.rs) | Configure HTTP exporters for traces, logs and metrics, attach the service and game versions, and flush the providers on shutdown. |
| [Trace context](src/trace_context.rs) | Inject a span's W3C `traceparent` and restore a valid sampled parent received from another process. |

Set `OTEL_EXPORTER_OTLP_ENDPOINT` to enable export. See the [server telemetry
guide](../../../docs/telemetry.md) for the application spans and metrics.

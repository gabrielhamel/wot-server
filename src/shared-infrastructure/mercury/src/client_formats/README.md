# Client formats

Shared infrastructure for Player Sessions and Accounts. It re-exports the Resources Packed XML and gettext codecs and
handles the Python pickle values carried in Account messages and compressed
garage caches. The [bundle reader](../../../../resources/README.md) supplies
decoded definitions.

| Module | Responsibility |
| --- | --- |
| [Packed XML](../../../../resources/src/pxml/) | Decode typed values and nested elements from resource definitions. |
| `pickle/` | Encode server payloads and decode bounded pickle data without executing it. |
| `util/` | Binary read/write primitives and wire diagnostics. |

Mercury owns the shared script ABI and packet framing. Player Sessions owns
admission policy. Accounts owns the garage cache projection. The shared codecs are independent of both contexts and their domain
models. See [third-party notices](../../../../../THIRD_PARTY_NOTICES.md) for provenance.

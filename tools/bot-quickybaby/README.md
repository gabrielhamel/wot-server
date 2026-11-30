# QuickyBaby

QuickyBaby is a standalone gRPC bot connector. It registers one display name
and maintains independent pursuit, navigation and aiming state for every
assigned tank. It loads terrain and static scenery from the same extracted
resource bundle used by the server.

```sh
cargo run --locked -p bot-quickybaby -- --resource-dir /path/to/resources
```

Select **QuickyBaby** under **Behavior** in Admin → Battles. Use `--endpoint`
to connect to a different server, or `--name` to change the dropdown label.
See the [bot control guide](../../docs/bot-control.md) for the stream contract
and the [Bot AI settings](../../docs/battle-mechanics.md#bot-ai) for tuning.

The server release workflow publishes the ARM64 container as
`ghcr.io/gabrielhamel/wot-server:bot-quickybaby-latest` and an immutable release
alias prefixed with `bot-quickybaby-`. The container carries the resource bundle
used to verify the server release. Set `--endpoint` to reach the server from
inside the container.

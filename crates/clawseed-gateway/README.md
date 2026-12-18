# clawseed-gateway

HTTP/WebSocket gateway for the [ClawSeed](https://github.com/lzx1413/clawseed) agent runtime.

Exposes REST and WebSocket endpoints, session persistence, authentication/pairing, and the remote tool bridge on top of `clawseed-agent`.

```toml
[dependencies]
clawseed-gateway = "0.7"
```

Start the server with `run_gateway(host, port, config, external_event_tx)` or embed the router in an existing `axum` application. See the [gateway documentation](https://github.com/lzx1413/clawseed/tree/main/docs/en/modules/gateway.md) for API and protocol details.

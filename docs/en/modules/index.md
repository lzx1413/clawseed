# Modules

ClawSeed is organized as a Cargo workspace of crates with clean dependency flow.

| Crate | Role |
|-------|------|
| [clawseed-api](api.md) | Core trait definitions only |
| [clawseed-agent](agent.md) | Agent loop, hooks, dispatch, runtime assembly |
| [clawseed-tools](tools.md) | 25+ built-in tool implementations |
| [clawseed-providers](providers.md) | LLM provider implementations |
| [clawseed-memory](memory.md) | SQLite-backed memory + vector search |
| [clawseed-config](config.md) | TOML config schema and loading |
| [clawseed-gateway](gateway.md) | Axum HTTP/WS server + remote tool bridge |

Cross-module topic: [Media (media v2)](media.md) — content-addressed storage and opaque identity, the media HTTP API, message references and model projection, `media_read`, presentation v2, the plugin media contract, workspace snapshots and collection.

Cross-module topic: [Workspaces and path policy](workspaces.md) — anchor vs session cwd, runtime filesystem layout, the workspace registry and API, session binding and deletion, external storage roots and Linux mounts.

Cross-module rule: [Platform adapters](platform.md) — platform-neutral protocols/traits, adapter boundaries, and current/planned platform-specific modules.

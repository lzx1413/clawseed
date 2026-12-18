# clawseed-agent

Core agent loop, tool dispatch, hook pipeline, security policy, and cron engine for the [ClawSeed](https://github.com/lzx1413/clawseed) runtime.

```toml
[dependencies]
clawseed-agent = "0.7"
```

Build an agent with `Agent::builder()` and inject custom providers, tools, memory, and observers, or assemble it from configuration with `Agent::from_config()`.

See the [agent documentation](https://github.com/lzx1413/clawseed/tree/main/docs/en/modules/agent.md) and [architecture overview](https://github.com/lzx1413/clawseed/tree/main/docs/en/architecture.md) for details.

# clawseed-api

Core traits and shared types for the [ClawSeed](https://github.com/lzx1413/clawseed) agent runtime.

This crate contains no implementations: only the extension points (`Provider`, `Tool`, `Hook`, `Memory`, `ToolRegistry`) and the shared message/tool types used across the other ClawSeed crates.

```toml
[dependencies]
clawseed-api = "0.7"
```

See the [ClawSeed documentation](https://github.com/lzx1413/clawseed/tree/main/docs/en) for architecture details and extension tutorials.

# clawseed-memory

Memory storage, retrieval, consolidation, and optional local ONNX embedding support for the [ClawSeed](https://github.com/lzx1413/clawseed) agent runtime.

```toml
[dependencies]
clawseed-memory = "0.7"
```

The default build uses SQLite storage. Enable the `local-embedding` feature for local ONNX embeddings (requires an ONNX Runtime dynamic library at runtime).

See the [memory documentation](https://github.com/lzx1413/clawseed/tree/main/docs/en/modules/memory.md) for details.

---
description: Open-source Rust runtime for Android AI agents and the Windows ACP v1 agent backend for dsh-Go desktop, with on-device execution, personas, user profiles, speech output, and cross-app tools through CETP.
---

# ClawSeed: Rust Mobile AI Agent Runtime

ClawSeed is an open-source Rust AI agent runtime for Android, mobile, and edge
devices. It combines a complete on-device Android app with personas, a structured
user profile, speech output, and tools supplied by the device or other apps.

![ClawSeed running on a laptop and an Android phone](../assets/clawseed-prev.jpeg){ width="720" }

## Download

[Download the latest ClawSeed release](https://github.com/lzx1413/clawseed/releases/latest){ .md-button .md-button--primary }

Open the release page and download the Android `.apk` asset for your device. All
published versions and release notes are available on the
[GitHub Releases page](https://github.com/lzx1413/clawseed/releases).

Windows desktop users can download the per-user `ClawSeed-Setup-<version>-x64.exe`
installer or portable ZIP from `windows-v*` releases to run ClawSeed as an ACP v1
stdio agent backend for [dsh-Go](https://github.com/ccch1mneyyy/dsh-Go). See the
[ACP agent guide](acp-agent.md).

## A Complete Mobile Agent Stack

ClawSeed is a **runtime, not an application**. It provides crates with stable traits; applications compose them.

- **On-device Android runtime**: The Rust gateway, agent loop, memory, and tool system run on the phone
- **dsh-Go desktop ACP agent**: Windows x64 `clawseed acp` stdio backend that uses dsh-Go model channels and supports session resume, permissions, images, and streaming tool progress
- **Personas**: Create focused assistants with their own Soul, model and thinking settings, private memory, tool access, and skills
- **Structured user profile**: Learn durable preferences after successful turns while preserving manual edits and filtering sensitive data
- **Speech output**: Read completed AI replies aloud with Android Text-to-Speech and per-chat playback controls
- **Cross-app tools**: Discover tools exposed by other Android apps through CETP and use them in the same agent loop
- **Built-in capabilities**: 25+ tools, on-demand skills, scheduled tasks, hybrid memory, and extended thinking
- **Provider choice**: Anthropic, Gemini, Bedrock, OpenAI-compatible, DeepSeek, Ollama, Groq, and more
- **Security controls**: Autonomy levels, command allowlists, path guards, approval hooks, and rate limiting

## Android Apps Become Agent Tools

ClawSeed is the unified AI interaction layer on the phone. A compatible Android
app can expose focused capabilities through the ClawSeed External Tool Protocol
(CETP); ClawSeed discovers those tools and presents them to the model alongside
its built-in and device tools.

```text
User -> ClawSeed persona -> CETP tool call -> Android app -> structured result -> answer
```

[Jiucaihua](https://github.com/lzx1413/jiucaihua-android) is a working integration.
ClawSeed can combine its portfolio, holdings, market quotes, K-line data, news,
transactions, and performance tools in one conversation. See the
[Jiucaihua integration guide](integrations/jiucaihua.md) for setup, example prompts,
and the boundary between read-only CETP v1 tools and alert-management extensions.

## Quick Links

- [Architecture Overview](architecture.md) — understand the crate structure and design principles
- [Build and Test](build-and-test.md) — get started with building the project
- [Modules](modules/index.md) — dive into each crate's internals
- [Workspaces and path policy](modules/workspaces.md) — anchor vs session cwd, runtime filesystem layout, registry and API, session binding and deletion, external storage roots
- [Media (media v2)](modules/media.md) — content-addressed storage, opaque identity, media API, presentation v2 and plugin media contract
- [Tutorials](tutorials/index.md) — hands-on guides for extending ClawSeed
- [Android Demo](android-demo.md) — run the full agent stack on-device
- [ACP Agent for dsh-Go Desktop](acp-agent.md) — run ClawSeed as a Windows x64 ACP v1 stdio agent backend
- [CETP v1](external-tool-protocol.md) / [experimental v2 specification](external-tool-protocol-v2.md) — Android cross-app tool protocol
- [Jiucaihua Integration](integrations/jiucaihua.md) — use investment data from another Android app through CETP
- [Download Releases](https://github.com/lzx1413/clawseed/releases) — get the latest Android APK and release notes

## Architecture

```
clawseed-api (traits only, no impls) — depended on by every crate
  ← clawseed-config (TOML config)
  ← clawseed-providers (LLM backends; also depends on config)
  ← clawseed-memory (SQLite + vector/keyword search; also depends on config)
  ← clawseed-tools (25+ built-in tools; also depends on config + memory)
  ← clawseed-agent (orchestration + runtime assembly; depends on config/providers/memory/tools)
    ← clawseed-gateway (Axum HTTP/WS server, remote tool bridge; depends on all six crates)
    ← clawseed-acp (ACP v1 stdio agent backend for dsh-Go desktop; depends on api/agent/config/tools)
      ← clawseed (CLI binary; also depends on gateway/agent/config/api and optional acp)

clients/android (Kotlin/Compose demo app)
```

- [Offline Linux, Node.js and Python on Android](android-linux-runtime.md)

<p align="center">
  <img src="assets/clawseed.png" alt="ClawSeed" width="240" />
</p>

<p align="center">
  <strong>An on-device Android AI agent powered by Rust.</strong>
</p>

<p align="center">
  <a href="https://github.com/lzx1413/clawseed/releases/latest"><strong>Download the latest Android APK</strong></a>
</p>

<p align="center">
  <a href="LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20OR%20Apache%202.0-blue.svg" alt="License" /></a>
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/rust-edition%202024-orange?logo=rust" alt="Rust Edition 2024" /></a>
  <a href="https://github.com/lzx1413/clawseed/actions/workflows/ci.yml"><img src="https://github.com/lzx1413/clawseed/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <strong>English</strong> | <a href="README_zh.md">中文</a>
</p>

<p align="center">
  <img src="docs/assets/clawseed-prev.jpeg" alt="ClawSeed running on a laptop and an Android phone" width="720" />
</p>

---

ClawSeed is an AI agent app that runs on your Android phone. The gateway, agent loop, memory, and tools execute on-device; your data leaves the phone only for the LLM provider you choose, model downloads, and the backups or updates you opt into. Install the APK, pick a provider, and start chatting — no server required.

The same Rust runtime also ships as a Windows x64 **ACP v1 stdio agent backend for [dsh-Go](https://github.com/ccch1mneyyy/dsh-Go) desktop**. dsh-Go launches `clawseed acp` and can use the model channels configured in dsh-Go directly — see the [ACP agent guide](docs/en/acp-agent.md).

## Features

- **dsh-Go desktop ACP agent** — Windows x64 `clawseed acp` stdio backend with session resume, permissions, images, streaming tool progress, model/thought-level config, and dsh-Go model-channel environment integration
- **Streaming chat with rich media** — content-addressed media for images, audio, video, and documents (PDF, DOCX, Markdown, text, CSV), with streamed uploads, resumable reads, LaTeX, Markdown, tables, and code highlighting
- **Personas** — focused assistants with their own personality, model, thinking mode, memory, tools, skills, plugin admission, and a generated workspace
- **Skills** — reusable multi-step workflows loaded on demand, permission-scoped, and kept active across context compaction
- **Memory that accumulates** — conversation memory, a structured user profile, and knowledge-graph memory across sessions
- **Scheduled tasks & voice** — repeatable scheduled prompts (daily / weekday / once) and optional text-to-speech playback
- **Cross-app tools** — capabilities exposed by other Android apps through CETP, such as Jiucaihua portfolio and market data
- **On-device & Linux tools** — device info and location built in; an optional arm64 or x86_64 Linux runtime runs Python/Node.js plugins and CLI tools, with plugin hot-reload and per-call file staging
- **Multiple workspaces** — each persona and session binds to a project directory while memory, skills and personality stay in one anchor; workspace backup/restore and optional shared-storage access on Android
- **Provider freedom** — presets for DeepSeek, Qwen, OpenAI-compatible APIs, Anthropic, Ollama, OpenCode, and more, plus custom channels with ChatGPT sign-in
- **Thinking & control** — collapsible extended-thinking cards, a context-pressure ring with usage details, one-tap regenerate, session management, and a two-pane tablet layout
- **Themes & feel** — light, dark, and OLED modes, six accent presets with a custom hue picker, and optional haptic feedback

## Get started

1. [Download the latest APK](https://github.com/lzx1413/clawseed/releases/latest) and install it on your Android device.
2. Open the app and configure a provider and model in Settings.
3. Start a conversation; attach files, create personas, or schedule prompts as needed.

Setup details: [Android guide](docs/en/android-demo.md) · [Media and attachments](docs/en/android-file-attachments.md) · [All releases](https://github.com/lzx1413/clawseed/releases)

### Windows desktop agent for dsh-Go

Download the `ClawSeed-Setup-<version>-x64.exe` installer or portable ZIP from the [Windows releases](https://github.com/lzx1413/clawseed/releases?q=windows-v), add ClawSeed as a Custom ACP Agent in dsh-Go with Command `clawseed` and Args `acp`, then bind a dsh-Go model channel. Setup installs per-user, adds `clawseed` to your `PATH`, and never overwrites an existing config. See the [ACP agent guide](docs/en/acp-agent.md) for model-channel precedence, configuration, and troubleshooting.

## News

- **ClawSeed Android 2.4.8** — hardened the agent turn loop against stream errors, cancellation races, truncated tool calls and tool-iteration overruns; made the system prompt byte-stable for provider prompt caching by moving user profile, stable memory references, skill index and active skill instructions into append-only, section-delta context with resume deduplication; reduced context growth and kept internal context blocks out of Android chat bubbles, on Rust runtime 0.7.8. [Release notes](CHANGELOG.md)

Older releases: [CHANGELOG](CHANGELOG.md) · [GitHub Releases](https://github.com/lzx1413/clawseed/releases)

## The Rust runtime underneath

The app is built on ClawSeed's open-source Rust agent runtime: a static, auditable core (agent loop, providers, memory, personas, hooks, approvals, tool registry) plus a dynamic extension layer (Linux plugins, CETP app tools, WebSocket remote tools) that can be discovered, loaded, and permissioned without recompiling the core. The same crates can power a CLI, a bot, a server-side agent whose mobile clients register device tools over WebSocket, or the Windows ACP agent backend for dsh-Go desktop.

- [Architecture overview](docs/en/architecture.md) · [Build and test](docs/en/build-and-test.md) · [Module reference](docs/en/modules/index.md)
- [ACP agent for dsh-Go desktop](docs/en/acp-agent.md) · [Remote tool calls](docs/en/remote-tool-call.md) · [Android client](clients/android/README.md) · [Tutorials](docs/en/tutorials/index.md)
- [Workspaces and path policy](docs/en/modules/workspaces.md) — session working directories, the workspace registry, deletion semantics and external storage roots

ClawSeed's trait-based architecture is derived from [ZeroClaw](https://github.com/zeroclaw-labs/zeroclaw), with a runtime-not-application positioning and a full Android app on top.

## License

Dual-licensed: [MIT](LICENSE-MIT) OR [Apache 2.0](LICENSE-APACHE). You may choose either.

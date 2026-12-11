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

ClawSeed is an AI agent app that runs on your Android phone. The gateway, agent loop, memory, and tools execute on-device; only the LLM provider you choose is reached over the network. Install the APK, pick a provider, and start chatting — no server required.

## Features

- **Streaming chat with attachments** — Markdown rendering plus image, PDF, DOCX, Markdown, text, and CSV files in the conversation
- **Personas** — focused assistants with their own personality, model, thinking mode, memory, tools, and skills
- **Memory that accumulates** — conversation memory, a structured user profile, and knowledge-graph memory across sessions
- **Scheduled tasks & voice** — repeatable scheduled prompts (daily / weekday / once) and optional text-to-speech playback
- **Cross-app tools** — capabilities exposed by other Android apps through CETP, such as Jiucaihua portfolio and market data
- **On-device & Linux tools** — device info and location built in; an optional arm64 Linux runtime runs Python/Node.js plugins and CLI tools
- **Multiple workspaces** — bind each session to a project directory while memory, skills and personality stay in one anchor; optional shared-storage access on Android
- **Provider freedom** — presets for DeepSeek, Qwen, OpenAI-compatible APIs, Anthropic, Ollama, and more, plus custom channels with ChatGPT sign-in
- **Thinking & control** — collapsible extended-thinking cards, one-tap regenerate, session management, and token usage metrics
- **Themes** — light, dark, and OLED modes

## Get started

1. [Download the latest APK](https://github.com/lzx1413/clawseed/releases/latest) and install it on your Android device.
2. Open the app and configure a provider and model in Settings.
3. Start a conversation; attach files, create personas, or schedule prompts as needed.

Setup details: [Android guide](docs/en/android-demo.md) · [Supported attachments](docs/en/android-file-attachments.md) · [All releases](https://github.com/lzx1413/clawseed/releases)

## News

- **ClawSeed Android 2.4.0** — the embedding model is no longer bundled; the app downloads it in-app with checksum verification and resume support. Adds knowledge-graph memory, custom model channels with ChatGPT sign-in, and unified reasoning-effort controls on Rust runtime 0.7.0. [Release notes](CHANGELOG.md)

Older releases: [CHANGELOG](CHANGELOG.md) · [GitHub Releases](https://github.com/lzx1413/clawseed/releases)

## The Rust runtime underneath

The app is built on ClawSeed's open-source Rust agent runtime: a static, auditable core (agent loop, providers, memory, personas, hooks, approvals, tool registry) plus a dynamic extension layer (Linux plugins, CETP app tools, WebSocket remote tools) that can be discovered, loaded, and permissioned without recompiling the core. The same crates can power a CLI, a bot, or a server-side agent whose mobile clients register device tools over WebSocket.

- [Architecture overview](docs/en/architecture.md) · [Build and test](docs/en/build-and-test.md) · [Module reference](docs/en/modules/index.md)
- [Remote tool calls](docs/en/remote-tool-call.md) · [Android client](clients/android/README.md) · [Tutorials](docs/en/tutorials/index.md)
- [Workspaces and path policy](docs/en/modules/workspaces.md) — session working directories, the workspace registry, deletion semantics and external storage roots

ClawSeed's trait-based architecture is derived from [ZeroClaw](https://github.com/zeroclaw-labs/zeroclaw), with a runtime-not-application positioning and a full Android app on top.

## License

Dual-licensed: [MIT](LICENSE-MIT) OR [Apache 2.0](LICENSE-APACHE). You may choose either.

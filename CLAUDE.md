# CLAUDE.md

This file is the short operating guide for Claude Code in this repository. Keep detailed architecture and module documentation in `docs/`; use this file only for commands, conventions, and pointers.

## Priority Rules

- Start every user-facing reply with `Developer`.
- Before starting development work, write a short plan and ask the user to confirm it. Do not begin implementation until the user confirms.
- If unclear or risky details appear during development, stop and ask the user before proceeding.
- Use detailed Angular-style commit messages: `type(scope): subject`. Include a commit body for non-trivial changes explaining what changed, why it changed, and how it was verified.
- Commit directly on the current branch. Do not create a new branch automatically unless the user explicitly asks for one.
- Every code change that can affect the provider-visible prompt must evaluate two costs before implementation and report them in the commit body / verification: **does it increase context token consumption?** and **does it reduce prompt-cache hit rate?** Prefer designs that add zero/minimal tokens and preserve the append-only prefix.

## Context Budget & Prompt Cache Invariants

Provider prompt-cache hits (automatic prefix cache on OpenAI/DeepSeek-compatible APIs, explicit `cache_control` on Anthropic/Bedrock) and bounded model context are core performance requirements. Treat the provider-visible prompt prefix as **append-only** and keep model-visible token growth bounded; never trade either away for convenience.

### Prompt cache

- **System prompt must stay byte-stable** across turns, tool rounds, background learning, session resume, and gateway restarts. Do not add timestamps, user profile, stable Core-memory references, active skills, skill index, or other per-session/mutable data to the system prompt.
- **Inject dynamic context only into the newest user message** (or append a new tail message) when it changes, as `agent/turn.rs::inject_turn_context()` does. Never rewrite old user/assistant messages or `history[0]` to refresh dynamic state.
- **Do not call `rebuild_system_prompt()` on mutable state changes** (profile/memory refresh, skill activation/deactivation, learning). System prompt rebuilding is reserved for truly static configuration/persona changes or explicit session reset.
- Tool call results and structured history are the append point for dynamic instructions (e.g. activated skill content goes in the `Skill` tool result, not the system prompt). Keep message serialization deterministic; do not drop/reorder earlier tool-call/result messages between requests.
- **Resume must reproduce the same bytes**: persist enriched user content and assistant content exactly as sent to the provider; keep system prompt independent of volatile state; preserve structured tool history rather than reconstructing a lossy transcript. Do not let a resume make historical messages byte-different from the live session.
- Tool definitions/tool lists are part of the cached prefix. Keep them deterministic and ordered; treat any runtime tool-set change (plugins/remote tools) as a deliberate cache-invalidating event, not a per-turn behavior.
- Context compaction/trimming is the only intentional prefix rewrite: keep boundaries deterministic, avoid repeated re-compaction/moving summaries, and preserve the summary request-only view identically on resume.

### Context consumption

- Treat model-visible context (system prompt + messages + tool results + injected context) as a bounded budget. Every feature that adds to it must state its **steady-state cost, per-change cost, and resume cost** in tokens.
- Never duplicate content across the system prompt, user messages, tool results, or repeated turns. Inject large/reference data (skill index, profiles, memory references, schemas) once, and inject only references/keys unless full content is explicitly needed.
- Dynamic context must be **section-aware and delta-injected**: track per-section hashes/markers (profile, stable memory refs, skills, etc.) and append only the changed section in `[Context update]` form. Do not re-inject a full snapshot when one section changes.
- Persist per-section markers in enriched history and hydrate them on resume so unchanged context is never injected again after reconnect/restart. Every new dynamic section needs the same delta + resume-dedup handling.
- Avoid unbounded accumulation in history: because old snapshots/deltas cannot be deleted without breaking prefix cache, control growth at the source (smaller deltas, fewer emissions, dedupe, lazy loading). Context compaction is a safety net, not a substitute for designing bounded context.
- Whenever adding a runtime-injected block, define its exact delimiter/format and update both prompt assembly and Android `stripEnrichmentPrefixes()` so internal context never leaks into user-facing chat bubbles.

### Required verification for prompt/history changes

Any feature touching prompts, history, memory/profile injection, skills, tools, compaction, or session resume must include regression coverage and verification for both axes:

- **Cache**: verify `system_sha` is unchanged across turns + resume and previous request messages remain an exact prefix; check `cache_hit_ratio` / `cached_input_tokens` from `TurnEvent::Metrics`.
- **Context**: verify unchanged turns add no extra injected block, a single section change emits only that section's delta (not a full snapshot), and resume does not re-inject an unchanged snapshot. See `agent/tests.rs::dynamic_context_uses_section_deltas_and_resume_marker_dedup` and the emulator/mock-provider metrics workflow (compare `input_tokens`, `cached_tokens`, `common_prefix_messages`, `last_user_len`, context marker kind).

## Common Commands

```bash
cargo build                          # Debug build
cargo build --release                # Optimized release build
cargo check                          # Fast workspace type-check
cargo clippy                         # Lint
cargo test                           # All tests
cargo test -p clawseed-agent         # Single crate
cargo test --test agent_integration  # Single integration test target
cargo fmt                            # Format
./tools/ci-local.sh                  # Pre-commit local CI
```

Run the gateway:

```bash
./target/release/clawseed gateway --host 0.0.0.0 --port 3000
```

Run local interactive chat:

```bash
./target/release/clawseed chat
./target/release/clawseed chat --model gpt-4o --temperature 0.5
./target/release/clawseed chat --system-prompt "You are..."
```

Android demo:

```bash
./tools/build-clawseed-android.sh aarch64 build
cd clients/android && ./gradlew assembleDebug
adb install -r app/build/outputs/apk/debug/app-debug.apk
```

## Project Facts

- Rust edition 2024, minimum Rust version 1.95.
- Config defaults to `~/.clawseed/clawseed.toml`; workspace defaults to `~/.clawseed/workspace/`.
- Workspace crates: `clawseed-api`, `clawseed-agent`, `clawseed-tools`, `clawseed-providers`, `clawseed-memory`, `clawseed-config`, `clawseed-gateway`, `clawseed-acp`, `clawseed`.
- Android client lives in `clients/android/`.
- Release profile uses fat LTO, `codegen-units = 1`, `strip = true`, `panic = "abort"`.

## Where To Read

- Overview and quick start: `README.md` / `README_zh.md`
- Architecture and runtime init chain: `docs/en/architecture.md` / `docs/zh/architecture.md`
- Build, test, Android cross-compilation: `docs/en/build-and-test.md` / `docs/zh/build-and-test.md`
- Module docs:
  - Agent: `docs/en/modules/agent.md` / `docs/zh/modules/agent.md`
  - API traits: `docs/en/modules/api.md` / `docs/zh/modules/api.md`
  - Config: `docs/en/modules/config.md` / `docs/zh/modules/config.md`
  - Gateway: `docs/en/modules/gateway.md` / `docs/zh/modules/gateway.md`
  - Memory: `docs/en/modules/memory.md` / `docs/zh/modules/memory.md`
  - Providers: `docs/en/modules/providers.md` / `docs/zh/modules/providers.md`
  - Tools: `docs/en/modules/tools.md` / `docs/zh/modules/tools.md`
- Remote tools: `docs/en/remote-tool-call.md` / `docs/zh/remote-tool-call.md`
- CETP external tool protocol: `docs/en/external-tool-protocol.md` / `docs/zh/external-tool-protocol.md`
- Android demo architecture: `docs/en/android-demo.md` / `docs/zh/android-demo.md`
- Skills: `docs/en/skills.md` / `docs/zh/skills.md`

## Architecture Notes

- ClawSeed is a Rust AI agent runtime with trait-based extension points.
- Runtime dependency flow is one-way: `clawseed-api <- agent <- tools/providers/memory <- gateway <- binary`.
- `Agent::from_config_with_registry()` is used for CLI/embedded assembly and creates provider, memory, tools, hooks, and dispatcher from config.
- `Agent::from_config_with_shared_components()` is used by gateway paths and reuses shared `AppState` provider, memory, observer, model, temperature, and BuiltIn tool instances.
- Gateway has two tool registries: shared `AppState.tool_registry` for `/api/tools`, and per-agent `Agent.tool_registry` for actual dispatch.
- Remote tools must be visible in the shared registry and injected into the per-connection agent before use.
- MCP is an outbound client capability under `[mcp]`: `stdio` and `streamable-http` tools are registered as `ToolSource::Mcp`, with resources/prompts, deferred loading, and per-persona server gating on Android.

## Conventions

- Before commits, run `./tools/ci-local.sh` and fix failures.
- Keep commit subjects imperative, lowercase unless naming code, and usually under 72 chars.
- Use `!` plus a `BREAKING CHANGE:` footer for breaking changes.
- Prefer existing crate boundaries and helper APIs over new abstractions.
- Disabled tools should not register; missing memory should degrade to `NoneMemory`.
- Hook pipeline supports before/after tool execution; `SecurityPolicy` is the first hook.

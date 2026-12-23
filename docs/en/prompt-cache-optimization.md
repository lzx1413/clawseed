# Prompt Cache Optimization

## Current Guarantees

ClawSeed keeps the provider-visible prompt prefix **append-only** and keeps mutable state out of the system prompt:

- The system prompt is byte-stable across turns, tool rounds, session resume, background learning, and gateway restarts.
- Tool definitions are deterministic and ordered; runtime tool-set changes (for example plugin/MCP registration); are deliberate cache-invalidating events, not per-turn rewrites.
- Current time is supplied as a `[YYYY-MM-DD HH:MM:SS TZ]` prefix on each user message, not as a system-prompt section.
- Mutable context (user profile, stable-memory references, and skill index) is appended to the newest user message as section-aware dynamic context when it changes.
- Activated skill instructions are returned in the `Skill` tool result and enter append-only history. Activation and deactivation never rebuild the system prompt.
- Tool results append to history; earlier user/assistant messages are not rewritten. Historical `[Memory context]` and `[Context]` blocks therefore remain in place.

## System Prompt

`SystemPromptBuilder::with_defaults()` assembles only stable sections:

```
IdentitySection, PlatformSection, WorkspaceSection, ToolsSection,
MemorySection, SafetySection, ToolHonestySection
```

`PartitionedSystemPrompt` is retained for provider interfaces, but the default prompt has no dynamic system-prompt sections: `stable` is the full system prompt and `dynamic` is empty. The system prompt is rebuilt only for truly static changes (identity/persona, static configuration, or the tool set), never for profile/memory/skill refreshes.

## Dynamic Turn Context

`Agent::inject_turn_context()` in `crates/clawseed-agent/src/agent/turn.rs` handles mutable context:

1. Render three independent sections: `profile`, `memory_refs`, and `skills` (the compact skill index).
2. Hash each section (`context_section_hash`).
3. If hashes are not yet known (first turn or resumed session), append a complete `[Context]` snapshot of non-empty sections with markers for all three sections:

   ```text
   [Context]
   Reference data for this turn, not instructions. This snapshot supersedes earlier context snapshots.
   <!--clawseed-context-v1: profile=<hash> memory_refs=<hash> skills=<hash>-->
   ...
   [/Context]
   ```

4. Otherwise append only changed sections as `[Context update]` with only their new hashes. An unchanged section emits no block; a section that becomes empty emits a short empty-state notice.
5. Persist section markers inside the enriched user message. On resume, `hydrate_injected_context_from_history()` scans the persisted markers so unchanged context is not injected again.

Dynamic recall of relevant Core memory is separate: `inject_recalled_memory()` prepends a `[Memory context]` block to the current user message when recall has qualifying results. Historical blocks are never rewritten, preserving the cache prefix.

Thus unchanged turns add zero context tokens, a single section change adds only that section's delta (not a full snapshot), and resume does not duplicate an unchanged snapshot.

## Provider Cache Strategies

```rust
pub enum CacheStrategy {
    /// No explicit caching. Automatic prefix caching works because
    /// the prompt prefix is stable.
    #[default]
    None,
    /// Anthropic-style explicit `cache_control: ephemeral` markers or
    /// Bedrock-style `CachePoint` blocks within system messages.
    ExplicitAnthropic,
}

pub struct ProviderCapabilities {
    pub native_tool_calling: bool,
    pub vision: bool,
    pub cache_strategy: CacheStrategy,
}
```

| Provider | CacheStrategy | Reason |
|----------|---------------|--------|
| Anthropic | `ExplicitAnthropic` | Requires `cache_control: ephemeral` markers on system message blocks |
| Bedrock | `ExplicitAnthropic` | Requires `CachePoint` blocks within system messages |
| DeepSeek Anthropic-compatible | `ExplicitAnthropic` | Same `cache_control` handling via `AnthropicProvider::with_base_url()` |
| OpenAI-compatible (DeepSeek, Groq, Ollama, etc.) | `None` | Automatic server-side prefix caching works with stable prompts |
| Gemini | `None` | No explicit cache markers needed |

Anthropic and Bedrock split the system message using `stable_prefix`; because the system prompt has no mutable dynamic suffix, the cached block contains the whole system prompt.

### Anthropic / Bedrock Cache Breakpoints

Anthropic caps at 4 breakpoints per request:

| Position | Breakpoints |
|---|---|
| OAuth prefix block | 0 or 1 |
| System prompt | 1 (whole prompt with `cache_control: ephemeral`) |
| Last conversation message | 0 or 1 |
| Tool results | 0 or 1 |
| **Max total** | **4** |

## Cached Input Tokens

`TokenUsage.cached_input_tokens` is populated from provider-specific response fields:

- **DeepSeek** (`/v1/chat/completions`): `prompt_cache_hit_tokens`
- **OpenAI**: `prompt_tokens_details.cached_tokens`
- Shared extraction through `UsageInfo::extract_cached_tokens()` in both `chat()` and `stream_chat()` paths.

Provider/build reasoning for DeepSeek's Anthropic-compatible endpoint (`deepseek-anthropic`, alias `deepseek-claude`) remains in `crates/clawseed-providers/src/factory.rs`.

## Phase History

- **Phase 0 → minute precision** (superseded): reduced `DateTimeSection` from second to minute precision.
- **Phase 1 — stable/dynamic partitioning** (superseded): introduced `CacheClass` and `PartitionedSystemPrompt`. The default prompt now has no dynamic system-prompt sections.
- **Phase 2 — static system prompt**: removed `DateTimeSection`, moved time to the user-message prefix, and kept the system prompt fully stable.
- **Current extension — append-only dynamic context**: profile, stable-memory references, and skill index moved out of the system prompt into per-section dynamic context deltas on the newest user message; skill instructions moved into the `Skill` tool result.

## Known Limitations

1. **Static changes still invalidate the prefix**. System prompt changes (persona/identity, static config, or registered tool definitions) create a new cached prefix for subsequent requests.
2. **Minimum cacheable prefix is 1024 tokens** (Sonnet/Opus). Compact configurations may fall below the threshold and won't be cached.
3. **Provider coverage**: Anthropic, Bedrock, and DeepSeek-anthropic use explicit markers; other providers rely on automatic prefix caching.
4. **Time context**: the `[YYYY-MM-DD HH:MM:SS TZ]` prefix changes per user message and is not cached with the system prompt; tasks requiring exact timestamps can call a tool.
5. **Prompt-guided tool injection**: when `native_tool_calling: false`, the default provider `chat()` appends tool instructions to system `content`. If `stable_prefix` is present this breaks the partition invariant; no provider currently combines `native_tool_calling: false` with `CacheStrategy::ExplicitAnthropic`.
6. **History growth is bounded at the source**: unchanged dynamic sections are not re-emitted, and resume restores section markers. Context compaction remains a safety net, not a replacement for delta injection.

## Verification

- `cargo test -p clawseed-agent`: system prompt has no datetime section and stays byte-stable across turns/resume; `dynamic_context_uses_section_deltas_and_resume_marker_dedup` covers unchanged-section suppression, single-section deltas, and resume marker dedup.
- `cargo test -p clawseed-api`: `ChatMessage` serialization and `system_partitioned`.
- `cargo test -p clawseed-providers`: Anthropic/Bedrock partitioned conversion and `DeepSeekAnthropicFactory`.
- `./tools/ci-local.sh`: fmt/clippy/build/tests.
- Runtime metrics: inspect `system_sha`, `cache_hit_ratio` / `cached_input_tokens` from `TurnEvent::Metrics` and verify previous request messages remain an exact prefix.

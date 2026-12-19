# clawseed-providers — LLM Provider Implementations

## Overview

`clawseed-providers` implements the `Provider` trait for multiple LLM providers, supporting both native protocols and OpenAI-compatible protocols, with retry and fallback mechanisms.

## Supported Providers

### Native Protocol

| Provider | File | Native Tool Calling | Cache Strategy |
|----------|------|:-------------------:|:--------------:|
| Anthropic | `anthropic.rs` | yes | ExplicitAnthropic |
| Google Gemini | `gemini.rs` | yes | None (auto prefix cache) |
| AWS Bedrock | `bedrock.rs` | yes | ExplicitAnthropic |
| DeepSeek (Anthropic API) | `factory.rs` → `anthropic.rs` | yes | ExplicitAnthropic |

Anthropic supports structured image attachments (`ImageAttachment`) as base64
image blocks, applies channel runtime options (`extra_headers`, `timeout_secs`,
`provider_extra`, `max_tokens`, `vision` override), and replays signed
`thinking`/`redacted_thinking` blocks across multi-turn tool calls through
`ReasoningBlock`. Non-streaming responses also report thinking text as
`reasoning_content`.

### OpenAI-Compatible Protocol

| Provider | File | Auth Style | Cache Strategy |
|----------|------|------------|:--------------:|
| OpenAI | `compatible.rs` | Bearer Token | None (auto prefix cache) |
| OpenRouter | `compatible.rs` | Bearer Token | None |
| Ollama | `compatible.rs` | None | None |
| DeepSeek | `compatible.rs` | Bearer Token | None (auto prefix cache) |
| Groq | `compatible.rs` | Bearer Token | None (auto prefix cache) |
| Mistral | `compatible.rs` | Bearer Token | None |
| xAI / Grok | `compatible.rs` | Bearer Token | None |

### China-Region Providers

| Provider | File | Auth Style |
|----------|------|------------|
| GLM (Zhipu) | `factory.rs` | ZhipuJwt |
| MiniMax | `factory.rs` | Bearer Token |
| Moonshot (Kimi) | `factory.rs` | Bearer Token |
| Qwen (Tongyi) | `factory.rs` | Bearer Token |
| Bailian | `factory.rs` | Bearer Token |
| Z.AI | `factory.rs` | ZhipuJwt |
| Qianfan (Baidu) | `factory.rs` | Bearer Token |
| Doubao (Volcengine) | `factory.rs` | Bearer Token |

### Other OpenAI-Compatible Providers

Venice, Together, Fireworks, Perplexity, Cohere, Novita, NVIDIA, GitHub Copilot, Vercel, Cloudflare, Azure OpenAI, and generic compatible endpoints like sglang/vllm.

## Core Modules

### Provider Trait (defined in clawseed-api)

```rust
#[async_trait]
pub trait Provider: Send + Sync {
    async fn chat_with_system(&self, system_prompt: Option<&str>, message: &str, model: &str, temperature: Option<f64>) -> Result<String>;
    async fn chat(&self, request: ChatRequest<'_>, model: &str, temperature: Option<f64>) -> Result<ChatResponse>;
    fn supports_native_tools(&self) -> bool;
    fn stream_chat(&self, request: ChatRequest<'_>, model: &str, temperature: Option<f64>, options: StreamOptions) -> BoxStream<'static, StreamResult<StreamEvent>>;
    // ... more methods with defaults
}
```

### compatible/mod.rs — OpenAI-Compatible Client

A generic client that adapts to different providers through configuration:

```rust
pub struct CompatibleProvider {
    base_url: String,
    auth_style: AuthStyle,
    model: String,
    api_key: Option<String>,
    // ...
}

pub enum AuthStyle {
    Bearer,          // Authorization: Bearer <key>
    XApiKey,         // x-api-key: <key> (used by some Chinese providers)
    Custom(String),  // Custom header name
    ZhipuJwt,        // Zhipu/GLM JWT: credential is id.secret; a short-lived JWT (HMAC-SHA256, 3.5 min expiry) is generated per request
}
```

### reliable.rs — Reliable Provider

Wraps any Provider with retry and fallback:

```rust
pub struct ReliableProvider {
    providers: Vec<(String, Box<dyn Provider>)>,
    max_retries: u32,
    base_backoff_ms: u64,
    api_keys: Vec<String>,
    key_index: AtomicUsize,
    model_fallbacks: HashMap<String, Vec<String>>,
}
```

- Retry: Automatically retries on failure, configurable count
- Fallback: Switches to backup provider when primary is unavailable
- Transparent to the agent

### registry.rs — Provider Registry

Look up provider implementations by name.

### factory.rs — Provider Factory

Replaces the previous 300+ line match chain with a `ProviderFactory` trait + `ProviderFactoryRegistry`:

```rust
/// Provider factory trait
pub trait ProviderFactory: Send + Sync {
    fn name(&self) -> &str;
    fn aliases(&self) -> &[&str] { &[] }
    fn create(&self, provider_name: &str, api_key: Option<&str>,
              base_url: Option<&str>, options: &ProviderRuntimeOptions
    ) -> Result<Box<dyn Provider>>;
}

/// Factory registry
pub struct ProviderFactoryRegistry {
    factories: HashMap<String, Arc<dyn ProviderFactory>>,
}
```

**Built-in factories**:
- `AnthropicFactory` — Native Anthropic protocol with `cache_control: ephemeral` support
- `GeminiFactory` — Native Gemini protocol
- `BedrockFactory` — Native Bedrock protocol with `CachePoint` support
- `DeepSeekAnthropicFactory` — DeepSeek's Anthropic-compatible endpoint (`deepseek-anthropic` / `deepseek-claude`). Wraps `AnthropicProvider::with_base_url()` with DeepSeek's `/anthropic` URL, giving full `cache_control: ephemeral` support
- `OpenAiCompatFactory` — Parameterized OpenAI-compatible factory; most providers only need name, default URL, and auth style
- Individual China-region factories (GLM, MiniMax, Moonshot, Qwen, Bailian, Z.AI, Qianfan, Doubao)
- `GenericCompatFactory` — Generic compatible endpoints (requires `base_url`)
- `AzureOpenAiFactory` — Azure OpenAI (must provide `base_url`)

**Creation functions**:
```rust
// Uses default registry (LazyLock singleton)
pub fn create_resilient_provider_with_options(
    provider_name: &str, api_key: Option<&str>,
    base_url: Option<&str>, reliability: &ReliabilityConfig,
    options: &ProviderRuntimeOptions,
) -> Result<Box<dyn Provider>>

// Uses a custom registry (Android/embedded scenarios can pass a minimal provider set)
pub fn create_resilient_provider_with_registry(
    registry: &ProviderFactoryRegistry,
    provider_name: &str, api_key: Option<&str>,
    base_url: Option<&str>, reliability: &ReliabilityConfig,
    options: &ProviderRuntimeOptions,
) -> Result<Box<dyn Provider>>
```

### Other Modules

| Module | Responsibility |
|--------|---------------|
| `multimodal.rs` | Image/multimodal support |
| `options.rs` | Provider runtime options |
| `auth/` | OAuth and credential handling |
| `aliases.rs` | Provider name aliases |
| `models_dev.rs` | models.dev catalog stub; returns empty lists |

## Token Usage

Providers retain reported token counts from response metadata. Missing counts remain unknown. `TokenUsage.cached_input_tokens` is populated from provider-specific fields:

- **DeepSeek** (`/v1/chat/completions`): `prompt_cache_hit_tokens` — reports prefix-cached input tokens
- **OpenAI**: `prompt_tokens_details.cached_tokens` — nested cached token count
- **Anthropic**: `cache_read_input_tokens`
- **Bedrock Converse**: `cacheReadInputTokens`
- **Gemini generateContent**: `cachedContentTokenCount`
- Extraction logic in `UsageInfo::extract_cached_tokens()` tries DeepSeek's field first, then falls back to OpenAI's nested field

Streaming usage travels in cumulative `StreamEvent::Usage` snapshots. Anthropic and Bedrock input totals include cache reads and writes. Responses API usage is retained on fallback. See [provider balances and reply statistics](../response-metrics.md) for the Android display and aggregation rules.

## OpenCode Go

`opencode-go` speaks the OpenAI chat-completions protocol at
`https://opencode.ai/inference/go/openai/v1`. It requires two headers that are
not part of the default OpenAI SDK behavior:

- `User-Agent` — must identify ClawSeed (`clawseed/<version>`), not the HTTP
  library default. The built-in factory sets it.
- `x-opencode-session` — a stable `ses_`-prefixed cache/routing id. OpenCode Go
  keys its prompt cache by this header, so ClawSeed derives it from the static
  system prompt: conversations sharing the same persona/workspace system prompt
  share one cache namespace and reuse the system+tools prefix across
  conversations, while different system prompts hash apart. Requests without a
  system message fall back to the explicit gateway/CLI session id or a
  deterministic id from the conversation prefix. Profiles created by clients with
  generated ids (for example `channel-<uuid>`) are matched to this provider by
  their base URL.

The `/responses` fallback is disabled for both OpenCode providers. `opencode`
(Zen) uses `https://opencode.ai/zen/v1` and only needs the ClawSeed User-Agent.
Model listing for Go uses `https://opencode.ai/inference/go/v1/models`, not the
chat base URL plus `/models`. With `wire_api = "anthropic"`, ClawSeed resolves
the Go Anthropic Messages base URL `https://opencode.ai/inference/go/anthropic`
and sends the same `User-Agent` and `x-opencode-session` headers, even when the
profile still stores the OpenAI base URL. With `wire_api = "responses"`, Go
uses `https://opencode.ai/inference/go/openai/v1/responses` with those same
headers. The native Responses provider supports structured image attachments
(and legacy `[IMAGE:...]` markers) by emitting `input_image` content parts, and
reports model-scoped vision capability through the channel's `vision` override.

Free-tier chat models return 403 to third-party agents; use paid/Go models.
Traffic is expected to look like a coding agent (stable session, custom user
agent, coding requests), so do not use the Go endpoint for general-purpose
chat/RAG workloads.

## Configuration Example

```toml
[providers]
fallback = "anthropic"

[providers.models.anthropic]
model = "claude-sonnet-4-20250514"
api_key = "${ANTHROPIC_API_KEY}"

[providers.models.openai]
model = "gpt-5.2"
api_key = "${OPENAI_API_KEY}"
reasoning_effort = "high" # none/minimal/low/medium/high/xhigh

[providers.models.groq]
model = "llama-3.1-8b"
api_key = "${GROQ_API_KEY}"

[reliability]
max_retries = 3
provider_backoff_ms = 500
```

## Structured image requests

The first supported provider/model pair is `deepseek` / `deepseek-v4-flash-vision-exp`. Android `custom:` provider entries pointing to the official `https://api.deepseek.com` endpoint (including `/v1`) are recognized as well. Model capability is checked separately from provider-wide vision flags; incompatible retries and fallback providers cannot discard images silently. Compatible requests resolve authorized attachments at the request boundary and reuse `text` + `image_url` blocks, including streaming and tool continuations.

Product budgets retain recent complete image messages: at most 8 images and 20 MiB of image bytes per request context, independently of text token estimates. The request budget is 32 MiB including Base64 expansion. Persistent history is untouched. Legacy text image markers do not grant filesystem access through the structured attachment loader. See [DeepSeek vision documentation](https://api-docs.deepseek.com/zh-cn/guides/vision/) for upstream limits; the application limits are deliberately separate.

### Model vision override

Set `vision = "auto" | "enabled" | "disabled"` in a `[providers.models.NAME]`
profile. The default is `auto`. Overrides are scoped to that profile's model;
they do not authorize fallback models. `[agents.NAME].vision` accepts the same
values; omission inherits only when the persona uses the same model. Explicit
settings cannot enable unsupported request formats (for example system merging).
`/api/status.image_model_support` distinguishes `supported`, `unsupported`, and
`unknown`; `session_start.image_model_support` reports the effective persona
capability. Media storage support is advertised separately by `session_start.media_v2`
and `/api/status.plugin_media_supported`. The client image picker requires `media_v2`
and `image_model_support == "supported"`, matching the server's `validate_image_model`
gate. See [Media (media v2)](media.md).

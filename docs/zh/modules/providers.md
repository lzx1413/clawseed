# clawseed-providers — LLM 提供商实现

## 概述

`clawseed-providers` 实现了多种 LLM 提供商的 `Provider` trait，支持原生协议和 OpenAI 兼容协议，并提供重试和回退机制。

## 支持的提供商

### 原生协议

| 提供商 | 文件 | 原生工具调用 | 缓存策略 |
|--------|------|:----------:|:--------:|
| Anthropic | `anthropic.rs` | yes | ExplicitAnthropic |
| Google Gemini | `gemini.rs` | yes | None (自动前缀缓存) |
| AWS Bedrock | `bedrock.rs` | yes | ExplicitAnthropic |
| DeepSeek (Anthropic API) | `factory.rs` → `anthropic.rs` | yes | ExplicitAnthropic |

Anthropic 支持结构化图片附件（`ImageAttachment`）转 base64 图片块，应用渠道运行时配置（`extra_headers`、`timeout_secs`、`provider_extra`、`max_tokens`、`vision` 覆盖），并通过 `ReasoningBlock` 在多轮工具调用中回传带签名的 `thinking`/`redacted_thinking` 块。非流式响应也会将思考文本写入 `reasoning_content`。

### OpenAI 兼容协议

| 提供商 | 文件 | 认证方式 | 缓存策略 |
|--------|------|---------|:--------:|
| OpenAI | `compatible.rs` | Bearer Token | None (自动前缀缓存) |
| OpenRouter | `compatible.rs` | Bearer Token | None |
| Ollama | `compatible.rs` | 无认证 | None |
| DeepSeek | `compatible.rs` | Bearer Token | None (自动前缀缓存) |
| Groq | `compatible.rs` | Bearer Token | None (自动前缀缓存) |
| Mistral | `compatible.rs` | Bearer Token | None |
| xAI / Grok | `compatible.rs` | Bearer Token | None |

### 中国区提供商

| 提供商 | 文件 | 认证方式 |
|--------|------|---------|
| GLM (智谱) | `factory.rs` | ZhipuJwt |
| MiniMax | `factory.rs` | Bearer Token |
| Moonshot (Kimi) | `factory.rs` | Bearer Token |
| Qwen (通义千问) | `factory.rs` | Bearer Token |
| Bailian (百炼) | `factory.rs` | Bearer Token |
| Z.AI | `factory.rs` | ZhipuJwt |
| Qianfan (千帆) | `factory.rs` | Bearer Token |
| Doubao (豆包) | `factory.rs` | Bearer Token |

### 其他 OpenAI 兼容提供商

Venice、Together、Fireworks、Perplexity、Cohere、Novita、NVIDIA、GitHub Copilot、Vercel、Cloudflare、Azure OpenAI，以及 sglang/vllm 等通用兼容端点。

## 核心模块

### Provider trait（定义在 clawseed-api）

```rust
#[async_trait]
pub trait Provider: Send + Sync {
    async fn chat_with_system(&self, system_prompt: Option<&str>, message: &str, model: &str, temperature: Option<f64>) -> Result<String>;
    async fn chat(&self, request: ChatRequest<'_>, model: &str, temperature: Option<f64>) -> Result<ChatResponse>;
    fn supports_native_tools(&self) -> bool;
    fn stream_chat(&self, request: ChatRequest<'_>, model: &str, temperature: Option<f64>, options: StreamOptions) -> BoxStream<'static, StreamResult<StreamEvent>>;
    // ... 更多带默认实现的方法
}
```

### compatible/mod.rs — OpenAI 兼容客户端

通用客户端，通过配置适配不同提供商：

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
    XApiKey,         // x-api-key: <key>（部分中国区提供商使用）
    Custom(String),  // 自定义 header 名称
    ZhipuJwt,        // 智谱/GLM JWT：凭证为 id.secret，每请求生成短时效 JWT（HMAC-SHA256，3.5 分钟过期）
}
```

### reliable.rs — 可靠提供者

包装任意 Provider，添加重试和回退：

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

- 重试：失败后自动重试，可配置次数
- 回退：主提供者不可用时切换到备用提供者
- 对 Agent 透明

### registry.rs — 提供者注册表

按名称查找提供者实现。

### factory.rs — 提供者工厂

通过 `ProviderFactory` trait + `ProviderFactoryRegistry` 替代了原来 300+ 行的 match 链：

```rust
/// 提供者工厂 trait
pub trait ProviderFactory: Send + Sync {
    fn name(&self) -> &str;
    fn aliases(&self) -> &[&str] { &[] }
    fn create(&self, provider_name: &str, api_key: Option<&str>,
              base_url: Option<&str>, options: &ProviderRuntimeOptions
    ) -> Result<Box<dyn Provider>>;
}

/// 工厂注册表
pub struct ProviderFactoryRegistry {
    factories: HashMap<String, Arc<dyn ProviderFactory>>,
}
```

**内置工厂**：
- `AnthropicFactory` — 原生 Anthropic 协议，支持 `cache_control: ephemeral`
- `GeminiFactory` — 原生 Gemini 协议
- `BedrockFactory` — 原生 Bedrock 协议，支持 `CachePoint`
- `DeepSeekAnthropicFactory` — DeepSeek Anthropic 兼容端点 (`deepseek-anthropic` / `deepseek-claude`)。使用 `AnthropicProvider::with_base_url()` 包装 DeepSeek `/anthropic` URL，提供完整的 `cache_control: ephemeral` 支持
- `OpenAiCompatFactory` — 参数化的 OpenAI 兼容工厂，大多数提供商仅需提供名称、默认 URL 和认证方式
- 中国区各厂商独立工厂（GLM、MiniMax、Moonshot、Qwen、Bailian、Z.AI、Qianfan、Doubao）
- `GenericCompatFactory` — 通用兼容端点（需要 `base_url`）
- `AzureOpenAiFactory` — Azure OpenAI（必须提供 `base_url`）

**创建函数**：
```rust
// 使用默认注册表（LazyLock 单例）
pub fn create_resilient_provider_with_options(
    provider_name: &str, api_key: Option<&str>,
    base_url: Option<&str>, reliability: &ReliabilityConfig,
    options: &ProviderRuntimeOptions,
) -> Result<Box<dyn Provider>>

// 使用自定义注册表（Android/嵌入式场景可传入最小化的 provider 集合）
pub fn create_resilient_provider_with_registry(
    registry: &ProviderFactoryRegistry,
    provider_name: &str, api_key: Option<&str>,
    base_url: Option<&str>, reliability: &ReliabilityConfig,
    options: &ProviderRuntimeOptions,
) -> Result<Box<dyn Provider>>
```

### 其他模块

| 模块 | 职责 |
|------|------|
| `multimodal.rs` | 图片/多模态支持 |
| `options.rs` | 提供者运行时选项 |
| `auth/` | OAuth 和凭证处理 |
| `aliases.rs` | 提供者名称别名 |
| `models_dev.rs` | models.dev 目录 stub，返回空列表 |

## 令牌用量

提供者保留响应元数据中上报的真实用量，缺失计数保持未知。`TokenUsage.cached_input_tokens` 从提供商特定字段填充：

- **DeepSeek** (`/v1/chat/completions`)：`prompt_cache_hit_tokens` — 报告前缀缓存的输入 tokens
- **OpenAI**：`prompt_tokens_details.cached_tokens` — 嵌套的缓存 token 计数
- **Anthropic**：`cache_read_input_tokens`
- **Bedrock Converse**：`cacheReadInputTokens`
- **Gemini generateContent**：`cachedContentTokenCount`
- 提取逻辑在 `UsageInfo::extract_cached_tokens()` 中，先尝试 DeepSeek 字段，然后回退到 OpenAI 嵌套字段

流式用量通过累计快照 `StreamEvent::Usage` 传递。Anthropic 和 Bedrock 的输入总量包含缓存读取与写入，Responses API 回退路径也保留用量。Android 展示和汇总规则见 [Provider 余额与回复统计](../response-metrics.md)。

## OpenCode Go

`opencode-go` 使用 OpenAI chat-completions 协议，地址为
`https://opencode.ai/inference/go/openai/v1`。它要求两个非 OpenAI SDK 默认行为的
请求头：

- `User-Agent` — 必须标识 ClawSeed（`clawseed/<版本号>`），不能使用 HTTP 库默认值。
  内置 factory 会自动设置。
- `x-opencode-session` — 带 `ses_` 前缀的稳定缓存/路由 ID。OpenCode Go 以此请求头
  作为 prompt cache key，因此 ClawSeed 在有 system prompt 时从静态 system prompt
  派生该值：相同 persona/workspace（相同 system prompt）的对话共享同一缓存命名空间，
  可跨对话复用 system+tools 前缀缓存；不同 system prompt 会得到不同 hash。没有
  system message 的请求才回退到显式网关/CLI 会话 ID 或基于对话前缀的确定性 ID。
  客户端用生成 ID（如 `channel-<uuid>`）创建的配置会按 base URL 自动匹配到该 provider。

两个 OpenCode provider 都禁用了 `/responses` 回退。`opencode`（Zen）使用
`https://opencode.ai/zen/v1`，只需要 ClawSeed 的 User-Agent。Go 的模型列表地址是
`https://opencode.ai/inference/go/v1/models`，不是 chat base URL 加 `/models`。
当 `wire_api = "anthropic"` 时，ClawSeed 会自动解析为 Go 的 Anthropic Messages 地址
`https://opencode.ai/inference/go/anthropic` 并发送相同的 `User-Agent` 与
`x-opencode-session` 请求头，即使配置里仍保存的是 OpenAI 协议的 base URL。
当 `wire_api = "responses"` 时，Go 使用 `https://opencode.ai/inference/go/openai/v1/responses`
并同样发送这两个请求头。原生 Responses provider 支持结构化图片附件（及旧式
`[IMAGE:...]` 标记），会构造 `input_image` 内容块，并通过渠道的 `vision` 覆盖项
上报模型级视觉能力。

免费档聊天模型对第三方 agent 返回 403，请使用付费/Go 模型。流量需要表现为编程
agent（稳定 session、自定义 UA、编码请求），不要把 Go 端点用于通用聊天/RAG 流量。

## 配置示例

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

## 结构化图片请求

首个支持组合为 `deepseek` / `deepseek-v4-flash-vision-exp`。Android 保存的 `custom:` Provider 若指向官方 `https://api.deepseek.com` 地址（包括 `/v1`），同样识别为支持的组合。按模型检查附件能力，不使用 Provider 级 vision 标志推断全部模型可用；重试和回退不能通过不兼容模型静默丢图。兼容协议在请求边界读取已授权附件，复用 `text` + `image_url` 内容块，覆盖流式和工具后续请求。

产品预算优先保留最近完整图片消息：单次上下文最多 8 张、图片总字节最多 20 MiB，与文本 token 估算分开；请求预算 32 MiB 包括 Base64 膨胀。不会修改持久历史。结构化附件读取器不允许正文中的旧图片标记获得文件读取权限。上游限制见 [DeepSeek 图像理解文档](https://api-docs.deepseek.com/zh-cn/guides/vision/)，不要把产品限制当作官方上限。

### 模型视觉能力覆盖

在 `[providers.models.NAME]` 中设置 `vision = "auto" | "enabled" | "disabled"`，
默认值为 `auto`。设置仅作用于该配置的模型，不会自动允许备用模型接收图片。
`[agents.NAME].vision` 接受相同值；省略时仅在分身使用同一模型的情况下继承。
手动开启也不能绕过不支持图片的请求格式，例如合并系统消息的模式。

`/api/status.image_model_support` 区分 `supported`、`unsupported` 和 `unknown`。
会话握手的 `session_start.image_model_support` 返回当前分身的实际能力；媒体存储
能力另由 `session_start.media_v2` 与 `/api/status.plugin_media_supported` 表示。
客户端图片选择器要求 `media_v2` 且 `image_model_support == "supported"`，与服务端
`validate_image_model` 门禁一致。详见[媒体（media v2）](media.md)。

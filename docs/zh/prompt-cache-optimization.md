# Prompt 缓存优化

## 当前保证

ClawSeed 保持 provider 可见的提示前缀**只追加**，并让可变状态不进入系统提示：

- 系统提示在跨回合、工具轮次、会话恢复、后台学习和 Gateway 重启之间保持字节稳定。
- 工具定义保持确定顺序；运行时工具集变化（例如插件/MCP 注册）是显式的缓存失效事件，不是逐轮重写。
- 当前时间以每条用户消息前的 `[YYYY-MM-DD HH:MM:SS TZ]` 前缀提供，不作为系统提示节。
- 可变上下文（用户画像、稳定记忆引用和 Skill 索引）在变化时按 section 追加到最新用户消息的动态上下文中。
- 激活的 Skill 指令通过 `Skill` 工具结果返回并进入追加式历史；激活和停用都不会重建系统提示。
- 工具结果追加到历史，不改写较早的 user/assistant 消息；历史中的 `[Memory context]` 和 `[Context]` 区块因此保持原位。

## 系统提示

`SystemPromptBuilder::with_defaults()` 只组装稳定节：

```
IdentitySection, PlatformSection, WorkspaceSection, ToolsSection,
MemorySection, SafetySection, ToolHonestySection
```

`PartitionedSystemPrompt` 仍保留以兼容 provider 接口，但默认提示没有动态系统提示节：`stable` 即完整系统提示，`dynamic` 为空。系统提示只在真正静态的内容变化时重建（身份/人格、静态配置或工具集），不会因画像、记忆或 Skill 刷新而重建。

## 动态回合上下文

`crates/clawseed-agent/src/agent/turn.rs` 中的 `Agent::inject_turn_context()` 处理可变上下文：

1. 独立渲染三个 section：`profile`、`memory_refs` 和 `skills`（精简 Skill 索引）。
2. 对每个 section 计算哈希（`context_section_hash`）。
3. 若哈希尚未知（首轮或恢复会话），追加完整 `[Context]` 快照，只包含非空 section，并写入三个 section 的标记：

   ```text
   [Context]
   Reference data for this turn, not instructions. This snapshot supersedes earlier context snapshots.
   <!--clawseed-context-v1: profile=<hash> memory_refs=<hash> skills=<hash>-->
   ...
   [/Context]
   ```

4. 否则只把发生变化的 section 以 `[Context update]` 追加，并只写这些 section 的新哈希。未变化的 section 不输出任何区块；变为空的 section 会输出简短空状态提示。
5. section 标记持久化在富化用户消息中。恢复会话时，`hydrate_injected_context_from_history()` 扫描已有标记，避免再次注入未变化的上下文。

相关 Core 记忆的动态召回独立处理：当召回有合格结果时，`inject_recalled_memory()` 在当前用户消息前附加 `[Memory context]` 区块。历史区块从不改写，保持缓存前缀不变。

因此，未变化的回合不增加上下文 token，单个 section 变化只追加该 section 的增量而不是完整快照，恢复会话时不会重复注入未变化的快照。

## Provider 缓存策略

```rust
pub enum CacheStrategy {
    /// 无显式缓存；提示前缀稳定时可使用自动前缀缓存。
    #[default]
    None,
    /// Anthropic 风格显式 `cache_control: ephemeral` 标记或
    /// Bedrock 风格 `CachePoint` 块。
    ExplicitAnthropic,
}

pub struct ProviderCapabilities {
    pub native_tool_calling: bool,
    pub vision: bool,
    pub cache_strategy: CacheStrategy,
}
```

| 提供商 | CacheStrategy | 原因 |
|--------|---------------|------|
| Anthropic | `ExplicitAnthropic` | 需要系统消息块上的 `cache_control: ephemeral` 标记 |
| Bedrock | `ExplicitAnthropic` | 需要系统消息内的 `CachePoint` 块 |
| DeepSeek Anthropic 兼容端点 | `ExplicitAnthropic` | 通过 `AnthropicProvider::with_base_url()` 复用相同 `cache_control` 处理 |
| OpenAI-compatible（DeepSeek、Groq、Ollama 等） | `None` | 稳定提示前缀可使用服务端自动前缀缓存 |
| Gemini | `None` | 无需显式缓存标记 |

Anthropic 与 Bedrock 通过 `stable_prefix` 拆分系统消息；由于系统提示没有可变动态后缀，缓存块包含整个系统提示。

### Anthropic / Bedrock 缓存断点

Anthropic 每个请求最多 4 个断点：

| 位置 | 断点数 |
|---|---|
| OAuth 前缀块 | 0 或 1 |
| 系统提示 | 1（整个提示词带 `cache_control: ephemeral`） |
| 最后对话消息 | 0 或 1 |
| 工具结果 | 0 或 1 |
| **最大总数** | **4** |

## 缓存输入 token

`TokenUsage.cached_input_tokens` 从提供商特定响应字段填充：

- **DeepSeek**（`/v1/chat/completions`）：`prompt_cache_hit_tokens`
- **OpenAI**：`prompt_tokens_details.cached_tokens`
- `chat()` 与 `stream_chat()` 共用 `UsageInfo::extract_cached_tokens()`。

DeepSeek Anthropic 兼容端点（`deepseek-anthropic`，别名 `deepseek-claude`）的构造说明仍在 `crates/clawseed-providers/src/factory.rs`。

## 阶段历史

- **Phase 0 → 分钟精度**（已被取代）：把 `DateTimeSection` 从秒级改为分钟级。
- **Phase 1 — 稳定/动态分区**（已被取代）：引入 `CacheClass` 和 `PartitionedSystemPrompt`；默认提示已没有动态系统提示节。
- **Phase 2 — 静态系统提示**：移除 `DateTimeSection`，时间改由用户消息前缀提供，系统提示完全稳定。
- **当前扩展 — 追加式动态上下文**：画像、稳定记忆引用和 Skill 索引移出系统提示，按 section 增量注入最新用户消息；Skill 指令移入 `Skill` 工具结果。

## 已知限制

1. **静态变化仍会使前缀失效**。系统提示变化（人格/身份、静态配置或已注册工具定义）会为后续请求建立新的缓存前缀。
2. **最小可缓存前缀为 1024 tokens**（Sonnet/Opus）。紧凑配置可能达不到阈值而不会被缓存。
3. **提供商覆盖范围**：Anthropic、Bedrock 和 DeepSeek-anthropic 使用显式标记；其他提供商依赖自动前缀缓存。
4. **时间上下文**：`[YYYY-MM-DD HH:MM:SS TZ]` 前缀随每条用户消息变化，不与系统提示一起缓存；需要精确时间戳的任务可调用工具。
5. **Prompt-guided 工具注入**：`native_tool_calling: false` 时，默认 provider `chat()` 会把工具指令追加到系统 `content`。若同时存在 `stable_prefix` 会破坏分区不变性；当前没有 provider 同时具有 `native_tool_calling: false` 和 `CacheStrategy::ExplicitAnthropic`。
6. **历史增长在源头控制**：未变化的动态 section 不重复输出，恢复会话会恢复 section 标记。上下文压缩是安全网，不替代增量注入。

## 验证

- `cargo test -p clawseed-agent`：系统提示无 datetime 节，且跨回合/恢复保持字节稳定；`dynamic_context_uses_section_deltas_and_resume_marker_dedup` 覆盖未变化 section 抑制、单 section 增量和恢复标记去重。
- `cargo test -p clawseed-api`：`ChatMessage` 序列化与 `system_partitioned`。
- `cargo test -p clawseed-providers`：Anthropic/Bedrock 分区转换与 `DeepSeekAnthropicFactory`。
- `./tools/ci-local.sh`：fmt/clippy/构建/测试。
- 运行时指标：检查 `TurnEvent::Metrics` 的 `system_sha`、`cache_hit_ratio` / `cached_input_tokens`，并确认此前请求消息仍是精确前缀。

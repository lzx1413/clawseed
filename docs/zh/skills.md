# Skill System

ClawSeed 的 Skill 系统让你可以定义可复用的工作流，LLM 可以按需加载。Skill 不是 Tool —— Skill 通过声明的 permissions 来编排 Tool。

## 核心概念

**Skill 与 Tool 的区别**：Tool 是原子操作（读文件、跑命令）。Skill 是多步骤工作流，引导 LLM 按结构化流程执行。Skill *消费* Tool，永远不会 *变成* Tool。

**索引优先，按需加载**：LLM 在本轮最新用户消息的追加式动态上下文中看到一个精简的 Skill 索引（仅在内容变化时注入），不在系统提示中。只有当 LLM 调用 `Skill` 工具时才加载完整指令。

**追加历史持久化**：激活后，Skill 指令作为 `Skill` 工具结果返回并追加到对话历史。系统提示保持字节稳定以复用前缀缓存：激活和停用都不会重建系统提示或改写旧消息。

## 架构

```
┌─ Agent 初始化 ────────────────────────────────────────┐
│                                                         │
│  load_skill_index()  →  Vec<SkillIndexEntry>           │
│  active_skills       =  []                              │
│  system_prompt       =  静态基础节                       │
│                                                         │
└─────────────────────────────────────────────────────────┘
                          │
                          ▼
┌─ Agent 循环 ───────────────────────────────────────────┐
│                                                         │
│  1. build_system_prompt()                               │
│     → 稳定基础提示（不含易变的 Skill 内容）              │
│  2. inject_turn_context()                               │
│     → skills 节变化时，仅向最新用户消息追加 Skill 索引    │
│                                                         │
│  3. provider.chat(messages, tool_specs)                  │
│     tool_specs 包含 Skill 工具                          │
│                                                         │
│  4. 解析响应 → (text, tool_calls)                       │
│                                                         │
│  5. 对每个 tool_call:                                   │
│     ├─ "Skill" → 在 agent 循环中拦截                    │
│     │    ├─ activate: 加载 + 权限检查 + 指令通过工具结果返回 │
│     │    └─ deactivate: 移除 + 返回工具结果              │
│     │                                                    │
│     └─ 其他 → tool_registry.get_tool(name).execute()    │
│                                                         │
│  6. 格式化结果 → 追加到历史                              │
│  7. 循环直到无 tool_calls 或达到最大迭代次数             │
│                                                         │
└─────────────────────────────────────────────────────────┘
```

## 执行流程

### Agent 初始化

```
1. load_skill_index(workspace_dir)
     → 按优先级扫描 Skill 根目录
     → 读取每个 Skill 目录的 manifest.toml
     → 提取 name、description、triggers、permissions
     → 按有效名称去重（高优先级根目录优先）
     → 返回 Vec<SkillIndexEntry>

2. active_skills = Vec::new()

3. build_system_prompt()
     → 静态基础提示

4. inject_turn_context()
     → skills 节变化时，把 <available_skills> 追加到最新用户消息
       （不改写系统提示或旧历史）
```

### Skill 激活

```
用户: "帮我实现一个功能"
  │
  ▼
LLM 看到 <available_skills> → 匹配 "implement feature" 触发词 → auto-coder
  │
  ▼
tool_call: Skill({ "skill": "auto-coder" })
  │
  ▼
Agent 拦截 Skill 工具调用:
  1. 检查是否已激活? → 否
  2. load_skill_by_name("auto-coder") → 读取 manifest.toml + SKILL.md
  3. 检查权限 ["file_read", "file_write", "shell_exec"] → 全部满足
  4. active_skills.push(auto-coder)
  5. 通过 Skill 工具结果返回激活确认和 <active_skill> 内容
     （不重建系统提示）
  │
  ▼
LLM 在追加到历史的 Skill 工具结果中看到完整的 auto-coder 指令
LLM 按工作流步骤使用可用工具执行
```

### 后续对话

此前的工具结果保留在追加式对话历史中，`active_skills` 记录已激活集合。系统提示保持静态；激活或停用 Skill 不会改变已缓存前缀。正常上下文压缩可能摘要较早历史，因此 SKILL.md 应保持简洁。

### Skill 停用

```
tool_call: Skill({ "skill": "auto-coder", "action": "deactivate" })
  │
  ▼
Agent 从 active_skills 移除该 Skill，并通过工具结果告知模型不要再遵循此前加载的指令
（不重建系统提示）
返回: "Skill 'auto-coder' deactivated. Do not follow its previously loaded instructions."
```

## Skill 发现

Skill 按优先级从多个根目录中发现：

| 优先级 | 路径 | 作用域 |
|--------|------|--------|
| 1（最高） | `<workspace>/.clawseed/skills/` | 项目级 |
| 2 | `<workspace>/.claude/skills/` | 项目级（Claude Code 兼容） |
| 3 | `~/.clawseed/skills/` | 用户级 |
| 4（最低） | `~/.claude/skills/` | 用户级（Claude Code 兼容） |

可通过 `config.toml` 配置额外根目录：

```toml
[skills]
extra_roots = ["/opt/shared-skills", "/home/user/my-skills"]
```

名称冲突时，高优先级根目录优先。Skill 按其 manifest 中的 `name` 字段标识，而非目录名。

## 权限系统

Skill 通过 manifest.toml 中的 `permissions` 字段声明所需工具。激活时，Agent 逐项检查权限是否与当前工具注册表匹配：

| 权限 | 对应工具名 |
|------|-----------|
| `file_read` | `file_read` |
| `file_write` | `file_write`, `file_edit` |
| `shell_exec` | `shell` |
| `web_search` | `web_search` |
| `web_fetch` | `web_fetch` |
| `http_request` | `http_request` |
| `memory` | `memory_store`, `memory_update`, `memory_recall`, `memory_export`, `memory_forget`, `memory_purge` |
| `knowledge` | `knowledge` |
| `calculator` | `calculator` |
| `git` | `git` |
| `cron` | `cron_add`, `cron_list`, `cron_remove`, `cron_run`, `cron_runs`, `cron_update` |
| `backup` | `backup` |
| `glob_search` | `glob_search` |
| `content_search` | `content_search` |
| `llm_task` | `llm_task` |
| `pdf_read` | `pdf_read` |

未知权限会回退到精确工具名匹配。如果 Skill 需要的权限没有可用工具满足，激活会失败并给出清晰的错误信息。

## 配置

```toml
[skills]
enabled = true                # 启用/禁用 Skill 系统（默认: true）
max_active = 5                # 最大同时激活 Skill 数（默认: 5）
excluded = ["legacy-skill"]   # 从索引中排除的 Skill
extra_roots = []              # 额外的 Skill 根目录
```

## Skill 清单格式

### manifest.toml

```toml
[skill]
name = "auto-coder"
version = "0.3.0"
author = "your-name"
description = "Autonomous code generation agent. Reads context, writes code, runs tests."
category = "coding"
tags = ["Official", "Featured"]
license = "MIT"
permissions = ["file_read", "file_write", "shell_exec"]
triggers = ["write code", "implement feature", "make code changes"]
```

除 `name` 外所有字段可选。早期设计中的 `[[tools]]` 部分已弃用并被忽略 —— 如果存在会记录警告。

### SKILL.md

```markdown
---
name: auto-coder
description: "Autonomous code generation agent..."
version: 0.3.0
tags: [coding, official]
permissions: [file_read, file_write, shell_exec]
triggers: [write code, implement feature]
---

# Auto Coder

You are an autonomous coding agent.

## Workflow
1. **Understand the task.** Read the user's request carefully.
2. **Read before you write.** Use `file_read` to examine existing code.
3. **Plan your changes.** ...
```

SKILL.md 支持以 `---` 分隔的 YAML frontmatter。列表支持行内格式（`[a, b]`）和块格式。当 `manifest.toml` 和 SKILL.md frontmatter 同时存在时，`manifest.toml` 优先。

## 回合上下文渲染

### Skill 索引（动态上下文）

Skill 索引内容变化时，作为追加式动态上下文注入最新用户消息，不属于系统提示。

```xml
<available_skills>
  <skill name="auto-coder" triggers="write code, implement feature">
    Autonomous code generation. Reads context, writes code, runs tests.
  </skill>
  <skill name="web-researcher" triggers="research, find information">
    Deep web research with source citation.
  </skill>
</available_skills>
```

### 已激活 Skill 内容（位于 Skill 工具结果中）

```xml
<active_skill name="auto-coder">
# Auto Coder

You are an autonomous coding agent.

## Workflow
1. **Understand the task.** ...
</active_skill>
```

## Skill 工具 API

内置 `Skill` 工具接受两个参数：

| 参数 | 类型 | 必填 | 描述 |
|------|------|------|------|
| `skill` | string | 是 | `<available_skills>` 中的精确 Skill 名称 |
| `action` | string | 否 | `"activate"`（默认）或 `"deactivate"` |

Agent 在循环中拦截 Skill 工具调用。激活操作加载完整 Skill 内容、检查权限，并把指令放入工具结果以进入追加式历史；不会重建系统提示。工具结果包含人类可读的确认信息 —— 不会向 LLM、Hooks 或 Observers 暴露内部 JSON。停用操作更新激活集合并返回停用提示；系统提示和旧历史保持不变。

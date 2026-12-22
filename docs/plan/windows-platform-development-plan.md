# ClawSeed Windows 平台开发计划

> 状态：草案 v0.1，待评审
>
> 版本：v0.1 · 2026-12-20
>
> 关联文档：[Windows 发版验收清单](windows-release-acceptance-checklist.md)、[ACP 实施规划](acp-development-plan.md)、[ACP-0 协议契约](acp-0-contract.md)、[个人 Agent A2A 架构](personal-agent-a2a-architecture.md)、[架构总览](../zh/architecture.md)、[Tools 模块](../zh/modules/tools.md)、[Config 模块](../zh/modules/config.md)

## 1. 背景与目标

ClawSeed 的 Windows 目标不是单独做一个聊天页面，而是作为 **Windows 上的本地 Agent runtime**，优先通过 ACP 被 dsh-Go 等客户端调用，提供：

- 标准 ACP v1 stdio 服务；
- Windows 工作区文件读写与命令执行；
- 权限审批、取消、会话恢复；
- 读取 dsh-Go 模型渠道配置（环境变量）或本地 `clawseed.toml`；
- 可重复构建、可分发的 `clawseed.exe`。

当前验证路径：

```text
dsh-Go Windows UI
  → ACP stdio
  → clawseed.exe acp
  → ClawSeed Agent（工具 / 权限 / 模型 provider）
  → DeepSeek 或其他 OpenAI-compatible / Anthropic / Gemini 服务
```

### 1.1 设计原则

1. **平台隔离**：Windows 执行器放在 `clawseed-tools/src/platform/windows.rs`，不修改 Unix/Android 的 `platform/unix.rs` 与 Linux 运行时路径。
2. **协议标准优先**：ClawSeed 只依赖 ACP v1 公开语义；dsh-Go 专属能力通过标准可选能力或加法式扩展实现，不破坏通用 ACP 客户端兼容性。
3. **提示缓存不退化**：Windows 适配不修改 provider-visible 系统提示/工具定义；任何影响历史恢复的改动必须遵守仓库 prompt cache / context budget 不变量。
4. **安全默认**：密钥不以明文作为唯一方案；权限审批优先于工具执行；Windows 进程/路径边界 fail-closed。
5. **可验证**：每个阶段有自动化测试和 Windows 实机验收；不在无 Windows 测试的情况下宣称能力可用。

## 2. 当前基线（2026-12-20）

### 2.1 已完成

| 能力 | 状态 | 说明 |
|---|---|---|
| Windows 交叉构建 | 可用 | `x86_64-pc-windows-gnu` release 构建验证通过，产物 `clawseed.exe` 约 17MB |
| ACP v1 stdio 服务 | 可用 | `initialize`、`session/new`、`session/close`、`session/resume`、`session/prompt`、`session/update`、`session/cancel`、`$/cancel_request`、`session/request_permission` |
| dsh-Go 接入 | 已验证 | dsh-Go 自定义 Agent 配置 `clawseed.exe acp`，Windows 上完成真实 DeepSeek 对话测试 |
| 模型渠道环境变量 | 已实现 | 读取 dsh-Go 注入的 `OPENAI_*` / `ANTHROPIC_*` / `GEMINI_*`，优先级 `CLAWSEED_* > dsh-Go env > clawseed.toml` |
| Windows shell 执行器 | 基础可用 | 自动选择 Git Bash → pwsh → Windows PowerShell → cmd；已实测 Git Bash 执行 `echo` |
| 配置路径 | 可用 | 支持 `USERPROFILE` 回退，默认 `%USERPROFILE%\.clawseed\clawseed.toml` |
| 假 ACP CLI 测试 | 可用 | Rust 集成测试 12 个用例；另有 `tools/acp-mock-client.py` |
| Windows 构建脚本与 CI | 已实现 | `tools/build-windows.ps1`；`.github/workflows/ci.yml` 新增 `windows` job（`windows-latest`） |
| `[shell].backend` 配置 | 已实现 | `auto \| git-bash \| pwsh \| powershell \| cmd`；`CLAWSEED_WINDOWS_SHELL` 环境变量优先 |
| Windows shell 集成测试 | 已实现 | 9 个 Windows 测试：Git Bash 执行、配置 `cmd`、UTF-8 输出、超时、取消、输出截断等 |
| 后台任务锁竞争回退 | 已实现 | 多进程共享 workspace 时锁竞争回退为进程内内存存储，不再禁用后台任务；Windows 测试通过 |
| 显式环境变量覆盖 | 已实现 | `CLAWSEED_PROVIDER/MODEL/API_KEY/PROVIDER_URL` 更新 active profile，优先级高于 dsh-Go env 与 TOML |
| ACP 模型 configOptions | 已实现 | `session/new`/`session/resume` 返回模型 select configOptions；支持 `session/set_config_option` 切换模型 |
| ACP thought_level | 已实现 | 对 DeepSeek/MiniMax/GPT-5 或显式 reasoning 配置模型暴露 `thought_level` select configOption；支持 `session/set_config_option` 切换 reasoning effort 并发送 `config_option_update` |
| ACP usage_update | 已实现 | `TurnEvent::Metrics` 映射为 `usage_update`（used/size），供 dsh-Go 显示上下文用量 |
| ACP 图片输入与媒体准入 | 已实现 | `initialize` 声明 `promptCapabilities.image=true`；解析 ACP `image` block 并准入会话媒体；ACP 绑定本地 `MediaAdmitter`，`read_image`/`media_read` 可用；DeepSeek 默认支持 vision，工具媒体映射到 `tool_call_update` |
| ACP 结构化会话恢复 | 已实现 | `session/resume` 持久化并逐字节恢复 provider-visible 完整历史（系统提示、enriched user 内容与动态上下文标记、assistant tool_calls/tool results、media/attachment 引用）；旧版纯文本 transcript 保持兼容 |
| ACP stopReason 与结构化错误 | 已实现 | 支持 `end_turn`/`cancelled`/`max_tokens`/`max_turn_requests`/`refusal`；Provider 错误按鉴权/限流/上下文/网络/模型分类并脱敏返回 ACP error.data.kind + 可读 message |
| ACP 权限与工具事件增强 | 已实现 | 权限支持 `allow_once`/`allow_always`/`reject_once`/`reject_always` 及会话级记忆；工具事件包含 `in_progress`、`locations`、text/image `content` 与 file diff；shell 长耗时命令按 250ms 节流推送累计输出快照 |
| ACP 会话与内容块扩展 | 已实现 | `session/load` 历史与图片附件回放、`session/list`/`session/delete`、`config_option_update`/`session_info_update` 通知、`resource`/embeddedContext 文本与图片 blob 输入；`loadSession=true` |
| ACP MCP Client | 已实现（默认关闭） | `[acp].allow_client_mcp=true` 时连接客户端 `mcpServers`（stdio JSON-RPC `initialize`/`tools/list`/`tools/call`），注册为 `mcp__<server>__<tool>` 并走现有工具审批 gate；会话/子进程 drop 自动终止 |
| ACP 客户端 fs/terminal 桥接 | 已实现（默认关闭） | `[acp].allow_client_fs=true` + 客户端 `fs.readTextFile/writeTextFile` 能力时，`file_read`/`file_write`/`file_edit` 通过 `fs/*` 请求执行（read 支持 offset/limit 行切片）；`[acp].allow_client_terminal=true` + `terminal` 能力时 `shell` 通过 `terminal/create`/`wait_for_exit`/`output`/`release` 执行；均保留服务端路径策略与审批 gate |
| Windows 发版硬化 | 进行中 | 子进程 Job Object 清理；安全示例配置与 README 打包资产；`tools/build-windows.ps1 -Package` 与 `tools/package-windows.sh` 生成带 SHA256SUMS 的 ZIP；`packaging/windows/clawseed.nsi` + `tools/build-windows-installer.sh` 生成 per-user NSIS Setup EXE；`.github/workflows/windows-release.yml` 由独立的 `windows-v*` tag 触发（与 Android 的 `v*` 发布节奏解耦），测试+构建+打包并将 ZIP/Setup/`SHA256SUMS-windows.txt` 上传到 GitHub Release；验收清单见 [Windows 发版验收清单](windows-release-acceptance-checklist.md) |
| Windows 文件路径测试 | 已实现 | 含空格/中文 workspace、`子目录/笔记 文件.txt` 读写、glob/content_search、junction 逃逸拒绝 |
| Windows shell 边界测试 | 已实现 | 空格/中文路径、非零退出、输出截断、PowerShell UTF-8、Git Bash/cmd/PowerShell 配置选择 |
| `pdf_read` Windows 启用 | 已实现 | 增加 `rag-pdf` feature 传播（clawseed → agent/gateway → tools），Windows 构建启用 `acp,rag-pdf`；无 feature 时不再注册该工具 |
| `content_search` Windows 探测 | 已实现 | 自动发现 Git 安装目录 `usr/bin/grep.exe`，Windows 下默认注册 `content_search` |
| Windows 工具冒烟矩阵 | 已通过 | Windows `clawseed-tools` lib 369 tests + `tool_integration` 54 tests 全部通过（含 content_search、glob absolute root、git_operations、file/memory/knowledge/pdf/shell） |
| Windows cron 对齐 | 已实现 | `cron_shell_command` 在 Windows 复用 host shell 解析器（Git Bash 优先） |
| `DEEPSEEK_API_KEY` 环境变量 | 已实现 | 无 dsh-Go/CLAWSEED key 时自动注入 DeepSeek profile |

### 2.2 已知问题与缺口

- Windows shell 已覆盖基础执行、配置 Git Bash/cmd/PowerShell、UTF-8 中文输出、超时、取消、空格/中文路径、非零退出、输出截断；Job Object 孤儿进程保证仍待评估；
- 后台任务锁竞争已改为内存回退（多进程可创建任务，但非持有锁进程的结果不跨重启保留）；
- Windows CI 与构建脚本已加入，但尚未在 GitHub Actions 实际跑过；MSVC 发布流程待验证；
- Windows 上使用 `--no-default-features --features acp` 规避 `local-embedding`，本地 ONNX embedding 不可用；
- API key 当前存在明文 `clawseed.toml`；
- ACP 的 MCP Client 与客户端 fs/terminal 桥接均需显式配置（默认关闭）；`authenticate`/多用户认证仍按本地单用户 stdio 定位保持未实现；

## 3. 阶段路线

### P0：Windows 基础可用性

状态：实现完成（2026-12-21；Windows CI 仍需推送后在 GitHub Actions 首次验证；DPAPI 凭据存储按计划放 P2）。

目标：让 Windows 上能稳定完成真实编码任务，并通过 Windows CI 可重复验证。

#### P0.1 构建与 CI
- 新增 `tools/build-windows.ps1` 与 Windows CI job（GitHub Actions `windows-latest`）；
- 确定正式发布工具链：优先原生 **MSVC**；WSL MinGW 交叉构建保留为开发备用；
- 产物：
  - `clawseed.exe`（`--no-default-features --features acp`）
  - 配置模板/默认配置说明
  - SHA256
- CI 覆盖：Windows `cargo check/test`、Windows shell 集成测试、ACP mock client 测试。

验收：
- 干净 Windows 环境可一键构建并启动 `clawseed.exe acp`；
- CI 失败可阻止回归。

#### P0.2 Shell 执行器加固
- 增加配置（保留 `CLAWSEED_WINDOWS_SHELL` 作为覆盖）：

  ```toml
  [shell]
  backend = "auto" # auto | git-bash | pwsh | powershell | cmd
  ```

- 补齐 Windows 测试：
  - 超时与取消：进程/进程树是否被终止、退出码与输出状态；
  - `taskkill /T /F` 与 Job Object 清理（父进程退出后无孤儿进程）；
  - 非零退出码、大输出截断；
  - 带空格/引号/中文路径与命令；
  - PowerShell 5.1 / pwsh 输出编码统一为 UTF-8；
  - Git Bash 缺失时回退 pwsh → PowerShell → cmd；
  - `cmd.exe` 参数转义（必要时使用 raw_arg）；
  - `cwd` 与相对路径行为；
  - Git Bash `C:\...` 与 `/c/...` 路径混用处理。

验收：
- Windows 实测运行 `cargo`/`git`/文件操作脚本/失败命令/超时命令均行为符合预期。

#### P0.3 文件与后台任务可靠性
- 修复 Windows 后台任务 store 锁失败问题（多进程/多会话共享 workspace 时不得静默禁用）；
- 验证 `background_run`、cron、文件工具在 Windows 上的行为；
- 覆盖 `\\?\` 长路径、UNC、符号链接/路径逃逸、文件锁与并发会话。

验收：
- 两个以上 ClawSeed 进程/会话并存时后台任务仍可创建；
- 文件路径安全测试通过。

#### P0.4 配置与密钥安全
- 支持环境变量注入 API key（`CLAWSEED_API_KEY`、`DEEPSEEK_API_KEY` 等）并记录优先级；
- 文档明确 dsh-Go 渠道环境变量、`CLAWSEED_*` 与 `clawseed.toml` 的关系；
- 后续接入 Windows Credential Manager/DPAPI 或加密配置，避免分发包含明文 key 的压缩包。

### P1：ACP 与 dsh-Go 深度集成

目标：让 ClawSeed 在 dsh-Go 中的体验接近内置 Agent。

#### P1.1 模型设置与界面联动
- 在 `session/new` / `session/resume` 返回可用模型/configOptions；
- 实现 `session/set_config_option`（以及必要时 `session/set_mode` / legacy `session/set_model`）；
- 将 dsh-Go 模型渠道的 OpenAI/Anthropic/Gemini 协议与鉴权差异映射到 ClawSeed provider；
- 把 `TurnEvent::Metrics` 映射为 ACP `usage_update`，让 dsh-Go 显示 token/context/cost；
- 保留 `CLAWSEED_* > dsh-Go env > TOML` 优先级。

#### P1.2 ACP 能力补齐
- 完整 `stopReason` 映射：`end_turn`、`cancelled`、`max_tokens`、`max_turn_requests`、`refusal`；
- 工具事件增加 `in_progress`、`content`、`locations` 等展示字段；
- 权限支持 `allow_always` / `reject_always` 及会话级权限记忆；
- 实现 `session/load` 历史回放（按需）；
- 结构化错误映射：Provider 错误脱敏后回传，不再只显示 `Agent turn failed`；
- MCP：明确为后续独立工作项；当前接受并忽略 `mcpServers`，如需 dsh-Go peer MCP 工具则实现最小 MCP Client。

#### P1.3 会话恢复与 Prompt Cache 一致性
- 当前 `session/resume` 仅持久化文本 user/assistant transcript；
- 按仓库 prompt cache 不变量改造为持久化完整 provider-visible history：
  - enriched user content（含动态上下文 section 标记）；
  - assistant tool calls / tool results 结构化历史；
  - resume 后历史字节与 live session 一致，不重复注入动态上下文，不破坏系统提示前缀。

### P2：Windows 原生能力完善

1. **本地 embedding / ONNX Runtime**
   - 提供 Windows `onnxruntime.dll` 获取或打包方案；
   - 或明确 `--no-default-features` 下的 memory/检索降级能力；
   - Windows 测试 memory 检索。
2. **后台与系统集成**
   - 后台任务 store Windows 兼容锁；
   - cron/scheduler Windows 实测；
   - 可选托盘/自启动/单实例/更新器（若 ClawSeed 独立桌面运行）。
3. **稳定性与性能**
   - 启动时间、内存占用、release 体积基线；
   - 长任务、断线重连、被 dsh-Go 终止后的清理；
   - 日志脱敏与诊断包。
4. **安全**
   - DPAPI/凭据管理；
   - 代码签名与 SmartScreen 处理；
   - Windows 路径/命令执行策略专项安全审计。

### P3：跨平台 UI 与分发

- **继续使用 dsh-Go（推荐先做）**：保持 ACP 兼容，优先补 dsh-Go 实际使用的能力；不修改 dsh-Go 源码即可通过自定义 Agent 获得 Android/iOS/鸿蒙/Windows UI。
- **自建跨平台 UI（按需）**：
  - 注意 dsh-Go 为 AGPL-3.0，建议独立仓库 fork 或自研薄 ACP Client，不把 AGPL 代码并入 ClawSeed core；
  - 先提炼 Flutter UI + ACP client + session/permission 模型，再逐步替换/裁剪 DSH 专属模块；
  - 增加 ClawSeed 专属面板：模型渠道、记忆、技能、权限策略、诊断。
- **Windows 分发**：安装包/便携 zip、自动更新、配置迁移、代码签名。

## 4. 里程碑与验收总览

| 阶段 | 核心交付 | 出口标准 |
|---|---|---|
| P0 | Windows 构建 CI、shell 加固、后台锁修复、配置安全 | Windows CI 通过；dsh-Go 真实编码任务（shell/文件/后台/权限/取消/恢复）可用 |
| P1 | 模型 configOptions、usage_update、完整 ACP 能力、结构化 resume | dsh-Go 中模型切换/用量/权限/错误/恢复体验达标；ACP 契约测试完整 |
| P2 | Windows embedding、系统集成、性能与安全 | Windows 原生能力完整，release 性能/安全基线达标 |
| P3 | UI 策略落地与 Windows 分发 | 可用安装包/便携版；许可证与分发合规 |

## 5. 测试矩阵

| 测试层 | 覆盖内容 | 运行环境 |
|---|---|---|
| Rust 单元测试 | Windows shell 类型/参数构造/截断；config env 优先级 | Linux 可编译运行 + Windows CI |
| Windows 集成测试 | Git Bash/pwsh/powershell/cmd 真执行、超时/取消/编码/进程清理/路径 | Windows CI / 本地 Windows |
| ACP mock client 测试 | initialize/session/prompt/update/permission/cancel/resume/error | Linux + Windows |
| 真实联调 | dsh-Go Windows 自定义 Agent、真实模型对话、工具调用 | Windows 手动/发布门禁 |
| 安全回归 | 日志脱敏、审批防绕过、路径逃逸、明文密钥检查 | Linux + Windows |

## 6. 风险与对策

| 风险 | 影响 | 对策 |
|---|---|---|
| Windows shell 语义与 POSIX 差异 | 命令失败/输出乱码/进程残留 | Git Bash 优先 + PowerShell fallback；UTF-8 编码；Job Object/taskkill 测试 |
| Git Bash 不保证安装 | shell 工具行为变化 | 自动探测多路径；缺失回退 pwsh/powershell/cmd 并文档说明 |
| 后台任务文件锁跨进程互斥 | 多会话功能退化 | 实现 Windows 兼容锁/重试；并发集成测试 |
| dsh-Go 注入环境变量不完整或不稳定 | 模型配置失效 | 单元测试 + 真实 dsh-Go 联调；保留 TOML 兜底；明确优先级 |
| ACP 可选能力与规范演进 | 客户端兼容问题 | 锁定 v1 schema；只声明已实现能力；契约 golden 测试 |
| Resume 破坏 prompt cache | 成本上升/缓存失效 | 按仓库不变量保存完整结构化历史与 markers，测试 system_sha/prefix/cached tokens |
| Windows 本地 embedding 缺失 | 记忆检索质量下降 | 明确构建 feature；补充 ONNX Runtime 打包方案 |
| 明文密钥泄露 | 安全风险 | 环境变量/凭据管理；分发文档警告；轮换流程 |
| dsh-Go fork 许可与维护成本 | 合规/长期维护风险 | 优先保持外部 ACP 兼容；若 fork 独立仓库并遵循 AGPL-3.0 |

## 7. 待确认决策

1. Windows 正式发布是否统一使用 MSVC 原生构建？GNU 交叉构建是否仅作为开发/快速验证通道？
2. 是否把 `[shell].backend` 配置纳入近期 P0，还是在 P1 再做？
3. 后台任务锁问题优先用独立 per-session 存储、文件锁重试，还是换用 SQLite/Windows 命名锁？
4. 是否近期实现 ACP `configOptions` / `session/set_config_option`，还是先通过 dsh-Go 渠道环境变量覆盖模型设置？
5. MCP Client（stdio/HTTP MCP）放到 P1 还是长期后置？
6. 跨平台 UI 是继续依赖 dsh-Go，还是计划 fork/自研？若 fork，目标平台和许可证归属如何确定？
7. 本地 embedding 在 Windows 上是必选能力还是可选降级能力？

## 8. 代码与验证入口

- Windows shell 适配器：`crates/clawseed-tools/src/platform/windows.rs`
- Unix/Android 适配器（保持不变）：`crates/clawseed-tools/src/platform/unix.rs`
- ACP 服务：`crates/clawseed-acp/src/lib.rs`
- ACP 假客户端测试：`crates/clawseed-acp/tests/mock_client.rs`、`tools/acp-mock-client.py`
- 配置与 dsh-Go 环境变量映射：`crates/clawseed-config/src/schema/mod.rs`、`crates/clawseed-config/src/lib.rs`
- Windows 发布构建命令（参考）：

  ```powershell
  cargo build --release --target x86_64-pc-windows-msvc --no-default-features --features acp
  ```

  或 WSL 交叉：

  ```bash
  CC_x86_64_pc_windows_gnu=<mingw-gcc> \
  CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=<mingw-gcc> \
  cargo build --release --target x86_64-pc-windows-gnu --no-default-features --features acp
  ```

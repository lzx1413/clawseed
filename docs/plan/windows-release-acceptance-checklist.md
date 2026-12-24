# ClawSeed Windows ACP 发版验收清单

> 状态：P0/P1 已实现，P2/P3 待实施；本清单用于下一次 Windows ACP 发版验收。
>
> 适用目标：在 Windows 上通过 `clawseed.exe acp` 作为 dsh-Go 的 ACP Agent backend 发布。
>
> 当前使用说明：[ACP Agent 指南](../zh/acp-agent.md)、[架构总览](../zh/architecture.md)。内部待决策项见 [开放事项](open-items.md)。
>
> 验收原则：所有 P0 项必须通过；P1 项除明确标注“可选”外必须通过；每个验收项需保留命令输出、截图、日志或 SHA256 证据。

## 1. 版本与工作区

- [ ] 发布基于干净工作区：`git status --short` 无未提交改动。
- [ ] 发布提交已记录在 `CHANGELOG` 或 release notes 中，当前 commit SHA 明确。
- [ ] 版本号与 `clawseed --version` 输出一致。
- [ ] 远程 `main` 与 Windows 发布 tag（`windows-vX.Y.Z`，与 Android 的 `v*` 独立）一致。
- [ ] `Cargo.lock` 已提交，Windows 构建使用 `--locked`。
- [ ] 发布产物文件名包含版本与目标平台，例如 `clawseed-windows-x64-acp-vX.Y.Z.zip`。

## 2. Windows 构建与产物

- [ ] 在干净目录或干净 worktree 执行发布构建，不包含未提交的本地改动。
- [ ] 构建命令固定（在 Windows 宿主工具链执行；当前 CI/发布使用 `windows-latest`，GNU 交叉仅作开发备用）：
  ```powershell
  cargo build --release --locked `
    --no-default-features --features acp,rag-pdf
  ```
  或直接运行打包脚本 `./tools/build-windows.ps1 -Package`。
- [ ] Windows 构建脚本 `tools/build-windows.ps1` 可执行并通过，或已同步更新为同一构建参数。
- [ ] 产物为独立可运行的 `clawseed.exe`，无需用户本机安装 Rust 工具链。
- [ ] `clawseed.exe --version` 可运行。
- [ ] `clawseed.exe acp --help` 或 `clawseed.exe acp` 在无配置时可明确启动（或按预期提示配置错误）。
- [ ] 发布包包含：
  - `clawseed.exe`
  - `README-Windows.txt`（或 `README-Windows.md`）
  - 不含真实 API key 的示例配置 `clawseed.toml.example`
  - 版本说明 / 已知限制说明
- [ ] 发布包不包含 `.old`、调试日志、临时数据库、个人 `.dsh-go` 文件或测试夹具。
- [ ] 生成并记录 `SHA256`：
  ```powershell
  Get-FileHash .\clawseed.exe -Algorithm SHA256
  ```
- [ ] 发布包解压路径与 `clawseed.exe` 启动路径不含必须依赖开发目录的内容。

## 3. 配置与凭据

- [ ] 默认配置路径为 `%USERPROFILE%\.clawseed\clawseed.toml`，workspace 默认为 `%USERPROFILE%\.clawseed\workspace`。
- [ ] `USERPROFILE` 缺失或环境不同的情况下路径解析正确。
- [ ] 配置优先级明确且验证通过：`CLAWSEED_* > dsh-Go env > clawseed.toml`。
- [ ] dsh-Go 注入的模型渠道环境变量可用：
  - `OPENAI_API_KEY` / `OPENAI_BASE_URL` / `OPENAI_MODEL`
  - `ANTHROPIC_AUTH_TOKEN` / `ANTHROPIC_BASE_URL` / `ANTHROPIC_MODEL`
  - `GEMINI_API_KEY` / `GEMINI_MODEL`
- [ ] `DEEPSEEK_API_KEY` fallback 可用（无 dsh-Go/CLAWSEED key 时）。
- [ ] `deepseek-flash[1m]` 等 dsh-Go context suffix 被正确规范化，不向 API 发送非法模型名，并记录 context window。
- [ ] 发布包与默认配置文件中不存在明文 API key。
- [ ] 日志、错误输出、崩溃信息、ACP `error.data.detail` 均不包含 API key / Bearer token（验收时使用假 key 触发鉴权错误验证脱敏）。
- [ ] 已知限制文档明确说明：当前凭据管理/DPAPI 状态，以及如何安全配置 key。
- [ ] 可选（如已实现）：DPAPI/Windows Credential Manager 存储与读取验证。

## 4. ACP 协议与 dsh-Go 核心回归

在真实 dsh-Go Windows 客户端中完成以下检查（mock-client 测试不能替代本节）：

- [ ] dsh-Go 能通过自定义 ACP Agent 配置启动 `clawseed.exe acp`。
- [ ] `initialize` 成功：协议版本、`agentInfo`、能力声明与已实现能力一致。
- [ ] `session/new` 成功，`cwd` 校验正确，`configOptions` 至少包含 `model`。
- [ ] 模型选择器显示配置模型，`session/set_config_option` 切换模型成功并收到 `config_option_update`。
- [ ] 对 DeepSeek/MiniMax/GPT-5 或显式 reasoning 配置，`thought_level` 显示并可切换；切换后请求包含对应 reasoning 配置。
- [ ] 普通文本 prompt 可流式显示 assistant 回复。
- [ ] `usage_update` 能显示 input/context 使用量（used/size），数值随请求变化。
- [ ] `session/cancel` 能中止流式回复或工具调用，最终返回 `stopReason: "cancelled"`。
- [ ] 工具调用 UI 显示调用名称、参数、状态 `pending → in_progress → completed/failed`。
- [ ] 工具卡片显示 `locations`、file diff、文本或图片结果。
- [ ] `shell` 长耗时命令执行期间，dsh-Go 工具卡片能实时追加累计输出；结束后显示最终状态。
- [ ] 权限执行在 readonly 模式下对写操作弹出确认：
  - `allow_once` 执行成功
  - `allow_always` 后续同工具不再弹窗
  - `reject_once` 不执行
  - `reject_always` 后续同工具不再弹窗并保持拒绝
- [ ] 权限超时按拒绝处理，不执行工具。
- [ ] 权限拒绝/策略拒绝不会绕过 `SecurityPolicy`。

## 5. ACP 会话与媒体回归

- [ ] `session/resume` 能在进程重启后恢复会话。
- [ ] 恢复后的 provider 请求前缀与恢复前一致（system prompt 与历史消息字节稳定）。
- [ ] 历史工具调用/工具结果在恢复后仍为结构化消息，不退化为纯文本。
- [ ] 历史图片附件在恢复后仍可使用。
- [ ] `session/load` 能恢复会话并回放 user/assistant 文本、工具调用/结果与图片附件。
- [ ] `session/list` 能列出会话，包含 `sessionId`、规范化 `cwd`、标题、`updatedAt`，且最近会话排在前面。
- [ ] 首次 prompt 后 dsh-Go 收到 `session_info_update` 标题更新，会话列表标题正确。
- [ ] `session/delete` 能删除持久化会话与媒体目录；删除后 `session/resume` 返回 `-32002`。
- [ ] `session/close` 幂等，关闭后再次 prompt 返回 session not found。
- [ ] 图片 prompt（PNG/JPEG/WebP/GIF）可发送并被模型/工具处理；非法图片内容返回明确错误。
- [ ] `resource` 文本与图片 blob prompt block 可处理。
- [ ] 会话标题、模型切换、推理强度切换后系统提示与历史前缀不意外变化。

## 6. Windows 工具与平台冒烟矩阵

- [ ] 文件工具：空格/中文路径读写、编辑、父目录创建、路径越界拒绝、junction 逃逸拒绝。
- [ ] 搜索工具：`glob_search`、`content_search`（含 `include=*.txt`、`output_mode=content/count/files_with_matches`），在 Git Bash / Git grep 环境无超时。
- [ ] shell 工具：Git Bash 优先，`cmd`/PowerShell 配置可切换；中文/空格路径、非零退出、输出截断、超时、取消均正确。
- [ ] `background_run` / `background_status` / `background_cancel` 可启动、查询、取消；锁竞争时降级为进程内存储不阻塞任务。
- [ ] `pdf_read` 在 Windows release 构建中可用（`rag-pdf` 已启用）。
- [ ] `read_image` / `media_read` 可用，返回媒体 ID，不泄露本地路径。
- [ ] `git_operations` 能发现 Git for Windows 的 `git.exe` 并执行 status/diff/log。
- [ ] `memory_*`、`user_profile_*`、`knowledge_tool` 基本读写正常。
- [ ] `cron_*` 创建、列出、删除与 Windows 调度命令格式正常。
- [ ] 不可用工具（如无运行时支持的插件/未配置凭据的 web_search）不被注册为可调用工具。
- [ ] “列出的工具都可以调用”，不存在提示词已暴露但调用时报 unavailable 的工具。

## 7. 可选能力验收（按配置开启时）

### 7.1 客户端文件系统 / 终端桥接

- [ ] 默认关闭时行为与本地工具完全一致，不发送客户端请求。
- [ ] `allow_client_fs = true` 且客户端声明 fs 能力时：
  - `file_read` 通过 `fs/read_text_file`，`offset`/`limit` 生效；
  - `file_write` 通过 `fs/write_text_file`；
  - `file_edit` 通过客户端读取后写回。
- [ ] `allow_client_terminal = true` 且客户端声明 terminal 能力时，`shell` 走 `terminal/create` / `wait_for_exit` / `output` / `release`，超时会 kill 并释放。
- [ ] 客户端请求取消、session 关闭、EOF 时 pending 请求被清理。

### 7.2 MCP Client

- [ ] 默认关闭时 `mcpServers` 只记录警告并忽略，不影响会话。
- [ ] `allow_client_mcp = true` 时能连接 stdio MCP server，完成 initialize/tools/list。
- [ ] MCP 工具以 `mcp__<server>__<tool>` 注册，工具参数 schema 与 server 一致。
- [ ] MCP 工具调用经过现有审批 gate，不绕过 `SecurityPolicy`。
- [ ] MCP server 异常退出、超时、会话关闭时不会遗留子进程。
- [ ] `tools/list_changed` 刷新与 MCP resources/prompts 行为如出现在发布说明中，需按当前实现单独验收；ACP 客户端 MCP 桥接只支持 stdio，HTTP/SSE 不作为 ACP 客户端 bridge 能力。

## 8. 进程、后台与稳定性

- [ ] ACP 进程退出/被 dsh-Go 终止后，不遗留长时间运行的 shell、background、MCP 或 terminal 子进程。
- [ ] 取消/超时后子进程树被清理（Windows `taskkill /T` 或 Job Object 策略验证）。
- [ ] 并发 Session 数达到配置上限时返回明确 `-33001`，不会崩溃。
- [ ] 同一 Session 并发 prompt 返回 `-33000`。
- [ ] 畸形 JSON、未知方法、非法参数不会导致进程崩溃。
- [ ] 断线/EOF 时取消活跃 turn、pending permission 与 pending client request。
- [ ] 会话文件损坏时不会阻止服务启动，并有日志警告。
- [ ] 长会话、长工具输出、大图片均不会使进程 OOM 或卡死。
- [ ] 启动时间、空闲内存、典型会话内存、release 二进制体积记录在发版说明中。

## 9. 安全与日志

- [ ] ACP 不暴露未声明的危险能力；`authMethods` 与当前本地模式一致。
- [ ] 路径穿越、绝对路径越界、内部目录访问、symlink/junction 逃逸均被拒绝。
- [ ] 日志脱敏覆盖 `sk-*`、Bearer token、API key/token/secret 赋值。
- [ ] debug 日志不会输出完整 prompt 中的敏感信息到不安全位置（或文档明确告知）。
- [ ] 发布说明包含安全注意事项（本地单用户边界、API key 保护、MCP/客户端桥接的 opt-in 风险）。
- [ ] 安全回归测试无新增失败。

## 10. 文档与交付

- [ ] `README-Windows` 包含：解压、配置、dsh-Go 添加自定义 ACP Agent、示例 `clawseed.toml`、网络代理/模型配置说明。
- [ ] 文档列出已知限制：
  - 本地单用户 stdio，无 `authenticate`/网络 ACP server
  - MCP / client fs / terminal 默认关闭及启用方式
  - Windows 本地 embedding/ONNX 状态
  - 未声明/未实现的可选 ACP 通知与模式（如本地单用户认证、非 stdio 传输等）
- [ ] 文档给出故障排查：日志位置、常见 401/400、session not found、工具超时、shell backend 选择。
- [ ] 发版产物、SHA256、提交 SHA、测试结果汇总归档。
- [ ] 若使用 GitHub Actions：`windows` job 绿灯，或明确记录尚未在 CI 执行但本地已验证。

## 11. 验收出口标准

- [ ] 第 1～6、8～10 节全部 P0 项通过；第 7 节按发布包承诺的能力执行。
- [ ] 至少完成一次真实 dsh-Go Windows 端到端会话（含图片、工具、权限、取消、resume、长任务进度）。
- [ ] 无阻塞级缺陷（P0/P1 bug）。
- [ ] 发布负责人记录：产物路径、SHA256、验收日期、验收人、遗留非阻塞问题列表。

## 12. 后续阶段（P2/P3，不阻塞当前 ACP 发布）

- [ ] Windows 本地 embedding / ONNX Runtime 打包方案，或明确 `--no-default-features` 下的降级行为；补 Windows memory 检索验证。
- [ ] DPAPI / Windows Credential Manager 凭据存储，避免仅依赖明文 `clawseed.toml`。
- [ ] 代码签名、SmartScreen 处理与发布安全审计。
- [ ] Windows 启动时间、内存、release 体积基线和长任务/被终止后的清理验证。
- [ ] 跨平台 UI 决策：继续依赖 dsh-Go，或独立 fork/自研薄 ACP Client（若 fork 需确认 AGPL-3.0 合规）。
- [ ] `windows-release.yml` / `ci.yml` 的 `windows` job 实际运行记录归档。

## 验收记录模板

| 项目 | 结果 | 证据 |
|---|---|---|
| 发布 commit / tag |  |  |
| Windows exe SHA256 |  |  |
| 构建方式 / 工具链 |  |  |
| dsh-Go 版本 |  |  |
| 模型 / channel |  |  |
| 真实 dsh-Go 回归 |  |  |
| Windows 工具冒烟 |  |  |
| 权限/取消/resume/load |  |  |
| 图片/长任务进度 |  |  |
| 凭据与日志脱敏 |  |  |
| 遗留非阻塞问题 |  |  |
| 验收结论 | 通过 / 有条件通过 / 不通过 |  |

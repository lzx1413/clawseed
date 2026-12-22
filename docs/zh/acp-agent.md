# 面向 dsh-Go 桌面版的 ACP Agent

ClawSeed 可以作为 [Agent Client Protocol (ACP) v1](https://agentclientprotocol.com/)
stdio Agent 后端，供 [dsh-Go](https://github.com/ccch1mneyyy/dsh-Go) 桌面版等客户端调用。
桌面应用将 `clawseed` 作为子进程启动，通过 stdin/stdout 交换 JSON-RPC，无需启动
Gateway 服务、监听 HTTP 端口或常驻后台服务。

通过 `windows-v*` 标签发布的 Windows x64 安装包包括：

- `ClawSeed-Setup-<version>-x64.exe` — 按用户安装的安装程序（推荐）
- `clawseed-windows-x64-acp-<version>.zip` — 便携版压缩包
- `SHA256SUMS-windows.txt` — 发布文件校验和

ACP 适配器本身是平台无关的，通过 Cargo feature `acp` 启用；Windows x64 是当前
提供预打包产物的桌面目标。

## Windows 安装

### 安装程序（推荐）

1. 从 GitHub Release 下载 `ClawSeed-Setup-<version>-x64.exe`，并使用
   `SHA256SUMS-windows.txt` 校验文件。
2. 运行安装程序。默认按用户安装到
   `%LOCALAPPDATA%\Programs\ClawSeed\clawseed.exe`，将安装目录加入当前用户
   `PATH`，并且仅在不存在配置时创建 `%USERPROFILE%\.clawseed\clawseed.toml`，
   绝不覆盖已有配置。
3. 注销/重新登录，或重启 Windows Explorer 与 dsh-Go，使新的 `PATH` 生效。
   如果客户端无法从 `PATH` 找到 `clawseed`，请在 Agent 配置中填写完整路径。
4. 可在 Windows 设置 → 应用 中卸载。卸载会移除安装目录对应的 `PATH` 条目，
   并保留用户配置与工作区数据。

### 便携版 ZIP

将压缩包解压到固定目录（例如 `C:\Tools\clawseed`），并使用
`C:\Tools\clawseed\clawseed.exe` 作为 ACP Agent 命令。压缩包包含
`clawseed.exe`、`clawseed.toml.example`、`README-Windows.txt` 和
`SHA256SUMS.txt`。

## 配置 dsh-Go

在 dsh-Go 中添加 Custom ACP Agent：

| 字段 | 值 |
|------|-----|
| 名称（Label） | `ClawSeed` |
| 命令（Command） | `clawseed`（安装版，需重启 dsh-Go）或 `%LOCALAPPDATA%\Programs\ClawSeed\clawseed.exe` |
| 参数（Args） | `acp` |

然后为该 Agent 绑定/选择 dsh-Go 中已配置的模型通道。

### 模型通道与环境变量

dsh-Go 启动 Agent 时会注入绑定通道的 `OPENAI_*`、`ANTHROPIC_*` 或 `GEMINI_*`
环境变量（API Key、Base URL、模型名和上下文窗口后缀）。ClawSeed 会自动使用这些
值，因此在这种方式下不需要在 `clawseed.toml` 中填写 API Key。

配置优先级如下：

```text
CLAWSEED_* 环境变量 > dsh-Go 注入的通道环境变量 > clawseed.toml
```

dsh-Go 的上下文后缀（例如 `deepseek-flash[1m]`）会规范化为 API 模型名
（`deepseek-flash`），同时保留其隐含的上下文窗口（例如 `[1m]` 表示 1 MiB
tokens）。

如果不使用 dsh-Go 通道注入，也可以通过 `DEEPSEEK_API_KEY`、
`CLAWSEED_API_KEY` 或显式配置文件提供凭据：

```powershell
clawseed.exe acp --config C:\Private\clawseed.toml
```

可以将 `clawseed.toml.example` 复制到 `%USERPROFILE%\.clawseed\clawseed.toml`
作为起点。不要把包含真实 API Key 的配置文件提交或分享给他人，建议优先使用环境
变量或 dsh-Go 通道凭据。

## 配置项

ACP 配置位于 `[acp]`：

```toml
[acp]
enabled = true
max_concurrent_sessions = 2
permission_timeout_secs = 120

# 可选桥接，默认关闭。
allow_client_fs = false       # 通过 ACP 客户端文件系统执行文件工具
allow_client_terminal = false # 通过 ACP 客户端终端执行 shell
allow_client_mcp = false      # 连接客户端提供的 stdio MCP server
```

客户端文件系统/终端桥接与客户端 MCP 默认关闭，因为它们会通过 ACP 客户端访问或
执行资源，并绕过部分本地工具路径。除非客户端支持且你接受这一边界，否则请保持
关闭。

Windows 上会自动选择 Shell：

```text
Git Bash -> pwsh -> Windows PowerShell -> cmd.exe
```

建议安装 Git for Windows 以获得更好的 POSIX 命令兼容性。可通过
`[shell].backend = "auto" | "git-bash" | "pwsh" | "powershell" | "cmd"`
或 `CLAWSEED_WINDOWS_SHELL` 环境变量覆盖。

## ACP 能力

- **会话生命周期**：`initialize`、`session/new`、`session/resume`、
  `session/load`、`session/list`、`session/delete`、`session/close`、
  `session/prompt`、`session/cancel`、`$/cancel_request`、
  `session/request_permission`、`session/set_config_option`。
- **流式更新**：助手文本/思考、工具调用、执行中更新、工具位置与 diff/内容，
  以及长耗时 Shell 命令的累计进度输出。
- **提示与媒体**：文本与图片提示、`read_image` / `media_read`、DeepSeek 视觉
  能力推断、`resource` 与 `embeddedContext` 文本/图片块，以及 `session/load`
  图片重放。
- **权限**：`allow_once`、`allow_always`、`reject_once`、`reject_always`，
  支持会话级权限记忆并强制执行 `SecurityPolicy`。
- **配置与用量**：模型选择、`thought_level` 推理强度配置，以及上下文/token
  用量更新。
- **错误与停止原因**：完整映射 `stopReason`（`end_turn`、`cancelled`、
  `max_tokens`、`max_turn_requests`、`refusal`），并提供结构化、已脱敏的
  Provider 错误。
- **历史与缓存一致性**：持久化 Provider 可见的结构化历史以支持恢复，保持
  cached prompt 前缀字节稳定；通过 `session_info_update` 与 `session/list`
  暴露会话标题。
- **Windows 运行时加固**：子 Shell 关闭 stdin、限制输出大小，超时/取消时通过
  Windows Job Object（kill-on-close，失败时回退 `taskkill /T /F`）清理子进程树，
  并为长耗时命令提供流式进度。

## 构建与打包

Windows（PowerShell）：

```powershell
# 测试并构建启用 ACP 的 release 二进制
./tools/build-windows.ps1

# 构建并打包 ZIP 与 NSIS Setup EXE（需安装 NSIS 3.x）
./tools/build-windows.ps1 -Package -Version 0.7.6
```

构建参数为 `--no-default-features --features acp,rag-pdf`。产物写入 `dist/`
（PowerShell）或 `target/windows-dist/`（交叉打包脚本）。Linux 交叉编译命令和发布
工作流说明参见[构建与测试](build-and-test.md)。

## 故障排查

- **dsh-Go 找不到 `clawseed`**：安装后重启 dsh-Go（或注销/重新登录），或直接
  使用完整路径 `%LOCALAPPDATA%\Programs\ClawSeed\clawseed.exe`。
- **401 / 认证错误**：检查 dsh-Go 模型通道绑定及其 API Key，或设置
  `DEEPSEEK_API_KEY` / `CLAWSEED_API_KEY`。
- **直接配置 Provider 时出现 400 模型错误**：如果 Provider 不接受 dsh-Go 的
  上下文后缀，请移除后缀。
- **Agent 日志**：在 Args 中加入 `--debug` 可在 stderr 输出更多 ACP 诊断信息；
  dsh-Go 的 agent-host 日志位于
  `%USERPROFILE%\.dsh-go\agents\logs\agent-host.log`。
- **会话文件**：`%USERPROFILE%\.clawseed\workspace\acp\sessions\`；媒体文件位于
  `%USERPROFILE%\.clawseed\workspace\acp\media\`。

## 已知限制

- 本地单用户 stdio Agent，不提供 ACP 网络服务（TCP/HTTP/WebSocket）或多用户认证流程。
- 未暴露 `session/set_mode` / modes，模型与推理强度通过 `configOptions` 配置。
- 客户端文件系统/终端桥接与客户端 MCP 默认关闭，需要显式启用；客户端 MCP
  桥接仅支持 stdio。
- 打包的 Windows 版本未内置本地 Embedding/ONNX 运行时。
- `clawseed.toml` 中的 API Key 为明文存储；请限制文件权限，优先使用环境变量或
  dsh-Go 通道凭据。

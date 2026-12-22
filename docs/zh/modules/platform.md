# 平台适配层

## 原则

协议与模块 trait 以平台无关的方式描述能力，具体操作系统集成放在平台适配层：

- `clawseed-api` 只定义 trait 和共享类型，不包含 `cfg(target_os)`、`cfg(unix)`、`std::os::`、`libc`、Android feature 分支或系统路径。
- `clawseed-config`、`clawseed-agent`、`clawseed-tools`、`clawseed-memory`、`clawseed-gateway` 暴露中性接口，通过 trait 或注入数据接收平台信息。
- 环境变量、系统路径、原生库加载、shell/runtime 细节和平台私有配置扩展由平台适配器负责。
- 平台 Cargo feature 只用于选择适配器 wiring，不改变核心协议语义。

`crates/clawseed-api/tests/platform_neutral.rs` 守卫测试会在 `clawseed-api/src` 重新出现平台构造时让 CI 失败。

## 当前适配器

### Prompt 平台信息

`clawseed_agent::platform::PlatformInfo` 提供 `os`、`arch` 和适配器注入的 `details`。`prompt.rs` 中的 `PlatformSection` 只负责渲染这些字段。

`PlatformInfo::current()` 是当前构建目标的本地适配器；启用 `android` feature 时携带 Android shell/toybox 与客户端可视化说明。嵌入方可调用 `AgentBuilder::platform_info()` 显式注入。

### 文件系统访问策略

`clawseed_config::workspace::filesystem_policy()` 返回 `(extra_roots, writable_roots, mounts)`，挂载类型使用中性的 `clawseed_api::tool_context::BindMount`。

配置中的 `filesystem.extra_roots` 与 `filesystem.writable_roots` 由核心处理；平台额外项来自 `clawseed_config::platform::FilesystemAccessAdapter`：

```rust
pub trait FilesystemAccessAdapter: Send + Sync {
    fn augment(&self, config: &Config, access: &mut PlatformFilesystemAccess);
}
```

`platform_filesystem_access()` 选择当前生效的适配器。Android（`target_os = "android"` 或 `android` feature）使用 `AndroidFilesystemAdapter`：

- 从保留的 `[filesystem]` 平台扩展表读取 `phone_access`（或由 `CLAWSEED_FS_PHONE_ACCESS` 环境变量覆盖）；
- 获得授权且 `/storage/emulated/0` 存在时，将其加入可读/可写根并挂载为 `/sdcard`；
- 将 `CLAWSEED_FS_ANDROID_EXTERNAL_DIR` 加入两个根并挂载为 `/external`。

其它平台使用 `NoopFilesystemAdapter`。

`[filesystem]` 中的平台键保存在 `FilesystemConfig.platform: toml::Table`，因此已有包含 `phone_access` 的配置仍可加载和往返序列化，而核心 schema 不需要了解 Android 术语。平台环境变量由适配器读取，不再放在 `Config::apply_env_overrides()` 中。

### 命令执行

`clawseed_tools::command` 定义平台无关协议：`CommandRequest`、`CommandOutput`、`CommandTermination`、`CommandExecutor` trait、`CommandRuntime`（执行器注册表），以及不透明字符串形式的 `CommandBackend` 标识。

- `CommandRuntime::standard()` 通过 `clawseed_tools::platform::command_runtime()` 选择适配器。
- `HostShellExecutor`（`shell.rs`）是宿主工作区 shell 适配器；Unix 实现位于 `platform/unix.rs`（POSIX `sh -c`、进程组、信号、有界输出）。Windows 实现位于 `platform/windows.rs`，自动选择 Git Bash、`pwsh`、Windows PowerShell 或 `cmd.exe`（可通过 `[shell].backend` 或 `CLAWSEED_WINDOWS_SHELL` 覆盖），关闭 stdin、限制捕获输出大小、为长耗时命令流式上报累计进度，并通过 Windows Job Object（`KILL_ON_JOB_CLOSE`，失败时回退 `taskkill /T /F`）配合超时/取消处理终止整个子进程树。它接受历史 `android` 别名并解析为 `host`，别名只在适配器内部解析，不会出现在 schema 中。
- `LinuxCommandExecutor`（`platform/linux.rs`）是 Linux 用户态 runtime 适配器（tawcroot/PRoot），仅在 Unix 构建注册，其描述通过 runtime schema 发布。
- `linux_exec.rs` 现在只是 runtime 引擎之上的薄工具适配器：仅定义 `LinuxExecTool` / `RuntimeStatusTool` 的 schema 与分发，tawcroot/PRoot 布局、执行、锁、guest 挂载与清理均位于 `platform/linux.rs`。
- 核心工具注册表不再直接 import Linux 工具实现，而是通过 `platform::supplemental_tools()` 与 `platform::host_command_available()` 按当前 `CommandRuntime`/host 命令能力决定是否注册 `linux_exec`、`runtime_status`、`shell` 与 `background_run`。
- `command_schema()` 从 runtime 已注册的 executor 动态生成 `backend` 枚举与描述，新增后端不需要改协议。
- `BackgroundJobManager` 与工具共用同一 runtime 注册表，后台快照保存规范化后的后端 ID。
- `clawseed_tools::registry` 不再用 `feature = "android"` 移除 cron/backup/git 工具，平台差异由适配器决定而不是核心注册分支。
- ACP v1 stdio 后端（`clawseed-acp`，Cargo feature `acp`）由二进制入口选择，不经过 Gateway。在 Windows 上作为 dsh-Go 桌面版 Agent 打包发布，详见[面向 dsh-Go 桌面版的 ACP Agent](../acp-agent.md)。

### 本地 embedding 模型供应

`clawseed_memory::model_cache` 使用平台无关逻辑校验已缓存模型文件，缺失资产交给 `LocalEmbeddingProvisioner`：

- `crate::platform::local_embedding_provisioner()` 选择适配器（`target_os = "android"` 或 `android` feature）。
- `AndroidProvisioner` 拒绝服务端下载模型（模型由 Android 应用记忆设置下载），runtime 预加载返回 `None`（ONNX Runtime 由应用打包）。
- `DesktopProvisioner` 从 ort-sys CDN 下载模型/tokenizer 和 ONNX Runtime 动态库（支持 Linux/macOS 目标），使用按平台区分的库文件名；不支持的平台返回明确错误而不是编译失败。
- `embeddings.rs` 只调用 `ensure_model_available()` / `ensure_runtime_available()` 并按返回路径预加载，不再包含 Android cfg 分支。

### 状态与凭据文件安全

- `clawseed_tools::platform::fs` 负责私有目录权限和 Android `flock` 兜底；`background/store.rs` 调用 `secure_directory()` 与 `try_lock_exclusive()`。
- `clawseed_providers::platform::fs` 负责私有凭据写入（Unix 下 `0o600`）；ChatGPT token 刷新与 auth profile 持久化均通过它写入。
- `clawseed_config::platform::fs` 以仅当前用户可读写的权限写入本地加密密钥。

### Gateway 安全文件打开

`clawseed_gateway::platform::SafeFileOpener` 抽象防符号链接读取：

- `UnixSafeFileOpener` 使用 `rustix` 的 `O_PATH`/`O_NOFOLLOW` 逐级打开，并保留 Android SELinux 兼容行为。
- `FallbackSafeFileOpener` 在非 Unix 目标上使用 canonicalize 包含检查。
- `media.rs` 只调用选中的打开器，不再包含 Unix `cfg` 分支。

### 命令敏感路径策略

`clawseed_agent::platform::forbidden_path_argument()` 提供 `SecurityPolicy` 使用的平台敏感路径检查（Unix 系统路径与 `~user` 路径，Windows SAM/SYSTEM/SECURITY 与 `.ssh` 路径）。

### 插件宿主与 Linux guest 挂载

- `clawseed_tools::platform::plugins::PluginRuntime` 是平台无关的插件启动边界；`platform::plugin_runtime()` 选择当前适配器，`plugins.rs` 不再包含 `cfg(unix)` 分支。
- `platform/linux.rs` 中的 `LinuxPluginRuntime` 在 Unix 上实现该 trait；非 Unix 构建使用 `UnsupportedPluginRuntime` 并返回明确错误。
- `platform::append_linux_guest_system_mounts()` 负责 Android 专用的 `/system`、`/apex` 挂载，使 `linux_exec.rs` 不再包含 `target_os` 分支。

### 外部工具能力检测与 cron shell

- `clawseed_tools::platform::capabilities` 使用 `which` 解析外部可执行文件（`rg`/`grep`、`git`）。`ContentSearchTool` 与 `GitOperationsTool` 提供 `is_available()`，缺失时返回明确错误，并在注册表中跳过不可用的工具。
- `clawseed_agent::platform::cron_shell_command()` 按当前平台构造 cron shell 调用：Unix 在校验 `sh` 存在后使用 `sh -c`；Windows 优先 `sh`，否则回退 `COMSPEC /C`；不支持的平台返回错误。

## 迁移状态

平台相关逻辑已集中在各 crate 的 `platform/` 适配器模块中；核心协议、trait 与工具模块不再包含 `cfg(target_os)`/`cfg(unix)` 行为分支。仍然存在的原生/运行时依赖属于能力或依赖层面：SQLite/QuickJS/ONNX Runtime 库和外部可执行文件（`rg`/`grep`、`git`、`sh`），均在运行时检测或明确报错。

## 新增平台行为的步骤

1. 若能力需要共享，先在对应核心模块定义中性 trait 或数据类型。
2. 在平台适配器模块中实现（例如 `config/src/platform/android.rs`、`agent/src/platform.rs`）。
3. 通过小的 dispatch 函数或 feature wiring 选择实现。
4. 系统环境变量、路径、二进制和 cfg 属性留在适配器内部。
5. 为适配器补测试，同时保证核心测试保持平台无关。

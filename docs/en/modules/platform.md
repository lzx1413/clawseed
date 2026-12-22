# Platform Adapters

## Principle

Protocols and module traits describe capabilities in a platform-neutral way. Concrete OS integrations belong in platform adapters:

- `clawseed-api` defines traits and shared types only. It must not contain `cfg(target_os)`, `cfg(unix)`, `std::os::`, `libc`, Android feature branches, or OS-specific paths.
- `clawseed-config`, `clawseed-agent`, `clawseed-tools`, `clawseed-memory` and `clawseed-gateway` expose neutral interfaces and accept platform facts through traits or injected data.
- Platform adapters own environment variables, OS paths, native library loading, shell/runtime details, and platform-specific config extensions.
- A platform Cargo feature selects adapter wiring. It should not change core protocol semantics.

A guard test in `crates/clawseed-api/tests/platform_neutral.rs` fails CI if platform constructs are added back to `clawseed-api/src`.

## Current Adapters

### Platform prompt info

`clawseed_agent::platform::PlatformInfo` provides `os`, `arch`, and adapter-supplied `details`. `PlatformSection` in `prompt.rs` only renders those fields.

`PlatformInfo::current()` is the local adapter for the active build target. It carries Android shell/toybox and client visualization notes when the `android` feature is enabled. Embedders can inject explicit values through `AgentBuilder::platform_info()`.

### Filesystem access policy

`clawseed_config::workspace::filesystem_policy()` returns `(extra_roots, writable_roots, mounts)` using the neutral `clawseed_api::tool_context::BindMount` type.

Configured `filesystem.extra_roots` and `filesystem.writable_roots` are handled by the core. Platform-specific additions come from a `clawseed_config::platform::FilesystemAccessAdapter`:

```rust
pub trait FilesystemAccessAdapter: Send + Sync {
    fn augment(&self, config: &Config, access: &mut PlatformFilesystemAccess);
}
```

`platform_filesystem_access()` selects the active adapter. On Android (`target_os = "android"` or the `android` feature), `AndroidFilesystemAdapter`:

- reads `phone_access` from the preserved `[filesystem]` platform extension table (or the `CLAWSEED_FS_PHONE_ACCESS` env override);
- mounts `/storage/emulated/0` as `/sdcard` and adds it to readable/writable roots when granted;
- mounts `CLAWSEED_FS_ANDROID_EXTERNAL_DIR` as `/external` and adds it to both root lists.

Other platforms use `NoopFilesystemAdapter`.

Platform keys in `[filesystem]` are kept in `FilesystemConfig.platform: toml::Table`, so existing configs containing `phone_access` still load and round-trip without the core schema knowing Android terminology. Platform environment variables are read by the adapter, not by `Config::apply_env_overrides()`.

### Command execution

`clawseed_tools::command` defines the platform-neutral protocol: `CommandRequest`, `CommandOutput`, `CommandTermination`, the `CommandExecutor` trait, `CommandRuntime` (executor registry), and the opaque string-like `CommandBackend` identifier.

- `CommandRuntime::standard()` delegates adapter selection to `clawseed_tools::platform::command_runtime()`.
- `HostShellExecutor` (`shell.rs`) is the native workspace shell adapter. On Unix its implementation lives in `platform/unix.rs` (POSIX `sh -c`, process groups, signals, bounded output). On Windows it lives in `platform/windows.rs`, automatically selecting Git Bash, `pwsh`, Windows PowerShell, or `cmd.exe` (override with `[shell].backend` or `CLAWSEED_WINDOWS_SHELL`), closing stdin, bounding captured output, streaming cumulative progress for long commands, and using a Windows Job Object (`KILL_ON_JOB_CLOSE`, with `taskkill /T /F` fallback) plus timeout/cancellation handling to terminate the whole child tree. It accepts the legacy `android` alias for `host`; aliases are resolved by the adapter but never advertised in schemas.
- `LinuxCommandExecutor` (`platform/linux.rs`) is the Linux user-space runtime adapter (tawcroot/PRoot). It is registered only when compiled for Unix, and its description is published through the runtime schema.
- `linux_exec.rs` is now a thin tool adapter over the runtime engine: it only defines `LinuxExecTool` / `RuntimeStatusTool` schemas and dispatch, while tawcroot/PRoot layout, execution, locks, guest mounts and cleanup live in `platform/linux.rs`.
- The core tool registry does not import Linux tool implementations. It queries `platform::supplemental_tools()` and `platform::host_command_available()`, which gate `linux_exec`, `runtime_status`, `shell` and `background_run` on the active `CommandRuntime` and host command capability.
- `command_schema()` builds the `backend` enum and description from the executors registered in the runtime, so adding a backend does not change the protocol.
- `BackgroundJobManager` and the tools use the same runtime registry; background snapshots store the canonical backend id.
- Tool registration in `clawseed_tools::registry` no longer uses `feature = "android"` to remove cron/backup/git tools. Platform behavior is selected through adapters, not core registry branches.
- The ACP v1 stdio backend (`clawseed-acp`, Cargo feature `acp`) is selected by the binary rather than the gateway. On Windows it is packaged as the desktop agent for dsh-Go; see [ACP Agent for dsh-Go Desktop](../acp-agent.md).

### Local embedding model provisioning

`clawseed_memory::model_cache` verifies cached model files with platform-neutral logic and delegates missing-asset provisioning to `LocalEmbeddingProvisioner`:

- `crate::platform::local_embedding_provisioner()` selects the adapter (`target_os = "android"` or the `android` feature).
- `AndroidProvisioner` rejects server-side model downloads (models come from the Android app's memory settings) and returns `None` for runtime preload because ONNX Runtime is bundled in the app.
- `DesktopProvisioner` downloads model/tokenizer files and the ONNX Runtime dynamic library from the ort-sys CDN for supported Linux/macOS targets, using per-platform library filenames. Unsupported targets return a clear error instead of failing to compile.
- `embeddings.rs` only calls `ensure_model_available()` / `ensure_runtime_available()` and preloads the returned library path; no Android cfg branches remain there.

### State and credential file safety

- `clawseed_tools::platform::fs` owns private directory permissions and the Android `flock` fallback; `background/store.rs` calls `secure_directory()` and `try_lock_exclusive()`.
- `clawseed_providers::platform::fs` owns private credential writes (`0o600` on Unix); ChatGPT token refresh and auth profile persistence use it.
- `clawseed_config::platform::fs` writes the local secret key with owner-only permissions.

### Gateway safe file opening

`clawseed_gateway::platform::SafeFileOpener` abstracts symlink-safe reads:

- `UnixSafeFileOpener` uses `rustix` `O_PATH`/`O_NOFOLLOW` walking with the Android SELinux compatibility behavior.
- `FallbackSafeFileOpener` uses canonicalization containment on non-Unix targets.
- `media.rs` calls the selected opener and no longer contains Unix `cfg` branches.

### Command sensitive path policy

`clawseed_agent::platform::forbidden_path_argument()` supplies the platform-specific sensitive path checks used by `SecurityPolicy` (Unix system paths and tilde-user paths, Windows SAM/SYSTEM/SECURITY and `.ssh` paths).

### Plugin runtime and Linux guest mounts

- `clawseed_tools::platform::plugins::PluginRuntime` is the platform-neutral plugin spawn boundary. `platform::plugin_runtime()` selects the adapter; `plugins.rs` no longer contains `cfg(unix)` branches.
- `LinuxPluginRuntime` in `platform/linux.rs` implements the trait on Unix; non-Unix builds use `UnsupportedPluginRuntime` and return a clear error.
- `platform::append_linux_guest_system_mounts()` owns Android-only `/system` and `/apex` bind mounts, keeping `linux_exec.rs` free of `target_os` branches.

### External tool capabilities and cron shell

- `clawseed_tools::platform::capabilities` resolves external executables (`rg`/`grep`, `git`) with `which`. `ContentSearchTool` and `GitOperationsTool` expose `is_available()`, report clear errors when missing, and are skipped by the tool registry when their executable is absent.
- `clawseed_agent::platform::cron_shell_command()` builds cron shell invocations for the active platform: Unix uses `sh -c` after verifying `sh` exists; Windows prefers `sh` and falls back to `COMSPEC /C`. Unsupported platforms return an error.

## Migration Status

Platform-specific logic now lives in `platform/` adapter modules across the workspace; core protocol, trait and tool modules contain no `cfg(target_os)`/`cfg(unix)` behavior branches. Native/runtime dependencies that remain are capability- or dependency-level: SQLite/QuickJS/ONNX Runtime libraries and external executables (`rg`/`grep`, `git`, `sh`), each detected or reported at runtime.

## Adding Platform Behavior

1. Add a neutral trait or data type to the appropriate core module if the capability is shared.
2. Implement it in a platform adapter module (for example `config/src/platform/android.rs` or `agent/src/platform.rs`).
3. Select the implementation with a small dispatch function or feature wiring.
4. Keep OS-specific env vars, paths, binaries, and cfg attributes inside the adapter.
5. Add adapter-specific tests and ensure core tests remain platform-neutral.

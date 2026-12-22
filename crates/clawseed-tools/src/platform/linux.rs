//! Linux user-space runtime adapter: tawcroot/PRoot layout, execution,
//! plugin hosting, task cleanup and status checks.

use anyhow::Context;
use async_trait::async_trait;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use tokio::sync::Semaphore;
use tokio::time::timeout;

use crate::command::{CommandExecutor, CommandOutput, CommandRequest, CommandTermination};
use clawseed_api::tool_context::ToolProgressReporter;

const RUNTIME_DIR_ENV: &str = "CLAWSEED_PROOT_RUNTIME_DIR";
const BACKEND_ENV: &str = "CLAWSEED_LINUX_BACKEND";
const TAWCROOT_BINARY_ENV: &str = "CLAWSEED_TAWCROOT_BINARY";
const PROOT_BINARY_ENV: &str = "CLAWSEED_PROOT_BINARY";
const MAX_CONCURRENT_LINUX_EXEC: usize = 2;
const MAX_CONCURRENT_LINUX_PLUGINS: usize = 16;
const MAX_CONCURRENT_LINUX_MCP: usize = 8;
const PLUGIN_RUNTIME_ACQUIRE_TIMEOUT: Duration = Duration::from_secs(2);

fn linux_exec_limit() -> Arc<Semaphore> {
    static LIMIT: OnceLock<Arc<Semaphore>> = OnceLock::new();
    LIMIT
        .get_or_init(|| Arc::new(Semaphore::new(MAX_CONCURRENT_LINUX_EXEC)))
        .clone()
}

fn linux_plugin_limit() -> Arc<Semaphore> {
    static LIMIT: OnceLock<Arc<Semaphore>> = OnceLock::new();
    LIMIT
        .get_or_init(|| Arc::new(Semaphore::new(MAX_CONCURRENT_LINUX_PLUGINS)))
        .clone()
}

fn linux_mcp_limit() -> Arc<Semaphore> {
    static LIMIT: OnceLock<Arc<Semaphore>> = OnceLock::new();
    LIMIT
        .get_or_init(|| Arc::new(Semaphore::new(MAX_CONCURRENT_LINUX_MCP)))
        .clone()
}

/// Resources kept alive while a long-running MCP stdio server runs inside PRoot.
#[cfg(unix)]
pub struct LinuxMcpGuard {
    _permit: tokio::sync::OwnedSemaphorePermit,
    _lease: Option<usage::Lease>,
    _session_lock: std::fs::File,
    _task_tmp: tempfile::TempDir,
}

/// Resources that must stay alive while a persistent plugin runs in PRoot.
#[cfg(unix)]
pub(crate) struct LinuxPluginGuard {
    _permit: tokio::sync::OwnedSemaphorePermit,
    _lease: Option<usage::Lease>,
    _session_lock: std::fs::File,
    _task_tmp: tempfile::TempDir,
    out_dir: PathBuf,
    workspace_mount: Option<PathBuf>,
}

#[cfg(unix)]
impl LinuxPluginGuard {
    /// Host directory mounted at `/out`, independent of workspace permissions.
    /// Per-call output directories are created beneath it by the plugin host.
    pub(crate) fn out_dir(&self) -> &Path {
        &self.out_dir
    }

    /// Host directory actually mounted at `/workspace`, or `None` when the
    /// plugin has no workspace access.
    ///
    /// For `workspace=read` this is a snapshot copy, not the live project, so
    /// callers must use it rather than assuming the agent's cwd.
    pub(crate) fn workspace_mount(&self) -> Option<&Path> {
        self.workspace_mount.as_deref()
    }
}

pub(crate) struct LinuxPluginPermissions<'a> {
    pub workspace: &'a str,
    pub network: &'a str,
    pub environment: &'a [String],
}

impl<'a> From<&'a crate::platform::plugins::PluginPermissions<'a>> for LinuxPluginPermissions<'a> {
    fn from(value: &'a crate::platform::plugins::PluginPermissions<'a>) -> Self {
        Self {
            workspace: value.workspace,
            network: value.network,
            environment: value.environment,
        }
    }
}

/// Linux runtime implementation of the platform plugin runtime adapter.
#[cfg(unix)]
pub(crate) struct LinuxPluginRuntime;

#[cfg(unix)]
#[async_trait]
impl crate::platform::plugins::PluginRuntime for LinuxPluginRuntime {
    async fn spawn(
        &self,
        request: crate::platform::plugins::PluginSpawnRequest<'_>,
    ) -> anyhow::Result<(
        tokio::process::Child,
        crate::platform::plugins::PluginRuntimeGuard,
    )> {
        let permissions = LinuxPluginPermissions::from(request.permissions);
        let (child, guard) = spawn_linux_plugin(
            request.language,
            request.entry,
            request.plugin_root,
            request.workspace,
            request.runtime_dir,
            request.plugin_id,
            &permissions,
            request.mounts,
        )
        .await?;
        Ok((
            child,
            crate::platform::plugins::PluginRuntimeGuard::from_linux(guard),
        ))
    }
}

/// Append extra bind mounts (`-b host:guest`) for both runtime backends.
/// Non-existent hosts and guests colliding with reserved mounts are skipped.
/// These are exposure hints, not a write sandbox: write restrictions are
/// enforced by the file-tool path policy.
fn apply_extra_mounts(
    cmd: &mut tokio::process::Command,
    mounts: &[clawseed_api::tool_context::BindMount],
) {
    const RESERVED: [&str; 8] = [
        "/workspace",
        "/tmp",
        "/plugin",
        "/out",
        "/dev",
        "/proc",
        "/system",
        "/apex",
    ];
    for mount in mounts {
        if !mount.host.is_dir() || RESERVED.contains(&mount.guest.as_str()) {
            continue;
        }
        cmd.args(["-b"])
            .arg(format!("{}:{}", mount.host.display(), mount.guest));
    }
}

/// Whether a workspace permission exposes `/workspace` to the plugin.
///
/// `fetch` deliberately does not: the plugin gets no mount and no snapshot, only
/// the individual files the host copies into its private input directory for one
/// call. Copying the whole workspace (341MiB of models on a typical install) to
/// enforce read-only is unnecessary when the plugin never sees the tree at all.
fn mounts_workspace(permission: &str) -> bool {
    matches!(permission, "read" | "write")
}

/// Spawn a long-lived Python or Node.js process inside the active PRoot runtime.
#[cfg(unix)]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn spawn_linux_plugin(
    language: &str,
    entry: &Path,
    plugin_root: &Path,
    workspace: &Path,
    runtime_dir: Option<PathBuf>,
    plugin_id: &str,
    permissions: &LinuxPluginPermissions<'_>,
    mounts: &[clawseed_api::tool_context::BindMount],
) -> anyhow::Result<(tokio::process::Child, LinuxPluginGuard)> {
    anyhow::ensure!(
        workspace.is_dir(),
        "workspace is not a directory: {}",
        workspace.display()
    );
    let permit = timeout(
        PLUGIN_RUNTIME_ACQUIRE_TIMEOUT,
        linux_plugin_limit().acquire_owned(),
    )
    .await
    .map_err(|_| {
        anyhow::anyhow!(
            "timed out waiting for Linux runtime capacity; stop another Linux task or plugin and retry"
        )
    })??;
    let store = runtime_dir
        .clone()
        .or_else(|| std::env::var_os(RUNTIME_DIR_ENV).map(PathBuf::from));
    let lease = store
        .as_ref()
        .filter(|path| path.is_dir())
        .map(|path| usage::Lease::acquire(path))
        .transpose()
        .map_err(|e| anyhow::anyhow!("runtime is being removed or cannot be locked: {e}"))?;
    let layout = RuntimeLayout::load(runtime_dir).map_err(anyhow::Error::msg)?;
    let task_dir = layout.root.join("tasks");
    std::fs::create_dir_all(&task_dir)?;
    sweep_stale_task_dirs_once(store.clone());
    let task_tmp = tempfile::Builder::new()
        .prefix("clawseed-plugin-")
        .tempdir_in(&task_dir)?;
    let session_lock = lock_task_dir(task_tmp.path())?;
    let proot_tmp = task_tmp.path().join("proot-tmp");
    std::fs::create_dir(&proot_tmp)?;
    // `/out` is always writable by the plugin, even with `workspace=none`, so
    // generated media never lands in a read-only snapshot the host cannot find.
    let out_dir = task_tmp.path().join("out");
    std::fs::create_dir(&out_dir)?;
    let workspace_mount = if permissions.workspace == "read" {
        let snapshot = task_tmp.path().join("workspace");
        copy_workspace_snapshot(workspace, &snapshot)?;
        snapshot
    } else {
        workspace.to_path_buf()
    };
    let proot_l2s = layout.rootfs.join("root/.l2s");
    std::fs::create_dir_all(&proot_l2s)?;

    let plugin_root = plugin_root.canonicalize()?;
    let entry = entry.canonicalize()?;
    let relative_entry = entry
        .strip_prefix(&plugin_root)
        .map_err(|_| anyhow::anyhow!("plugin entry is outside its plugin directory"))?;
    let guest_entry = Path::new("/plugin").join(relative_entry);
    let interpreter = match language {
        // The signed runtime installs Python under /opt/python. This path is
        // inside the guest rootfs and is resolved after PRoot starts.
        "python" => "/opt/python/bin/python3",
        "node" => "/opt/node/bin/node",
        other => anyhow::bail!("unsupported plugin language: {other}"),
    };

    let backend = layout.backend();
    let mut cmd = layout.command(backend)?;
    if backend == RuntimeBackend::Proot {
        cmd.args(["--kill-on-exit", "--link2symlink", "--sysvipc", "-0", "-r"])
            .arg(&layout.rootfs);
    } else {
        cmd.args(["-r"]).arg(&layout.rootfs);
    }
    cmd.args(["-b"])
        .arg(format!("{}:/plugin", plugin_root.display()))
        .args(["-b"])
        .arg(format!("{}:/tmp", task_tmp.path().display()))
        .args(["-b"])
        .arg(format!("{}:/out", out_dir.display()))
        .args(if backend == RuntimeBackend::Tawcroot {
            vec![
                "-b".to_string(),
                "/dev:/dev".to_string(),
                "-b".to_string(),
                "/proc:/proc".to_string(),
            ]
        } else {
            vec![
                "-b".to_string(),
                "/dev".to_string(),
                "-b".to_string(),
                "/proc".to_string(),
            ]
        });
    if mounts_workspace(permissions.workspace) {
        cmd.args(["-b"])
            .arg(format!("{}:/workspace", workspace_mount.display()));
    }
    apply_extra_mounts(&mut cmd, mounts);
    crate::platform::append_linux_guest_system_mounts(
        &mut cmd,
        backend == RuntimeBackend::Tawcroot,
    );
    if backend == RuntimeBackend::Proot {
        cmd.args(["-w", "/plugin"]);
    }
    cmd.args([if backend == RuntimeBackend::Tawcroot {
        "--"
    } else {
        "/usr/bin/env"
    }]);
    if backend == RuntimeBackend::Tawcroot {
        cmd.args([
            "/usr/bin/env",
            "-i",
            "HOME=/root",
            "USER=root",
            "LOGNAME=root",
            "SHELL=/bin/sh",
            "PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
            "LANG=C.UTF-8",
            "SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt",
            "TMPDIR=/tmp",
            "TERM=dumb",
            interpreter,
        ]);
    } else {
        cmd.args([
            "-i",
            "HOME=/root",
            "USER=root",
            "LOGNAME=root",
            "SHELL=/bin/sh",
            "PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
            "LANG=C.UTF-8",
            "SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt",
            "TMPDIR=/tmp",
            "TERM=dumb",
            interpreter,
        ]);
    }
    cmd.arg(&guest_entry)
        .current_dir(&plugin_root)
        .env_clear()
        .env("HOME", "/root")
        .env(
            "PATH",
            "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
        )
        .env("LANG", "C.UTF-8")
        .env("TMPDIR", &proot_tmp)
        .env("TERM", "dumb")
        .env("CLAWSEED_PLUGIN_ID", plugin_id)
        .env("CLAWSEED_CETP_VERSION", "2")
        .env("CLAWSEED_PLUGIN_NETWORK", permissions.network)
        .env(
            "CLAWSEED_PLUGIN_WORKSPACE",
            if !mounts_workspace(permissions.workspace) {
                ""
            } else {
                "/workspace"
            },
        )
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    if backend == RuntimeBackend::Proot {
        if let Some(loader) = &layout.loader {
            cmd.env("PROOT_LOADER", loader);
        }
        if let Some(library_dir) = &layout.library_dir {
            cmd.env("LD_LIBRARY_PATH", library_dir);
        }
    }
    for name in permissions.environment {
        if let Some(value) = std::env::var_os(name) {
            cmd.env(name, value);
        }
    }
    cmd.env("PROOT_TMP_DIR", &proot_tmp)
        .env("PROOT_L2S_DIR", &proot_l2s);
    let child = match cmd.spawn() {
        Ok(child) => child,
        Err(error) if backend == RuntimeBackend::Tawcroot && layout.proot.is_some() => {
            let mut fallback = layout.command(RuntimeBackend::Proot)?;
            fallback
                .args(["--kill-on-exit", "--link2symlink", "--sysvipc", "-0", "-r"])
                .arg(&layout.rootfs)
                .args(["-b"])
                .arg(format!("{}:/plugin", plugin_root.display()))
                .args(["-b"])
                .arg(format!("{}:/tmp", task_tmp.path().display()))
                .args(["-b", "/dev", "-b", "/proc"]);
            if mounts_workspace(permissions.workspace) {
                fallback
                    .args(["-b"])
                    .arg(format!("{}:/workspace", workspace_mount.display()));
            }
            apply_extra_mounts(&mut fallback, mounts);
            crate::platform::append_linux_guest_system_mounts(&mut fallback, false);
            fallback
                .args([
                    "-w",
                    "/plugin",
                    "/usr/bin/env",
                    "-i",
                    "HOME=/root",
                    "USER=root",
                    "LOGNAME=root",
                    "SHELL=/bin/sh",
                    "PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
                    "LANG=C.UTF-8",
                    "SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt",
                    "TMPDIR=/tmp",
                    "TERM=dumb",
                ])
                .arg(interpreter)
                .arg(guest_entry)
                .current_dir(&plugin_root)
                .env_clear()
                .env("HOME", "/root")
                .env(
                    "PATH",
                    "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
                )
                .env("LANG", "C.UTF-8")
                .env("TMPDIR", &proot_tmp)
                .env("TERM", "dumb")
                .env("CLAWSEED_PLUGIN_ID", plugin_id)
                .env("CLAWSEED_CETP_VERSION", "2")
                .env("CLAWSEED_PLUGIN_NETWORK", permissions.network)
                .env(
                    "CLAWSEED_PLUGIN_WORKSPACE",
                    if !mounts_workspace(permissions.workspace) {
                        ""
                    } else {
                        "/workspace"
                    },
                )
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .kill_on_drop(true)
                .env("PROOT_TMP_DIR", &proot_tmp)
                .env("PROOT_L2S_DIR", &proot_l2s);
            if let Some(loader) = &layout.loader {
                fallback.env("PROOT_LOADER", loader);
            }
            if let Some(library_dir) = &layout.library_dir {
                fallback.env("LD_LIBRARY_PATH", library_dir);
            }
            for name in permissions.environment {
                if let Some(value) = std::env::var_os(name) {
                    fallback.env(name, value);
                }
            }
            fallback.spawn().with_context(|| {
                format!("tawcroot failed to start Linux plugin {plugin_id} ({error}); PRoot fallback failed")
            })?
        }
        Err(error) => {
            return Err(error).with_context(|| format!("failed to start Linux plugin {plugin_id}"));
        }
    };
    Ok((
        child,
        LinuxPluginGuard {
            _permit: permit,
            _lease: lease,
            _session_lock: session_lock,
            _task_tmp: task_tmp,
            out_dir,
            workspace_mount: (mounts_workspace(permissions.workspace)).then_some(workspace_mount),
        },
    ))
}

/// Spawn a long-lived stdio MCP server inside the installed Linux runtime.
///
/// Uses a dedicated long-running process lane (independent of the 2-slot shell
/// queue). The workspace is mounted at `/workspace`; when `config.cwd` points
/// to a host directory it is mounted at `/mcp-cwd` and becomes the process cwd.
#[cfg(unix)]
pub async fn spawn_linux_mcp_stdio(
    config: &clawseed_config::schema::McpServerConfig,
    workspace: Option<&Path>,
) -> anyhow::Result<(tokio::process::Child, LinuxMcpGuard)> {
    let command = config
        .command
        .as_deref()
        .map(str::trim)
        .filter(|command| !command.is_empty())
        .ok_or_else(|| anyhow::anyhow!("MCP server '{}' has no command", config.name))?;
    let permit = timeout(
        Duration::from_secs(2),
        linux_mcp_limit().acquire_owned(),
    )
    .await
    .map_err(|_| {
        anyhow::anyhow!(
            "timed out waiting for Linux runtime capacity for MCP server '{}'; stop another Linux MCP server and retry",
            config.name
        )
    })??;
    let store = std::env::var_os(RUNTIME_DIR_ENV).map(PathBuf::from);
    let lease = store
        .as_ref()
        .filter(|path| path.is_dir())
        .map(|path| usage::Lease::acquire(path))
        .transpose()
        .map_err(|e| anyhow::anyhow!("runtime is being removed or cannot be locked: {e}"))?;
    let layout = RuntimeLayout::load(None).map_err(|error| {
        anyhow::anyhow!(
            "runtime-not-ready: Linux runtime unavailable for MCP server '{}': {error}",
            config.name
        )
    })?;
    let task_dir = layout.root.join("tasks");
    std::fs::create_dir_all(&task_dir)?;
    sweep_stale_task_dirs_once(store.clone());
    let task_tmp = tempfile::Builder::new()
        .prefix("clawseed-mcp-")
        .tempdir_in(&task_dir)?;
    let session_lock = lock_task_dir(task_tmp.path())?;
    let proot_tmp = task_tmp.path().join("proot-tmp");
    std::fs::create_dir(&proot_tmp)?;
    let proot_l2s = layout.rootfs.join("root/.l2s");
    std::fs::create_dir_all(&proot_l2s)?;

    let host_cwd = config
        .cwd
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_dir());
    let workspace_mount = workspace
        .filter(|path| path.is_dir())
        .map(Path::to_path_buf);
    let guest_cwd = if host_cwd.is_some() {
        "/mcp-cwd"
    } else if workspace_mount.is_some() {
        "/workspace"
    } else {
        "/root"
    };

    let build = |backend: RuntimeBackend| -> anyhow::Result<tokio::process::Command> {
        let mut cmd = layout.command(backend)?;
        if backend == RuntimeBackend::Proot {
            cmd.args(["--kill-on-exit", "--link2symlink", "--sysvipc", "-0", "-r"])
                .arg(&layout.rootfs);
        } else {
            cmd.args(["-r"]).arg(&layout.rootfs);
        }
        if let Some(workspace) = &workspace_mount {
            cmd.args(["-b"])
                .arg(format!("{}:/workspace", workspace.display()));
        }
        if let Some(cwd) = &host_cwd {
            cmd.args(["-b"]).arg(format!("{}:/mcp-cwd", cwd.display()));
        }
        cmd.args(["-b"])
            .arg(format!("{}:/tmp", task_tmp.path().display()));
        if backend == RuntimeBackend::Tawcroot {
            cmd.args(["-b", "/dev:/dev", "-b", "/proc:/proc"]);
        } else {
            cmd.args(["-b", "/dev", "-b", "/proc"]);
        }
        crate::platform::append_linux_guest_system_mounts(
            &mut cmd,
            backend == RuntimeBackend::Tawcroot,
        );
        if backend == RuntimeBackend::Proot {
            cmd.args(["-w", guest_cwd, "/usr/bin/env"]);
        } else {
            cmd.args(["--", "/usr/bin/env"]);
        }
        let path = "/opt/python/bin:/opt/node/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
        cmd.args([
            "-i",
            "HOME=/root",
            "USER=root",
            "LOGNAME=root",
            "SHELL=/bin/sh",
            "LANG=C.UTF-8",
            "SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt",
            "TMPDIR=/tmp",
            "TERM=dumb",
        ]);
        cmd.arg(format!("PATH={path}"));
        // Use a formatted String for the PATH entry; avoid a literal format arg above.
        for (name, value) in &config.env {
            cmd.arg(format!("{name}={value}"));
        }
        cmd.arg(command).args(&config.args);
        let host_current_dir = workspace_mount
            .clone()
            .unwrap_or_else(|| PathBuf::from("/"));
        cmd.current_dir(host_current_dir)
            .env_clear()
            .env("HOME", "/root")
            .env("PATH", path)
            .env("LANG", "C.UTF-8")
            .env("TMPDIR", "/tmp")
            .env("TERM", "dumb")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        if backend == RuntimeBackend::Proot {
            if let Some(loader) = &layout.loader {
                cmd.env("PROOT_LOADER", loader);
            }
            if let Some(library_dir) = &layout.library_dir {
                cmd.env("LD_LIBRARY_PATH", library_dir);
            }
        }
        cmd.env("PROOT_TMP_DIR", &proot_tmp)
            .env("PROOT_L2S_DIR", &proot_l2s);
        Ok(cmd)
    };

    let backend = layout.backend();
    let child = match build(backend)?.spawn() {
        Ok(child) => child,
        Err(error) if backend == RuntimeBackend::Tawcroot && layout.proot.is_some() => {
            build(RuntimeBackend::Proot)?.spawn().with_context(|| {
                format!(
                    "tawcroot failed to start Linux MCP server {} ({error}); PRoot fallback failed",
                    config.name
                )
            })?
        }
        Err(error) => {
            return Err(error)
                .with_context(|| format!("failed to start Linux MCP server {}", config.name));
        }
    };
    Ok((
        child,
        LinuxMcpGuard {
            _permit: permit,
            _lease: lease,
            _session_lock: session_lock,
            _task_tmp: task_tmp,
        },
    ))
}

fn copy_workspace_snapshot(source: &Path, destination: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(destination)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let source_path = entry.path();
        let destination_path = destination.join(entry.file_name());
        let metadata = std::fs::symlink_metadata(&source_path)?;
        let file_type = metadata.file_type();
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            copy_workspace_snapshot(&source_path, &destination_path)?;
        } else if file_type.is_file() {
            std::fs::copy(&source_path, &destination_path)?;
        }
    }
    Ok(())
}

/// Marker held by every live Linux task directory.
const SESSION_LOCK_FILE: &str = ".session.lock";
/// Task directories written by builds without a marker are only reclaimed once
/// they have been untouched for this long, so a session still between
/// `tempdir_in` and marker creation is never mistaken for an orphan.
const LEGACY_STALE_GRACE: Duration = Duration::from_secs(300);
const TASK_DIR_PREFIXES: [&str; 2] = ["clawseed-plugin-", "clawseed-linux-"];

/// Hold an exclusive lock on the task directory marker for the session's whole
/// lifetime. The kernel drops it when the process dies (app update, force stop,
/// crash) - exactly when `TempDir::drop` cannot run and the directory, including
/// a full workspace snapshot, would otherwise be left behind forever.
///
/// Uses BSD flock rather than the POSIX record locks in `usage`: record locks
/// belong to the process, and closing any descriptor for that inode releases all
/// of them, including other concurrent sessions' locks. flock belongs to the open
/// file description, so a sweep can probe a directory without disturbing the
/// session that owns it.
#[cfg(unix)]
fn lock_task_dir(task_tmp: &Path) -> anyhow::Result<std::fs::File> {
    use std::os::unix::io::AsRawFd;
    let path = task_tmp.join(SESSION_LOCK_FILE);
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .with_context(|| format!("could not create task marker {}", path.display()))?;
    // SAFETY: the descriptor is live and flock only reads the operation flags.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == -1 {
        let error = std::io::Error::last_os_error();
        anyhow::bail!(
            "could not lock task directory {}: {error}",
            task_tmp.display()
        );
    }
    Ok(file)
}

/// Remove task directories whose owning session is gone. A directory is an
/// orphan when its marker can be locked exclusively; a live session holds that
/// lock and is skipped. Marker-less directories come from older builds and are
/// reclaimed after `grace` without writes. Returns the number removed.
#[cfg(unix)]
fn sweep_stale_task_dirs_with_grace(task_dir: &Path, grace: Duration) -> usize {
    use std::os::unix::io::AsRawFd;
    let Ok(entries) = std::fs::read_dir(task_dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.filter_map(std::result::Result::ok) {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !TASK_DIR_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
        {
            continue;
        }
        let path = entry.path();
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !metadata.is_dir() {
            continue;
        }
        let marker = path.join(SESSION_LOCK_FILE);
        let marker_is_file = std::fs::symlink_metadata(&marker)
            .map(|m| m.is_file())
            .unwrap_or(false);
        if marker_is_file {
            let Ok(file) = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&marker)
            else {
                continue;
            };
            // SAFETY: the descriptor is live and flock only reads the operation flags.
            let acquired =
                unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
            drop(file);
            if !acquired {
                continue;
            }
        } else {
            let Ok(modified) = metadata.modified() else {
                continue;
            };
            if modified.elapsed().map(|age| age < grace).unwrap_or(true) {
                continue;
            }
        }
        match std::fs::remove_dir_all(&path) {
            Ok(()) => {
                removed += 1;
                tracing::debug!(path = %path.display(), "removed abandoned Linux task directory");
            }
            Err(error) => {
                tracing::debug!(path = %path.display(), "could not remove abandoned Linux task directory: {error}");
            }
        }
    }
    removed
}

/// Reclaim abandoned task directories under an explicit `tasks` root.
#[cfg(unix)]
pub fn sweep_stale_task_dirs(task_dir: &Path) -> usize {
    sweep_stale_task_dirs_with_grace(task_dir, LEGACY_STALE_GRACE)
}

#[cfg(not(unix))]
pub fn sweep_stale_task_dirs(_task_dir: &Path) -> usize {
    0
}

/// Sweep at most once per process, before any new task directory is created.
/// Covers gateway start-up (even with no plugin installed any more) and
/// embedders that spawn a session without going through the plugin loader.
pub(crate) fn sweep_stale_task_dirs_once(runtime_dir: Option<PathBuf>) {
    static SWEEP: std::sync::Once = std::sync::Once::new();
    SWEEP.call_once(|| {
        let Ok(layout) = RuntimeLayout::load(runtime_dir) else {
            return;
        };
        let removed = sweep_stale_task_dirs(&layout.root.join("tasks"));
        if removed > 0 {
            tracing::info!(removed, "reclaimed abandoned Linux task directories");
        }
    });
}

// FileChannel.lock() on Android uses POSIX record locks. Keep one descriptor
// per store open in this process: closing any descriptor for that inode would
// release all process-owned record locks, including other concurrent tasks.
#[cfg(unix)]
mod usage {
    use parking_lot::Mutex;
    use std::collections::HashMap;
    use std::fs::{File, OpenOptions};
    use std::os::fd::AsRawFd;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, OnceLock};

    struct State {
        file: File,
        users: usize,
    }
    pub(super) struct Lease(Arc<Mutex<State>>);

    fn record_lock(file: &File, kind: libc::c_short) -> std::io::Result<()> {
        // SAFETY: a zeroed flock is valid; its whence/type are initialized below.
        let mut lock: libc::flock = unsafe { std::mem::zeroed() };
        lock.l_type = kind;
        lock.l_whence = libc::SEEK_SET as libc::c_short;
        // SAFETY: the descriptor is live and F_SETLK takes a pointer to flock.
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETLK, &lock) } == -1 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    impl Lease {
        pub(super) fn acquire(store: &Path) -> std::io::Result<Self> {
            type StoreLocks = Mutex<HashMap<PathBuf, Arc<Mutex<State>>>>;
            static STORES: OnceLock<StoreLocks> = OnceLock::new();
            let path = store.canonicalize()?;
            let mut stores = STORES.get_or_init(Mutex::default).lock();
            let state = if let Some(state) = stores.get(&path) {
                state.clone()
            } else {
                let file = OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .open(path.join("usage.lock"))?;
                let state = Arc::new(Mutex::new(State { file, users: 0 }));
                stores.insert(path, state.clone());
                state
            };
            let mut current = state.lock();
            if current.users == 0 {
                record_lock(&current.file, libc::F_RDLCK as libc::c_short)?;
            }
            current.users += 1;
            drop(current);
            Ok(Self(state))
        }
    }

    impl Drop for Lease {
        fn drop(&mut self) {
            let mut state = self.0.lock();
            state.users -= 1;
            if state.users == 0 {
                let _ = record_lock(&state.file, libc::F_UNLCK as libc::c_short);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RuntimeBackend {
    Tawcroot,
    Proot,
}

impl RuntimeBackend {
    fn name(self) -> &'static str {
        match self {
            Self::Tawcroot => "tawcroot",
            Self::Proot => "proot",
        }
    }
}

#[derive(Debug, Clone)]
struct RuntimeLayout {
    root: PathBuf,
    tawcroot: Option<PathBuf>,
    proot: Option<PathBuf>,
    backend: RuntimeBackend,
    rootfs: PathBuf,
    loader: Option<PathBuf>,
    library_dir: Option<PathBuf>,
}

impl RuntimeLayout {
    fn load(runtime_dir: Option<PathBuf>) -> Result<Self, String> {
        let mut root = runtime_dir
            .or_else(|| std::env::var_os(RUNTIME_DIR_ENV).map(PathBuf::from))
            .ok_or_else(|| {
                format!(
                    "PRoot runtime is not configured; set {RUNTIME_DIR_ENV} after installing it"
                )
            })?;
        // Android supplies the runtime store, so activation takes effect without
        // restarting the gateway. Explicit generation paths remain supported.
        let active = root.join("active.json");
        if active.is_file() {
            let pointer: Value = serde_json::from_slice(
                &std::fs::read(&active)
                    .map_err(|e| format!("could not read active runtime: {e}"))?,
            )
            .map_err(|e| format!("invalid active runtime: {e}"))?;
            let generation = pointer
                .get("generation")
                .and_then(Value::as_str)
                .filter(|name| {
                    !name.is_empty()
                        && *name != "."
                        && *name != ".."
                        && name
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
                })
                .ok_or("invalid runtime generation")?;
            root = root.join("versions").join(generation);
        }
        let tawcroot = std::env::var_os(TAWCROOT_BINARY_ENV)
            .map(PathBuf::from)
            .or_else(|| {
                let candidate = root.join("tawcroot");
                candidate.is_file().then_some(candidate)
            })
            .filter(|path| is_executable(path));
        let proot = std::env::var_os(PROOT_BINARY_ENV)
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join("proot"));
        let rootfs = root.join("rootfs");
        let proot = proot
            .is_file()
            .then_some(proot)
            .filter(|path| is_executable(path));
        let requested = std::env::var(BACKEND_ENV).ok();
        if requested
            .as_deref()
            .is_some_and(|name| !matches!(name, "tawcroot" | "proot"))
        {
            return Err(format!(
                "unsupported Linux runtime backend: {}",
                requested.unwrap()
            ));
        }
        let backend = match requested.as_deref() {
            Some("proot") => proot.as_ref().map(|_| RuntimeBackend::Proot),
            _ => tawcroot
                .as_ref()
                .map(|_| RuntimeBackend::Tawcroot)
                .or_else(|| proot.as_ref().map(|_| RuntimeBackend::Proot)),
        };
        let Some(backend) = backend else {
            return Err("Linux runtime has neither a usable tawcroot nor PRoot binary".into());
        };
        if !rootfs.is_dir() {
            return Err(format!("PRoot rootfs is missing: {}", rootfs.display()));
        }
        let health = root.join("health.json");
        if health.is_file() {
            let health: Value =
                serde_json::from_slice(&std::fs::read(&health).map_err(|e| e.to_string())?)
                    .map_err(|e| format!("invalid runtime health record: {e}"))?;
            if health.get("ok").and_then(Value::as_bool) != Some(true) {
                return Err(
                    "Linux runtime health check failed; check or repair it in settings".into(),
                );
            }
        }
        let manifest = root.join("manifest.json");
        if manifest.is_file() {
            let metadata: Value =
                serde_json::from_slice(&std::fs::read(&manifest).map_err(|e| e.to_string())?)
                    .map_err(|e| format!("invalid runtime manifest: {e}"))?;
            if metadata.get("components").is_some() {
                for component in [
                    "usr/bin/env",
                    "bin/sh",
                    "opt/node/bin/node",
                    "opt/python/bin/python3",
                ] {
                    if !is_executable(&rootfs.join(component)) {
                        return Err(format!(
                            "Linux runtime component is missing: {component}; repair it in settings"
                        ));
                    }
                }
            }
        }
        let loader = std::env::var_os("CLAWSEED_PROOT_LOADER")
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join("proot-loader"));
        let loader = loader.is_file().then_some(loader);
        let library_dir = std::env::var_os("CLAWSEED_PROOT_LIBRARY_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join("proot-libs"));
        let library_dir = library_dir.is_dir().then_some(library_dir);
        Ok(Self {
            root,
            tawcroot,
            proot,
            backend,
            rootfs,
            loader,
            library_dir,
        })
    }

    fn status(&self) -> String {
        let manifest = self.root.join("manifest.json");
        let metadata = std::fs::read_to_string(&manifest)
            .ok()
            .and_then(|content| serde_json::from_str::<Value>(&content).ok())
            .map(|value| {
                let version = value
                    .get("runtime_version")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                let runtime_id = value
                    .get("runtime_id")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                let components = value.get("components").cloned().unwrap_or(Value::Null);
                format!(", version={version}, runtime_id={runtime_id}, components={components}")
            })
            .unwrap_or_default();
        format!(
            "ready (runtime={}, backend={}, tawcroot={}, proot={}, rootfs={}{})",
            self.root.display(),
            self.backend.name(),
            self.tawcroot
                .as_ref()
                .map_or("unavailable".into(), |p| p.display().to_string()),
            self.proot
                .as_ref()
                .map_or("unavailable".into(), |p| p.display().to_string()),
            self.rootfs.display(),
            metadata,
        )
    }

    fn backend(&self) -> RuntimeBackend {
        self.backend
    }

    fn command(&self, backend: RuntimeBackend) -> anyhow::Result<tokio::process::Command> {
        let path = match backend {
            RuntimeBackend::Tawcroot => self.tawcroot.as_ref(),
            RuntimeBackend::Proot => self.proot.as_ref(),
        }
        .ok_or_else(|| anyhow::anyhow!("{} binary is unavailable", backend.name()))?;
        Ok(tokio::process::Command::new(path))
    }
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .map(|metadata| metadata.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

/// Command executor adapter for the installed Linux user-space runtime.
pub struct LinuxCommandExecutor;

#[async_trait]
impl CommandExecutor for LinuxCommandExecutor {
    fn id(&self) -> &str {
        "linux"
    }

    fn description(&self) -> &str {
        "installed Linux user-space runtime (PRoot/tawcroot); query runtime_status for readiness and bundled tools"
    }

    async fn execute(&self, request: CommandRequest<'_>) -> anyhow::Result<CommandOutput> {
        #[cfg(unix)]
        {
            run_linux_command(
                request.command,
                request.workspace,
                request.timeout,
                request.max_output_bytes,
                request.cancel_rx,
                request.runtime_dir,
                request.mounts,
                request.progress,
            )
            .await
        }
        #[cfg(not(unix))]
        {
            let _ = request;
            anyhow::bail!("Linux runtime execution is not supported on this platform")
        }
    }
}

/// Shared Linux backend for shell, background jobs, and the legacy alias.
#[cfg(unix)]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_linux_command(
    command: &str,
    workspace: &Path,
    timeout: Duration,
    max_output_bytes: usize,
    mut cancel_rx: Option<tokio::sync::watch::Receiver<bool>>,
    runtime_dir: Option<PathBuf>,
    mounts: &[clawseed_api::tool_context::BindMount],
    progress: Option<ToolProgressReporter>,
) -> anyhow::Result<CommandOutput> {
    let deadline = tokio::time::Instant::now() + timeout;
    let stopped = |termination| CommandOutput {
        termination,
        exit_code: None,
        stdout: String::new(),
        stderr: String::new(),
    };
    let acquire = linux_exec_limit().acquire_owned();
    let _permit = if let Some(cancel) = cancel_rx.as_mut() {
        tokio::select! {
            biased;
            _ = crate::platform::unix::wait_for_cancel(cancel) => return Ok(stopped(CommandTermination::Cancelled)),
            _ = tokio::time::sleep_until(deadline) => return Ok(stopped(CommandTermination::TimedOut)),
            permit = acquire => permit?,
        }
    } else {
        tokio::select! {
            biased;
            _ = tokio::time::sleep_until(deadline) => return Ok(stopped(CommandTermination::TimedOut)),
            permit = acquire => permit?,
        }
    };
    let store = runtime_dir
        .clone()
        .or_else(|| std::env::var_os(RUNTIME_DIR_ENV).map(PathBuf::from));
    let _lease = store
        .as_ref()
        .filter(|path| path.is_dir())
        .map(|path| usage::Lease::acquire(path))
        .transpose()
        .map_err(|e| anyhow::anyhow!("runtime is being removed or cannot be locked: {e}"))?;
    let layout = RuntimeLayout::load(runtime_dir).map_err(anyhow::Error::msg)?;

    // The Android global temp directory is not writable by apps.
    let task_dir = layout.root.join("tasks");
    std::fs::create_dir_all(&task_dir)?;
    sweep_stale_task_dirs_once(store.clone());
    let task_tmp = tempfile::Builder::new()
        .prefix("clawseed-linux-")
        .tempdir_in(&task_dir)
        .map_err(|error| anyhow::anyhow!("could not create task temp directory: {error}"))?;
    let _session_lock = lock_task_dir(task_tmp.path())?;
    let proot_tmp = task_tmp.path().join("proot-tmp");
    // link2symlink backing files must survive individual commands.
    let proot_l2s = layout.rootfs.join("root/.l2s");
    std::fs::create_dir(&proot_tmp)?;
    std::fs::create_dir_all(&proot_l2s)?;

    let backend = layout.backend();
    let mut cmd = layout.command(backend)?;
    if backend == RuntimeBackend::Proot {
        cmd.args(["--kill-on-exit", "--link2symlink", "--sysvipc", "-0", "-r"])
            .arg(&layout.rootfs);
    } else {
        cmd.args(["-r"]).arg(&layout.rootfs);
    }
    cmd.args(["-b"])
        .arg(format!("{}:/workspace", workspace.display()))
        .args(["-b"])
        .arg(format!("{}:/tmp", task_tmp.path().display()));
    apply_extra_mounts(&mut cmd, mounts);
    if backend == RuntimeBackend::Tawcroot {
        cmd.args(["-b", "/dev:/dev", "-b", "/proc:/proc"]);
    } else {
        cmd.args(["-b", "/dev", "-b", "/proc"]);
    }
    crate::platform::append_linux_guest_system_mounts(
        &mut cmd,
        backend == RuntimeBackend::Tawcroot,
    );
    if backend == RuntimeBackend::Proot {
        cmd.args(["-w", "/workspace"]);
    }
    if backend == RuntimeBackend::Tawcroot {
        cmd.args(["--", "/usr/bin/env", "-i"]);
    } else {
        cmd.args(["/usr/bin/env", "-i"]);
    }
    cmd.args([
        "HOME=/root",
        "USER=root",
        "LOGNAME=root",
        "SHELL=/bin/sh",
        "PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
        "LANG=C.UTF-8",
        "SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt",
        "TMPDIR=/tmp",
        "TERM=dumb",
        "/bin/sh",
        "-c",
    ])
    .arg(command)
    .current_dir(workspace)
    .env_clear()
    .env("HOME", "/root")
    .env(
        "PATH",
        "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
    )
    .env("LANG", "C.UTF-8")
    .env("TMPDIR", &proot_tmp)
    .env("TERM", "dumb");
    if backend == RuntimeBackend::Proot {
        if let Some(loader) = &layout.loader {
            cmd.env("PROOT_LOADER", loader);
        }
        if let Some(library_dir) = &layout.library_dir {
            cmd.env("LD_LIBRARY_PATH", library_dir);
        }
    }
    cmd.env("PROOT_TMP_DIR", &proot_tmp)
        .env("PROOT_L2S_DIR", &proot_l2s);

    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
    if remaining.is_zero() {
        return Ok(stopped(CommandTermination::TimedOut));
    }
    let result = if backend == RuntimeBackend::Proot {
        crate::platform::unix::run_proot_command_with_progress(
            cmd,
            remaining,
            max_output_bytes,
            cancel_rx,
            progress,
        )
        .await
    } else {
        crate::platform::unix::run_command_with_progress(
            cmd,
            remaining,
            max_output_bytes,
            cancel_rx,
            progress,
        )
        .await
    };
    match result {
        Ok(result) => Ok(result),
        Err(error) if backend == RuntimeBackend::Tawcroot && layout.proot.is_some() => {
            let mut fallback = layout.command(RuntimeBackend::Proot)?;
            fallback
                .args(["--kill-on-exit", "--link2symlink", "--sysvipc", "-0", "-r"])
                .arg(&layout.rootfs)
                .args(["-b"])
                .arg(format!("{}:/workspace", workspace.display()))
                .args(["-b"])
                .arg(format!("{}:/tmp", task_tmp.path().display()))
                .args(["-b", "/dev", "-b", "/proc"]);
            apply_extra_mounts(&mut fallback, mounts);
            fallback
                .args([
                    "-w",
                    "/workspace",
                    "/usr/bin/env",
                    "-i",
                    "HOME=/root",
                    "USER=root",
                    "LOGNAME=root",
                    "SHELL=/bin/sh",
                    "PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
                    "LANG=C.UTF-8",
                    "SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt",
                    "TMPDIR=/tmp",
                    "TERM=dumb",
                    "/bin/sh",
                    "-c",
                ])
                .arg(command)
                .current_dir(workspace)
                .env_clear()
                .env("HOME", "/root")
                .env(
                    "PATH",
                    "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
                )
                .env("LANG", "C.UTF-8")
                .env("TMPDIR", &proot_tmp)
                .env("TERM", "dumb")
                .env("PROOT_TMP_DIR", &proot_tmp)
                .env("PROOT_L2S_DIR", &proot_l2s);
            if let Some(loader) = &layout.loader {
                fallback.env("PROOT_LOADER", loader);
            }
            if let Some(library_dir) = &layout.library_dir {
                fallback.env("LD_LIBRARY_PATH", library_dir);
            }
            crate::platform::unix::run_proot_command(fallback, remaining, max_output_bytes, None)
                .await
                .with_context(|| format!("tawcroot failed ({error}); PRoot fallback failed"))
        }
        Err(error) => Err(error),
    }
}

/// Load the runtime layout and describe its readiness for the status tool.
pub(crate) fn runtime_status(runtime_dir: Option<PathBuf>) -> Result<String, String> {
    RuntimeLayout::load(runtime_dir).map(|layout| layout.status())
}

#[cfg(all(test, unix))]
pub(crate) mod tests {
    use super::*;
    use crate::linux_exec::LinuxExecTool;
    use clawseed_api::tool::Tool;
    use clawseed_api::tool_context::ToolContext;
    use std::os::unix::fs::PermissionsExt;
    use tempfile::TempDir;

    pub(crate) struct Context {
        workspace: PathBuf,
    }

    impl ToolContext for Context {
        fn workspace_dir(&self) -> &Path {
            &self.workspace
        }
    }

    pub(crate) fn fake_runtime() -> (TempDir, Context) {
        let runtime = tempfile::tempdir().unwrap();
        let rootfs = runtime.path().join("rootfs");
        std::fs::create_dir(&rootfs).unwrap();
        let proot = runtime.path().join("proot");
        std::fs::write(&proot, b"#!/bin/sh\nprintf linux > \"${0%/*}/launched\"\nwhile [ \"$1\" != \"/bin/sh\" ]; do shift; done\nshift\nshift\nexec /bin/sh -c \"$1\"\n").unwrap();
        let mut permissions = std::fs::metadata(&proot).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&proot, permissions).unwrap();
        let workspace = runtime.path().join("workspace");
        std::fs::create_dir(&workspace).unwrap();
        let context = Context { workspace };
        (runtime, context)
    }

    #[tokio::test]
    async fn missing_runtime_is_reported_without_fallback() {
        let tool = LinuxExecTool::with_runtime_dir(PathBuf::from("/definitely/missing"));
        let workspace = tempfile::tempdir().unwrap();
        let context = Context {
            workspace: workspace.path().to_path_buf(),
        };
        let result = tool
            .execute(serde_json::json!({"command": "echo no"}), &context)
            .await
            .unwrap();
        assert!(!result.success);
        assert!(
            result
                .error
                .unwrap()
                .contains("neither a usable tawcroot nor PRoot binary")
        );
    }

    #[test]
    fn failed_health_and_missing_interpreters_are_not_reported_ready() {
        let (runtime, _) = fake_runtime();
        std::fs::write(runtime.path().join("health.json"), br#"{"ok":false}"#).unwrap();
        assert!(
            RuntimeLayout::load(Some(runtime.path().into()))
                .unwrap_err()
                .contains("health check failed")
        );
        std::fs::write(runtime.path().join("health.json"), br#"{"ok":true}"#).unwrap();
        assert!(RuntimeLayout::load(Some(runtime.path().into())).is_ok());
        std::fs::write(
            runtime.path().join("manifest.json"),
            br#"{"components":{"node":"test"}}"#,
        )
        .unwrap();
        assert!(
            RuntimeLayout::load(Some(runtime.path().into()))
                .unwrap_err()
                .contains("component is missing")
        );
    }

    #[test]
    fn external_removal_lock_probe() {
        use std::os::fd::AsRawFd;
        let Some(path) = std::env::var_os("CLAWSEED_TEST_USAGE_PATH") else {
            return;
        };
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .unwrap();
        // SAFETY: initialized flock passed to F_SETLK on a live descriptor.
        let mut lock: libc::flock = unsafe { std::mem::zeroed() };
        lock.l_type = libc::F_WRLCK as libc::c_short;
        lock.l_whence = libc::SEEK_SET as libc::c_short;
        let result = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETLK, &lock) };
        assert_eq!(
            result == 0,
            std::env::var("CLAWSEED_TEST_USAGE_FREE").unwrap() == "true"
        );
    }

    #[test]
    fn removal_lock_waits_for_every_running_command() {
        let store = tempfile::tempdir().unwrap();
        let first = usage::Lease::acquire(store.path()).unwrap();
        let second = usage::Lease::acquire(store.path()).unwrap();
        let probe = |free: bool| {
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "platform::linux::tests::external_removal_lock_probe",
                ])
                .env("CLAWSEED_TEST_USAGE_PATH", store.path().join("usage.lock"))
                .env("CLAWSEED_TEST_USAGE_FREE", free.to_string())
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stdout)
            );
        };
        probe(false);
        drop(first);
        probe(false);
        drop(second);
        probe(true);
    }

    #[test]
    fn resolves_new_active_generation_without_recreating_tool() {
        let store = tempfile::tempdir().unwrap();
        for name in ["one", "two"] {
            let generation = store.path().join("versions").join(name);
            std::fs::create_dir_all(generation.join("rootfs")).unwrap();
            std::fs::write(generation.join("proot"), b"#!/bin/sh\n").unwrap();
            std::fs::set_permissions(
                generation.join("proot"),
                std::fs::Permissions::from_mode(0o755),
            )
            .unwrap();
            std::fs::write(
                store.path().join("active.json"),
                serde_json::json!({"generation": name}).to_string(),
            )
            .unwrap();
            let layout = RuntimeLayout::load(Some(store.path().to_path_buf())).unwrap();
            assert_eq!(layout.root, generation);
        }
        std::fs::write(
            store.path().join("active.json"),
            r#"{"generation":"../../outside"}"#,
        )
        .unwrap();
        assert!(RuntimeLayout::load(Some(store.path().to_path_buf())).is_err());
    }

    #[tokio::test]
    async fn executes_inside_runtime_and_returns_output() {
        let (runtime, context) = fake_runtime();
        let tool = LinuxExecTool::with_runtime_dir(runtime.path().to_path_buf());
        let result = tool
            .execute(serde_json::json!({"command": "printf ready"}), &context)
            .await
            .unwrap();
        assert!(result.success, "{result:?}");
        assert_eq!(result.output, "ready");
    }
    #[tokio::test]
    async fn cancellation_interrupts_waiting_for_linux_capacity() {
        let limit = linux_exec_limit();
        let permits = limit
            .acquire_many_owned(MAX_CONCURRENT_LINUX_EXEC as u32)
            .await
            .unwrap();
        let (_runtime, context) = fake_runtime();
        let (sender, receiver) = tokio::sync::watch::channel(false);
        let command = run_linux_command(
            "touch should-not-run",
            context.workspace_dir(),
            Duration::from_secs(1),
            1024,
            Some(receiver),
            Some(PathBuf::from("/missing")),
            &[],
            None,
        );
        let cancel = async {
            tokio::task::yield_now().await;
            sender.send(true).unwrap();
        };
        let (result, ()) = tokio::join!(command, cancel);
        assert_eq!(result.unwrap().termination, CommandTermination::Cancelled);
        assert!(!context.workspace_dir().join("should-not-run").exists());
        let timed_out = run_linux_command(
            "touch should-not-run",
            context.workspace_dir(),
            Duration::from_millis(20),
            1024,
            None,
            Some(PathBuf::from("/missing")),
            &[],
            None,
        )
        .await
        .unwrap();
        assert_eq!(timed_out.termination, CommandTermination::TimedOut);
        drop(permits);
    }

    #[test]
    fn task_marker_lock_is_exclusive_across_descriptors() {
        use std::os::unix::io::AsRawFd;
        let task = tempfile::tempdir().unwrap();
        let held = lock_task_dir(task.path()).unwrap();
        assert!(task.path().join(SESSION_LOCK_FILE).is_file());
        let second = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(task.path().join(SESSION_LOCK_FILE))
            .unwrap();
        // SAFETY: the descriptor is live and flock only reads the operation flags.
        assert_eq!(-1, unsafe {
            libc::flock(second.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB)
        });
        drop(held);
        // SAFETY: the descriptor is live and flock only reads the operation flags.
        assert_eq!(0, unsafe {
            libc::flock(second.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB)
        });
    }

    #[test]
    fn sweep_reclaims_abandoned_dirs_and_spares_live_sessions() {
        let tasks = tempfile::tempdir().unwrap();
        let orphan = tasks.path().join("clawseed-plugin-orphan");
        std::fs::create_dir_all(orphan.join("workspace/models")).unwrap();
        std::fs::write(orphan.join("workspace/models/big.bin"), vec![0_u8; 32]).unwrap();
        drop(lock_task_dir(&orphan).unwrap());
        let live = tasks.path().join("clawseed-plugin-live");
        std::fs::create_dir(&live).unwrap();
        let _session = lock_task_dir(&live).unwrap();
        assert_eq!(1, sweep_stale_task_dirs(tasks.path()));
        assert!(!orphan.exists());
        assert!(live.exists());
    }

    #[test]
    fn sweep_keeps_markerless_dirs_until_the_grace_expires() {
        let tasks = tempfile::tempdir().unwrap();
        let legacy = tasks.path().join("clawseed-linux-legacy");
        std::fs::create_dir(&legacy).unwrap();
        assert_eq!(0, sweep_stale_task_dirs(tasks.path()));
        assert!(legacy.exists());
        assert_eq!(
            1,
            sweep_stale_task_dirs_with_grace(tasks.path(), Duration::ZERO)
        );
        assert!(!legacy.exists());
    }

    #[test]
    fn sweep_ignores_unrelated_entries() {
        let tasks = tempfile::tempdir().unwrap();
        std::fs::write(tasks.path().join("clawseed-plugin-file"), b"x").unwrap();
        let unrelated = tasks.path().join("other-task");
        std::fs::create_dir(&unrelated).unwrap();
        std::os::unix::fs::symlink(&unrelated, tasks.path().join("clawseed-plugin-link")).unwrap();
        assert_eq!(
            0,
            sweep_stale_task_dirs_with_grace(tasks.path(), Duration::ZERO)
        );
        assert!(unrelated.exists());
        assert!(tasks.path().join("clawseed-plugin-file").exists());
        assert!(
            std::fs::symlink_metadata(tasks.path().join("clawseed-plugin-link"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn only_read_and_write_mount_the_workspace() {
        assert!(mounts_workspace("read"));
        assert!(mounts_workspace("write"));
        // fetch stages individual files instead, and none gets nothing. Both
        // must skip the snapshot, the mount and the CLAWSEED_WORKSPACE env.
        assert!(!mounts_workspace("fetch"));
        assert!(!mounts_workspace("none"));
        assert!(!mounts_workspace(""));
    }
}

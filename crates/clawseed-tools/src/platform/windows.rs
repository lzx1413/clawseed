//! Windows process execution adapter: Git Bash, PowerShell, or cmd.
//!
//! Independent from the Unix/Android adapter in `unix.rs`: Windows selects a
//! shell at execution time (Git Bash preferred for POSIX command compatibility,
//! then pwsh, Windows PowerShell, and finally cmd.exe) and runs each command in
//! the requested workspace with timeout, cancellation, bounded output, and
//! process-tree cleanup.

#![cfg_attr(not(windows), allow(dead_code))]

use crate::command::{CommandOutput, CommandTermination};
#[cfg(windows)]
use crate::windows_job::JobObject;
use clawseed_api::tool_context::ToolProgressReporter;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::watch;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShellKind {
    GitBash,
    Pwsh,
    PowerShell,
    Cmd,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedShell {
    pub program: PathBuf,
    pub kind: ShellKind,
    /// Git root (present for Git Bash) used to prepend MSYS tool directories.
    pub git_root: Option<PathBuf>,
}

/// Environment override, e.g. `CLAWSEED_WINDOWS_SHELL=git-bash|pwsh|powershell|cmd`
/// or an absolute path to the shell executable.
const SHELL_ENV: &str = "CLAWSEED_WINDOWS_SHELL";

fn is_file(path: &Path) -> bool {
    path.is_file()
}

fn file_name_any(path: &Path) -> String {
    path.to_string_lossy()
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn kind_from_program(program: &Path) -> ShellKind {
    let name = file_name_any(program);
    if name.contains("bash") {
        ShellKind::GitBash
    } else if name == "pwsh" || name == "pwsh.exe" {
        ShellKind::Pwsh
    } else if name.contains("powershell") {
        ShellKind::PowerShell
    } else {
        ShellKind::Cmd
    }
}

fn git_root_from_git(git: &Path) -> Option<PathBuf> {
    let text = git.to_string_lossy();
    let trimmed = text.trim_end_matches(['\\', '/']);
    let sep = if trimmed.contains('\\') { '\\' } else { '/' };
    let (parent, _git_name) = trimmed.rsplit_once(sep)?;
    let (root, parent_name) = parent.rsplit_once(sep)?;
    if parent_name.eq_ignore_ascii_case("cmd") || parent_name.eq_ignore_ascii_case("bin") {
        Some(PathBuf::from(root))
    } else {
        None
    }
}

fn find_git_bash() -> Option<ResolvedShell> {
    let mut candidates: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
    if let Ok(git) = which::which("git")
        && let Some(root) = git_root_from_git(&git)
    {
        candidates.push((root.join("bin").join("bash.exe"), Some(root.clone())));
        candidates.push((root.join("usr").join("bin").join("bash.exe"), Some(root)));
    }
    if let Ok(git) = which::which("git.exe")
        && let Some(root) = git_root_from_git(&git)
    {
        candidates.push((root.join("bin").join("bash.exe"), Some(root.clone())));
        candidates.push((root.join("usr").join("bin").join("bash.exe"), Some(root)));
    }
    for root_var in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(root) = std::env::var_os(root_var) {
            let git_root = PathBuf::from(root).join("Git");
            candidates.push((
                git_root.join("bin").join("bash.exe"),
                Some(git_root.clone()),
            ));
            candidates.push((
                git_root.join("usr").join("bin").join("bash.exe"),
                Some(git_root),
            ));
        }
    }
    if let Some(local) = std::env::var_os("LocalAppData") {
        let git_root = PathBuf::from(local).join("Programs").join("Git");
        candidates.push((
            git_root.join("bin").join("bash.exe"),
            Some(git_root.clone()),
        ));
        candidates.push((
            git_root.join("usr").join("bin").join("bash.exe"),
            Some(git_root),
        ));
    }
    // A `bash` on PATH may point at Git Bash, but WSL's System32 launcher is
    // not a workspace shell; reject that path unless explicitly overridden.
    if let Ok(bash) = which::which("bash").or_else(|_| which::which("bash.exe")) {
        let lower = bash.to_string_lossy().to_ascii_lowercase();
        if !lower.contains("system32") && !lower.contains("windowsapps") {
            let root = bash.parent().and_then(|p| {
                if p.file_name().and_then(|n| n.to_str()) == Some("bin")
                    && p.parent()
                        .and_then(|q| q.file_name())
                        .and_then(|n| n.to_str())
                        == Some("usr")
                {
                    p.parent().and_then(|q| q.parent()).map(Path::to_path_buf)
                } else if p.file_name().and_then(|n| n.to_str()) == Some("bin") {
                    p.parent().map(Path::to_path_buf)
                } else {
                    None
                }
            });
            candidates.push((bash, root));
        }
    }
    candidates
        .into_iter()
        .find(|(path, _)| is_file(path))
        .map(|(program, git_root)| ResolvedShell {
            program,
            kind: ShellKind::GitBash,
            git_root,
        })
}

fn find_pwsh() -> Option<ResolvedShell> {
    which::which("pwsh")
        .or_else(|_| which::which("pwsh.exe"))
        .ok()
        .map(|program| ResolvedShell {
            program,
            kind: ShellKind::Pwsh,
            git_root: None,
        })
}

fn windows_system_root() -> PathBuf {
    std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("SYSTEMROOT"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
}

fn find_windows_powershell() -> Option<ResolvedShell> {
    let program = windows_system_root()
        .join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe");
    if is_file(&program) {
        Some(ResolvedShell {
            program,
            kind: ShellKind::PowerShell,
            git_root: None,
        })
    } else {
        None
    }
}

fn find_cmd() -> ResolvedShell {
    let program = std::env::var_os("ComSpec")
        .map(PathBuf::from)
        .filter(|path| is_file(path))
        .unwrap_or_else(|| windows_system_root().join("System32").join("cmd.exe"));
    ResolvedShell {
        program,
        kind: ShellKind::Cmd,
        git_root: None,
    }
}

fn resolve_specified(value: &str) -> Option<ResolvedShell> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    match value.to_ascii_lowercase().as_str() {
        "git-bash" | "gitbash" | "bash" => find_git_bash(),
        "pwsh" => find_pwsh(),
        "powershell" | "windows-powershell" => find_windows_powershell(),
        "cmd" | "cmd.exe" => Some(find_cmd()),
        _ => {
            let program = PathBuf::from(value);
            let lower = value.to_ascii_lowercase();
            if !(program.is_absolute()
                || value.contains('/')
                || value.contains('\\')
                || lower.ends_with(".exe"))
            {
                return None;
            }
            let kind = kind_from_program(&program);
            let git_root = if kind == ShellKind::GitBash {
                git_root_from_git(&program)
            } else {
                None
            };
            Some(ResolvedShell {
                program,
                kind,
                git_root,
            })
        }
    }
}

fn resolve_override() -> Option<ResolvedShell> {
    let raw = std::env::var(SHELL_ENV).ok()?;
    resolve_specified(&raw)
}

pub(crate) fn resolve_shell() -> ResolvedShell {
    resolve_shell_with_backend(None)
}

pub(crate) fn resolve_shell_with_backend(configured: Option<&str>) -> ResolvedShell {
    if let Some(shell) = resolve_override() {
        return shell;
    }
    if let Some(value) = configured
        .map(str::trim)
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("auto"))
    {
        if let Some(shell) = resolve_specified(value) {
            return shell;
        }
        tracing::warn!(
            backend = value,
            "unknown Windows shell backend; falling back to auto"
        );
    }
    if let Some(shell) = find_git_bash() {
        return shell;
    }
    if let Some(shell) = find_pwsh() {
        return shell;
    }
    if let Some(shell) = find_windows_powershell() {
        return shell;
    }
    find_cmd()
}

fn prepare_command(
    shell: &ResolvedShell,
    command: &str,
    workspace: &Path,
) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(&shell.program);
    match shell.kind {
        ShellKind::GitBash => {
            cmd.arg("--noprofile").arg("--norc").arg("-c").arg(command);
            if let Some(root) = &shell.git_root {
                let mut paths = vec![
                    root.join("usr").join("bin"),
                    root.join("mingw64").join("bin"),
                    root.join("bin"),
                ];
                if let Some(existing) = std::env::var_os("PATH") {
                    paths.extend(std::env::split_paths(&existing));
                }
                if let Ok(joined) = std::env::join_paths(paths) {
                    cmd.env("PATH", joined);
                }
            }
        }
        ShellKind::Pwsh | ShellKind::PowerShell => {
            let script = format!(
                "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; $OutputEncoding = [System.Text.Encoding]::UTF8; {command}"
            );
            cmd.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"])
                .arg(script);
        }
        ShellKind::Cmd => {
            #[cfg(windows)]
            {
                cmd.arg("/D")
                    .arg("/S")
                    .arg("/C")
                    .raw_arg(format!("\"{command}\""));
            }
            #[cfg(not(windows))]
            {
                cmd.args(["/D", "/S", "/C"]).arg(command);
            }
        }
    }
    cmd.current_dir(workspace);
    cmd
}

/// Build a prepared Windows shell command without executing it (used by cron).
pub(crate) fn command_for_script(
    shell_backend: Option<&str>,
    command: &str,
    workspace: &Path,
) -> tokio::process::Command {
    let shell = resolve_shell_with_backend(shell_backend);
    prepare_command(&shell, command, workspace)
}

/// Run a workspace command via the resolved Windows shell.
#[allow(dead_code)]
pub(crate) async fn run_shell_command(
    command: &str,
    workspace: &Path,
    timeout: Duration,
    max_output_bytes: usize,
    cancel_rx: Option<watch::Receiver<bool>>,
    shell_backend: Option<&str>,
) -> anyhow::Result<CommandOutput> {
    run_shell_command_with_progress(
        command,
        workspace,
        timeout,
        max_output_bytes,
        cancel_rx,
        shell_backend,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_shell_command_with_progress(
    command: &str,
    workspace: &Path,
    timeout: Duration,
    max_output_bytes: usize,
    cancel_rx: Option<watch::Receiver<bool>>,
    shell_backend: Option<&str>,
    progress: Option<ToolProgressReporter>,
) -> anyhow::Result<CommandOutput> {
    let shell = resolve_shell_with_backend(shell_backend);
    let cmd = prepare_command(&shell, command, workspace);
    tracing::debug!(
        shell = ?shell.kind,
        program = %shell.program.display(),
        "running Windows host shell command"
    );
    execute_command(cmd, timeout, max_output_bytes, cancel_rx, progress).await
}

async fn execute_command(
    mut cmd: tokio::process::Command,
    timeout: Duration,
    max_output_bytes: usize,
    mut cancel_rx: Option<watch::Receiver<bool>>,
    progress: Option<ToolProgressReporter>,
) -> anyhow::Result<CommandOutput> {
    let deadline = tokio::time::Instant::now() + timeout;
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = cmd.spawn()?;
    // Best-effort Job Object so the whole child tree is terminated when this
    // command finishes, times out, is cancelled, or the ACP process exits.
    let job = attach_job(&child);
    let stdout = child.stdout.take().expect("stdout was piped");
    let stderr = child.stderr.take().expect("stderr was piped");
    let progress = progress.map(crate::platform::ShellProgress::new);
    let mut stdout_task = tokio::spawn(read_bounded_with_progress(
        stdout,
        max_output_bytes,
        progress.clone(),
    ));
    let mut stderr_task = tokio::spawn(read_bounded_with_progress(
        stderr,
        max_output_bytes,
        progress,
    ));

    enum WaitOutcome {
        Exited(std::io::Result<std::process::ExitStatus>),
        TimedOut,
        Cancelled,
    }

    let outcome = {
        let wait = child.wait();
        tokio::pin!(wait);
        if let Some(cancel) = cancel_rx.as_mut() {
            tokio::select! {
                status = &mut wait => WaitOutcome::Exited(status),
                _ = tokio::time::sleep(timeout) => WaitOutcome::TimedOut,
                _ = wait_for_cancel(cancel) => WaitOutcome::Cancelled,
            }
        } else {
            tokio::select! {
                status = &mut wait => WaitOutcome::Exited(status),
                _ = tokio::time::sleep(timeout) => WaitOutcome::TimedOut,
            }
        }
    };

    let (termination, exit_code) = match outcome {
        WaitOutcome::Exited(status) => {
            let status = status?;
            (CommandTermination::Exited, status.code())
        }
        WaitOutcome::TimedOut => {
            terminate_process_tree(&job, &mut child).await;
            let status = child.wait().await?;
            (CommandTermination::TimedOut, status.code())
        }
        WaitOutcome::Cancelled => {
            terminate_process_tree(&job, &mut child).await;
            let status = child.wait().await?;
            (CommandTermination::Cancelled, status.code())
        }
    };

    let drain_deadline = if termination == CommandTermination::Exited {
        deadline
    } else {
        tokio::time::Instant::now()
    } + Duration::from_secs(2);
    let drained = tokio::time::timeout_at(drain_deadline, async {
        tokio::join!(&mut stdout_task, &mut stderr_task)
    })
    .await;
    let (stdout, stderr) = match drained {
        Ok((stdout, stderr)) => (stdout??, stderr??),
        Err(_) => {
            terminate_process_tree(&job, &mut child).await;
            stdout_task.abort();
            stderr_task.abort();
            return Ok(CommandOutput {
                termination: if termination == CommandTermination::Cancelled {
                    CommandTermination::Cancelled
                } else {
                    CommandTermination::TimedOut
                },
                exit_code,
                stdout: String::new(),
                stderr: "Command output pipes did not close before the deadline".into(),
            });
        }
    };
    Ok(CommandOutput {
        termination,
        exit_code,
        stdout,
        stderr,
    })
}

#[cfg(windows)]
type ProcessJob = Option<JobObject>;

#[cfg(not(windows))]
struct ProcessJob;

#[cfg(windows)]
fn attach_job(child: &tokio::process::Child) -> ProcessJob {
    let job = JobObject::new_kill_on_close().ok()?;
    if let Some(handle) = child.raw_handle() {
        let _ = job.assign_process(handle);
    }
    Some(job)
}

#[cfg(not(windows))]
fn attach_job(_child: &tokio::process::Child) -> ProcessJob {
    ProcessJob
}

async fn terminate_process_tree(job: &ProcessJob, child: &mut tokio::process::Child) {
    #[cfg(windows)]
    if let Some(job) = job {
        if job.terminate(1).is_ok() {
            return;
        }
    }
    #[cfg(not(windows))]
    let _ = job;
    terminate_tree(child).await;
}

async fn terminate_tree(child: &mut tokio::process::Child) {
    if let Some(pid) = child.id() {
        let taskkill = windows_system_root().join("System32").join("taskkill.exe");
        let program = if is_file(&taskkill) {
            taskkill
        } else {
            PathBuf::from("taskkill.exe")
        };
        let mut kill = tokio::process::Command::new(program);
        kill.args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let _ = tokio::time::timeout(Duration::from_secs(3), async {
            if let Ok(mut killer) = kill.spawn() {
                let _ = killer.wait().await;
            }
        })
        .await;
    }
    let _ = child.start_kill();
}

async fn wait_for_cancel(cancel_rx: &mut watch::Receiver<bool>) {
    if *cancel_rx.borrow() {
        return;
    }
    while cancel_rx.changed().await.is_ok() {
        if *cancel_rx.borrow() {
            return;
        }
    }
}

#[allow(dead_code)]
async fn read_bounded<R: AsyncRead + Unpin>(
    reader: R,
    max_output_bytes: usize,
) -> std::io::Result<String> {
    read_bounded_with_progress(reader, max_output_bytes, None).await
}

async fn read_bounded_with_progress<R: AsyncRead + Unpin>(
    mut reader: R,
    max_output_bytes: usize,
    progress: Option<crate::platform::ShellProgress>,
) -> std::io::Result<String> {
    let mut kept = Vec::with_capacity(max_output_bytes.min(64 * 1024));
    let mut buffer = [0_u8; 8192];
    let mut truncated = false;
    loop {
        let read = reader.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        if let Some(progress) = &progress {
            progress
                .push(&String::from_utf8_lossy(&buffer[..read]))
                .await;
        }
        let remaining = max_output_bytes.saturating_sub(kept.len());
        let to_keep = remaining.min(read);
        kept.extend_from_slice(&buffer[..to_keep]);
        truncated |= to_keep < read;
    }
    let mut output = String::from_utf8_lossy(&kept).into_owned();
    if truncated {
        output.push_str("\n[Output truncated]");
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_kind_detection() {
        assert_eq!(
            kind_from_program(Path::new(r"C:\Git\bin\bash.exe")),
            ShellKind::GitBash
        );
        assert_eq!(
            kind_from_program(Path::new(r"C:\Program Files\PowerShell\7\pwsh.exe")),
            ShellKind::Pwsh
        );
        assert_eq!(
            kind_from_program(Path::new(
                r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"
            )),
            ShellKind::PowerShell
        );
        assert_eq!(
            kind_from_program(Path::new(r"C:\Windows\System32\cmd.exe")),
            ShellKind::Cmd
        );
    }

    #[test]
    fn git_root_from_git_cmd_or_bin() {
        assert_eq!(
            git_root_from_git(Path::new(r"C:\Program Files\Git\cmd\git.exe")),
            Some(PathBuf::from(r"C:\Program Files\Git"))
        );
        assert_eq!(
            git_root_from_git(Path::new(r"C:\Program Files\Git\bin\git.exe")),
            Some(PathBuf::from(r"C:\Program Files\Git"))
        );
        assert_eq!(git_root_from_git(Path::new(r"C:\tools\git.exe")), None);
    }

    #[test]
    fn builds_shell_invocations_without_profile_noise() {
        let workspace = Path::new(".");
        let bash = ResolvedShell {
            program: PathBuf::from("bash.exe"),
            kind: ShellKind::GitBash,
            git_root: None,
        };
        let cmd = prepare_command(&bash, "printf hi", workspace);
        let args: Vec<String> = cmd
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args, ["--noprofile", "--norc", "-c", "printf hi"]);

        let pwsh = ResolvedShell {
            program: PathBuf::from("pwsh.exe"),
            kind: ShellKind::Pwsh,
            git_root: None,
        };
        let cmd = prepare_command(&pwsh, "Write-Output hi", workspace);
        let args: Vec<String> = cmd
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args[..4],
            ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"]
        );
        assert!(args[4].starts_with("[Console]::OutputEncoding"));
        assert!(args[4].ends_with("Write-Output hi"));

        let cmd_shell = ResolvedShell {
            program: PathBuf::from("cmd.exe"),
            kind: ShellKind::Cmd,
            git_root: None,
        };
        let cmd = prepare_command(&cmd_shell, "echo hi", workspace);
        let args: Vec<String> = cmd
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        #[cfg(windows)]
        assert_eq!(args, ["/D", "/S", "/C", "\"echo hi\""]);
        #[cfg(not(windows))]
        assert_eq!(args, ["/D", "/S", "/C", "echo hi"]);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn runs_echo_through_resolved_windows_shell() {
        let shell = resolve_shell();
        eprintln!(
            "resolved windows shell: {:?} at {}",
            shell.kind,
            shell.program.display()
        );
        let workspace = std::env::temp_dir().join(format!(
            "clawseed-windows-shell-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&workspace).unwrap();
        let result = run_shell_command(
            "echo hello-win",
            &workspace,
            Duration::from_secs(10),
            4096,
            None,
            None,
        )
        .await
        .unwrap();
        let _ = std::fs::remove_dir_all(&workspace);
        assert_eq!(result.termination, CommandTermination::Exited);
        assert_eq!(result.exit_code, Some(0), "stderr: {}", result.stderr);
        assert_eq!(result.stdout.trim(), "hello-win");
    }

    #[cfg(windows)]
    fn slow_command(kind: ShellKind) -> &'static str {
        match kind {
            ShellKind::GitBash => "sleep 5",
            ShellKind::Pwsh | ShellKind::PowerShell => "Start-Sleep -Seconds 5",
            ShellKind::Cmd => "ping -n 6 127.0.0.1 > nul",
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn respects_configured_cmd_backend() {
        let workspace =
            std::env::temp_dir().join(format!("clawseed-windows-cmd-test-{}", std::process::id()));
        std::fs::create_dir_all(&workspace).unwrap();
        let result = run_shell_command(
            "echo cmd-ok",
            &workspace,
            Duration::from_secs(10),
            4096,
            None,
            Some("cmd"),
        )
        .await
        .unwrap();
        let _ = std::fs::remove_dir_all(&workspace);
        assert_eq!(result.termination, CommandTermination::Exited);
        assert_eq!(result.exit_code, Some(0), "stderr: {}", result.stderr);
        assert_eq!(result.stdout.trim(), "cmd-ok");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn preserves_utf8_output_from_resolved_shell() {
        let shell = resolve_shell();
        let command = match shell.kind {
            ShellKind::GitBash => "printf '你好'",
            ShellKind::Pwsh | ShellKind::PowerShell => "Write-Output '你好'",
            ShellKind::Cmd => return,
        };
        let workspace =
            std::env::temp_dir().join(format!("clawseed-windows-utf8-test-{}", std::process::id()));
        std::fs::create_dir_all(&workspace).unwrap();
        let result = run_shell_command(
            command,
            &workspace,
            Duration::from_secs(10),
            4096,
            None,
            None,
        )
        .await
        .unwrap();
        let _ = std::fs::remove_dir_all(&workspace);
        assert_eq!(result.termination, CommandTermination::Exited);
        assert!(
            result.stdout.contains("你好"),
            "stdout: {:?}",
            result.stdout
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn times_out_slow_command() {
        let shell = resolve_shell();
        let workspace = std::env::temp_dir().join(format!(
            "clawseed-windows-timeout-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&workspace).unwrap();
        let started = std::time::Instant::now();
        let result = run_shell_command(
            slow_command(shell.kind),
            &workspace,
            Duration::from_millis(200),
            4096,
            None,
            None,
        )
        .await
        .unwrap();
        let _ = std::fs::remove_dir_all(&workspace);
        assert_eq!(result.termination, CommandTermination::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(4));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn cancel_terminates_slow_command() {
        let shell = resolve_shell();
        let workspace = std::env::temp_dir().join(format!(
            "clawseed-windows-cancel-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&workspace).unwrap();
        let (tx, rx) = watch::channel(false);
        let handle = tokio::spawn({
            let workspace = workspace.clone();
            let command = slow_command(shell.kind).to_string();
            async move {
                run_shell_command(
                    &command,
                    &workspace,
                    Duration::from_secs(10),
                    4096,
                    Some(rx),
                    None,
                )
                .await
            }
        });
        tokio::time::sleep(Duration::from_millis(150)).await;
        let _ = tx.send(true);
        let result = tokio::time::timeout(Duration::from_secs(4), handle)
            .await
            .expect("cancel should settle")
            .unwrap()
            .unwrap();
        let _ = std::fs::remove_dir_all(&workspace);
        assert_eq!(result.termination, CommandTermination::Cancelled);
    }

    #[cfg(windows)]
    fn shell_write_command(kind: ShellKind, content: &str) -> String {
        match kind {
            ShellKind::GitBash => format!("printf '{content}' > \"输出 文件.txt\""),
            ShellKind::Pwsh | ShellKind::PowerShell => {
                format!(
                    "Set-Content -LiteralPath '输出 文件.txt' -Value '{content}' -Encoding UTF8"
                )
            }
            ShellKind::Cmd => format!("echo {content}> \"输出 文件.txt\""),
        }
    }

    #[cfg(windows)]
    fn exit_command(kind: ShellKind, code: i32) -> String {
        match kind {
            ShellKind::GitBash | ShellKind::Pwsh | ShellKind::PowerShell => format!("exit {code}"),
            ShellKind::Cmd => format!("exit /b {code}"),
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn handles_spaces_and_chinese_workspace_paths() {
        let root =
            std::env::temp_dir().join(format!("clawseed 中文 空格 测试-{}", std::process::id()));
        let workspace = root.join("项目 目录");
        std::fs::create_dir_all(&workspace).unwrap();
        let shell = resolve_shell();
        let result = run_shell_command(
            &shell_write_command(shell.kind, "你好 space"),
            &workspace,
            Duration::from_secs(10),
            4096,
            None,
            None,
        )
        .await
        .unwrap();
        let created = workspace.join("输出 文件.txt");
        let content = std::fs::read_to_string(&created).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(result.termination, CommandTermination::Exited);
        assert_eq!(result.exit_code, Some(0), "stderr: {}", result.stderr);
        assert!(
            content.contains("你好 space"),
            "workspace-relative Chinese file was not written: {content:?}"
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn reports_non_zero_exit_and_truncates_output() {
        let workspace =
            std::env::temp_dir().join(format!("clawseed-windows-exit-test-{}", std::process::id()));
        std::fs::create_dir_all(&workspace).unwrap();
        let shell = resolve_shell();
        let exit = run_shell_command(
            &exit_command(shell.kind, 7),
            &workspace,
            Duration::from_secs(10),
            4096,
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(exit.termination, CommandTermination::Exited);
        assert_eq!(exit.exit_code, Some(7));

        let long_output = "abcdefghijklmnopqrstuvwxyz0123456789";
        let command = match shell.kind {
            ShellKind::GitBash => format!("printf '{long_output}'"),
            ShellKind::Pwsh | ShellKind::PowerShell => format!("Write-Output '{long_output}'"),
            ShellKind::Cmd => format!("echo {long_output}"),
        };
        let truncated = run_shell_command(
            &command,
            &workspace,
            Duration::from_secs(10),
            16,
            None,
            None,
        )
        .await
        .unwrap();
        let _ = std::fs::remove_dir_all(&workspace);
        assert_eq!(truncated.termination, CommandTermination::Exited);
        assert!(
            truncated.stdout.contains("[Output truncated]"),
            "stdout: {:?}",
            truncated.stdout
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn configured_powershell_backend_emits_utf8() {
        if find_windows_powershell().is_none() {
            return;
        }
        let workspace =
            std::env::temp_dir().join(format!("clawseed-windows-ps-test-{}", std::process::id()));
        std::fs::create_dir_all(&workspace).unwrap();
        let result = run_shell_command(
            "Write-Output 'ps-ok 你好'",
            &workspace,
            Duration::from_secs(10),
            4096,
            None,
            Some("powershell"),
        )
        .await
        .unwrap();
        let _ = std::fs::remove_dir_all(&workspace);
        assert_eq!(result.termination, CommandTermination::Exited);
        assert_eq!(result.exit_code, Some(0), "stderr: {}", result.stderr);
        assert!(
            result.stdout.contains("ps-ok 你好"),
            "stdout: {:?}",
            result.stdout
        );
    }

    #[tokio::test]
    async fn read_bounded_truncates() {
        let data = [b'a'; 32];
        let output = read_bounded(&data[..], 8).await.unwrap();
        assert!(output.starts_with("aaaaaaaa"));
        assert!(output.ends_with("[Output truncated]"));
    }
}

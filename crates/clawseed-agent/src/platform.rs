//! Platform description adapter for prompt assembly.
//!
//! The prompt builder renders only the fields supplied here; platform-specific
//! shell or client wording stays inside this adapter module.

/// Host platform facts injected into the system prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformInfo {
    /// Operating system name shown to the model.
    pub os: String,
    /// CPU architecture shown to the model.
    pub arch: String,
    /// Additional platform adapter notes appended after the OS line.
    pub details: String,
}

impl PlatformInfo {
    /// Construct an explicit platform description.
    pub fn new(os: impl Into<String>, arch: impl Into<String>, details: impl Into<String>) -> Self {
        Self {
            os: os.into(),
            arch: arch.into(),
            details: details.into(),
        }
    }

    /// Platform description for the current build target.
    pub fn current() -> Self {
        Self {
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            details: current_platform_details().to_string(),
        }
    }
}

impl Default for PlatformInfo {
    fn default() -> Self {
        Self::current()
    }
}

#[allow(unused_variables)]
fn current_platform_details() -> &'static str {
    #[cfg(feature = "android")]
    {
        "Shell: /system/bin/sh (mksh) — toybox commands only\n\
         Available commands: ls, cat, grep, cp, mv, mkdir, rm, rmdir, chmod, chown, \
         ps, id, wc, sort, head, tail, find, xargs, sed, awk, df, du, mount, \
         ping, ifconfig, echo, env, date, stat, touch, ln, basename, dirname, \
         readlink, realpath, md5sum, sha256sum, sleep, kill, pidof, uname, whoami\n\
         IMPORTANT: Full Linux tools (bash, python, git, curl, apt, pip, npm, wget, \
         ssh, systemctl) are NOT available. Only generate commands using the tools \
         listed above.\
         \n\nVisualization: this Android chat client renders statistical charts from a fenced `visualize` JSON block. When a chart helps answer the user, emit a block with type `line`, `bar`, `pie`, or `doughnut`, plus `labels` and `datasets` whose data lengths match. For an interactive multi-chart dashboard, use type `dashboard` with a `charts` array containing those chart objects. Keep the payload valid JSON and do not put executable HTML or JavaScript in it."
    }
    #[cfg(not(feature = "android"))]
    {
        ""
    }
}

/// Build a shell command for cron job execution using the active platform adapter.
#[cfg(unix)]
pub fn cron_shell_command(
    command: &str,
    workspace_dir: &std::path::Path,
) -> anyhow::Result<tokio::process::Command> {
    which::which("sh").map_err(|_| anyhow::anyhow!("sh shell is not available in PATH"))?;
    let mut cmd = tokio::process::Command::new("sh");
    cmd.arg("-c").arg(command);
    Ok(finish_cron_command(cmd, workspace_dir))
}

#[cfg(windows)]
pub fn cron_shell_command(
    command: &str,
    workspace_dir: &std::path::Path,
) -> anyhow::Result<tokio::process::Command> {
    let cmd = clawseed_tools::shell::host_shell_command(command, workspace_dir)?;
    Ok(finish_cron_command(cmd, workspace_dir))
}

#[cfg(any(unix, windows))]
fn finish_cron_command(
    mut cmd: tokio::process::Command,
    workspace_dir: &std::path::Path,
) -> tokio::process::Command {
    cmd.current_dir(workspace_dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    cmd
}

#[cfg(not(any(unix, windows)))]
pub fn cron_shell_command(
    _command: &str,
    _workspace_dir: &std::path::Path,
) -> anyhow::Result<tokio::process::Command> {
    anyhow::bail!("cron shell execution is not supported on this platform")
}

/// Return a forbidden sensitive path referenced in a shell command for the
/// active platform, if any.
pub fn forbidden_path_argument(command: &str) -> Option<String> {
    #[cfg(unix)]
    {
        for sensitive in ["/etc/passwd", "/etc/shadow", "/etc/ssh", "/root/.ssh"] {
            if command.contains(sensitive) {
                return Some((*sensitive).to_string());
            }
        }
        regex_tilde_user_path(command)
    }
    #[cfg(windows)]
    {
        let lower = command.to_ascii_lowercase();
        for sensitive in [
            "\\windows\\system32\\config\\sam",
            "\\windows\\system32\\config\\system",
            "\\windows\\system32\\config\\security",
            "\\.ssh\\",
        ] {
            if lower.contains(sensitive) {
                return Some(sensitive.to_string());
            }
        }
        None
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = command;
        None
    }
}

#[cfg(unix)]
fn regex_tilde_user_path(command: &str) -> Option<String> {
    for part in command.split_whitespace() {
        if part.starts_with('~') && part.len() > 1 && !part.starts_with("~/") {
            // Tilde with a username (e.g. ~root) — potentially sensitive
            return Some(part.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_platform_info_round_trips_fields() {
        let info = PlatformInfo::new("test-os", "test-arch", "line one\nline two");
        assert_eq!(info.os, "test-os");
        assert_eq!(info.arch, "test-arch");
        assert_eq!(info.details, "line one\nline two");
    }

    #[cfg(unix)]
    #[test]
    fn sensitive_paths_cover_unix_system_files_and_tilde_users() {
        assert_eq!(
            forbidden_path_argument("cat /etc/passwd").as_deref(),
            Some("/etc/passwd")
        );
        assert_eq!(
            forbidden_path_argument("ls ~root/.ssh").as_deref(),
            Some("~root/.ssh")
        );
        assert_eq!(forbidden_path_argument("echo hello"), None);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_cron_shell_executes_command() {
        let dir =
            std::env::temp_dir().join(format!("clawseed-windows-cron-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut cmd = cron_shell_command("echo cron-ok", &dir).unwrap();
        let output = cmd.output().await.unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            output.status.success(),
            "cron stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("cron-ok"),
            "stdout: {}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
}

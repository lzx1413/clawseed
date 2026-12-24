//! Minimal security policy for the clawseed-agent crate.
//!
//! Provides basic command allowlist and autonomy enforcement.
//! SecurityPolicy also implements the Hook trait so it can intercept
//! tool calls before execution without per-tool checks.

pub mod pairing;
pub mod read_only;
pub mod secrets;

use clawseed_api::hook::{Hook, HookResult, ToolCall, ToolExecutionResult};
use clawseed_config::schema::AutonomyConfig;
use std::path::Path;
use std::time::{Duration, Instant};

pub use clawseed_config::schema::AutonomyLevel;
pub use pairing::PairingGuard;
pub use read_only::{is_read_only_shell_command, is_read_only_tool_call, is_shell_command_tool};
pub use secrets::{SecretStore, WebAuthnConfig, WebAuthnManager};

/// Minimal security policy based on autonomy config.
///
/// Enforces:
/// - Autonomy level for unattended actions (`can_act` / command validation)
/// - Command allowlist
/// - Action rate limiting
/// - Forbidden path arguments
///
/// Interactive permission escalation (read-only classification and approval
/// requests) runs in the agent tool-execution pipeline before/after this hook.
pub struct SecurityPolicy {
    autonomy_level: AutonomyLevel,
    allowed_commands: Vec<String>,
    max_actions_per_hour: u32,
    rate_window: std::sync::Mutex<RateWindow>,
}

struct RateWindow {
    started_at: Instant,
    action_count: u32,
}

impl SecurityPolicy {
    const RATE_WINDOW: Duration = Duration::from_secs(60 * 60);

    /// Build a SecurityPolicy from the autonomy config and workspace dir.
    pub fn from_config(autonomy: &AutonomyConfig, _workspace_dir: &Path) -> Self {
        Self {
            autonomy_level: autonomy.level,
            allowed_commands: autonomy.allowed_commands.clone(),
            max_actions_per_hour: autonomy.max_actions_per_hour,
            rate_window: std::sync::Mutex::new(RateWindow {
                started_at: Instant::now(),
                action_count: 0,
            }),
        }
    }

    fn rate_window(&self) -> std::sync::MutexGuard<'_, RateWindow> {
        self.rate_window.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn reset_window_if_expired(window: &mut RateWindow) {
        if window.started_at.elapsed() >= Self::RATE_WINDOW {
            window.started_at = Instant::now();
            window.action_count = 0;
        }
    }

    /// Whether the agent may perform unattended actions without an approval
    /// step (cron jobs, background runs).
    pub fn can_act(&self) -> bool {
        self.autonomy_level == AutonomyLevel::Full
    }

    /// The configured autonomy level.
    pub fn autonomy_level(&self) -> AutonomyLevel {
        self.autonomy_level
    }

    /// Whether the action rate limit has been exceeded.
    ///
    /// When `max_actions_per_hour` is 0, no actions are allowed at all.
    pub fn is_rate_limited(&self) -> bool {
        if self.max_actions_per_hour == 0 {
            return true;
        }
        let mut window = self.rate_window();
        Self::reset_window_if_expired(&mut window);
        window.action_count >= self.max_actions_per_hour
    }

    /// Record an action and return whether the budget allows it.
    ///
    /// When `max_actions_per_hour` is 0, no actions are allowed.
    pub fn record_action(&self) -> bool {
        if self.max_actions_per_hour == 0 {
            return false;
        }
        let mut window = self.rate_window();
        Self::reset_window_if_expired(&mut window);
        if window.action_count >= self.max_actions_per_hour {
            return false;
        }
        window.action_count += 1;
        true
    }

    /// Validate a command for unattended execution (cron).
    ///
    /// `None` and `ReadOnly` never allow unattended commands; `ReadOnly`
    /// reports the dedicated read-only error. `Full` checks the allowlist and
    /// the medium-risk approval gate.
    pub fn validate_command_execution(&self, command: &str, approved: bool) -> Result<(), String> {
        match self.autonomy_level {
            AutonomyLevel::None => {
                return Err("autonomy requires explicit approval".to_string());
            }
            AutonomyLevel::ReadOnly => {
                return Err("autonomy is read-only".to_string());
            }
            AutonomyLevel::Full => {}
        }

        if self.allowed_commands.is_empty() {
            return Ok(());
        }

        let cmd_binary = command.split_whitespace().next().unwrap_or("");
        if self
            .allowed_commands
            .iter()
            .any(|allowed| cmd_binary == allowed.as_str())
        {
            // Allowed by command allowlist, but medium-risk commands
            // (like touch, rm, cp, mv) still need explicit approval.
            let medium_risk = ["touch", "rm", "cp", "mv", "mkdir", "chmod", "chown", "kill"];
            if medium_risk.contains(&cmd_binary) && !approved {
                return Err(format!(
                    "command '{cmd_binary}' requires explicit approval (medium risk)"
                ));
            }
            return Ok(());
        }

        Err(format!("command '{cmd_binary}' is not allowed"))
    }

    /// Check whether a command binary is present in the configured allowlist.
    ///
    /// Unlike [`Self::validate_command_execution`], this does not decide
    /// autonomy or medium-risk approval: interactive tool execution escalates
    /// mutating commands to the approval gate instead of rejecting them here.
    fn command_allowlist_allows(&self, command: &str) -> Result<(), String> {
        if self.allowed_commands.is_empty() {
            return Ok(());
        }
        let cmd_binary = command.split_whitespace().next().unwrap_or("");
        if self
            .allowed_commands
            .iter()
            .any(|allowed| cmd_binary == allowed.as_str())
        {
            Ok(())
        } else {
            Err(format!("command '{cmd_binary}' is not allowed"))
        }
    }

    /// Check if a command contains a forbidden path argument.
    ///
    /// Returns `Some(path)` if a forbidden path is found, `None` otherwise.
    /// Also checks for input redirection to sensitive paths (e.g. `cat </etc/passwd`).
    pub fn forbidden_path_argument(&self, command: &str) -> Option<String> {
        crate::platform::forbidden_path_argument(command)
    }

    /// Check if a command is allowed by the policy.
    pub fn is_command_allowed(&self, command: &str) -> bool {
        self.validate_command_execution(command, false).is_ok()
    }
}

#[cfg(test)]
impl SecurityPolicy {
    fn force_rate_window_started_at(&self, started_at: Instant) {
        let mut window = self.rate_window();
        window.started_at = started_at;
    }
}

impl Hook for SecurityPolicy {
    fn before_tool_call(&self, call: &mut ToolCall) -> HookResult {
        // 1. Rate limiting still applies before any interactive approval.
        if self.is_rate_limited() {
            return HookResult::Cancel("Action rate limit exceeded".into());
        }

        // 2. Shell execution entry points share the same command policy.
        // Autonomy and approval are enforced by the tool-execution pipeline so
        // mutating commands can reach the approval gate instead of failing here.
        if (call.name == "shell"
            || call.name == "exec"
            || call.name == "background_run"
            || call.name == "linux_exec")
            && let Some(cmd) = call.arguments.get("command").and_then(|v| v.as_str())
        {
            if let Some(forbidden) = self.forbidden_path_argument(cmd) {
                return HookResult::Cancel(format!("Forbidden path in command: {forbidden}"));
            }
            if let Err(reason) = self.command_allowlist_allows(cmd) {
                return HookResult::Cancel(reason);
            }
        }

        HookResult::Continue
    }

    fn after_tool_call(&self, _result: &ToolExecutionResult) -> HookResult {
        self.record_action();
        HookResult::Continue
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limit_resets_after_one_hour_window() {
        let autonomy = AutonomyConfig {
            max_actions_per_hour: 1,
            ..AutonomyConfig::default()
        };
        let policy = SecurityPolicy::from_config(&autonomy, Path::new("."));

        assert!(!policy.is_rate_limited());
        assert!(policy.record_action());
        assert!(policy.is_rate_limited());

        policy.force_rate_window_started_at(Instant::now() - SecurityPolicy::RATE_WINDOW);

        assert!(!policy.is_rate_limited());
        assert!(policy.record_action());
        assert!(policy.is_rate_limited());
    }

    #[test]
    fn zero_action_budget_is_always_limited() {
        let autonomy = AutonomyConfig {
            max_actions_per_hour: 0,
            ..AutonomyConfig::default()
        };
        let policy = SecurityPolicy::from_config(&autonomy, Path::new("."));

        assert!(policy.is_rate_limited());
        assert!(!policy.record_action());
    }

    #[test]
    fn background_run_uses_shell_command_allowlist() {
        let autonomy = AutonomyConfig {
            allowed_commands: vec!["echo".into()],
            ..AutonomyConfig::default()
        };
        let policy = SecurityPolicy::from_config(&autonomy, Path::new("."));
        let mut allowed = ToolCall {
            id: "allowed".into(),
            name: "background_run".into(),
            arguments: serde_json::json!({"command": "echo ok"}),
        };
        let mut denied = ToolCall {
            id: "denied".into(),
            name: "background_run".into(),
            arguments: serde_json::json!({"command": "cat /etc/passwd"}),
        };

        assert!(matches!(
            policy.before_tool_call(&mut allowed),
            HookResult::Continue
        ));
        assert!(matches!(
            policy.before_tool_call(&mut denied),
            HookResult::Cancel(_)
        ));
    }
    #[test]
    fn linux_exec_uses_command_policy() {
        let config = AutonomyConfig {
            allowed_commands: vec!["echo".into()],
            ..AutonomyConfig::default()
        };
        let policy = SecurityPolicy::from_config(&config, Path::new("."));
        for (command, allowed) in [
            ("echo ok", true),
            ("python3 script.py", false),
            ("echo /etc/shadow", false),
        ] {
            let mut call = ToolCall {
                id: "linux".into(),
                name: "linux_exec".into(),
                arguments: serde_json::json!({"command": command}),
            };
            assert_eq!(
                matches!(policy.before_tool_call(&mut call), HookResult::Continue),
                allowed
            );
        }
    }
}

//! Conservative read-only classification for permission escalation.
//!
//! The classifier decides which tool calls may run without approval in
//! `AutonomyLevel::ReadOnly`. It must never return `true` for an operation
//! that can create, modify, or delete state; unknown tools and shell
//! constructs intentionally fall through to interactive approval.

use serde_json::Value;

/// Tools that only read data or update ephemeral UI state.
///
/// The list is intentionally conservative: anything not known to be
/// read-only requires approval under `ReadOnly`.
const READ_ONLY_TOOLS: &[&str] = &[
    "Skill",
    "ToolSearch",
    "ask_user",
    "background_status",
    "calculator",
    "content_search",
    "file_read",
    "glob_search",
    "media_read",
    "memory_recall",
    "pdf_read",
    "read_image",
    "runtime_status",
    "todo_write",
    "user_profile_change_plan",
    "user_profile_search",
    "web_fetch",
    "web_search",
    "web_search_tool",
];

/// Shell-like tools whose `command` argument can be classified.
const SHELL_TOOLS: &[&str] = &["exec", "linux_exec", "shell"];

/// Whether [name] is a shell-command tool whose `command` argument determines
/// whether the call is read-only.
///
/// `background_run` is excluded on purpose: starting a background process
/// writes job state even when the command itself only reads.
pub fn is_shell_command_tool(name: &str) -> bool {
    SHELL_TOOLS.contains(&name)
}

/// Whether this tool call cannot mutate files, processes, or durable state.
///
/// Unknown tools (including remote/CETP and plugin tools) return `false` and
/// therefore require approval under `ReadOnly`.
pub fn is_read_only_tool_call(name: &str, arguments: &Value) -> bool {
    match name {
        "git_operations" => matches!(
            arguments.get("operation").and_then(Value::as_str),
            Some("status" | "diff" | "log" | "show" | "branch" | "rev-parse")
        ),
        "csv_process" => matches!(
            arguments.get("operation").and_then(Value::as_str),
            Some("inspect" | "read" | "query")
        ),
        "knowledge" => matches!(
            arguments.get("action").and_then(Value::as_str),
            Some("search" | "graph_stats")
        ),
        "plugin" => matches!(
            arguments.get("action").and_then(Value::as_str),
            Some("list" | "validate")
        ),
        "canvas" => matches!(
            arguments.get("action").and_then(Value::as_str),
            Some("snapshot")
        ),
        _ if is_shell_command_tool(name) => arguments
            .get("command")
            .and_then(Value::as_str)
            .is_some_and(is_read_only_shell_command),
        _ => READ_ONLY_TOOLS.contains(&name),
    }
}

/// Whether a shell command is conservatively read-only.
///
/// Only simple read-only commands (optionally joined with `|`, `&&`, `||`,
/// or `;`) are accepted. Any redirection, substitution, backgrounding,
/// unknown executable, or write-capable option returns `false`.
pub fn is_read_only_shell_command(command: &str) -> bool {
    let Some(segments) = split_shell_segments(command) else {
        return false;
    };
    if segments.is_empty() {
        return false;
    }
    segments
        .iter()
        .all(|segment| is_read_only_simple_command(segment))
}

/// Split a command line into simple command segments, rejecting shell syntax
/// that can redirect output, substitute commands, or spawn background work.
fn split_shell_segments(command: &str) -> Option<Vec<&str>> {
    let bytes = command.as_bytes();
    let mut segments = Vec::new();
    let mut start = 0;
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\n' | b'\r' | b'>' | b'<' | b'`' | b'$' | b'(' | b')' | b'{' | b'}' => {
                return None;
            }
            b'|' => {
                segments.push(&command[start..index]);
                if index + 1 < bytes.len() && bytes[index + 1] == b'|' {
                    index += 1;
                } else if index + 1 < bytes.len() && bytes[index + 1] == b'&' {
                    return None;
                }
                start = index + 1;
            }
            b'&' => {
                if index + 1 < bytes.len() && bytes[index + 1] == b'&' {
                    segments.push(&command[start..index]);
                    index += 1;
                    start = index + 1;
                } else {
                    return None;
                }
            }
            b';' => {
                segments.push(&command[start..index]);
                start = index + 1;
            }
            _ => {}
        }
        index += 1;
    }
    segments.push(&command[start..]);
    let trimmed: Vec<&str> = segments
        .into_iter()
        .map(str::trim)
        .filter(|segment| !segment.is_empty())
        .collect();
    Some(trimmed)
}

fn is_read_only_simple_command(segment: &str) -> bool {
    let mut tokens = segment.split_whitespace();
    let Some(program) = tokens.next() else {
        return false;
    };
    // Reject path-qualified executables (`./ls`, `/tmp/ls`) and environment
    // assignments (`PATH=/tmp ls`): they can change which binary runs.
    if program.contains(['/', '\\']) || program.contains('=') {
        return false;
    }
    let args: Vec<&str> = tokens.collect();

    match program {
        "cd" | "ls" | "cat" | "head" | "tail" | "wc" | "pwd" | "stat" | "file" | "du" | "df"
        | "echo" | "printf" | "uname" | "whoami" | "id" | "which" | "whereis" | "type"
        | "printenv" | "basename" | "dirname" | "realpath" | "readlink" | "cut" | "tr" | "rev"
        | "nl" | "column" | "fold" | "fmt" | "od" | "hexdump" | "strings" | "md5sum"
        | "sha1sum" | "sha256sum" | "sha512sum" | "cksum" | "diff" | "cmp" | "comm" | "join"
        | "paste" | "expand" | "unexpand" | "tac" | "seq" | "true" | "false" | "test" | "["
        | "expr" | "bc" | "hostname" | "uptime" | "free" | "nproc" | "locale" | "tty" | "ps"
        | "grep" | "egrep" | "fgrep" | "ag" => true,
        "rg" => !args.iter().any(|arg| arg.starts_with("--pre")),
        "sort" => !args.iter().any(|arg| {
            arg.starts_with("--output")
                || arg.starts_with("--compress-program")
                || (arg.starts_with('-') && !arg.starts_with("--") && arg[1..].contains('o'))
        }),
        "uniq" => args.iter().filter(|arg| !arg.starts_with('-')).count() <= 1,
        "tree" => !args
            .iter()
            .any(|arg| arg.starts_with("--output") || *arg == "-o" || arg.starts_with("-o")),
        "date" => date_args_safe(&args),
        "find" => !args.iter().any(|arg| {
            matches!(
                *arg,
                "-delete"
                    | "-exec"
                    | "-execdir"
                    | "-ok"
                    | "-okdir"
                    | "-fprint"
                    | "-fprint0"
                    | "-fprintf"
                    | "-fls"
            )
        }),
        "git" => git_args_safe(&args),
        "env" => args
            .iter()
            .all(|arg| arg.starts_with('-') || is_env_assignment(arg)),
        _ => false,
    }
}

fn is_env_assignment(token: &str) -> bool {
    let Some((name, _value)) = token.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn date_args_safe(args: &[&str]) -> bool {
    let mut expect_value = false;
    for arg in args {
        if expect_value {
            expect_value = false;
            continue;
        }
        if *arg == "-s"
            || arg.starts_with("--set")
            || matches!(
                *arg,
                "-d" | "--date" | "-r" | "--reference" | "-f" | "--file"
            )
        {
            if matches!(
                *arg,
                "-d" | "--date" | "-r" | "--reference" | "-f" | "--file"
            ) {
                expect_value = true;
                continue;
            }
            return false;
        }
        if arg.starts_with('+') || arg.starts_with('-') {
            continue;
        }
        return false;
    }
    true
}

fn git_args_safe(args: &[&str]) -> bool {
    let Some((subcommand, rest)) = args.split_first() else {
        return false;
    };
    if rest
        .iter()
        .any(|arg| arg.starts_with("--output") || *arg == "--ext-diff" || *arg == "--textconv")
    {
        return false;
    }
    match *subcommand {
        "status" | "diff" | "log" | "show" | "rev-parse" | "blame" | "describe" | "shortlog"
        | "ls-files" | "ls-tree" | "cat-file" | "grep" | "name-rev" | "for-each-ref"
        | "merge-base" | "diff-tree" | "diff-files" | "diff-index" | "whatchanged" => true,
        "branch" => rest.iter().all(|arg| {
            matches!(
                *arg,
                "-a" | "-r"
                    | "-v"
                    | "-vv"
                    | "--all"
                    | "--remotes"
                    | "--list"
                    | "--show-current"
                    | "--verbose"
            ) || arg.starts_with("--contains")
                || arg.starts_with("--merged")
                || arg.starts_with("--no-merged")
        }),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn read_only_tools_and_argument_sensitive_operations() {
        assert!(is_read_only_tool_call("file_read", &json!({})));
        assert!(is_read_only_tool_call("todo_write", &json!({})));
        assert!(!is_read_only_tool_call("file_write", &json!({})));
        assert!(!is_read_only_tool_call("memory_store", &json!({})));
        assert!(!is_read_only_tool_call("device_info", &json!({})));

        assert!(is_read_only_tool_call(
            "git_operations",
            &json!({"operation": "status"})
        ));
        assert!(!is_read_only_tool_call(
            "git_operations",
            &json!({"operation": "commit"})
        ));
        assert!(is_read_only_tool_call(
            "csv_process",
            &json!({"operation": "read"})
        ));
        assert!(!is_read_only_tool_call(
            "csv_process",
            &json!({"operation": "write"})
        ));
        assert!(is_read_only_tool_call(
            "knowledge",
            &json!({"action": "search"})
        ));
        assert!(!is_read_only_tool_call(
            "knowledge",
            &json!({"action": "capture"})
        ));
        assert!(is_read_only_tool_call(
            "canvas",
            &json!({"action": "snapshot"})
        ));
        assert!(!is_read_only_tool_call(
            "canvas",
            &json!({"action": "render"})
        ));
    }

    #[test]
    fn read_only_shell_commands_are_accepted() {
        for command in [
            "ls -la",
            "cat README.md",
            "echo hello",
            "git status --short",
            "git log -5",
            "grep -rn foo src",
            "find . -name '*.rs'",
            "ls | grep foo",
            "pwd && date",
            "rg --files",
            "sort -n data.txt",
            "date +%s",
        ] {
            assert!(
                is_read_only_shell_command(command),
                "expected read-only: {command}"
            );
        }
    }

    #[test]
    fn mutating_or_ambiguous_shell_commands_require_approval() {
        for command in [
            "touch new.txt",
            "rm -rf build",
            "echo hi > out.txt",
            "cat README.md >> log.txt",
            "cat < /etc/passwd",
            "mkdir out",
            "cp a b",
            "mv a b",
            "git commit -m x",
            "git branch new-branch",
            "find . -delete",
            "find . -exec rm {} ;",
            "rg --pre cat foo",
            "sort -o out.txt in.txt",
            "tree -o out.txt",
            "date -s 2020-01-01",
            "sh -c 'echo hi > out.txt'",
            "ls; rm x",
            "ls $(rm x)",
            "ls `rm x`",
            "env sh -c true",
            "python3 script.py",
            "sed -i 's/a/b/' file",
            "ls > /tmp/x",
            "sleep 1 &",
            "./ls",
            "/tmp/ls",
            "PATH=/tmp ls",
        ] {
            assert!(
                !is_read_only_shell_command(command),
                "expected approval required: {command}"
            );
        }
    }

    #[test]
    fn consolidated_tool_actions_are_classified() {
        assert!(is_read_only_tool_call("plugin", &json!({"action": "list"})));
        assert!(is_read_only_tool_call(
            "plugin",
            &json!({"action": "validate"})
        ));
        assert!(!is_read_only_tool_call(
            "plugin",
            &json!({"action": "create"})
        ));
        assert!(!is_read_only_tool_call(
            "memory",
            &json!({"action": "store"})
        ));
        assert!(!is_read_only_tool_call(
            "memory",
            &json!({"action": "export"})
        ));
    }

    #[test]
    fn shell_tool_classification_uses_command_argument() {
        assert!(is_read_only_tool_call("shell", &json!({"command": "ls"})));
        assert!(!is_read_only_tool_call(
            "shell",
            &json!({"command": "touch out.txt"})
        ));
        assert!(!is_read_only_tool_call(
            "background_run",
            &json!({"command": "ls"})
        ));
        assert!(!is_read_only_tool_call("shell", &json!({})));
    }
}

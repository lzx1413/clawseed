use crate::util_helpers::{PathAccess, resolve_tool_path};
use async_trait::async_trait;
use clawseed_api::tool::{Tool, ToolResult};
use clawseed_api::tool_context::ToolContext;
use serde_json::json;
use std::path::{Path, PathBuf};

const MAX_RESULTS: usize = 1000;

/// Search for files by glob pattern within the workspace.
pub struct GlobSearchTool;

impl GlobSearchTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for GlobSearchTool {
    fn default() -> Self {
        Self::new()
    }
}

/// Resolve a glob pattern relative to the workspace. Rejects path traversal and absolute paths.
fn resolve_glob_pattern(pattern: &str, workspace: &Path) -> anyhow::Result<PathBuf> {
    if pattern.starts_with('/') || pattern.starts_with('\\') || Path::new(pattern).is_absolute() {
        anyhow::bail!("Absolute paths are not allowed. Use a relative glob pattern.");
    }
    if pattern.contains("../") || pattern.contains("..\\") || pattern == ".." {
        anyhow::bail!("Path traversal ('..') is not allowed in glob patterns.");
    }
    // Handle tilde expansion
    if pattern.starts_with('~')
        && let Some(home) = std::env::var("HOME").ok().map(PathBuf::from)
    {
        let expanded = pattern.replacen('~', &home.to_string_lossy(), 1);
        return Ok(PathBuf::from(expanded));
    }
    Ok(workspace.join(pattern))
}

/// Check that a resolved canonical path is within the workspace or an allowed root.
fn is_within_scope(resolved: &Path, workspace_canon: &Path, roots: &[PathBuf]) -> bool {
    resolved.starts_with(workspace_canon)
        || roots.iter().any(|root| {
            let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.clone());
            resolved.starts_with(root)
        })
}

/// Split an absolute glob pattern into its literal directory prefix and the
/// remaining glob portion. The prefix stops before the first component that
/// contains glob metacharacters.
fn split_literal_prefix(pattern: &str) -> (PathBuf, String) {
    let mut prefix = PathBuf::new();
    let mut remainder: Vec<String> = Vec::new();
    for component in Path::new(pattern).components() {
        let part = component.as_os_str().to_string_lossy();
        if remainder.is_empty() && !has_glob_meta(&part) {
            prefix.push(component.as_os_str());
        } else {
            remainder.push(part.into_owned());
        }
    }
    if prefix.as_os_str().is_empty() {
        prefix.push("/");
    }
    (prefix, remainder.join("/"))
}

fn has_glob_meta(s: &str) -> bool {
    s.contains(['*', '?', '[', '{'])
}

#[async_trait]
impl Tool for GlobSearchTool {
    fn name(&self) -> &str {
        "glob_search"
    }

    fn description(&self) -> &str {
        "Search for files matching a glob pattern within the workspace or allowed roots. \
         Returns a sorted list of matching file paths (workspace-relative when possible). \
         Examples: '**/*.rs' (all Rust files), 'src/**/mod.rs' (all mod.rs in src)."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "pattern": {
                    "type": "string",
                    "description": "Glob pattern to match files, e.g. '**/*.rs', 'src/**/mod.rs'; absolute patterns must stay within allowed roots"
                }
            },
            "required": ["pattern"]
        })
    }

    async fn execute(
        &self,
        args: serde_json::Value,
        ctx: &dyn ToolContext,
    ) -> anyhow::Result<ToolResult> {
        let pattern = args
            .get("pattern")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow::anyhow!("Missing 'pattern' parameter"))?;

        let workspace = ctx.workspace_dir();

        // Security: reject path traversal
        if pattern.contains("../") || pattern.contains("..\\") || pattern == ".." {
            return Ok(ToolResult {
                media: Vec::new(),
                success: false,
                output: String::new(),
                error: Some("Path traversal ('..') is not allowed in glob patterns.".into()),
                presentation: None,
            });
        }

        // Build full pattern: relative patterns resolve against the workspace;
        // absolute patterns resolve their literal prefix through the path policy.
        let full_pattern = if pattern.starts_with('/')
            || pattern.starts_with('\\')
            || Path::new(pattern).is_absolute()
        {
            let (prefix, remainder) = split_literal_prefix(pattern);
            let resolved_prefix = match resolve_tool_path(
                workspace,
                ctx.allowed_roots(),
                ctx.writable_roots(),
                &prefix.to_string_lossy(),
                PathAccess::Read,
            ) {
                Ok(p) => p,
                Err(e) => {
                    return Ok(ToolResult {
                        media: Vec::new(),
                        success: false,
                        output: String::new(),
                        error: Some(e),
                        presentation: None,
                    });
                }
            };
            resolved_prefix
                .join(remainder)
                .to_string_lossy()
                .to_string()
        } else {
            resolve_glob_pattern(pattern, workspace)
                .map_err(|e| anyhow::anyhow!("{e}"))?
                .to_string_lossy()
                .to_string()
        };

        let entries = match glob::glob(&full_pattern) {
            Ok(paths) => paths,
            Err(e) => {
                return Ok(ToolResult {
                    media: Vec::new(),
                    success: false,
                    output: String::new(),
                    error: Some(format!("Invalid glob pattern: {e}")),
                    presentation: None,
                });
            }
        };

        // Workspace dir may not exist yet (e.g. fresh install on Android);
        // fall back to the non-canonicalized path for comparison.
        let workspace_canon =
            std::fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf());
        let roots = ctx.allowed_roots();

        let mut results = Vec::new();
        let mut truncated = false;

        for entry in entries {
            let path = match entry {
                Ok(p) => p,
                Err(_) => continue,
            };

            // Canonicalize to resolve symlinks, then verify still inside scope
            let resolved = match std::fs::canonicalize(&path) {
                Ok(p) => p,
                Err(_) => continue,
            };

            if !is_within_scope(&resolved, &workspace_canon, roots) {
                continue;
            }

            // Only include files, not directories
            if resolved.is_dir() {
                continue;
            }

            // Workspace-relative when possible, absolute otherwise
            let display = match resolved.strip_prefix(&workspace_canon) {
                Ok(rel) => rel.to_string_lossy().to_string(),
                Err(_) => resolved.to_string_lossy().to_string(),
            };
            results.push(display);

            if results.len() >= MAX_RESULTS {
                truncated = true;
                break;
            }
        }

        results.sort();

        let output = if results.is_empty() {
            format!("No files matching pattern '{pattern}' found in workspace.")
        } else {
            use std::fmt::Write;
            let mut buf = results.join("\n");
            if truncated {
                let _ = write!(
                    buf,
                    "\n\n[Results truncated: showing first {MAX_RESULTS} of more matches]"
                );
            }
            let _ = write!(buf, "\n\nTotal: {} files", results.len());
            buf
        };

        Ok(ToolResult {
            media: Vec::new(),
            success: true,
            output,
            error: None,
            presentation: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    struct TestToolContext {
        workspace: PathBuf,
        roots: Vec<PathBuf>,
    }

    impl ToolContext for TestToolContext {
        fn workspace_dir(&self) -> &Path {
            &self.workspace
        }

        fn allowed_roots(&self) -> &[PathBuf] {
            &self.roots
        }
    }

    fn ctx(workspace: PathBuf) -> TestToolContext {
        TestToolContext {
            workspace,
            roots: Vec::new(),
        }
    }

    fn ctx_with_roots(workspace: PathBuf, roots: Vec<PathBuf>) -> TestToolContext {
        TestToolContext { workspace, roots }
    }

    #[test]
    fn glob_search_name_and_schema() {
        let tool = GlobSearchTool::new();
        assert_eq!(tool.name(), "glob_search");

        let schema = tool.parameters_schema();
        assert!(schema["properties"]["pattern"].is_object());
        assert!(
            schema["required"]
                .as_array()
                .unwrap()
                .contains(&json!("pattern"))
        );
    }

    #[tokio::test]
    async fn glob_search_single_file() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("hello.txt"), "content").unwrap();

        let tool = GlobSearchTool::new();
        let result = tool
            .execute(
                json!({"pattern": "hello.txt"}),
                &ctx(dir.path().to_path_buf()),
            )
            .await
            .unwrap();

        assert!(result.success);
        assert!(result.output.contains("hello.txt"));
    }

    #[tokio::test]
    async fn glob_search_multiple_files() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("a.txt"), "").unwrap();
        std::fs::write(dir.path().join("b.txt"), "").unwrap();
        std::fs::write(dir.path().join("c.rs"), "").unwrap();

        let tool = GlobSearchTool::new();
        let result = tool
            .execute(json!({"pattern": "*.txt"}), &ctx(dir.path().to_path_buf()))
            .await
            .unwrap();

        assert!(result.success);
        assert!(result.output.contains("a.txt"));
        assert!(result.output.contains("b.txt"));
        assert!(!result.output.contains("c.rs"));
    }

    #[tokio::test]
    async fn glob_search_no_matches() {
        let dir = TempDir::new().unwrap();

        let tool = GlobSearchTool::new();
        let result = tool
            .execute(
                json!({"pattern": "*.nonexistent"}),
                &ctx(dir.path().to_path_buf()),
            )
            .await
            .unwrap();

        assert!(result.success);
        assert!(result.output.contains("No files matching pattern"));
    }

    #[tokio::test]
    async fn glob_search_missing_param() {
        let tool = GlobSearchTool::new();
        let result = tool.execute(json!({}), &ctx(std::env::temp_dir())).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn glob_search_rejects_absolute_outside_roots() {
        let workspace = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        let pattern = format!("{}/**/*", outside.path().display()).replace('\\', "/");
        let tool = GlobSearchTool::new();
        let result = tool
            .execute(
                json!({"pattern": pattern}),
                &ctx(workspace.path().to_path_buf()),
            )
            .await
            .unwrap();

        assert!(!result.success);
        assert!(result.error.as_ref().unwrap().contains("outside workspace"));
    }

    #[tokio::test]
    async fn glob_search_absolute_pattern_within_root() {
        let ws = TempDir::new().unwrap();
        let root = TempDir::new().unwrap();
        std::fs::write(root.path().join("a.txt"), "").unwrap();
        std::fs::write(root.path().join("b.rs"), "").unwrap();

        let pattern = format!("{}/**/*.txt", root.path().display());
        let tool = GlobSearchTool::new();
        let result = tool
            .execute(
                json!({"pattern": pattern}),
                &ctx_with_roots(ws.path().to_path_buf(), vec![root.path().to_path_buf()]),
            )
            .await
            .unwrap();

        assert!(result.success, "{:?}", result.error);
        assert!(result.output.contains("a.txt"));
        assert!(!result.output.contains("b.rs"));
    }

    #[tokio::test]
    async fn glob_search_rejects_path_traversal() {
        let tool = GlobSearchTool::new();
        let result = tool
            .execute(
                json!({"pattern": "../../../etc/passwd"}),
                &ctx(std::env::temp_dir()),
            )
            .await
            .unwrap();

        assert!(!result.success);
        assert!(result.error.as_ref().unwrap().contains("Path traversal"));
    }

    #[tokio::test]
    async fn glob_search_rejects_dotdot_only() {
        let tool = GlobSearchTool::new();
        let result = tool
            .execute(json!({"pattern": ".."}), &ctx(std::env::temp_dir()))
            .await
            .unwrap();

        assert!(!result.success);
        assert!(result.error.as_ref().unwrap().contains("Path traversal"));
    }

    #[tokio::test]
    async fn glob_search_results_sorted() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("c.txt"), "").unwrap();
        std::fs::write(dir.path().join("a.txt"), "").unwrap();
        std::fs::write(dir.path().join("b.txt"), "").unwrap();

        let tool = GlobSearchTool::new();
        let result = tool
            .execute(json!({"pattern": "*.txt"}), &ctx(dir.path().to_path_buf()))
            .await
            .unwrap();

        assert!(result.success);
        let lines: Vec<&str> = result.output.lines().collect();
        assert!(lines.len() >= 3);
        assert_eq!(lines[0], "a.txt");
        assert_eq!(lines[1], "b.txt");
        assert_eq!(lines[2], "c.txt");
    }

    #[tokio::test]
    async fn glob_search_excludes_directories() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir(dir.path().join("subdir")).unwrap();
        std::fs::write(dir.path().join("file.txt"), "").unwrap();

        let tool = GlobSearchTool::new();
        let result = tool
            .execute(json!({"pattern": "*"}), &ctx(dir.path().to_path_buf()))
            .await
            .unwrap();

        assert!(result.success);
        assert!(result.output.contains("file.txt"));
        assert!(!result.output.contains("subdir"));
    }

    #[tokio::test]
    async fn glob_search_invalid_pattern() {
        let dir = TempDir::new().unwrap();

        let tool = GlobSearchTool::new();
        let result = tool
            .execute(
                json!({"pattern": "[invalid"}),
                &ctx(dir.path().to_path_buf()),
            )
            .await
            .unwrap();

        assert!(!result.success);
        assert!(
            result
                .error
                .as_ref()
                .unwrap()
                .contains("Invalid glob pattern")
        );
    }
}

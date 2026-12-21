//! Executable capability detection for tools that rely on external binaries.

use std::path::{Path, PathBuf};

/// Resolved content-search backend executable.
pub(crate) enum SearchBackend {
    Ripgrep(PathBuf),
    Grep(PathBuf),
}

impl SearchBackend {
    pub(crate) fn is_ripgrep(&self) -> bool {
        matches!(self, Self::Ripgrep(_))
    }

    pub(crate) fn program(&self) -> &Path {
        match self {
            Self::Ripgrep(path) | Self::Grep(path) => path,
        }
    }
}

#[cfg(windows)]
fn windows_git_tool_candidates(name: &str) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for git in ["git", "git.exe"] {
        if let Ok(path) = which::which(git) {
            let parent = path.parent().map(Path::to_path_buf);
            if let Some(parent) = parent {
                let parent_name = parent
                    .file_name()
                    .and_then(|value| value.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if parent_name == "cmd" || parent_name == "bin" {
                    if let Some(root) = parent.parent() {
                        roots.push(root.to_path_buf());
                    }
                }
            }
        }
    }
    for root_var in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(root) = std::env::var_os(root_var) {
            roots.push(PathBuf::from(root).join("Git"));
        }
    }
    if let Some(local) = std::env::var_os("LocalAppData") {
        roots.push(PathBuf::from(local).join("Programs").join("Git"));
    }
    roots.push(PathBuf::from(r"C:\Program Files\Git"));
    roots.push(PathBuf::from(r"C:\Program Files (x86)\Git"));
    let mut candidates = Vec::new();
    for root in roots {
        candidates.push(root.join("usr").join("bin").join(name));
        candidates.push(root.join("mingw64").join("bin").join(name));
        candidates.push(root.join("bin").join(name));
    }
    candidates
}

#[cfg(windows)]
fn find_windows_tool(name: &str) -> Option<PathBuf> {
    let exe_name = if name.to_ascii_lowercase().ends_with(".exe") {
        name.to_string()
    } else {
        format!("{name}.exe")
    };
    which::which(name)
        .ok()
        .or_else(|| which::which(&exe_name).ok())
        .or_else(|| {
            windows_git_tool_candidates(&exe_name)
                .into_iter()
                .find(|path| path.is_file())
        })
}

/// Prefer ripgrep when available, otherwise fall back to grep.
pub(crate) fn search_backend() -> Option<SearchBackend> {
    #[cfg(windows)]
    {
        if let Some(path) = find_windows_tool("rg") {
            return Some(SearchBackend::Ripgrep(path));
        }
        if let Some(path) = find_windows_tool("grep") {
            return Some(SearchBackend::Grep(path));
        }
        return None;
    }
    #[cfg(not(windows))]
    {
        if let Ok(path) = which::which("rg") {
            return Some(SearchBackend::Ripgrep(path));
        }
        which::which("grep").ok().map(SearchBackend::Grep)
    }
}

/// Resolve the git executable when available on PATH (or Git for Windows).
pub(crate) fn git_executable() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        find_windows_tool("git")
    }
    #[cfg(not(windows))]
    {
        which::which("git").ok()
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    #[test]
    fn finds_content_search_backend_on_windows() {
        let backend = search_backend();
        let program = backend.as_ref().map(|b| b.program().to_path_buf());
        let candidates = windows_git_tool_candidates("grep.exe");
        eprintln!("backend={program:?} grep_candidates={candidates:?}");
        assert!(program.is_some(), "no content search backend found");
    }
}

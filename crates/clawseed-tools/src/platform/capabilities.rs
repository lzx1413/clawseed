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

/// Prefer ripgrep when available, otherwise fall back to grep.
pub(crate) fn search_backend() -> Option<SearchBackend> {
    if let Ok(path) = which::which("rg") {
        return Some(SearchBackend::Ripgrep(path));
    }
    which::which("grep").ok().map(SearchBackend::Grep)
}

/// Resolve the git executable when available on PATH.
pub(crate) fn git_executable() -> Option<PathBuf> {
    which::which("git").ok()
}

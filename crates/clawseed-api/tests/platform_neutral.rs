//! Guardrail: `clawseed-api` defines platform-neutral protocols and traits.
//!
//! Platform-specific behavior belongs in an adapter crate/module, never in the
//! core API surface.

use std::path::{Path, PathBuf};

const FORBIDDEN: &[&str] = &[
    "target_os",
    "target_arch",
    "target_family",
    "cfg(unix)",
    "cfg(windows)",
    "feature = \"android\"",
    "std::os::",
    "libc::",
    "nix::",
    "LinuxMount",
    "linux_mounts",
    "Android",
];

fn rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = std::fs::read_dir(dir).expect("read api source directory");
    for entry in entries {
        let path = entry.expect("api source entry").path();
        if path.is_dir() {
            rust_sources(&path, out);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

#[test]
fn api_sources_contain_no_platform_specific_constructs() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_sources(&src, &mut files);
    files.sort();
    assert!(!files.is_empty(), "no api source files found under {src:?}");

    let mut violations = Vec::new();
    for file in files {
        let content = std::fs::read_to_string(&file).expect("read api source file");
        for (line_index, line) in content.lines().enumerate() {
            for forbidden in FORBIDDEN {
                if line.contains(forbidden) {
                    violations.push(format!(
                        "{}:{}: forbidden platform construct `{forbidden}` in `{line}`",
                        file.display(),
                        line_index + 1
                    ));
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "clawseed-api must stay platform-neutral:\n{}",
        violations.join("\n")
    );
}

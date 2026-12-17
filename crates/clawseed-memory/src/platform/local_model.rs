//! Concrete local embedding adapters.
//!
//! Android bundles the ONNX Runtime shared library with the app and expects
//! model downloads through the app's memory settings. Desktop targets provision
//! both model files and the runtime dynamic library from the configured sources.

use async_trait::async_trait;
use std::path::{Path, PathBuf};

use crate::model_cache::LocalEmbeddingProvisioner;
#[cfg(not(any(target_os = "android", feature = "android")))]
use crate::model_cache::download_model_files;

/// Android adapter: models are user-downloaded; ONNX Runtime is bundled by the app.
#[cfg_attr(not(any(target_os = "android", feature = "android")), allow(dead_code))]
pub(crate) struct AndroidProvisioner;

#[async_trait]
impl LocalEmbeddingProvisioner for AndroidProvisioner {
    async fn provision_model(&self, _model_name: &str, model_dir: &Path) -> anyhow::Result<()> {
        anyhow::bail!(
            "Local embedding model is missing or invalid at {}. Download it from the Android app's memory settings.",
            model_dir.display()
        )
    }

    async fn provision_runtime(&self, _model_dir: &Path) -> anyhow::Result<Option<PathBuf>> {
        Ok(None)
    }
}

/// Desktop adapter: downloads model files and ONNX Runtime when missing.
#[cfg(not(any(target_os = "android", feature = "android")))]
pub(crate) struct DesktopProvisioner;

#[cfg(not(any(target_os = "android", feature = "android")))]
#[async_trait]
impl LocalEmbeddingProvisioner for DesktopProvisioner {
    async fn provision_model(&self, model_name: &str, model_dir: &Path) -> anyhow::Result<()> {
        download_model_files(model_name, model_dir).await
    }

    async fn provision_runtime(&self, model_dir: &Path) -> anyhow::Result<Option<PathBuf>> {
        ensure_ort_lib_available(model_dir).await
    }
}

#[cfg(all(
    not(any(target_os = "android", feature = "android")),
    target_os = "macos"
))]
const ORT_LIB_FILE: &str = "libonnxruntime.dylib";
#[cfg(all(
    not(any(target_os = "android", feature = "android")),
    target_os = "windows"
))]
const ORT_LIB_FILE: &str = "onnxruntime.dll";
#[cfg(all(
    not(any(target_os = "android", feature = "android")),
    not(any(target_os = "macos", target_os = "windows"))
))]
const ORT_LIB_FILE: &str = "libonnxruntime.so";

#[cfg(all(
    not(any(target_os = "android", feature = "android")),
    target_os = "linux",
    target_arch = "x86_64"
))]
fn ort_dist_url(_model_dir: &Path) -> anyhow::Result<&'static str> {
    Ok("https://cdn.pyke.io/0/pyke:ort-rs/ms@1.24.2/x86_64-unknown-linux-gnu.tar.lzma2")
}

#[cfg(all(
    not(any(target_os = "android", feature = "android")),
    target_os = "linux",
    target_arch = "aarch64"
))]
fn ort_dist_url(_model_dir: &Path) -> anyhow::Result<&'static str> {
    Ok("https://cdn.pyke.io/0/pyke:ort-rs/ms@1.24.2/aarch64-unknown-linux-gnu.tar.lzma2")
}

#[cfg(all(
    not(any(target_os = "android", feature = "android")),
    target_os = "macos",
    target_arch = "aarch64"
))]
fn ort_dist_url(_model_dir: &Path) -> anyhow::Result<&'static str> {
    Ok("https://cdn.pyke.io/0/pyke:ort-rs/ms@1.24.2/aarch64-apple-darwin.tar.lzma2")
}

#[cfg(all(
    not(any(target_os = "android", feature = "android")),
    target_os = "macos",
    target_arch = "x86_64"
))]
fn ort_dist_url(_model_dir: &Path) -> anyhow::Result<&'static str> {
    Ok("https://cdn.pyke.io/0/pyke:ort-rs/ms@1.24.2/x86_64-apple-darwin+wgpu.tar.lzma2")
}

#[cfg(all(
    not(any(target_os = "android", feature = "android")),
    not(any(
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64")
    ))
))]
fn ort_dist_url(model_dir: &Path) -> anyhow::Result<&'static str> {
    anyhow::bail!(
        "ONNX Runtime is not available for this platform through the built-in downloader; place {ORT_LIB_FILE} under {}",
        model_dir.display()
    )
}

#[cfg(not(any(target_os = "android", feature = "android")))]
async fn ensure_ort_lib_available(model_dir: &Path) -> anyhow::Result<Option<PathBuf>> {
    let ort_lib_path = model_dir.join(ORT_LIB_FILE);
    if ort_lib_path.exists() {
        tracing::info!(
            "ONNX Runtime library already available at {}",
            ort_lib_path.display()
        );
        return Ok(Some(ort_lib_path));
    }

    std::fs::create_dir_all(model_dir)?;

    tracing::info!(
        "Downloading ONNX Runtime shared library to {}",
        model_dir.display()
    );

    let client =
        clawseed_config::schema::build_runtime_proxy_client_with_timeouts("ort-download", 300, 30);

    let url = ort_dist_url(model_dir)?;
    let resp = client.get(url).send().await?;

    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        anyhow::bail!("Failed to download ONNX Runtime from {url}: HTTP {status} — {text}");
    }

    let compressed = resp.bytes().await?;

    // Decompress lzma2 and extract tar archive.
    let mut decompressed = Vec::new();
    {
        let mut reader = lzma_rust2::Lzma2Reader::new(&compressed[..], 1 << 26, None);
        std::io::Read::read_to_end(&mut reader, &mut decompressed)?;
    }
    let mut archive = tar::Archive::new(decompressed.as_slice());
    archive.unpack(model_dir)?;

    if !ort_lib_path.exists()
        && let Some(found_path) = find_file_recursive(model_dir, ORT_LIB_FILE)
    {
        std::fs::copy(&found_path, &ort_lib_path)?;
    }

    if ort_lib_path.exists() {
        tracing::info!(
            "ONNX Runtime library available at {} ({} bytes)",
            ort_lib_path.display(),
            ort_lib_path.metadata().map(|m| m.len()).unwrap_or(0)
        );
        Ok(Some(ort_lib_path))
    } else {
        tracing::warn!(
            "{ORT_LIB_FILE} not found in extracted archive at {}. \
             ONNX Runtime will attempt to load from system paths.",
            model_dir.display()
        );
        Ok(None)
    }
}

#[cfg(not(any(target_os = "android", feature = "android")))]
fn find_file_recursive(dir: &Path, filename: &str) -> Option<PathBuf> {
    for entry in std::fs::read_dir(dir).ok()? {
        let entry = entry.ok()?;
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_file_recursive(&path, filename) {
                return Some(found);
            }
        } else if path.file_name().map(|n| n == filename).unwrap_or(false) {
            return Some(path);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn android_provisioner_rejects_missing_model_and_skips_runtime_download() {
        let dir = tempfile::tempdir().unwrap();
        let model_dir = dir.path().join("model");
        let error = AndroidProvisioner
            .provision_model("gte-multilingual-base", &model_dir)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("Android app's memory settings"));
        assert_eq!(
            AndroidProvisioner
                .provision_runtime(&model_dir)
                .await
                .unwrap(),
            None
        );
    }

    #[cfg(all(
        not(any(target_os = "android", feature = "android")),
        any(
            all(target_os = "linux", target_arch = "x86_64"),
            all(target_os = "linux", target_arch = "aarch64"),
            all(target_os = "macos", target_arch = "aarch64"),
            all(target_os = "macos", target_arch = "x86_64")
        )
    ))]
    #[test]
    fn desktop_provisioner_has_runtime_url_for_supported_target() {
        assert!(ort_dist_url(Path::new("/tmp")).is_ok());
    }
}

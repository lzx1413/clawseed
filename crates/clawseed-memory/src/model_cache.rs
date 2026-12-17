//! Model download and cache for local ONNX embedding models.
//!
//! Models are stored in `{workspace_dir}/models/{model_name}/`.
//! Core verification and download helpers are platform-neutral; concrete
//! provisioning (desktop download vs Android bundled runtime) is delegated to
//! the active [`LocalEmbeddingProvisioner`] platform adapter.

use anyhow::Context;
use async_trait::async_trait;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// Platform adapter for provisioning local embedding model assets and the
/// native ONNX Runtime library.
#[async_trait]
pub trait LocalEmbeddingProvisioner: Send + Sync {
    /// Provision missing model/tokenizer files into `model_dir`.
    async fn provision_model(&self, model_name: &str, model_dir: &Path) -> anyhow::Result<()>;

    /// Ensure the ONNX Runtime dynamic library is available. Returns a path to
    /// preload, or `None` when the platform provides it through dynamic loading.
    async fn provision_runtime(&self, model_dir: &Path) -> anyhow::Result<Option<PathBuf>>;
}

/// Known model configurations: download URLs and file names.
#[allow(dead_code)]
struct ModelSpec {
    /// Remote URL for the ONNX model file.
    onnx_url: &'static str,
    /// Remote URL for the tokenizer file.
    tokenizer_url: &'static str,
    /// ONNX model file name in the repo
    onnx_file: &'static str,
    /// Tokenizer file name in the repo
    tokenizer_file: &'static str,
    /// Expected ONNX file size, when the source publishes a pinned artifact.
    onnx_size: Option<u64>,
    /// Expected ONNX SHA-256, when the source publishes a pinned artifact.
    onnx_sha256: Option<&'static str>,
    /// Expected tokenizer file size, when the source publishes a pinned artifact.
    tokenizer_size: Option<u64>,
    /// Expected tokenizer SHA-256, when the source publishes a pinned artifact.
    tokenizer_sha256: Option<&'static str>,
}

/// Registry of supported local embedding models.
fn model_spec(model_name: &str) -> Option<ModelSpec> {
    match model_name {
        "gte-multilingual-base" => Some(ModelSpec {
            onnx_url: "https://www.modelscope.cn/api/v1/models/onnx-community/gte-multilingual-base/repo?Revision=master&FilePath=onnx%2Fmodel_int8.onnx",
            tokenizer_url: "https://www.modelscope.cn/api/v1/models/onnx-community/gte-multilingual-base/repo?Revision=master&FilePath=tokenizer.json",
            onnx_file: "model_int8.onnx",
            tokenizer_file: "tokenizer.json",
            onnx_size: Some(340_318_797),
            onnx_sha256: Some("ab2bd164ebd8ca9003dc49a981b611e849b5d326f504c8873ba76e07fa6c0082"),
            tokenizer_size: Some(17_082_734),
            tokenizer_sha256: Some(
                "3a56def25aa40facc030ea8b0b87f3688e4b3c39eb8b45d5702b3a1300fe2a20",
            ),
        }),
        "gte-multilingual-base-full" => Some(ModelSpec {
            onnx_url: "https://huggingface.co/clawseed/gte-multilingual-base-onnx/resolve/main/model.onnx",
            tokenizer_url: "https://huggingface.co/clawseed/gte-multilingual-base-onnx/resolve/main/tokenizer.json",
            onnx_file: "model.onnx",
            tokenizer_file: "tokenizer.json",
            onnx_size: None,
            onnx_sha256: None,
            tokenizer_size: None,
            tokenizer_sha256: None,
        }),
        _ => None,
    }
}

/// Whether `model_name` is a known local embedding model.
pub(crate) fn is_supported_model(model_name: &str) -> bool {
    model_spec(model_name).is_some()
}

/// Ensure model files are available in `model_dir`.
///
/// Existing verified files are reused; missing files are provisioned through
/// the active platform adapter.
pub async fn ensure_model_available(model_name: &str, model_dir: &Path) -> anyhow::Result<PathBuf> {
    let spec = model_spec(model_name).with_context(|| {
        format!("Unknown local embedding model '{model_name}'. Supported: gte-multilingual-base, gte-multilingual-base-full")
    })?;

    let onnx_path = model_dir.join(spec.onnx_file);
    let tokenizer_path = model_dir.join(spec.tokenizer_file);

    let onnx_ready = verify_file(&onnx_path, spec.onnx_size, spec.onnx_sha256)
        .with_context(|| format!("Failed to verify {}", onnx_path.display()))?;
    let tokenizer_ready = verify_file(&tokenizer_path, spec.tokenizer_size, spec.tokenizer_sha256)
        .with_context(|| format!("Failed to verify {}", tokenizer_path.display()))?;

    if onnx_ready && tokenizer_ready {
        tracing::info!(
            "Local embedding model already available at {}",
            model_dir.display()
        );
        return Ok(model_dir.to_path_buf());
    }

    crate::platform::local_embedding_provisioner()
        .provision_model(model_name, model_dir)
        .await?;
    Ok(model_dir.to_path_buf())
}

/// Ensure the ONNX Runtime native library needed by `local-embedding` is
/// available, returning a path to preload when the platform requires it.
pub async fn ensure_runtime_available(model_dir: &Path) -> anyhow::Result<Option<PathBuf>> {
    crate::platform::local_embedding_provisioner()
        .provision_runtime(model_dir)
        .await
}

/// Download the configured model files into `model_dir` (used by desktop adapter).
#[allow(dead_code)]
pub(crate) async fn download_model_files(model_name: &str, model_dir: &Path) -> anyhow::Result<()> {
    let spec = model_spec(model_name).with_context(|| {
        format!("Unknown local embedding model '{model_name}'. Supported: gte-multilingual-base, gte-multilingual-base-full")
    })?;
    let onnx_path = model_dir.join(spec.onnx_file);
    let tokenizer_path = model_dir.join(spec.tokenizer_file);

    std::fs::create_dir_all(model_dir)?;

    tracing::info!(
        "Downloading local embedding model '{}' to {}",
        model_name,
        model_dir.display()
    );

    let client = clawseed_config::schema::build_runtime_proxy_client_with_timeouts(
        "model-download",
        300, // 5 min timeout for large model downloads
        30,
    );

    download_file(
        &client,
        spec.onnx_url,
        &onnx_path,
        spec.onnx_size,
        spec.onnx_sha256,
    )
    .await?;

    download_file(
        &client,
        spec.tokenizer_url,
        &tokenizer_path,
        spec.tokenizer_size,
        spec.tokenizer_sha256,
    )
    .await?;

    tracing::info!(
        "Local embedding model downloaded successfully ({} bytes)",
        onnx_path.metadata().map(|m| m.len()).unwrap_or(0)
    );

    Ok(())
}

fn verify_file(
    path: &Path,
    expected_size: Option<u64>,
    expected_sha256: Option<&str>,
) -> anyhow::Result<bool> {
    if !path.is_file() {
        return Ok(false);
    }

    let size = path.metadata()?.len();
    if expected_size.is_some_and(|expected| expected != size) {
        tracing::warn!(
            "Invalid cached model file {}: expected {} bytes, found {}",
            path.display(),
            expected_size.unwrap_or_default(),
            size
        );
        return Ok(false);
    }

    if let Some(expected) = expected_sha256 {
        let actual = sha256_file(path)?;
        if actual != expected {
            tracing::warn!(
                "Invalid cached model file {}: SHA-256 mismatch",
                path.display()
            );
            return Ok(false);
        }
    }

    Ok(size > 0)
}

fn sha256_file(path: &Path) -> anyhow::Result<String> {
    use std::io::Read;

    let mut file = std::fs::File::open(path)?;
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 1024 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    Ok(format!("{:x}", digest.finalize()))
}

#[allow(dead_code)]
async fn download_file(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    expected_size: Option<u64>,
    expected_sha256: Option<&str>,
) -> anyhow::Result<()> {
    use futures_util::StreamExt;
    use std::io::Write;

    tracing::info!("Downloading {} → {}", url, dest.display());
    let resp = client.get(url).send().await?;

    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        let filename = dest.file_name().unwrap_or_default().to_string_lossy();
        tracing::info!(
            "EMBEDDING_DOWNLOAD_ERROR:{}:HTTP {}",
            filename,
            status.as_u16()
        );
        anyhow::bail!("Failed to download {url}: HTTP {status} — {text}");
    }

    let total_size = resp.content_length();
    let filename = dest.file_name().unwrap_or_default().to_string_lossy();

    tracing::info!(
        "EMBEDDING_DOWNLOAD_START:{}:{}",
        filename,
        total_size
            .map(|s| s.to_string())
            .unwrap_or_else(|| "-1".to_string())
    );

    let partial = dest.with_file_name(format!(
        ".{}.part",
        dest.file_name().unwrap_or_default().to_string_lossy()
    ));
    let mut file = std::fs::File::create(&partial)?;
    let mut downloaded: u64 = 0;
    let mut last_reported_percent: u32 = 0;
    let mut stream = resp.bytes_stream();

    while let Some(chunk_result) = stream.next().await {
        let chunk = match chunk_result {
            Ok(c) => c,
            Err(e) => {
                tracing::info!(
                    "EMBEDDING_DOWNLOAD_ERROR:{}:{}",
                    filename,
                    e.to_string().chars().take(200).collect::<String>()
                );
                anyhow::bail!("Download stream error for {url}: {e}");
            }
        };

        file.write_all(&chunk)?;
        downloaded += chunk.len() as u64;

        let should_report = match total_size {
            Some(total) if total > 0 => {
                let percent = ((downloaded as f64 / total as f64) * 100.0) as u32;
                percent >= last_reported_percent + 5 || downloaded >= total
            }
            _ => {
                // Unknown size: report every 1MB milestone
                downloaded / 1_000_000 > (downloaded - chunk.len() as u64) / 1_000_000
            }
        };

        if should_report {
            let percent = total_size
                .filter(|&t| t > 0)
                .map(|total| ((downloaded as f64 / total as f64) * 100.0) as u32)
                .unwrap_or(0);
            last_reported_percent = percent;

            tracing::info!(
                "EMBEDDING_DOWNLOAD_PROGRESS:{}:{}:{}:{}",
                percent,
                downloaded,
                total_size
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "-1".to_string()),
                filename
            );
        }
    }

    file.sync_all()?;

    let downloaded_size = partial.metadata()?.len();
    if expected_size.is_some_and(|expected| expected != downloaded_size) {
        let _ = std::fs::remove_file(&partial);
        anyhow::bail!(
            "Downloaded {} has unexpected size: expected {} bytes, found {}",
            filename,
            expected_size.unwrap_or_default(),
            downloaded_size
        );
    }
    if let Some(expected) = expected_sha256 {
        let actual = sha256_file(&partial)?;
        if actual != expected {
            let _ = std::fs::remove_file(&partial);
            anyhow::bail!("Downloaded {} failed SHA-256 verification", filename);
        }
    }

    std::fs::rename(&partial, dest)?;
    tracing::info!("EMBEDDING_DOWNLOAD_COMPLETE:{}:{}", filename, downloaded);

    Ok(())
}

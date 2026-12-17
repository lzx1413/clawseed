//! Model download and cache for local ONNX embedding models.
//!
//! Models are stored in `{workspace_dir}/models/{model_name}/`.
//! If missing, the default INT8 model is downloaded from ModelScope.
//! ONNX Runtime shared library (`libonnxruntime.so`) is also cached here on desktop,
//! downloaded from the ort-sys CDN. On Android, the .so is bundled in jniLibs.

use anyhow::Context;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// Known model configurations: download URLs and file names.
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
/// If the model directory doesn't exist or is missing files, downloads them
/// from the model's configured source. Returns the model directory path on success.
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

    #[cfg(target_os = "android")]
    anyhow::bail!(
        "Local embedding model is missing or invalid at {}. Download it from the Android app's memory settings.",
        model_dir.display()
    );

    #[cfg(not(target_os = "android"))]
    {
        // Create model directory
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

        // Download ONNX model
        download_file(
            &client,
            spec.onnx_url,
            &onnx_path,
            spec.onnx_size,
            spec.onnx_sha256,
        )
        .await?;

        // Download tokenizer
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

        Ok(model_dir.to_path_buf())
    }
}

/// Platform-specific ONNX Runtime download URL from ort-sys CDN.
#[cfg(not(target_os = "android"))]
fn ort_dist_url() -> &'static str {
    // URLs from ort-sys v2.0.0-rc.12 dist.txt (ONNX Runtime 1.24.2)
    match () {
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        () => "https://cdn.pyke.io/0/pyke:ort-rs/ms@1.24.2/x86_64-unknown-linux-gnu.tar.lzma2",
        #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
        () => "https://cdn.pyke.io/0/pyke:ort-rs/ms@1.24.2/aarch64-unknown-linux-gnu.tar.lzma2",
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        () => "https://cdn.pyke.io/0/pyke:ort-rs/ms@1.24.2/aarch64-apple-darwin.tar.lzma2",
        #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
        () => "https://cdn.pyke.io/0/pyke:ort-rs/ms@1.24.2/x86_64-apple-darwin+wgpu.tar.lzma2",
    }
}

/// Ensure ONNX Runtime shared library is available in `model_dir`.
///
/// On desktop: downloads the ort-sys CDN archive and extracts `libonnxruntime.so`.
/// On Android: skipped (the .so is bundled in nativeLibraryDir by the build system).
/// The .so is needed for ort's `load-dynamic` feature to work at runtime.
#[cfg(not(target_os = "android"))]
pub async fn ensure_ort_lib_available(model_dir: &Path) -> anyhow::Result<PathBuf> {
    let ort_lib_path = model_dir.join("libonnxruntime.so");
    if ort_lib_path.exists() {
        tracing::info!(
            "ONNX Runtime .so already available at {}",
            ort_lib_path.display()
        );
        return Ok(ort_lib_path);
    }

    std::fs::create_dir_all(model_dir)?;

    tracing::info!(
        "Downloading ONNX Runtime shared library to {}",
        model_dir.display()
    );

    let client =
        clawseed_config::schema::build_runtime_proxy_client_with_timeouts("ort-download", 300, 30);

    let url = ort_dist_url();
    let resp = client.get(url).send().await?;

    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        anyhow::bail!("Failed to download ONNX Runtime from {url}: HTTP {status} — {text}");
    }

    let compressed = resp.bytes().await?;

    // Decompress lzma2 and extract tar archive.
    // lzma_rust2::Lzma2Reader implements std::io::Read for lzma2 streams.
    let mut decompressed = Vec::new();
    {
        let mut reader = lzma_rust2::Lzma2Reader::new(&compressed[..], 1 << 26, None);
        std::io::Read::read_to_end(&mut reader, &mut decompressed)?;
    }
    let mut archive = tar::Archive::new(decompressed.as_slice());
    archive.unpack(model_dir)?;

    // Verify .so exists after extraction
    if !ort_lib_path.exists() {
        // Walk subdirectories recursively
        let found = find_file_recursive(model_dir, "libonnxruntime.so");
        if let Some(found_path) = found {
            std::fs::copy(&found_path, &ort_lib_path)?;
        } else {
            tracing::warn!(
                "libonnxruntime.so not found in extracted archive at {}. \
                 ONNX Runtime will attempt to load from system paths.",
                model_dir.display()
            );
        }
    }

    if ort_lib_path.exists() {
        tracing::info!(
            "ONNX Runtime .so available at {} ({} bytes)",
            ort_lib_path.display(),
            ort_lib_path.metadata().map(|m| m.len()).unwrap_or(0)
        );
    }

    Ok(ort_lib_path)
}

#[cfg(not(target_os = "android"))]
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

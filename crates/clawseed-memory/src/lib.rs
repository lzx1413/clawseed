//! Memory storage and retrieval for ClawSeed.
//!
//! SQLite-backed memory with vector search, decay, and importance scoring.

pub mod backend;
pub mod chunker;
pub mod conflict;
pub mod consolidation;
pub mod curator;
pub mod decay;
pub mod embeddings;
pub mod entities;
pub mod hygiene;
pub mod importance;
pub mod knowledge;
pub mod maintenance;
pub mod namespaced;
pub mod none;
pub mod relevance;
pub mod retrieval;
pub mod snapshot;
pub mod sqlite;
pub mod temporal;
pub mod traits;
pub mod user_profile;
pub mod vector;

#[cfg(feature = "local-embedding")]
pub mod model_cache;
#[cfg(feature = "local-embedding")]
pub(crate) mod platform;

use clawseed_api::memory_traits::Memory;
use clawseed_config::schema::MemoryConfig;
use std::sync::Arc;

/// Memory backends actually implemented in this build.
///
/// Other backends (lucid, postgres, qdrant, markdown, custom) are declared in
/// config/backend metadata but have no implementation; selecting them must
/// fail loudly instead of silently routing to SQLite.
const IMPLEMENTED_BACKENDS: &[&str] = &["sqlite", "none", ""];

/// Reject unimplemented memory backends before any side effects run.
fn ensure_backend_implemented(backend: &str) -> anyhow::Result<()> {
    if IMPLEMENTED_BACKENDS.contains(&backend) {
        Ok(())
    } else {
        anyhow::bail!(
            "memory backend '{backend}' is not implemented in this build; \
             supported backends: 'sqlite' (default), 'none'"
        )
    }
}

/// Create a memory backend based on the configuration.
///
/// Returns `NoneMemory` when the backend is "none" or when SQLite
/// initialization fails (graceful degradation). Returns `SqliteMemory`
/// for the "sqlite" backend. Unimplemented backends return an error.
///
/// Also runs hygiene (if due) and auto-hydration (if brain.db is missing).
pub fn create_memory(
    config: &MemoryConfig,
    workspace_dir: &std::path::Path,
    _api_key: Option<&str>,
) -> anyhow::Result<Arc<dyn Memory>> {
    ensure_backend_implemented(&config.backend)?;

    // Best-effort hygiene pass (throttled by state file).
    if let Err(e) = hygiene::run_if_due(config, workspace_dir) {
        tracing::warn!("memory hygiene skipped: {e}");
    }

    // Snapshot after hygiene if enabled.
    if config.snapshot_enabled
        && let Err(e) = snapshot::export_snapshot(workspace_dir)
    {
        tracing::warn!("memory snapshot skipped: {e}");
    }

    // Auto-hydrate from snapshot if brain.db is missing.
    if config.auto_hydrate && snapshot::should_hydrate(workspace_dir) {
        tracing::info!("Cold boot detected — hydrating from MEMORY_SNAPSHOT.md");
        match snapshot::hydrate_from_snapshot(workspace_dir) {
            Ok(count) => {
                if count > 0 {
                    tracing::info!("Hydrated {count} core memories from snapshot");
                }
            }
            Err(e) => {
                tracing::warn!("memory hydration failed: {e}");
            }
        }
    }

    match config.backend.as_str() {
        "none" => Ok(Arc::new(none::NoneMemory::new())),
        // "sqlite" or "" (validated by ensure_backend_implemented above).
        _ => {
            // Default to SQLite; fall back to NoneMemory on error.
            match sqlite::SqliteMemory::new(workspace_dir) {
                Ok(m) => Ok(Arc::new(m)),
                Err(e) => {
                    tracing::warn!(
                        "Failed to create SQLite memory, falling back to NoneMemory: {e}"
                    );
                    Ok(Arc::new(none::NoneMemory::new()))
                }
            }
        }
    }
}

/// Create a memory backend with storage and routes.
///
/// Resolves the embedding provider from config (local ONNX or remote API)
/// and constructs SqliteMemory with config-driven search weights and mode.
/// Falls back to NoopEmbedding when no embedding provider is configured.
/// Unimplemented backends return an error instead of silently using SQLite.
pub async fn create_memory_with_storage_and_routes(
    config: &MemoryConfig,
    providers_config: &clawseed_config::schema::ProvidersConfig,
    _storage_config: Option<&clawseed_config::schema::StorageConfig>,
    workspace_dir: &std::path::Path,
    _api_key: Option<&str>,
) -> anyhow::Result<Arc<dyn Memory>> {
    ensure_backend_implemented(&config.backend)?;

    // Best-effort hygiene pass (throttled by state file).
    if let Err(e) = hygiene::run_if_due(config, workspace_dir) {
        tracing::warn!("memory hygiene skipped: {e}");
    }

    // Snapshot after hygiene if enabled.
    if config.snapshot_enabled
        && let Err(e) = snapshot::export_snapshot(workspace_dir)
    {
        tracing::warn!("memory snapshot skipped: {e}");
    }

    // Auto-hydrate from snapshot if brain.db is missing.
    if config.auto_hydrate && snapshot::should_hydrate(workspace_dir) {
        tracing::info!("Cold boot detected — hydrating from MEMORY_SNAPSHOT.md");
        match snapshot::hydrate_from_snapshot(workspace_dir) {
            Ok(count) => {
                if count > 0 {
                    tracing::info!("Hydrated {count} core memories from snapshot");
                }
            }
            Err(e) => {
                tracing::warn!("memory hydration failed: {e}");
            }
        }
    }

    match config.backend.as_str() {
        "none" => Ok(Arc::new(none::NoneMemory::new())),
        // "sqlite" or "" (validated by ensure_backend_implemented above).
        _ => {
            // Resolve embedding provider from config, fall back to NoopEmbedding on failure.
            let embedder =
                embeddings::resolve_embedding_provider(config, providers_config, workspace_dir)
                    .await
                    .unwrap_or_else(|e| {
                        tracing::warn!("Embedding provider failed: {e}, using keyword-only search");
                        Arc::new(embeddings::NoopEmbedding)
                    });

            let search_mode = config.effective_search_mode();
            let vector_weight = config.effective_vector_weight();
            let keyword_weight = config.effective_keyword_weight();
            let cache_max = config.effective_embedding_cache_max();
            let defer_embedding = config.effective_defer_embedding();

            // Default to SQLite; fall back to NoneMemory on error.
            match sqlite::SqliteMemory::with_embedder(
                workspace_dir,
                embedder,
                vector_weight,
                keyword_weight,
                cache_max,
                None,
                search_mode,
                config.effective_merge_strategy(),
                defer_embedding,
            ) {
                Ok(mem) => {
                    let needs_backfill = mem.needs_backfill();
                    let (entity, temporal, recency) = config.effective_signal_weights();
                    let mem = Arc::new(mem.with_signal_weights(entity, temporal, recency));
                    if mem.dimensions() > 0 && (config.backfill_on_startup || needs_backfill) {
                        mem.arm_lazy_backfill();
                    }
                    Ok(mem)
                }
                Err(e) => {
                    tracing::warn!(
                        "Failed to create SQLite memory, falling back to NoneMemory: {e}"
                    );
                    Ok(Arc::new(none::NoneMemory::new()))
                }
            }
        }
    }
}

/// Check if content should be skipped for autosave.
///
/// Filters out noise from automated tasks and system-generated content
/// that would pollute memory with low-value entries.
pub fn should_skip_autosave_content(content: &str) -> bool {
    if content.trim().is_empty() {
        return true;
    }
    let trimmed = content.trim_start();
    let lower = trimmed.to_lowercase();
    trimmed.starts_with("[cron:")
        || trimmed.starts_with("[heartbeat")
        || trimmed.starts_with("[distilled_")
        || lower.starts_with("[memory context]")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unimplemented_backends_are_rejected() {
        let dir = tempfile::TempDir::new().unwrap();
        for backend in ["lucid", "postgres", "qdrant", "markdown", "custom", "bogus"] {
            let config = MemoryConfig {
                backend: backend.into(),
                ..Default::default()
            };
            let err = match create_memory(&config, dir.path(), None) {
                Ok(_) => panic!("{backend} should be rejected"),
                Err(e) => e,
            };
            assert!(
                err.to_string().contains("not implemented"),
                "{backend}: {err}"
            );
        }
    }

    #[test]
    fn implemented_backends_are_accepted() {
        let dir = tempfile::TempDir::new().unwrap();
        for backend in ["sqlite", "none", ""] {
            let config = MemoryConfig {
                backend: backend.into(),
                ..Default::default()
            };
            assert!(
                create_memory(&config, dir.path(), None).is_ok(),
                "{backend} should be accepted"
            );
        }
    }

    #[tokio::test]
    async fn unimplemented_backends_rejected_with_storage_routes() {
        let dir = tempfile::TempDir::new().unwrap();
        let config = MemoryConfig {
            backend: "postgres".into(),
            ..Default::default()
        };
        let providers = clawseed_config::schema::ProvidersConfig::default();
        let err = match create_memory_with_storage_and_routes(
            &config,
            &providers,
            None,
            dir.path(),
            None,
        )
        .await
        {
            Ok(_) => panic!("postgres backend should be rejected"),
            Err(e) => e,
        };
        assert!(err.to_string().contains("not implemented"));
    }
}

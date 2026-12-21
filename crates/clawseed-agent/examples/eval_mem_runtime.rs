//! Run one isolated retrieval case supplied on stdin and emit ranked source keys.
//! With `--batch`, read one JSON case per line, reuse the embedding model
//! across cases, and write one JSON result per line.
use std::{
    collections::HashMap,
    io::{self, BufRead},
    path::PathBuf,
    sync::Arc,
};

use anyhow::{Context, Result};
use clawseed_agent::{agent::Agent, dispatcher::NativeToolDispatcher, observer::NoopObserver};
use clawseed_api::{
    memory_traits::{Memory, MemoryCategory, MemoryQuery, MemoryScope, MergeStrategy},
    provider::Provider,
};
use clawseed_memory::{embeddings::EmbeddingProvider, sqlite::SqliteMemory};
use serde::Deserialize;

#[derive(Deserialize)]
struct FactInput {
    key: String,
    #[serde(alias = "content")]
    fact: String,
    #[serde(default)]
    keywords: Vec<String>,
    #[serde(default)]
    event_date: Option<String>,
    #[serde(default)]
    importance: Option<f64>,
}

#[derive(Deserialize)]
struct Case {
    query: Option<String>,
    queries: Option<Vec<String>>,
    k: usize,
    #[serde(default)]
    history: Vec<Vec<String>>,
    facts: Option<Vec<FactInput>>,
    model_dir: Option<PathBuf>,
    /// Reference date (e.g. LongMemEval `question_date`) for relative time queries.
    reference_date: Option<String>,
    #[serde(default)]
    merge_strategy: MergeStrategy,
    #[serde(default)]
    entity_boost_weight: Option<f32>,
    #[serde(default)]
    temporal_boost_weight: Option<f32>,
    #[serde(default)]
    recency_boost_weight: Option<f32>,
    #[serde(default)]
    legacy_retrieval: bool,
    #[serde(default)]
    embedding_dims: Option<usize>,
}

struct OfflineProvider;

#[async_trait::async_trait]
impl Provider for OfflineProvider {
    async fn chat_with_system(
        &self,
        _: Option<&str>,
        _: &str,
        _: &str,
        _: Option<f64>,
    ) -> Result<String> {
        Ok("ok".to_owned())
    }
}

#[cfg(feature = "local-embedding")]
fn load_embedder(
    model_dir: &std::path::Path,
    dims: Option<usize>,
) -> Result<Arc<dyn EmbeddingProvider>> {
    let name = model_dir
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("gte-multilingual-base")
        .to_string();
    let dims = dims.unwrap_or(128);
    anyhow::ensure!(dims > 0, "embedding_dims must be greater than zero");
    // Lazy provider provisions missing model files and ONNX Runtime on first use.
    Ok(Arc::new(
        clawseed_memory::embeddings::LazyOnnxEmbedding::new(name, model_dir.to_path_buf(), dims),
    ))
}

#[cfg(not(feature = "local-embedding"))]
fn load_embedder(_: &std::path::Path, _: Option<usize>) -> Result<Arc<dyn EmbeddingProvider>> {
    anyhow::bail!("enable local-embedding to run hybrid retrieval")
}

fn build_memory(
    workspace: &std::path::Path,
    embedder: Option<&Arc<dyn EmbeddingProvider>>,
    strategy: MergeStrategy,
    weights: (Option<f32>, Option<f32>, Option<f32>),
    legacy: bool,
) -> Result<SqliteMemory> {
    use clawseed_api::memory_traits::SearchMode;
    let memory = match embedder {
        Some(embedder) => SqliteMemory::with_embedder(
            workspace,
            embedder.clone(),
            0.7,
            0.3,
            10_000,
            None,
            SearchMode::Hybrid,
            strategy,
            false,
        )?,
        None => SqliteMemory::new(workspace)?,
    };
    if legacy {
        Ok(memory
            .with_legacy_retrieval(true)
            .with_signal_weights(0.0, 0.0, 0.0))
    } else {
        Ok(memory.with_signal_weights(
            weights.0.unwrap_or(0.15),
            weights.1.unwrap_or(0.15),
            weights.2.unwrap_or(0.05),
        ))
    }
}

async fn recall(
    memory: &SqliteMemory,
    query: &str,
    k: usize,
    reference_date: Option<&str>,
) -> Result<Vec<String>> {
    let entries = memory
        .recall_scoped_at(
            MemoryQuery {
                query,
                scope: MemoryScope::default(),
                category: Some(&MemoryCategory::Core),
                since: None,
                until: None,
                limit: k,
                min_relevance_score: None,
                search_mode: None,
                exclude_ids: &[],
                exclude_keys: &[],
            },
            reference_date,
        )
        .await?;
    Ok(entries.into_iter().map(|entry| entry.key).collect())
}

async fn run_case(
    case: Case,
    embedder: Option<&Arc<dyn EmbeddingProvider>>,
    memory: &Arc<SqliteMemory>,
    workspace: &std::path::Path,
) -> Result<serde_json::Value> {
    let expected_entries = if let Some(facts) = case.facts.as_ref() {
        for fact in facts {
            memory
                .store_with_details(
                    &fact.key,
                    &fact.fact,
                    MemoryCategory::Core,
                    None,
                    Some("default"),
                    fact.importance,
                    &fact.keywords,
                    fact.event_date.as_deref(),
                )
                .await?;
        }
        facts.len()
    } else {
        for (s, turns) in case.history.iter().enumerate() {
            for (t, content) in turns.iter().enumerate() {
                let event_date = clawseed_memory::temporal::parse_date(content)
                    .map(|date| date.format("%Y-%m-%d").to_string());
                memory
                    .store_with_details(
                        &format!("{s}/{t}"),
                        content,
                        MemoryCategory::Core,
                        Some(&s.to_string()),
                        Some("default"),
                        None,
                        &[],
                        event_date.as_deref(),
                    )
                    .await?;
            }
        }
        case.history.iter().map(Vec::len).sum::<usize>()
    };
    if embedder.is_some() {
        let count: usize = memory.connection().lock().query_row(
            "SELECT count(*) FROM memories WHERE length(embedding) = ?1",
            [memory.dimensions() * 4],
            |row| row.get(0),
        )?;
        anyhow::ensure!(count == expected_entries, "missing stored vectors");
    }
    if let Some(queries) = case.queries {
        let mut rows = Vec::new();
        for query in queries {
            let start = std::time::Instant::now();
            let keys = recall(memory, &query, case.k, case.reference_date.as_deref()).await?;
            let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
            if embedder.is_some() {
                verify_query(memory, &query).await?;
            }
            rows.push(serde_json::json!({"recall": keys, "ms": elapsed_ms}));
        }
        return Ok(serde_json::Value::Array(rows));
    }
    let query = case.query.context("missing query")?;
    if embedder.is_some() {
        verify_query(memory, &query).await?;
    }
    let recalled = recall(memory, &query, case.k, case.reference_date.as_deref()).await?;
    let mut agent = Agent::builder()
        .provider(Box::new(OfflineProvider))
        .observer(Arc::new(NoopObserver))
        .tool_dispatcher(Box::new(NativeToolDispatcher))
        .tools(vec![])
        .memory(Arc::clone(memory) as Arc<dyn Memory>)
        .auto_recall_limit(case.k)
        .memory_min_relevance_score(0.3)
        .memory_reference_date(case.reference_date.clone())
        .legacy_memory_injection_order(case.legacy_retrieval)
        .workspace_dir(workspace.to_path_buf())
        .build()?;
    agent.turn(&query).await?;
    let prompt = agent
        .last_user_message_content()
        .context("missing user message")?;
    let mut injected = Vec::new();
    if let Some(context) = prompt.strip_prefix("[Memory context]\n") {
        let (records, _) = context
            .split_once("\n[/Memory context]")
            .context("incomplete memory context")?;
        #[derive(Deserialize)]
        struct Record {
            key: String,
        }
        for line in records.lines().skip(1) {
            let record: Record =
                serde_json::from_str(line.strip_prefix("- ").context("invalid context record")?)?;
            injected.push(record.key);
        }
    }
    Ok(serde_json::json!({"recall": recalled, "injection": injected}))
}

async fn verify_query(memory: &SqliteMemory, query: &str) -> Result<()> {
    anyhow::ensure!(
        memory
            .get_or_compute_embedding(query)
            .await?
            .is_some_and(|v| v.iter().any(|x| *x != 0.0)),
        "missing query vector"
    );
    Ok(())
}

async fn run_one(
    case: Case,
    embedders: &mut HashMap<PathBuf, Arc<dyn EmbeddingProvider>>,
) -> Result<serde_json::Value> {
    let dir = tempfile::tempdir()?;
    let embedder = match case.model_dir.clone() {
        Some(model_dir) => {
            if !embedders.contains_key(&model_dir) {
                let loaded = load_embedder(&model_dir, case.embedding_dims)?;
                embedders.insert(model_dir.clone(), loaded);
            }
            Some(
                embedders
                    .get(&model_dir)
                    .context("embedder missing")?
                    .clone(),
            )
        }
        None => None,
    };
    let weights = (
        case.entity_boost_weight,
        case.temporal_boost_weight,
        case.recency_boost_weight,
    );
    let memory = Arc::new(build_memory(
        dir.path(),
        embedder.as_ref(),
        case.merge_strategy.clone(),
        weights,
        case.legacy_retrieval,
    )?);
    run_case(case, embedder.as_ref(), &memory, dir.path()).await
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let batch = std::env::args().any(|arg| arg == "--batch");
    let mut embedders: HashMap<PathBuf, Arc<dyn EmbeddingProvider>> = HashMap::new();
    if batch {
        for line in io::stdin().lock().lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let case: Case = serde_json::from_str(&line)?;
            let result = run_one(case, &mut embedders).await?;
            println!("{}", serde_json::to_string(&result)?);
        }
        return Ok(());
    }
    let case: Case = serde_json::from_reader(io::stdin().lock())?;
    let result = run_one(case, &mut embedders).await?;
    println!("{}", serde_json::to_string(&result)?);
    Ok(())
}

//! Run one isolated retrieval case supplied on stdin and emit ranked source keys.
use std::{io, path::PathBuf, sync::Arc};

use anyhow::{Context, Result};
use clawseed_agent::{agent::Agent, dispatcher::NativeToolDispatcher, observer::NoopObserver};
use clawseed_api::{
    memory_traits::{Memory, MemoryCategory, MemoryQuery, MemoryScope, MergeStrategy},
    provider::Provider,
};
use clawseed_memory::sqlite::SqliteMemory;
use serde::Deserialize;

#[derive(Deserialize)]
struct Case {
    query: Option<String>,
    queries: Option<Vec<String>>,
    k: usize,
    history: Vec<Vec<String>>,
    model_dir: Option<PathBuf>,
    #[serde(default)]
    merge_strategy: MergeStrategy,
}

#[cfg(feature = "local-embedding")]
fn hybrid(
    workspace: &std::path::Path,
    model_dir: &std::path::Path,
    strategy: MergeStrategy,
) -> Result<SqliteMemory> {
    use clawseed_api::memory_traits::SearchMode;
    use clawseed_memory::embeddings::LocalOnnxEmbedding;
    let provider = LocalOnnxEmbedding::new(model_dir, None)?;
    SqliteMemory::with_embedder(
        workspace,
        Arc::new(provider),
        0.7,
        0.3,
        10_000,
        None,
        SearchMode::Hybrid,
        strategy,
        false,
    )
}
#[cfg(not(feature = "local-embedding"))]
fn hybrid(_: &std::path::Path, _: &std::path::Path, _: MergeStrategy) -> Result<SqliteMemory> {
    anyhow::bail!("enable local-embedding to run hybrid retrieval")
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

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let case: Case = serde_json::from_reader(io::stdin().lock())?;
    let dir = tempfile::tempdir()?;
    let memory = Arc::new(match &case.model_dir {
        Some(model) => hybrid(dir.path(), model, case.merge_strategy)?,
        None => SqliteMemory::new(dir.path())?,
    });
    for (s, turns) in case.history.iter().enumerate() {
        for (t, content) in turns.iter().enumerate() {
            memory
                .store(
                    &format!("{s}/{t}"),
                    content,
                    MemoryCategory::Core,
                    Some(&s.to_string()),
                )
                .await?;
        }
    }
    if case.model_dir.is_some() {
        let count: usize = memory.connection().lock().query_row(
            "SELECT count(*) FROM memories WHERE length(embedding) = ?1",
            [memory.dimensions() * 4],
            |row| row.get(0),
        )?;
        anyhow::ensure!(
            count == case.history.iter().map(Vec::len).sum::<usize>(),
            "missing stored vectors"
        );
    }
    if let Some(queries) = case.queries {
        let mut rows = Vec::new();
        for query in queries {
            let start = std::time::Instant::now();
            let keys = recall(&memory, &query, case.k).await?;
            let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
            if case.model_dir.is_some() {
                verify_query(&memory, &query).await?;
            }
            rows.push(serde_json::json!({"recall": keys, "ms": elapsed_ms}));
        }
        println!("{}", serde_json::to_string(&rows)?);
        return Ok(());
    }
    let query = case.query.context("missing query")?;
    if case.model_dir.is_some() {
        verify_query(&memory, &query).await?;
    }
    let recalled = recall(&memory, &query, case.k).await?;
    let mut agent = Agent::builder()
        .provider(Box::new(OfflineProvider))
        .observer(Arc::new(NoopObserver))
        .tool_dispatcher(Box::new(NativeToolDispatcher))
        .tools(vec![])
        .memory(memory)
        .auto_recall_limit(case.k)
        .workspace_dir(dir.path().to_owned())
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
    println!(
        "{}",
        serde_json::json!({"recall": recalled, "injection": injected})
    );
    Ok(())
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
async fn recall(memory: &SqliteMemory, query: &str, k: usize) -> Result<Vec<String>> {
    let entries = memory
        .recall_scoped(MemoryQuery {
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
        })
        .await?;
    Ok(entries.into_iter().map(|entry| entry.key).collect())
}

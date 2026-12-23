# clawseed-memory — Memory Storage and Retrieval

## Overview

`clawseed-memory` provides SQLite-backed memory storage with hybrid search (BM25 keyword + vector embeddings), entity matching, time-aware ranking, Reciprocal Rank Fusion (RRF) ranking, multi-signal conflict detection, deferred embedding, LLM-driven curator, text chunking, and lifecycle management (consolidation, hygiene, snapshot).

## Namespace Scope and Current Boundary

SQLite identifies a memory by `(user_id, namespace, key)`. Older-database migrations preserve IDs, session references, and embedding caches, and mark rows without message-level sources as `legacy_unknown`.

Use `MemoryScope` and `MemoryQuery` for scoped reads. Namespace, category, session, time range, exclusions, and minimum relevance are applied by SQLite before the result limit for BM25, vector, and LIKE fallback paths. Scoped behavior also applies to get, forget, list, export, purge, top-Core selection, and conflict resolution. `NamespacedMemory` exposes its private namespace plus `public`; it never exposes another persona's namespace.

`memory.namespace` selects the global agent's memory namespace. A persona's `agents.<name>.memory_namespace` overrides it for that persona. Neither setting is a session ID.

`memory.auto_save` enables project-fact extraction after three idle minutes, sharing a background request with profile inference. Each idle run sends all pending exchanges since the previous summary in one request (no chunk splitting); after a successful summary the pending queue is cleared. The summarizer extracts from both user and assistant messages, anchors relative time expressions to an absolute `event_date` using the observation/current date, and uses coarse granularity: it prefers one consolidated fact per conversation/topic (up to `memory.auto_save_fact_max_chars`, default 260 characters) covering concrete details, dates, quantities, and specific assistant recommendations, and accepts at most `memory.auto_save_max_items` (default 8) facts per run. It rates each fact high, medium, or low and supplies keywords: facts at or above `memory.auto_save_min_importance` (default 0.7, i.e. high only) are stored as Core with conflict detection; the rest are stored as Daily. Daily entries are not injected into the prompt automatically — automatic recall selects Core only — so a medium fact is reachable only through an explicit `memory_recall`, and hygiene deletes it once `conversation_retention_days` (default 30) has elapsed. Lower `auto_save_min_importance` only if those facts are worth keeping for that window. Facts returned in the legacy plain-string form count as medium. Raw user messages remain in session history and are not copied to `brain.db`. Durable user attributes and response preferences belong to the user profile, while project events, decisions, and results belong to memory. The current Knowledge Graph entry point is a separate manual capture API, and conversational extraction is disabled.

`memory.provider` and `memory.model` select the model for background profile inference. When both are unset, they follow the current chat; with a provider configured, its default model or a manually selected model is used. Project memory consolidation keeps the existing rules. Android's “Memory management” saves these settings through the existing gateway config-update and restart flow.

## Knowledge Graph Boundary

The graph uses `memory/knowledge.db` in the workspace. Manual capture writes Evidence, an active Entity, and one completed outbox row in the same transaction. Gateway exposes capture, search, relate, relations, evidence, and stats endpoints. Profile and Memory automatic learning continue through the existing `KnowledgeCoordinator`, profile inference, and consolidation. The graph does not duplicate conversational Evidence or run an independent lease worker. Full on-disk paths for `brain.db`, `knowledge.db`, the snapshot and the maintenance watermarks are in the "Runtime filesystem layout" section of [Workspaces and path policy](workspaces.md).

Knowledge backup and cross-device transfer are intended to reuse `DataTransferManager`, `DataCategory`, `ExportManifest`, `ImportStrategy`, the existing WebDAV client, and the CLI `BackupTool` without a second backup protocol. The Android `DataCategory` currently covers `brain.db` under `MEMORY`; `knowledge.db` is not yet included in that export/import path (tracked as a remaining step in the personal knowledge plan).

## Architecture

```
┌──────────────────────────────────────────────────────────┐
│                    Memory Trait                            │
│  store / recall / forget / purge / export / top_core / … │
└──────────────────────────┬───────────────────────────────┘
                           │
          ┌────────────────┴────────────────┐
          │                                 │
   ┌──────┴──────┐                   ┌──────┴──────┐
   │ SqliteMemory│                   │ NoneMemory  │
   │  (default)  │                   │  (fallback) │
   └──────┬──────┘                   └─────────────┘
          │
   ┌──────┴───────────────────────────────────────────┐
   │               Retrieval Pipeline                  │
   │  ┌─────────┐   ┌──────────────┐  ┌───────────┐ │
   │  │  Hot     │   │   BM25       │  │  Vector   │ │
   │  │  Cache   │──▶│  Keyword     │  │  Cosine   │ │
   │  │  (LRU)   │   │  (FTS5)      │  │  Similarity│ │
   │  └─────────┘   └──────┬───────┘  └─────┬─────┘ │
   │                       └──────┬──────────┘       │
   │                              ↓                   │
   │                     Merge Strategy               │
   │                ┌─────────┬──────────┐           │
   │                │  RRF    │ Weighted  │           │
   │                │(default)│ (legacy)  │           │
   │                └─────────┴──────────┘           │
   └──────────────────────────────────────────────────┘
          │
   ┌──────┴───────────────────────────────────────────┐
   │             Lifecycle Management                  │
   │  ┌──────────────┐ ┌─────────┐ ┌───────────────┐ │
   │  │ Consolidation │ │ Hygiene │ │  Conflict     │ │
   │  │ (Daily→Core) │ │(pruning)│ │  Detection    │ │
   │  └──────────────┘ └─────────┘ └───────────────┘ │
   │  ┌──────────────┐ ┌─────────────────────────┐   │
   │  │  Snapshot    │ │  Deferred Embedding     │   │
   │  │ (export/hydr)│ │  (async backfill)       │   │
   │  └──────────────┘ └─────────────────────────┘   │
   │  ┌──────────────┐ ┌─────────────────────────┐   │
   │  │  Curator     │ │  Chunker                │   │
   │  │ (LLM cleanup)│ │  (markdown splitting)   │   │
   │  └──────────────┘ └─────────────────────────┘   │
   └──────────────────────────────────────────────────┘
```

## Core Modules

### Memory Trait (defined in clawseed-api)

```rust
#[async_trait]
pub trait Memory: Send + Sync {
    fn name(&self) -> &str;
    async fn store(&self, key: &str, content: &str, category: MemoryCategory, session_id: Option<&str>) -> Result<()>;
    async fn store_with_metadata(&self, key: &str, content: &str, category: MemoryCategory,
                                  session_id: Option<&str>, namespace: Option<&str>, importance: Option<f64>) -> Result<()>;
    async fn get(&self, key: &str) -> Result<Option<MemoryEntry>>;
    async fn get_scoped(&self, scope: MemoryScope<'_>, key: &str) -> Result<Option<MemoryEntry>>;
    async fn recall(&self, query: &str, limit: usize, session_id: Option<&str>,
                    since: Option<&str>, until: Option<&str>, search_mode: Option<SearchMode>) -> Result<Vec<MemoryEntry>>;
    async fn recall_with_embeddings(&self, query: &str, limit: usize, session_id: Option<&str>,
                                     since: Option<&str>, until: Option<&str>, search_mode: Option<SearchMode>) -> Result<Vec<MemoryEntry>>;
    async fn recall_scoped(&self, query: MemoryQuery<'_>) -> Result<Vec<MemoryEntry>>;
    async fn list(&self, category: Option<&MemoryCategory>, session_id: Option<&str>) -> Result<Vec<MemoryEntry>>;
    async fn list_scoped(&self, scope: MemoryScope<'_>, category: Option<&MemoryCategory>) -> Result<Vec<MemoryEntry>>;
    async fn forget(&self, key: &str) -> Result<bool>;
    async fn forget_scoped(&self, scope: MemoryScope<'_>, key: &str) -> Result<bool>;
    async fn purge_namespace(&self, namespace: &str) -> Result<usize>;
    async fn purge_session(&self, session_id: &str) -> Result<usize>;
    async fn count(&self) -> Result<usize>;
    async fn export(&self, filter: &ExportFilter) -> Result<Vec<MemoryEntry>>;
    async fn health_check(&self) -> bool;
    // Default implementations:
    async fn top_core_memories(&self, limit: usize) -> Result<Vec<MemoryEntry>>;  // SqliteMemory overrides
    async fn top_core_memories_scoped(&self, namespace: &str, limit: usize) -> Result<Vec<MemoryEntry>>;
    fn semantic_search_status(&self) -> &'static str;  // Defaults to "keyword"
    async fn organize(&self) -> Result<MaintenanceStats>;  // Default returns an unsupported error
    fn accessible_namespaces(&self) -> Vec<String>;  // Defaults to vec!["default"]
    async fn recall_scoped_with_embeddings(&self, query: MemoryQuery<'_>) -> Result<Vec<MemoryEntry>>;  // Default delegates to recall_scoped
}
```

`reindex()` and `backfill_embeddings(batch_size)` are not Memory trait methods; they are inherent methods of `SqliteMemory` ([sqlite.rs](https://github.com/lzx1413/clawseed/blob/main/crates/clawseed-memory/src/sqlite.rs)).

### sqlite.rs — SQLite Backend

**Database Schema**:

| Table | Fields | Description |
|-------|--------|-------------|
| `memories` | user_id, id, key, content, category, embedding (BLOB), created_at, updated_at, session_id, namespace, importance, superseded_by, source_status, embedding_content_hash, keywords (JSON array), event_date | Memory storage with inline embeddings |
| `memories_fts` | key, content, keywords (FTS5 virtual table on `memories`) | Full-text search index |
| `embedding_cache` | user_id, content_hash, embedding (BLOB), created_at, accessed_at | LRU-evicted embedding cache |

**PRAGMA Tuning**: WAL mode (concurrent reads), `synchronous=NORMAL` (2× write speed), `mmap_size=8MB`, `cache_size=-2000`, `temp_store=MEMORY`.

The migration checks row counts and scoped identities, rebuilds the FTS index and verifies it against the stored content before committing.

`brain.db` keeps `PRAGMA user_version = 3` for downgrade compatibility: 2.4.0 rejects any higher value. The `keywords` shape is detected from the table columns instead of the pragma, so a database created by 2.4.1 still opens in 2.4.0; only the keyword-aware recall is unavailable there.

### retrieval.rs — Multi-Stage Retrieval Pipeline

Three-stage pipeline with early return optimization:

1. **Cache Stage** — LRU in-memory cache (256 entries, 5-min TTL) keyed by `query:limit:session:namespace`. Cache hit → immediate return.
2. **FTS/Vector Stages** — BM25 keyword search via FTS5, then vector cosine similarity. If top BM25 score > `fts_early_return_score` (0.85) → skip vector stage.
3. **Merge Stage** — Combine results via configured `MergeStrategy`.

**Query terms** (`relevance.rs`): the query is split on non-alphanumeric characters, Chinese runs are segmented with jieba's precise mode, and the result is filtered: terms shorter than two characters, English function words, and Chinese particles, pronouns, light verbs, and conversational filler are dropped. Terms are deduplicated. The vector path still embeds the whole query.

**Relevance and ranking**: `MemoryEntry.score` and `min_relevance_score` use query evidence on a 0–1 scale, independently of BM25, RRF, or weighted ranking scores. Lexical evidence is the fraction of distinct query terms matched in the key, content, or model-provided keywords; Latin terms require word matches and Chinese terms may match substrings. Hybrid relevance uses the stronger of lexical coverage, vector cosine similarity, and an entity-match signal (`entities.rs`: capitalized Latin names/acronyms, jieba-tagged Chinese proper nouns, and explicit Chinese name introductions). After fusion, a normalized ranking score adds bounded additive weights: entity match (`entity_boost_weight`), query-time/date match (`temporal_boost_weight`, using `temporal.rs` query expressions against `event_date` or a date in content/timestamp), and recency (`recency_boost_weight`). Weights default to 0.15 / 0.15 / 0.05 and 0 disables a signal. These are heuristic relevance measures, not probabilities. Filtering precedes the final result limit.

**Candidate stages**: Latin terms go through the FTS5 index. FTS5's unicode61 tokenizer keeps a whole Chinese run as one token, so Chinese terms are found with a `LIKE '%term%'` scan over key, content, and keywords instead. Both stages feed the same lexical filter. Keywords come from `store_with_keywords()` (the `memory_store` and `memory_update` tools and the idle summarizer); a write that does not supply keywords keeps the ones already stored.

**Fallback**: Empty Hybrid/Bm25 results may use a literal LIKE search of the complete query in content/key/keywords, with `%`, `_`, and backslash escaped. Fallback results undergo the same lexical relevance filter; they are never assigned a synthetic full score. Embedding-only mode does not fall back to keyword search. Empty queries with a relevance threshold return no results; explicit unfiltered browsing still lists recent entries.

**Automatic context**: Standalone greetings and acknowledgements such as “你好”, “Hello”, “好的”, “嗯嗯”, or “OK” skip dynamic recall. Recall considers four times the final limit before a second filter: candidates without lexical support require a semantic score of at least max(configured minimum, 0.65) for automatic injection. This is a conservative gate, not a probability guarantee. Explicit `memory_recall` searches wider (every category and visible namespace, plus time ranges) but applies the same evidence gate: keyword coverage of at least 0.5, or a relevance score of at least 0.65 when no keyword matches. It never falls back to listing every memory, so an empty result means nothing relevant was stored. No qualifying results means no new `[Memory context]` block. Historical blocks remain in their original messages to preserve prompt prefixes. Android Debug labels system, historical, and current-turn messages separately while retaining their contents and order.

**Search Mode Configuration**:

| Mode | Description |
|------|-------------|
| `Hybrid` | BM25 keyword + vector cosine, merged by strategy (default) |
| `Embedding` | Vector cosine similarity search only |
| `Bm25` | BM25 keyword search only (skip vector stage) |

### vector.rs — Merge Strategies

Two strategies for combining BM25 and vector search results:

| Strategy | Description | Default |
|----------|-------------|---------|
| `Rrf { k }` | Reciprocal Rank Fusion — uses rank positions, not raw scores. Score = `1/(k + rank + 1)`, summed for items in both lists. Eliminates BM25-vector scale mismatch. | `k=60` (paper recommendation), **current default** |
| `Weighted { vector_weight, keyword_weight }` | Weighted average merge — normalizes BM25 by max score, then `vector_weight × v_score + keyword_weight × kw_score`. Legacy behavior. | `vector=0.7, keyword=0.3` |

### embeddings.rs — Embedding Providers

Four embedding provider implementations:

| Provider | Description | Use Case |
|----------|-------------|----------|
| `NoopEmbedding` | Zero-dimensional, no-op embedding | Keyword-only mode when no provider configured |
| `OpenAiEmbedding` | HTTP client with OpenAI-compatible API (OpenAI, OpenRouter, custom endpoints) | Remote embedding with API access |
| `LazyOnnxEmbedding` | Defers model files, tokenizer, and ONNX Runtime session creation until the first actual embedding call (`local-embedding` feature gate) | Mobile/offline scenarios, low startup/idle memory |
| `LocalOnnxEmbedding` | Loaded ONNX Runtime session used internally by `LazyOnnxEmbedding` | On-device INT8 inference |

**Embedding Cache**: SHA-256 content hash (first 8 bytes → 16 hex chars) + embedding version as cache key. LRU-evicted `embedding_cache` table avoids redundant API calls. Cache hit → skip embedding computation. Entries with an old dimension/version are ignored and deleted so the next write recomputes with the active model.

**Deferred Embedding** (`defer_embedding=true`): Store writes metadata + FTS immediately (millisecond-level). A cache hit is written synchronously; on a cache miss embedding is computed asynchronously in background (the deferred task also populates the cache). Content hash guard prevents stale updates — if content changes before embedding completes, the update is silently discarded. Pending task tracking with `AtomicUsize` counter, drain with timeout on shutdown.

**Embedding Version & Repair**: Each embedding provider exposes a version (`provider:model:dims`), persisted in `memories.embedding_version` and `embedding_cache.version` (additive nullable migration; old databases remain compatible). On open, rows with a different vector byte length or explicit version mismatch are cleared to `NULL` so keyword/BM25 search keeps working, and stale cache entries are deleted. Rows without a version but with the matching length are left readable and counted as pending. When any stale data is detected, lazy backfill is armed even if `backfill_on_startup=false` and runs on the first non-empty non-BM25 recall. `Memory::embedding_repair_status()` / `repair_embeddings()` expose a background full repair pass with `state/processed/total/failed/pending/error`; `POST /api/memory/embeddings/repair` starts it and `GET /api/status` reports `memory.embedding_repair`. Android memory settings shows a persistent “Repair memory vectors” action and progress bar. A repair task updates vectors and versions in place (during the run Hybrid recall falls back to BM25) and refuses duplicate concurrent starts.

**Embedding Provider Resolution** (in `resolve_embedding_provider`):

Priority order:
1. `memory.embedding_provider = "local"` → `LazyOnnxEmbedding` (requires `local-embedding` feature). Resolution records the model path and dimensions without touching model files or ONNX Runtime; model verification/download, tokenizer loading, and ONNX session creation happen on the first real embedding call. If model files are missing at that point, the default INT8 `gte-multilingual-base` is auto-downloaded from ModelScope; only the FP32 `gte-multilingual-base-full` variant uses HuggingFace. On Android the Rust side does not auto-download: it returns an error directing the user to download via the in-app memory settings. In `bm25` search mode the local provider resolves to `NoopEmbedding` and never loads the model.
2. `memory.embedding_provider = "openai" | "openrouter" | "custom:URL"` → `OpenAiEmbedding` with remote API. Default model: `text-embedding-3-small`, default dims: 1536.
3. `providers.embedding_routes` non-empty (legacy path) → `OpenAiEmbedding` from first route.
4. None of the above → `NoopEmbedding` (keyword-only, backward compat).

### consolidation.rs — Memory Consolidation

The legacy consolidation helpers implement two heuristic stages. Active chat sessions use the idle summary flow described above.

1. **Daily history** — Creates timestamped Daily entries from conversation context. Key format: `daily_{date}_{uuid}`. Content truncated to 50 chars at word boundaries.
2. **Core promotion** — Promotes high-importance content to Core memory when importance ≥ **0.8** (`CORE_PROMOTION_THRESHOLD`) and content length ≥ 10 characters. Calls conflict detection before storing — conflicts are resolved via supersession marking.

### hygiene.rs — Memory Hygiene

Cadence-gated pruning that runs on a **12-hour** cycle (`HYGIENE_INTERVAL_HOURS`). **Core memories are never pruned.**

**Retention Floors**: Each category has a configurable `retention_floor` (minimum entries to preserve). Algorithm:
1. Count total non-superseded entries in category
2. If total ≤ floor → no pruning
3. Calculate `allowed_to_delete = max(0, total - floor)`
4. Delete oldest eligible entries up to the allowed count (uses rowid subquery for Android SQLite compatibility)

**Superseded entries**: Only non-superseded entries count toward the floor. Superseded entries are still pruned if old enough.

**State Tracking**: `memory_hygiene_state.json` records last-run timestamp and pruning report.

### snapshot.rs — Memory Snapshot & Hydration

- **Snapshot** — Exports all Core memories to `MEMORY_SNAPSHOT.md` at workspace root, preserving timestamps and metadata in structured Markdown format
- **Auto-hydration** — On cold boot, if `brain.db` is missing or < 4KB but `MEMORY_SNAPSHOT.md` exists, parses and re-indexes entries back into SQLite with new UUIDs. Uses `INSERT OR IGNORE` to prevent duplicates

### conflict.rs — Multi-Signal Conflict Detection

Two conflict detection modes:

| Mode | Description |
|------|-------------|
| `Jaccard` | Word-set overlap only (`|intersection| / |union|`). Legacy behavior. |
| `Combined { jaccard_w, cosine_w, bm25_w }` | Weighted fusion of Jaccard + cosine similarity + BM25 overlap. **Current default** (0.4/0.4/0.2). |

**Degradation rule**: If either side lacks embedding → automatically falls back to pure Jaccard (no weight renormalization).

**Contradiction Signal Detection** (boosted on top of similarity score, ×0.3 weight):

| Signal | Boost | Detection |
|--------|-------|-----------|
| Negation reversal | 0.4 | One text has negation words (`not`, `doesn't`, `never`, `no`…), other doesn't, with >0.3 Jaccard overlap |
| Preference change | 0.3 | Both texts have preference keywords (`prefers`, `likes`, `favorite`…) but differ |
| Temporal contradiction | 0.3 | Absolute terms (`always`, `forever`) vs temporal shift terms (`now`, `recently`, `switched`), with >0.2 Jaccard overlap |

**Resolution**: `total_score = combined_similarity + contradiction_boost × 0.3`. If `total_score > threshold` AND content differs → conflict. Older entry marked `[SUPERSEDED by 'newer_key'] {original_content}` (audit trail preserved).

### curator.rs — LLM-Driven Memory Curator

Scheduled cleanup that uses the configured Provider to intelligently analyze memories:

1. **Collect** — Gathers all Core + Daily memories
2. **Analyze** — Sends memory list to the LLM, asks it to identify duplicates, conflicts, and low-value entries
3. **Execute** — Deletes low-value entries, merges duplicates into concise summaries (truncated to 50 chars at word boundaries)

Designed to run as a scheduled cron job (e.g. nightly at 9 PM). Returns a `CurateReport` with deleted keys and merged groups.

**Report structure**:

```rust
pub struct CurateReport {
    pub deleted: Vec<String>,       // Keys of deleted entries
    pub merged: Vec<MergeGroup>,    // Groups merged into summaries
    pub total_before: usize,
    pub total_after: usize,
}
```

### chunker.rs — Markdown Text Chunker

Line-based markdown chunker that splits documents into semantic chunks for consolidation and embedding preparation:

1. Split on `## ` and `# ` headings (keeps heading with its content)
2. If a section exceeds `max_tokens` (~4 chars/token), split on blank lines (paragraphs)
3. If a paragraph still exceeds, split on line boundaries

Each chunk carries its heading context (`Rc<str>` for shared heading strings across sub-chunks).

### model_cache.rs — ONNX Model Download & Cache

Feature-gated (`local-embedding`) module that manages local embedding model files:

- **Model directory**: `{workspace_dir}/models/{model_name}/`
- **Auto-download**: If model files are missing, the default INT8 `gte-multilingual-base` is downloaded from ModelScope; only the FP32 `gte-multilingual-base-full` variant is downloaded from HuggingFace. On Android there is no auto-download: an error directs the user to download via the in-app memory settings
- **Supported models**: `gte-multilingual-base` (INT8, default), `gte-multilingual-base-full` (FP32)
- **ONNX Runtime**: On desktop, `libonnxruntime.so` is downloaded to the model directory and preloaded via `ort::util::preload_dylib()`. On Android, the .so is bundled in `jniLibs/` and the gateway sets `ORT_DYLIB_PATH` environment variable.
- **Idempotent**: Only downloads when files are missing; skips if already present

### importance.rs — Importance Scoring

Heuristic (non-LLM) importance computation:

| Category | Base Score |
|----------|-----------|
| Core | 0.7 |
| Custom | 0.4 |
| Daily | 0.3 |
| Conversation | 0.2 |

**Keyword Boost**: High-signal keywords (`decision`, `always`, `never`, `important`, `critical`, `must`, `requirement`, `policy`, `rule`, `principle`) — each match adds +0.1, capped at +0.2. Final: `min(1.0, base + boost)`.

### decay.rs — Time-Based Decay

Exponential decay for non-Core memories:

- **Core**: Never decayed (evergreen)
- **Other categories**: Half-life default 7 days. Formula: `score × 2^(-age_days / half_life_days)`
- At half-life: score → 50%; at 2× half-life: score → 25%

### namespaced.rs — Namespace Isolation

Supports namespace-based memory isolation (e.g., per user/session). Default namespace: `"default"`.

### none.rs — NoneMemory

Graceful degradation backend when SQLite initialization fails. All operations return empty results.

## Data Structures

### MemoryEntry

```rust
pub struct MemoryEntry {
    pub id: String,
    pub key: String,
    pub content: String,
    pub category: MemoryCategory,
    pub timestamp: String,           // RFC3339
    pub session_id: Option<String>,
    pub score: Option<f64>,          // Retrieval score
    pub namespace: String,           // Default: "default"
    pub importance: Option<f64>,     // 0.0–1.0
    pub superseded_by: Option<String>, // Key of superseding entry
    pub embedding: Option<Vec<f32>>,   // Populated via recall_with_embeddings()
    pub keywords: Vec<String>,        // Model-provided keywords, empty when none
}
```

### Key Enums

```rust
pub enum MemoryCategory {
    Core,                      // Persistent, high-signal facts
    Daily,                     // Session-scoped history
    Conversation,              // Ephemeral chat turns
    Custom(String),            // User-defined categories
}

pub enum SearchMode {
    Bm25,        // Keyword only
    Embedding,   // Vector only
    Hybrid,      // Both (default)
}

pub enum MergeStrategy {
    Weighted { vector_weight: f32, keyword_weight: f32 },  // Legacy: 0.7/0.3
    Rrf { k: u32 },                                       // Default: k=60
}

pub enum ConflictMode {
    Jaccard,                                                 // Legacy
    Combined { jaccard_w: f32, cosine_w: f32, bm25_w: f32 }, // Default: 0.4/0.4/0.2
}
```

## Memory Categories

| Category | Description | Decay | Hygiene |
|----------|-------------|-------|---------|
| `Core` | Persistent knowledge (preferences, rules, facts) | Never | Never pruned |
| `Daily` | Session-scoped history entries | 7-day half-life | Pruned after retention period (with floor) |
| `Conversation` | Ephemeral chat context | 7-day half-life | Pruned after retention period (with floor) |
| `Custom(String)` | User-defined categories | 7-day half-life | Not pruned by default hygiene |

## Factory Functions

```rust
// CLI / simple use — no embedding provider (keyword-only search)
pub fn create_memory(
    config: &MemoryConfig,
    workspace_dir: &Path,
    api_key: Option<&str>,
) -> anyhow::Result<Arc<dyn Memory>>

// Gateway / full initialization with embedding provider resolution
pub async fn create_memory_with_storage_and_routes(
    config: &MemoryConfig,
    providers_config: &ProvidersConfig,
    storage_config: Option<&StorageConfig>,
    workspace_dir: &Path,
    api_key: Option<&str>,
) -> anyhow::Result<Arc<dyn Memory>>
```

- Defaults to `SqliteMemory`, falls back to `NoneMemory` on failure
- Initialization order: hygiene pass → snapshot export → auto-hydration → lazy embedding provider resolution → SqliteMemory construction (embedding version detection/migration) → arm lazy backfill if configured or stale vectors were detected until first semantic recall or explicit repair
- `create_memory` uses `NoopEmbedding` (keyword-only); `create_memory_with_storage_and_routes` resolves the configured provider

### Autosave Content Filter

`should_skip_autosave_content()` filters out noise from automated tasks and system-generated content that would pollute memory:

- Empty content
- Lines starting with `[cron:` (cron task messages)
- Lines starting with `[heartbeat` (health check messages)
- Lines starting with `[distilled_` (consolidation artifacts)
- Lines starting with `[memory context]` (memory injection markers)

## Configuration Example

```toml
[memory]
backend = "sqlite"
auto_save = true
auto_save_min_importance = 0.7            # Min importance for summarized facts to become Core (default: 0.7); lower ones become Daily
auto_save_max_items = 8                   # Max facts stored per idle summarizer run (default: 8)
auto_save_fact_max_chars = 260            # Max chars per consolidated fact (default: 260, range 120-1000)
entity_boost_weight = 0.15                # Entity-match ranking boost, 0 disables (default: 0.15)
temporal_boost_weight = 0.15              # Query-time/date match boost, 0 disables (default: 0.15)
recency_boost_weight = 0.05               # Recency boost, 0 disables (default: 0.05)
hygiene_enabled = true                    # Enable periodic cleanup (default: true)
conversation_retention_days = 30          # Days before pruning (default: 30)
snapshot_enabled = false                  # Export Core memories to MEMORY_SNAPSHOT.md (default: false)
auto_hydrate = true                       # Re-index from snapshot if brain.db missing (default: true)
conflict_threshold = 0.6                  # Similarity threshold for conflict detection (default: 0.6)
conflict_mode = "combined"                # "jaccard" or "combined" (default: "combined")
search_mode = "hybrid"                    # "hybrid", "embedding", or "bm25" (default: "hybrid")
merge_strategy = "rrf"                    # "rrf" or "weighted" (default: "rrf")
defer_embedding = true                    # Async embedding backfill (default: true if provider exists)
embedding_provider = "local"              # "local", "openai", "openrouter", "custom:<url>", or None
embedding_model = "gte-multilingual-base" # Model name for embedding (default: gte-multilingual-base for local, text-embedding-3-small for openai)
embedding_dims = 128                      # Elastic dense dimensions for local GTE, 128-768 (default: 128)
embedding_cache_max = 10000               # Embedding cache size (default: 10000)
backfill_on_startup = false               # Backfill NULL embeddings on first semantic recall (default: false)
auto_recall = true                        # Auto-recall relevant memories per turn (default: true)
auto_recall_limit = 3                     # Max recalled entries per turn (default: 3)
stable_memory_in_system_prompt = true     # Inject Core lookup keys into turn context (legacy key name; default: true if auto_recall)
# Per-category retention floors (default: no floor)
# min_retention_floor = 50                # Global floor for all categories
# conversation_retention_floor = 30       # Floor for Conversation category
# daily_retention_floor = 20              # Floor for Daily category
```

**Persistent memory index**: With `stable_memory_in_system_prompt` enabled (legacy key name), sorted Core lookup keys and historical-reference guidance are injected into the newest user message as the `memory_refs` dynamic context section when it changes, not into the system prompt. The section contains no complete event bodies; referenced entries remain eligible for relevant recall. Historical conversation bodies are not rewritten.

//! Durable local task store for delegated A2A tasks.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::A2aError;
use crate::task::{DelegatedTask, LocalTaskState, message_parts_text, task_result_text};
use crate::types::{StreamResponse, TaskState};

/// Maximum retained events per local task; older events are pruned.
pub const MAX_EVENTS_PER_TASK: usize = 500;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// Append-only event attached to a local delegated task.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TaskEvent {
    pub seq: i64,
    pub task_id: String,
    pub kind: String,
    pub state: Option<LocalTaskState>,
    pub message: Option<String>,
    pub data: Option<Value>,
    pub created_at_ms: u64,
}

/// SQLite-backed store for `DelegatedTask` records and their event log.
pub struct TaskStore {
    path: PathBuf,
    conn: Mutex<Connection>,
}

impl std::fmt::Debug for TaskStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TaskStore")
            .field("path", &self.path)
            .finish()
    }
}

impl TaskStore {
    /// Open (creating if needed) the store at `path`.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, A2aError> {
        let raw = path.as_ref().to_path_buf();
        let path = if let Some(parent) = raw.parent() {
            std::fs::create_dir_all(parent).map_err(|error| {
                A2aError::Store(format!("failed to create task store dir: {error}"))
            })?;
            let canonical_parent =
                std::fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
            match raw.file_name() {
                Some(name) => canonical_parent.join(name),
                None => canonical_parent,
            }
        } else {
            raw
        };
        let conn = Connection::open(&path)
            .map_err(|error| A2aError::Store(format!("failed to open task store: {error}")))?;
        Self::initialize(conn, path)
    }

    /// Open the standard gateway task store under
    /// `<workspace>/gateway/a2a_tasks.db`.
    pub fn open_in_workspace(workspace: &Path) -> Result<Self, A2aError> {
        Self::open(workspace.join("gateway").join("a2a_tasks.db"))
    }

    fn initialize(conn: Connection, path: PathBuf) -> Result<Self, A2aError> {
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(store_err)?;
        let _: String = conn
            .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
            .map_err(store_err)?;
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS a2a_local_tasks (
                task_id TEXT PRIMARY KEY,
                request_id TEXT NOT NULL UNIQUE,
                agent_id TEXT NOT NULL,
                skill TEXT NOT NULL,
                state TEXT NOT NULL,
                remote_task_id TEXT,
                context_id TEXT,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                task_json TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_a2a_local_tasks_state
                ON a2a_local_tasks(state, updated_at_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_a2a_local_tasks_remote
                ON a2a_local_tasks(agent_id, remote_task_id);
            CREATE TABLE IF NOT EXISTS a2a_local_task_events (
                seq INTEGER PRIMARY KEY AUTOINCREMENT,
                task_id TEXT NOT NULL,
                kind TEXT NOT NULL,
                state TEXT,
                message TEXT,
                data_json TEXT,
                created_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_a2a_local_task_events_task
                ON a2a_local_task_events(task_id, seq);
            CREATE TABLE IF NOT EXISTS a2a_task_injections (
                task_id TEXT NOT NULL,
                event_key TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                PRIMARY KEY (task_id, event_key)
            );
            "#,
        )
        .map_err(store_err)?;
        Ok(Self {
            path,
            conn: Mutex::new(conn),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Insert or update one delegated task record.
    pub fn save_task(&self, task: &DelegatedTask) -> Result<(), A2aError> {
        let json = serde_json::to_string(task)
            .map_err(|error| A2aError::Store(format!("failed to serialize task: {error}")))?;
        let state = serde_json::to_value(task.state)
            .ok()
            .and_then(|value| value.as_str().map(str::to_string))
            .unwrap_or_else(|| task.state.to_string());
        let conn = self.conn.lock();
        conn.execute(
            r#"
            INSERT INTO a2a_local_tasks (
                task_id, request_id, agent_id, skill, state,
                remote_task_id, context_id, created_at_ms, updated_at_ms, task_json
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
            ON CONFLICT(task_id) DO UPDATE SET
                request_id = excluded.request_id,
                agent_id = excluded.agent_id,
                skill = excluded.skill,
                state = excluded.state,
                remote_task_id = excluded.remote_task_id,
                context_id = excluded.context_id,
                updated_at_ms = excluded.updated_at_ms,
                task_json = excluded.task_json
            "#,
            params![
                task.task_id,
                task.request_id,
                task.agent_id,
                task.skill,
                state,
                task.remote_task_id,
                task.context_id,
                task.created_at_ms as i64,
                task.updated_at_ms as i64,
                json,
            ],
        )
        .map_err(store_err)?;
        Ok(())
    }

    pub fn get_task(&self, task_id: &str) -> Result<Option<DelegatedTask>, A2aError> {
        let conn = self.conn.lock();
        let json: Option<String> = conn
            .query_row(
                "SELECT task_json FROM a2a_local_tasks WHERE task_id = ?1",
                params![task_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(store_err)?;
        decode_optional(json)
    }

    pub fn find_by_request_id(&self, request_id: &str) -> Result<Option<DelegatedTask>, A2aError> {
        let conn = self.conn.lock();
        let json: Option<String> = conn
            .query_row(
                "SELECT task_json FROM a2a_local_tasks WHERE request_id = ?1",
                params![request_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(store_err)?;
        decode_optional(json)
    }

    pub fn find_by_remote_task_id(
        &self,
        agent_id: &str,
        remote_task_id: &str,
    ) -> Result<Option<DelegatedTask>, A2aError> {
        let conn = self.conn.lock();
        let json: Option<String> = conn
            .query_row(
                "SELECT task_json FROM a2a_local_tasks \
                 WHERE agent_id = ?1 AND remote_task_id = ?2 \
                 ORDER BY updated_at_ms DESC LIMIT 1",
                params![agent_id, remote_task_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(store_err)?;
        decode_optional(json)
    }

    pub fn list_tasks(&self, limit: usize) -> Result<Vec<DelegatedTask>, A2aError> {
        let (tasks, _) = self.list_tasks_page(limit, 0, None, None, false)?;
        Ok(tasks)
    }

    /// Paginated/filtered task listing. Returns `(tasks, total_matching)`.
    pub fn list_tasks_page(
        &self,
        limit: usize,
        offset: usize,
        state: Option<&str>,
        agent_id: Option<&str>,
        active_only: bool,
    ) -> Result<(Vec<DelegatedTask>, usize), A2aError> {
        let mut conditions: Vec<String> = Vec::new();
        let mut values: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(state) = state.map(str::trim).filter(|value| !value.is_empty()) {
            conditions.push(format!("state = ?{}", values.len() + 1));
            values.push(rusqlite::types::Value::Text(state.to_string()));
        }
        if let Some(agent_id) = agent_id.map(str::trim).filter(|value| !value.is_empty()) {
            conditions.push(format!("agent_id = ?{}", values.len() + 1));
            values.push(rusqlite::types::Value::Text(agent_id.to_string()));
        }
        if active_only {
            conditions.push(
                "state NOT IN ('completed','failed','canceled','rejected','expired')".to_string(),
            );
        }
        let where_clause = if conditions.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", conditions.join(" AND "))
        };
        let conn = self.conn.lock();
        let total: i64 = conn
            .query_row(
                &format!("SELECT COUNT(*) FROM a2a_local_tasks{where_clause}"),
                rusqlite::params_from_iter(values.iter()),
                |row| row.get(0),
            )
            .map_err(store_err)?;
        let limit = limit.clamp(1, 200) as i64;
        let offset = offset as i64;
        let mut page_values = values;
        let limit_idx = page_values.len() + 1;
        let offset_idx = page_values.len() + 2;
        page_values.push(rusqlite::types::Value::Integer(limit));
        page_values.push(rusqlite::types::Value::Integer(offset));
        let mut stmt = conn
            .prepare(&format!(
                "SELECT task_json FROM a2a_local_tasks{where_clause} \
                 ORDER BY updated_at_ms DESC LIMIT ?{limit_idx} OFFSET ?{offset_idx}"
            ))
            .map_err(store_err)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(page_values.iter()), |row| {
                row.get::<_, String>(0)
            })
            .map_err(store_err)?;
        let mut tasks = Vec::new();
        for row in rows {
            let json = row.map_err(store_err)?;
            tasks.push(
                serde_json::from_str(&json)
                    .map_err(|error| A2aError::Store(format!("invalid task JSON: {error}")))?,
            );
        }
        Ok((tasks, total.max(0) as usize))
    }

    /// Delete one task and its events. The caller decides whether the state
    /// allows deletion.
    pub fn delete_task(&self, task_id: &str) -> Result<bool, A2aError> {
        let conn = self.conn.lock();
        conn.execute(
            "DELETE FROM a2a_local_task_events WHERE task_id = ?1",
            params![task_id],
        )
        .map_err(store_err)?;
        conn.execute(
            "DELETE FROM a2a_task_injections WHERE task_id = ?1",
            params![task_id],
        )
        .map_err(store_err)?;
        let deleted = conn
            .execute(
                "DELETE FROM a2a_local_tasks WHERE task_id = ?1",
                params![task_id],
            )
            .map_err(store_err)?;
        Ok(deleted > 0)
    }

    /// All non-terminal delegated tasks (for watchers and concurrency checks).
    pub fn list_active_tasks(&self) -> Result<Vec<DelegatedTask>, A2aError> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare("SELECT task_json FROM a2a_local_tasks ORDER BY updated_at_ms ASC")
            .map_err(store_err)?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(store_err)?;
        let mut tasks = Vec::new();
        for row in rows {
            let json = row.map_err(store_err)?;
            let task: DelegatedTask = serde_json::from_str(&json)
                .map_err(|error| A2aError::Store(format!("invalid task JSON: {error}")))?;
            if !task.state.is_terminal() {
                tasks.push(task);
            }
        }
        Ok(tasks)
    }

    pub fn append_event(
        &self,
        task_id: &str,
        kind: &str,
        state: Option<LocalTaskState>,
        message: Option<&str>,
        data: Option<Value>,
    ) -> Result<TaskEvent, A2aError> {
        let created_at_ms = now_ms();
        let state_json = state.and_then(|value| serde_json::to_value(value).ok());
        let state_text = state_json
            .as_ref()
            .and_then(Value::as_str)
            .map(str::to_string);
        let data_json = data
            .as_ref()
            .and_then(|value| serde_json::to_string(value).ok());
        let conn = self.conn.lock();
        conn.execute(
            r#"
            INSERT INTO a2a_local_task_events
                (task_id, kind, state, message, data_json, created_at_ms)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            "#,
            params![
                task_id,
                kind,
                state_text,
                message,
                data_json,
                created_at_ms as i64,
            ],
        )
        .map_err(store_err)?;
        let seq = conn.last_insert_rowid();
        let _ = conn.execute(
            r#"
            DELETE FROM a2a_local_task_events
            WHERE task_id = ?1
              AND seq NOT IN (
                  SELECT seq FROM a2a_local_task_events
                  WHERE task_id = ?1
                  ORDER BY seq DESC
                  LIMIT ?2
              )
            "#,
            params![task_id, MAX_EVENTS_PER_TASK as i64],
        );
        Ok(TaskEvent {
            seq,
            task_id: task_id.to_string(),
            kind: kind.to_string(),
            state,
            message: message.map(str::to_string),
            data,
            created_at_ms,
        })
    }

    pub fn list_events(
        &self,
        task_id: &str,
        after_seq: Option<i64>,
    ) -> Result<Vec<TaskEvent>, A2aError> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT seq, task_id, kind, state, message, data_json, created_at_ms \
                 FROM a2a_local_task_events \
                 WHERE task_id = ?1 AND seq > ?2 ORDER BY seq ASC LIMIT 500",
            )
            .map_err(store_err)?;
        let rows = stmt
            .query_map(params![task_id, after_seq.unwrap_or(0)], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, i64>(6)?,
                ))
            })
            .map_err(store_err)?;
        let mut events = Vec::new();
        for row in rows {
            let (seq, task_id, kind, state, message, data_json, created_at_ms) =
                row.map_err(store_err)?;
            let state = match state {
                Some(value) => serde_json::from_value(Value::String(value)).ok(),
                None => None,
            };
            let data = data_json.and_then(|text| serde_json::from_str(&text).ok());
            events.push(TaskEvent {
                seq,
                task_id,
                kind,
                state,
                message,
                data,
                created_at_ms: created_at_ms.max(0) as u64,
            });
        }
        Ok(events)
    }

    /// Claim a one-time session injection for a task/state pair. Returns true
    /// only the first time; used to keep background task notices idempotent
    /// across watcher retries and gateway restarts.
    pub fn claim_injection(&self, task_id: &str, event_key: &str) -> Result<bool, A2aError> {
        let conn = self.conn.lock();
        let changed = conn
            .execute(
                "INSERT OR IGNORE INTO a2a_task_injections \
                 (task_id, event_key, created_at_ms) VALUES (?1, ?2, ?3)",
                params![task_id, event_key, now_ms() as i64],
            )
            .map_err(store_err)?;
        Ok(changed > 0)
    }

    /// Delete terminal tasks (and their events) older than `cutoff_ms`.
    pub fn prune_terminal_before(&self, cutoff_ms: u64) -> Result<usize, A2aError> {
        let conn = self.conn.lock();
        let ids: Vec<String> = {
            let mut stmt = conn
                .prepare(
                    "SELECT task_id FROM a2a_local_tasks \
                     WHERE updated_at_ms < ?1 AND state IN \
                     ('completed','failed','canceled','rejected','expired')",
                )
                .map_err(store_err)?;
            let rows = stmt
                .query_map(params![cutoff_ms as i64], |row| row.get(0))
                .map_err(store_err)?;
            let mut ids = Vec::new();
            for row in rows {
                ids.push(row.map_err(store_err)?);
            }
            ids
        };
        for id in &ids {
            conn.execute(
                "DELETE FROM a2a_local_task_events WHERE task_id = ?1",
                params![id],
            )
            .map_err(store_err)?;
            conn.execute(
                "DELETE FROM a2a_local_tasks WHERE task_id = ?1",
                params![id],
            )
            .map_err(store_err)?;
            conn.execute(
                "DELETE FROM a2a_task_injections WHERE task_id = ?1",
                params![id],
            )
            .map_err(store_err)?;
        }
        Ok(ids.len())
    }
}

fn decode_optional(json: Option<String>) -> Result<Option<DelegatedTask>, A2aError> {
    match json {
        Some(json) => serde_json::from_str(&json)
            .map(Some)
            .map_err(|error| A2aError::Store(format!("invalid task JSON: {error}"))),
        None => Ok(None),
    }
}

fn store_err(error: impl std::fmt::Display) -> A2aError {
    A2aError::Store(error.to_string())
}

/// Apply one remote A2A stream event to the persisted local task and append a
/// matching task event. Returns the appended event, if any.
pub fn apply_stream_event(
    store: &TaskStore,
    local_task_id: &str,
    event: &StreamResponse,
) -> Result<Option<TaskEvent>, A2aError> {
    let Some(mut local) = store.get_task(local_task_id)? else {
        return Ok(None);
    };
    let previous_state = local.state;
    if let Some(task) = &event.task {
        let previous_result = local.result_text.clone();
        let previous_remote = local.remote_task.as_ref().map(|remote| {
            (
                remote.status.state,
                remote.artifacts.len(),
                remote.history.len(),
            )
        });
        local.sync_remote_task(task);
        let current_remote = Some((task.status.state, task.artifacts.len(), task.history.len()));
        let changed = local.state != previous_state
            || local.result_text != previous_result
            || previous_remote != current_remote;
        if !changed {
            return Ok(None);
        }
        store.save_task(&local)?;
        let kind = if local.state != previous_state {
            "status"
        } else {
            "task"
        };
        return store
            .append_event(
                local_task_id,
                kind,
                Some(local.state),
                Some(task.status.state.as_str()),
                Some(serde_json::json!({"remote_task_id": task.id})),
            )
            .map(Some);
    }
    if let Some(update) = &event.status_update {
        local.state = crate::task::local_state_for_remote(update.status.state);
        if update.status.state.is_terminal()
            && let Some(message) = &update.status.message
        {
            let text = message_parts_text(message);
            if !text.trim().is_empty() {
                local.result_text = Some(text);
            }
        }
        if let Some(progress) = update
            .metadata
            .as_ref()
            .and_then(|metadata| metadata.get("progress"))
        {
            let kind = progress
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("progress");
            let message = progress
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default();
            local.progress = Some(format!("{kind}: {message}"));
            local.updated_at_ms = now_ms();
            store.save_task(&local)?;
            return store
                .append_event(
                    local_task_id,
                    "progress",
                    Some(local.state),
                    Some(&local.progress.clone().unwrap_or_default()),
                    Some(progress.clone()),
                )
                .map(Some);
        }
        if matches!(update.status.state, TaskState::Completed) {
            local.progress = None;
        }
        if matches!(
            update.status.state,
            TaskState::Completed | TaskState::Failed | TaskState::Canceled | TaskState::Rejected
        ) && update.status.message.is_none()
            && let Some(task) = &local.remote_task
            && let Some(message) = &task.status.message
        {
            let text = message_parts_text(message);
            if !text.trim().is_empty() {
                local.result_text = Some(text);
            }
        }
        store.save_task(&local)?;
        let kind = if local.state != previous_state {
            "status"
        } else {
            "status_update"
        };
        return store
            .append_event(
                local_task_id,
                kind,
                Some(local.state),
                Some(update.status.state.as_str()),
                None,
            )
            .map(Some);
    }
    if let Some(update) = &event.artifact_update {
        if let Some(task) = local.remote_task.as_mut() {
            if let Some(existing) = task
                .artifacts
                .iter_mut()
                .find(|artifact| artifact.artifact_id == update.artifact.artifact_id)
            {
                if update.append {
                    existing.parts.extend(update.artifact.parts.clone());
                } else {
                    *existing = update.artifact.clone();
                }
            } else {
                task.artifacts.push(update.artifact.clone());
            }
            local.result_text = Some(task_result_text(task));
        } else {
            let summary = update.artifact.summary();
            local.result_text = Some(match update.artifact.name.as_deref() {
                Some(name) if !name.is_empty() => format!("{name}:\n{summary}"),
                _ => summary,
            });
        }
        local.updated_at_ms = now_ms();
        store.save_task(&local)?;
        return store
            .append_event(
                local_task_id,
                "artifact",
                Some(local.state),
                Some(&truncate_chars(&update.artifact.summary(), 500)),
                Some(serde_json::json!({
                    "artifact_id": update.artifact.artifact_id,
                    "last_chunk": update.last_chunk,
                })),
            )
            .map(Some);
    }
    if let Some(message) = &event.message {
        local.result_text = Some(message_parts_text(message));
        local.updated_at_ms = now_ms();
        store.save_task(&local)?;
        return store
            .append_event(
                local_task_id,
                "message",
                Some(local.state),
                Some("direct message received"),
                None,
            )
            .map(Some);
    }
    Ok(None)
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push_str("...[truncated]");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Artifact, Part, TaskStatus, TaskStatusUpdateEvent};

    fn task() -> DelegatedTask {
        DelegatedTask::new("desktop-1", "assistant")
    }

    #[test]
    fn persists_tasks_and_events_across_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let store = TaskStore::open_in_workspace(dir.path()).unwrap();
        let mut local = task();
        local.remote_task_id = Some("remote-1".into());
        local.state = LocalTaskState::Running;
        store.save_task(&local).unwrap();
        let event = store
            .append_event(
                &local.task_id,
                "created",
                Some(local.state),
                Some("started"),
                None,
            )
            .unwrap();
        assert!(event.seq > 0);
        drop(store);

        let reopened = TaskStore::open_in_workspace(dir.path()).unwrap();
        let loaded = reopened.get_task(&local.task_id).unwrap().unwrap();
        assert_eq!(loaded, local);
        let found = reopened
            .find_by_request_id(&local.request_id)
            .unwrap()
            .unwrap();
        assert_eq!(found.task_id, local.task_id);
        let events = reopened.list_events(&local.task_id, None).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, "created");
        assert!(reopened.list_active_tasks().unwrap().len() == 1);
    }

    #[test]
    fn applies_stream_progress_and_artifacts() {
        let dir = tempfile::tempdir().unwrap();
        let store = TaskStore::open_in_workspace(dir.path()).unwrap();
        let mut local = task();
        local.state = LocalTaskState::Running;
        store.save_task(&local).unwrap();
        let progress = StreamResponse {
            status_update: Some(TaskStatusUpdateEvent {
                task_id: "remote-1".into(),
                context_id: Some("ctx".into()),
                status: TaskStatus {
                    state: TaskState::Working,
                    message: None,
                    timestamp: None,
                },
                metadata: Some(serde_json::json!({
                    "progress": {"kind": "tool_call", "message": "shell"}
                })),
            }),
            ..StreamResponse::default()
        };
        let event = apply_stream_event(&store, &local.task_id, &progress)
            .unwrap()
            .unwrap();
        assert_eq!(event.kind, "progress");
        let updated = store.get_task(&local.task_id).unwrap().unwrap();
        assert_eq!(updated.progress.as_deref(), Some("tool_call: shell"));

        let artifact = StreamResponse {
            artifact_update: Some(crate::types::TaskArtifactUpdateEvent {
                task_id: "remote-1".into(),
                context_id: Some("ctx".into()),
                artifact: Artifact {
                    artifact_id: "a1".into(),
                    name: Some("result".into()),
                    description: None,
                    parts: vec![Part::text("done")],
                    metadata: None,
                    extensions: Vec::new(),
                },
                append: false,
                last_chunk: true,
                metadata: None,
            }),
            ..StreamResponse::default()
        };
        apply_stream_event(&store, &local.task_id, &artifact).unwrap();
        let updated = store.get_task(&local.task_id).unwrap().unwrap();
        assert_eq!(updated.result_text.as_deref(), Some("result:\ndone"));
    }

    #[test]
    fn prunes_terminal_tasks() {
        let dir = tempfile::tempdir().unwrap();
        let store = TaskStore::open_in_workspace(dir.path()).unwrap();
        let mut local = task();
        local.state = LocalTaskState::Completed;
        local.updated_at_ms = 10;
        store.save_task(&local).unwrap();
        store
            .append_event(&local.task_id, "done", Some(local.state), None, None)
            .unwrap();
        assert_eq!(store.prune_terminal_before(100).unwrap(), 1);
        assert!(store.get_task(&local.task_id).unwrap().is_none());
        assert!(store.list_events(&local.task_id, None).unwrap().is_empty());
    }

    #[test]
    fn paginates_filters_and_deletes_tasks() {
        let dir = tempfile::tempdir().unwrap();
        let store = TaskStore::open_in_workspace(dir.path()).unwrap();
        let mut first = DelegatedTask::new("agent-a", "assistant");
        first.state = LocalTaskState::Running;
        first.updated_at_ms = 3;
        store.save_task(&first).unwrap();
        store
            .append_event(&first.task_id, "created", Some(first.state), None, None)
            .unwrap();
        let mut second = DelegatedTask::new("agent-b", "assistant");
        second.state = LocalTaskState::Completed;
        second.updated_at_ms = 2;
        store.save_task(&second).unwrap();
        let mut third = DelegatedTask::new("agent-a", "assistant");
        third.state = LocalTaskState::Failed;
        third.updated_at_ms = 1;
        store.save_task(&third).unwrap();

        let (page, total) = store.list_tasks_page(1, 0, None, None, false).unwrap();
        assert_eq!(total, 3);
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].task_id, first.task_id);

        let (by_state, total) = store
            .list_tasks_page(10, 0, Some("completed"), None, false)
            .unwrap();
        assert_eq!(total, 1);
        assert_eq!(by_state[0].task_id, second.task_id);

        let (by_agent, total) = store
            .list_tasks_page(10, 0, None, Some("agent-a"), false)
            .unwrap();
        assert_eq!(total, 2);
        assert_eq!(by_agent.len(), 2);

        let (active, total) = store.list_tasks_page(10, 0, None, None, true).unwrap();
        assert_eq!(total, 1);
        assert_eq!(active[0].task_id, first.task_id);

        assert!(store.delete_task(&first.task_id).unwrap());
        assert!(store.get_task(&first.task_id).unwrap().is_none());
        assert!(store.list_events(&first.task_id, None).unwrap().is_empty());
        assert!(!store.delete_task(&first.task_id).unwrap());
    }

    #[test]
    fn caps_retained_events_per_task() {
        let dir = tempfile::tempdir().unwrap();
        let store = TaskStore::open_in_workspace(dir.path()).unwrap();
        let task = task();
        store.save_task(&task).unwrap();
        for index in 0..(MAX_EVENTS_PER_TASK + 5) {
            store
                .append_event(
                    &task.task_id,
                    "progress",
                    Some(LocalTaskState::Running),
                    Some(&format!("event-{index}")),
                    None,
                )
                .unwrap();
        }
        let events = store.list_events(&task.task_id, None).unwrap();
        assert_eq!(events.len(), MAX_EVENTS_PER_TASK);
        assert!(
            events
                .last()
                .and_then(|event| event.message.as_deref())
                .is_some_and(|message| message.ends_with("event-504"))
        );
        assert!(
            events
                .iter()
                .all(|event| event.message.as_deref() != Some("event-0"))
        );
    }

    #[test]
    fn claims_task_injections_once_and_cleans_on_delete() {
        let dir = tempfile::tempdir().unwrap();
        let store = TaskStore::open_in_workspace(dir.path()).unwrap();
        let task = task();
        store.save_task(&task).unwrap();
        assert!(
            store
                .claim_injection(&task.task_id, "session-state:completed")
                .unwrap()
        );
        assert!(
            !store
                .claim_injection(&task.task_id, "session-state:completed")
                .unwrap()
        );
        assert!(
            store
                .claim_injection(&task.task_id, "session-state:needs_input")
                .unwrap()
        );
        assert!(store.delete_task(&task.task_id).unwrap());
        assert!(
            store
                .claim_injection(&task.task_id, "session-state:completed")
                .unwrap()
        );
    }
}

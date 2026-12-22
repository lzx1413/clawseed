//! Background watcher for non-terminal delegated tasks.
//!
//! Watchers are deduplicated process-wide by `(task store path, local task id)`
//! so tools and gateway APIs can both call `ensure_task_watcher` without
//! duplicate event streams.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use futures_util::StreamExt;
use parking_lot::Mutex;

use crate::client::A2aClient;
use crate::store::{TaskEvent, TaskStore, apply_stream_event};
use crate::types::StreamResponse;
use clawseed_config::schema::A2aAgentConfig;

/// Callback invoked with the latest local task and appended event.
pub type TaskEventCallback = Arc<dyn Fn(&crate::task::DelegatedTask, &TaskEvent) + Send + Sync>;

static WATCHING: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
static CALLBACKS: OnceLock<Mutex<HashMap<PathBuf, TaskEventCallback>>> = OnceLock::new();

/// Register the callback used by watchers for a given task store path.
/// Gateway code uses this to broadcast `a2a_task_update` events.
pub fn register_event_callback(store_path: &Path, callback: TaskEventCallback) {
    CALLBACKS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .insert(store_path.to_path_buf(), callback);
}

fn notify(store: &TaskStore, local_task_id: &str, event: &TaskEvent) {
    let Some(local) = store.get_task(local_task_id).ok().flatten() else {
        return;
    };
    let callback = CALLBACKS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .get(store.path())
        .cloned();
    if let Some(callback) = callback {
        callback(&local, event);
    }
}

/// Spawn (or reuse) a background watcher for one local delegated task.
pub fn ensure_task_watcher(
    store: Arc<TaskStore>,
    client: Arc<A2aClient>,
    agent: A2aAgentConfig,
    local_task_id: String,
) {
    let key = format!("{}::{}", store.path().display(), local_task_id);
    let watching = WATCHING.get_or_init(|| Mutex::new(HashSet::new()));
    if !watching.lock().insert(key.clone()) {
        return;
    }
    tokio::spawn(async move {
        watch_task(&store, &client, &agent, &local_task_id).await;
        WATCHING
            .get_or_init(|| Mutex::new(HashSet::new()))
            .lock()
            .remove(&key);
    });
}

async fn watch_task(
    store: &TaskStore,
    client: &A2aClient,
    agent: &A2aAgentConfig,
    local_task_id: &str,
) {
    let mut consecutive_errors = 0u32;
    while let Some(local) = store.get_task(local_task_id).ok().flatten() {
        if local.state.is_terminal() {
            break;
        }
        let Some(remote_id) = local.remote_task_id.clone() else {
            // No remote task id yet; wait for the caller to bind one.
            tokio::time::sleep(Duration::from_millis(500)).await;
            continue;
        };
        let mut terminal_observed = false;
        let supports_streaming = client
            .discover(agent)
            .await
            .map(|card| card.capabilities.streaming)
            .unwrap_or(false);
        if supports_streaming
            && let Ok(mut events) = client.subscribe_to_task(agent, &remote_id).await
        {
            loop {
                match tokio::time::timeout(Duration::from_secs(5), events.next()).await {
                    Ok(Some(Ok(event))) => {
                        if apply_stream_event(store, local_task_id, &event)
                            .ok()
                            .flatten()
                            .is_some_and(|appended| {
                                notify(store, local_task_id, &appended);
                                appended.state.is_some_and(|state| state.is_terminal())
                            })
                        {
                            terminal_observed = true;
                            break;
                        }
                        if store
                            .get_task(local_task_id)
                            .ok()
                            .flatten()
                            .is_some_and(|task| task.state.is_terminal())
                        {
                            terminal_observed = true;
                            break;
                        }
                    }
                    Ok(Some(Err(_))) | Ok(None) => break,
                    Err(_) => break,
                }
            }
        }
        if terminal_observed {
            break;
        }
        match client.get_task(agent, &remote_id, None).await {
            Ok(task) => {
                consecutive_errors = 0;
                let event = StreamResponse {
                    task: Some(task),
                    ..StreamResponse::default()
                };
                if let Ok(Some(appended)) = apply_stream_event(store, local_task_id, &event) {
                    notify(store, local_task_id, &appended);
                }
                if store
                    .get_task(local_task_id)
                    .ok()
                    .flatten()
                    .is_some_and(|task| task.state.is_terminal())
                {
                    break;
                }
            }
            Err(error) => {
                consecutive_errors += 1;
                if consecutive_errors >= 10 {
                    if let Some(mut local) = store.get_task(local_task_id).ok().flatten()
                        && !local.state.is_terminal()
                    {
                        local.record_failure(format!("task watcher failed: {error}"));
                        let _ = store.save_task(&local);
                        if let Ok(event) = store.append_event(
                            local_task_id,
                            "failed",
                            Some(local.state),
                            Some(&error.to_string()),
                            Some(error.to_json()),
                        ) {
                            notify(store, local_task_id, &event);
                        }
                    }
                    break;
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

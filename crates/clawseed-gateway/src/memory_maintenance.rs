//! In-process maintenance for already persisted memories.
use chrono::{DateTime, TimeDelta, Utc};
use clawseed_api::memory_traits::{MaintenanceStats, Memory};
use std::io::ErrorKind;
use std::path::Path;

#[derive(serde::Deserialize, serde::Serialize, Default)]
struct ScheduleState {
    enabled_at: Option<DateTime<Utc>>,
    last_completed_at: Option<DateTime<Utc>>,
}

impl ScheduleState {
    fn read(workspace: &Path) -> anyhow::Result<Self> {
        match std::fs::read(workspace.join("memory/memory_maintenance_state.json")) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(err.into()),
        }
    }

    fn save(&self, workspace: &Path) -> anyhow::Result<()> {
        let dir = workspace.join("memory");
        std::fs::create_dir_all(&dir)?;
        let temp = tempfile::NamedTempFile::new_in(&dir)?;
        serde_json::to_writer(temp.as_file(), self)?;
        temp.persist(dir.join("memory_maintenance_state.json"))?;
        Ok(())
    }

    fn due(&self, now: DateTime<Utc>, days: u8) -> bool {
        self.last_completed_at
            .or(self.enabled_at)
            .is_some_and(|at| {
                now.signed_duration_since(at) >= TimeDelta::days(i64::from(days.clamp(1, 7)))
            })
    }
}

/// Called with the maintenance lock held when the settings switch is turned on.
pub(crate) fn record_enable(workspace: &Path) -> anyhow::Result<()> {
    let mut schedule = ScheduleState::read(workspace)?;
    schedule.enabled_at = Some(Utc::now());
    schedule.save(workspace)
}

async fn run_if_due(
    memory: &dyn Memory,
    workspace: &Path,
    days: u8,
) -> anyhow::Result<Option<MaintenanceStats>> {
    let mut schedule = ScheduleState::read(workspace)?;
    let now = Utc::now();
    if schedule.enabled_at.is_none() && schedule.last_completed_at.is_none() {
        // The config may already be enabled at first launch or after an upgrade.
        schedule.enabled_at = Some(now);
        schedule.save(workspace)?;
    }
    if !schedule.due(now, days) {
        return Ok(None);
    }
    complete(memory, workspace, schedule).await.map(Some)
}

async fn complete(
    memory: &dyn Memory,
    workspace: &Path,
    mut schedule: ScheduleState,
) -> anyhow::Result<MaintenanceStats> {
    let stats = memory.organize().await?;
    schedule.last_completed_at = Some(Utc::now());
    schedule.save(workspace)?;
    Ok(stats)
}

pub(crate) async fn run_manual(state: &crate::AppState) -> anyhow::Result<MaintenanceStats> {
    let lock = state.maintenance_lock.clone();
    let memory = state.mem.clone();
    let workspace = state.config.lock().workspace_dir.clone();
    // Finish recording the run even when the settings screen closes its HTTP request.
    tokio::spawn(async move {
        let _guard = lock.lock().await;
        let schedule = ScheduleState::read(&workspace)?;
        complete(memory.as_ref(), &workspace, schedule).await
    })
    .await?
}

pub(crate) fn spawn_scheduler(state: &crate::AppState) {
    let memory = state.mem.clone();
    let config = state.config.clone();
    let lock = state.maintenance_lock.clone();
    let mut shutdown = state.shutdown_tx.subscribe();
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(60));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = shutdown.changed() => break,
                _ = ticker.tick() => {}
            }
            if !config.lock().memory.auto_organize {
                continue;
            }
            let _guard = lock.lock().await;
            let settings = {
                let cfg = config.lock();
                cfg.memory
                    .auto_organize
                    .then(|| (cfg.workspace_dir.clone(), cfg.memory.organize_interval_days))
            };
            if let Some((workspace, days)) = settings {
                match run_if_due(memory.as_ref(), &workspace, days).await {
                    Ok(Some(stats)) => tracing::info!(
                        inspected = stats.inspected,
                        removed = stats.removed_duplicates,
                        "memory maintenance complete"
                    ),
                    Ok(None) => {}
                    Err(error) => tracing::warn!(%error, "memory maintenance failed"),
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use clawseed_api::memory_traits::MemoryCategory;
    use clawseed_memory::sqlite::SqliteMemory;

    #[tokio::test]
    async fn first_enable_waits_and_manual_completion_resets_the_due_date() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let workspace = dir.path();
        let mem = SqliteMemory::new(workspace)?;
        mem.store("db", "SQLite", MemoryCategory::Core, None)
            .await?;
        assert!(run_if_due(&mem, workspace, 7).await?.is_none());
        let mut state = ScheduleState::read(workspace)?;
        let start = state.enabled_at.unwrap();
        assert!(!state.due(start + TimeDelta::days(7) - TimeDelta::seconds(1), 7));
        assert!(state.due(start + TimeDelta::days(7), 7));
        state.enabled_at = Some(start - TimeDelta::days(8));
        assert_eq!(complete(&mem, workspace, state).await?.inspected, 1);
        assert!(run_if_due(&mem, workspace, 7).await?.is_none());
        // Existing state files contain only last_completed_at; shortening the
        // interval makes overdue work eligible exactly once on the next tick.
        let path = workspace.join("memory/memory_maintenance_state.json");
        std::fs::write(
            path,
            serde_json::json!({"last_completed_at": start - TimeDelta::days(2)}).to_string(),
        )?;
        assert!(run_if_due(&mem, workspace, 7).await?.is_none());
        assert!(run_if_due(&mem, workspace, 1).await?.is_some());
        assert!(run_if_due(&mem, workspace, 1).await?.is_none());
        Ok(())
    }
}

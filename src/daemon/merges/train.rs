use super::*;
use crate::merge::QueueItem;
use std::collections::HashSet;
use std::path::Path;
use std::sync::{LazyLock, Mutex};
use tokio::task::JoinHandle;

/// Train directories whose cleanup failure is already in the log.
static REPORTED: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Default::default);

#[cfg(test)]
static LOGGED: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn log(line: String) {
    #[cfg(test)]
    LOGGED.lock().unwrap().push(line.clone());
    eprintln!("{line}");
}

/// Log lines written about `path`, for tests.
#[cfg(test)]
pub(super) fn logged(path: &Path) -> usize {
    let path = path.display().to_string();
    LOGGED
        .lock()
        .unwrap()
        .iter()
        .filter(|line| line.contains(&path))
        .count()
}

/// Removes the train worktree at `path`, including a leftover directory git
/// no longer lists. A failure is logged once per path and never returned:
/// the caller skips the slot and the queue carries on.
async fn clear(app: &Shared, path: &Path) -> bool {
    match remove(app, path).await {
        Ok(()) => true,
        Err(error) => {
            if REPORTED.lock().unwrap().insert(path.to_owned()) {
                log(format!(
                    "treadle: merge train: cannot clear {}: {error:#}",
                    path.display()
                ));
            }
            false
        }
    }
}

async fn remove(app: &Shared, path: &Path) -> Result<()> {
    let shown = path.display().to_string();
    let Err(refused) = git::run_git(&app.repo, &["worktree", "remove", "--force", &shown]).await
    else {
        return Ok(());
    };
    git::run_git(&app.repo, &["worktree", "prune"]).await?;
    if !path.exists() {
        return Ok(());
    }
    ensure!(
        path.parent() == Some(app.dot.join("merges").as_path())
            && path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("train-")),
        "{shown} is not a train directory under .treadle/merges"
    );
    // Still listed after the prune: git refused a real worktree; keep it.
    if registered(app, path).await? {
        return Err(refused);
    }
    std::fs::remove_dir_all(path)?;
    log(format!(
        "treadle: merge train: removed unregistered {shown}"
    ));
    Ok(())
}

async fn registered(app: &Shared, path: &Path) -> Result<bool> {
    let wanted = std::fs::canonicalize(path)?;
    let listed = git::run_git(&app.repo, &["worktree", "list", "--porcelain"]).await?;
    Ok(listed
        .lines()
        .filter_map(|line| line.strip_prefix("worktree "))
        .any(|listed| {
            let listed = Path::new(listed);
            std::fs::canonicalize(listed).unwrap_or_else(|_| listed.to_owned()) == wanted
        }))
}

pub(super) struct Proof {
    pub commands: Vec<String>,
    pub report: merge::CheckReport,
}

struct Slot {
    task: String,
    tip: String,
    path: PathBuf,
    worker: JoinHandle<Result<Proof>>,
}

#[derive(Default)]
pub(super) struct Train {
    slots: Vec<Slot>,
}

impl Drop for Train {
    fn drop(&mut self) {
        for slot in &self.slots {
            slot.worker.abort();
        }
    }
}

impl Train {
    pub async fn start(&mut self, app: &Shared, queued: &[QueueItem]) -> Result<()> {
        let config = app.reload_config();
        let limit = config.checks.max_parallel.max(1);
        if limit == 1 || queued.len() < 2 {
            return Ok(());
        }
        let first = app
            .task(&queued[0].task)
            .map_err(|error| anyhow::anyhow!(error.1))?;
        let branch = base(app, &first)?;
        let mut prefix = git::run_git(&app.repo, &["rev-parse", &branch]).await?;
        // Train directories that could not be cleared on this turn.
        let mut blocked = Vec::new();
        for (index, item) in queued.iter().take(limit).enumerate() {
            let task = app
                .task(&item.task)
                .map_err(|error| anyhow::anyhow!(error.1))?;
            if item.waiting_resolution
                || task
                    .merge
                    .as_ref()
                    .is_some_and(|record| record.held || record.main_failure.is_some())
                || base(app, &task)? != branch
                || !blockers(app, &task, true)
                    .await
                    .unwrap_or_else(|error| {
                        let _ = queue::item_error(app, &task, &error);
                        vec![error.to_string()]
                    })
                    .is_empty()
                || !queue::overlap_blockers(app, &task)
                    .await
                    .unwrap_or_else(|error| {
                        let _ = queue::item_error(app, &task, &error);
                        vec![error.to_string()]
                    })
                    .is_empty()
            {
                break;
            }
            let tip = git::head_sha(task.worktree.as_deref().unwrap()).await?;
            // Detached commits describe the prefix, but never enter a task or base branch.
            let merged =
                git::git_output(&app.repo, &["merge-tree", "--write-tree", &prefix, &tip]).await?;
            if !merged.status.success() {
                // Its normal turn owns conflict resolution, never the speculative slot.
                break;
            }
            let tree = String::from_utf8(merged.stdout)?
                .lines()
                .next()
                .unwrap_or_default()
                .to_owned();
            prefix = git::run_git(
                &app.repo,
                &[
                    "commit-tree",
                    &tree,
                    "-p",
                    &prefix,
                    "-p",
                    &tip,
                    "-m",
                    "Treadle speculative prefix",
                ],
            )
            .await?;
            if index == 0 {
                continue;
            }
            if self.slots.iter().any(|slot| slot.task == task.id) {
                continue;
            }
            let Some(path) = (1..=limit)
                .map(|number| app.dot.join("merges").join(format!("train-{number}")))
                .find(|path| {
                    !blocked.contains(path) && !self.slots.iter().any(|slot| &slot.path == path)
                })
            else {
                break;
            };
            std::fs::create_dir_all(path.parent().unwrap())?;
            if path.exists() && !clear(app, &path).await {
                // Its normal turn checks this item; only the slot is skipped.
                blocked.push(path);
                continue;
            }
            git::run_git(
                &app.repo,
                &[
                    "worktree",
                    "add",
                    "--force",
                    "--detach",
                    &path.display().to_string(),
                    &prefix,
                ],
            )
            .await?;
            let mut speculative = task.clone();
            speculative.worktree = Some(path.clone());
            let commands = merge::commands(&path, &branch, &config.merge, false).await?;
            update(app, &task.id, |record| {
                record.state = MergeState::Running;
                record.stage = format!("train-check:{index}");
                record.error = None;
            })?;
            let worker_app = app.clone();
            let check_config = config.merge.clone();
            let worker = tokio::spawn(async move {
                let _check = worker_app.check_lock(&speculative.id).lock_owned().await;
                let slot = check_slot(
                    &worker_app,
                    &speculative.id,
                    crate::workspace_status::CheckKind::Train,
                )
                .await?;
                let report = check_in_worktree(
                    &worker_app,
                    &speculative,
                    &check_config,
                    &commands,
                    slot.path(),
                    crate::workspace_status::CheckKind::Train,
                    false,
                )
                .await?;
                Ok(Proof { commands, report })
            });
            self.slots.push(Slot {
                task: task.id,
                tip,
                path,
                worker,
            });
        }
        Ok(())
    }

    pub async fn take(&mut self, app: &Shared, task: &TaskRecord) -> Result<Option<Proof>> {
        let Some(index) = self.slots.iter().position(|slot| slot.task == task.id) else {
            return Ok(None);
        };
        let result = (&mut self.slots[index].worker).await;
        let slot = self.slots.remove(index);
        clear(app, &slot.path).await;
        if git::head_sha(task.worktree.as_deref().unwrap()).await? != slot.tip {
            return Ok(None);
        }
        // A slot failure must not prevent the normal turn (including Stop/hold handling).
        Ok(result.ok().and_then(Result::ok))
    }

    pub async fn discard(&mut self, app: &Shared) -> Result<()> {
        for slot in &self.slots {
            slot.worker.abort();
        }
        while let Some(slot) = self.slots.pop() {
            let _ = slot.worker.await;
            clear(app, &slot.path).await;
            update(app, &slot.task, |record| {
                if record.stage.starts_with("train-check:")
                    && !record.held
                    && !record.cancel_requested
                {
                    record.state = MergeState::Queued;
                    record.stage = "waiting".into();
                    record.error = None;
                }
            })?;
        }
        Ok(())
    }
}

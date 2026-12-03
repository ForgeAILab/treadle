use super::*;
use anyhow::Context;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Instant;

struct Commit {
    task: Option<String>,
}

async fn ancestor(repo: &Path, commit: &str, base: &str) -> Result<bool> {
    let output = git::git_output(repo, &["merge-base", "--is-ancestor", commit, base]).await?;
    Ok(output.status.success())
}

// Match the review pin's integration rule without changing any review round.
async fn commits(
    repo: &Path,
    base: &str,
    branch: &str,
    base_head: &str,
    tip: &str,
) -> Result<Vec<Commit>> {
    #[cfg(test)]
    if repo.join(".wait-for-ancestry").exists() {
        git::git_output_timeout(
            repo,
            &["-c", "alias.ancestry=!touch .ancestry-started; while [ ! -e .ancestry-release ]; do sleep 0.01; done", "ancestry"],
            crate::test_wait::LIMIT,
        ).await?;
    }
    let log = git::run_git(
        repo,
        &[
            "log",
            "--first-parent",
            "--format=%P%x1f%T%x1f%s%x1f%(trailers:key=Treadle-Task,valueonly,separator=,)",
            &format!("{base_head}..{tip}"),
        ],
    )
    .await?;
    let mut commits = Vec::new();
    for line in log.lines().filter(|line| !line.is_empty()) {
        let mut fields = line.splitn(4, '\x1f');
        let parents = fields.next().context("missing merge parents")?;
        let tree = fields.next().context("missing merge tree")?;
        let subject = fields.next().context("missing merge subject")?;
        let task = fields
            .next()
            .filter(|task| !task.is_empty())
            .map(str::to_owned);
        if subject == format!("Merge {base} into {branch} (treadle)") {
            let parents: Vec<_> = parents.split(' ').collect();
            if let [ours, theirs] = parents[..]
                && ancestor(repo, theirs, base_head).await?
            {
                let merged =
                    git::git_output(repo, &["merge-tree", "--write-tree", ours, theirs]).await?;
                if merged.status.success()
                    && String::from_utf8_lossy(&merged.stdout).lines().next() == Some(tree)
                {
                    continue;
                }
            }
        }
        commits.push(Commit { task });
    }
    Ok(commits)
}

pub(super) async fn has_new_commits(app: &App, task: &TaskRecord) -> Result<bool> {
    let base = base(app, task)?;
    let branch = task.branch.as_deref().context("task has no branch")?;
    let base_head = git::run_git(&app.repo, &["rev-parse", &format!("refs/heads/{base}")]).await?;
    let tip = git::run_git(&app.repo, &["rev-parse", &format!("refs/heads/{branch}")]).await?;
    Ok(!commits(&app.repo, &base, branch, &base_head, &tip)
        .await?
        .is_empty())
}

#[derive(Clone, PartialEq, Eq)]
struct Pin {
    task: String,
    head: String,
}

#[derive(Clone, PartialEq, Eq)]
struct Input {
    repo: PathBuf,
    host: String,
    base: String,
    branch: String,
    base_head: String,
    tip: String,
    pins: Vec<Pin>,
}

impl Input {
    fn capture(app: &App, host: &TaskRecord) -> Result<Option<Self>> {
        if !app.has_git() {
            return Ok(None);
        }
        let owner = host
            .workspace
            .as_deref()
            .map(|id| app.task(id))
            .transpose()
            .map_err(|error| anyhow::anyhow!(error.1))?;
        let host = owner.as_ref().unwrap_or(host);
        let pins: Vec<_> = members(app, host)
            .into_iter()
            .filter_map(|member| {
                if member.review_of.is_some() || member.merge_of.is_some() {
                    return None;
                }
                Some(Pin {
                    task: member.id,
                    head: member.review.as_ref()?.pin.head.clone()?,
                })
            })
            .collect();
        if pins.is_empty() {
            return Ok(None);
        }
        let base = base(app, host)?;
        let branch = host.branch.clone().context("task has no branch")?;
        let base_head = git::local_object_id(&app.repo, &format!("refs/heads/{base}"))
            .with_context(|| format!("cannot resolve base branch {base}"))?;
        let tip = git::local_object_id(&app.repo, &format!("refs/heads/{branch}"))
            .with_context(|| format!("cannot resolve task branch {branch}"))?;
        Ok(Some(Self {
            repo: app.repo.clone(),
            host: host.id.clone(),
            base,
            branch,
            base_head,
            tip,
            pins,
        }))
    }
}

struct Facts {
    input: Input,
    ready: tokio::sync::OnceCell<HashSet<String>>,
    scheduled: AtomicBool,
    published: AtomicBool,
    had_landed: bool,
    error: Mutex<Option<String>>,
    created: Instant,
}

static FACTS: LazyLock<Mutex<HashMap<(PathBuf, String), Arc<Facts>>>> =
    LazyLock::new(Default::default);
static QUERIES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);

fn facts(input: Input) -> Arc<Facts> {
    let key = (input.repo.clone(), input.host.clone());
    let mut cache = FACTS.lock().unwrap();
    if let Some(existing) = cache.get(&key)
        && existing.input == input
    {
        return existing.clone();
    }
    let had_landed = cache.get(&key).is_some_and(|entry| {
        entry
            .ready
            .get()
            .map_or(entry.had_landed, |landed| !landed.is_empty())
    });
    if cache.len() >= 4096
        && let Some(oldest) = cache
            .iter()
            .filter(|(_, entry)| !entry.scheduled.load(Ordering::Acquire))
            .min_by_key(|(_, entry)| entry.created)
            .map(|(key, _)| key.clone())
    {
        cache.remove(&oldest);
    }
    let value = Arc::new(Facts {
        input,
        ready: tokio::sync::OnceCell::new(),
        scheduled: AtomicBool::new(false),
        published: AtomicBool::new(false),
        had_landed,
        error: Mutex::new(None),
        created: Instant::now(),
    });
    cache.insert(key, value.clone());
    value
}

impl Facts {
    async fn resolve(&self) -> Result<&HashSet<String>> {
        self.ready
            .get_or_try_init(|| async {
                let _permit = QUERIES
                    .acquire()
                    .await
                    .context("ancestry query pool closed")?;
                let result = self.compute().await;
                *self.error.lock().unwrap() =
                    result.as_ref().err().map(|error| format!("{error:#}"));
                result
            })
            .await
    }

    async fn compute(&self) -> Result<HashSet<String>> {
        let input = &self.input;
        let commits = commits(
            &input.repo,
            &input.base,
            &input.branch,
            &input.base_head,
            &input.tip,
        )
        .await?;
        let mut landed = HashSet::new();
        for pin in &input.pins {
            if commits.iter().any(|commit| {
                commit
                    .task
                    .as_deref()
                    .map_or(pin.task == input.host, |task| task == pin.task)
            }) {
                continue;
            }
            if ancestor(&input.repo, &pin.head, &input.base_head).await? {
                landed.insert(pin.task.clone());
            }
        }
        Ok(landed)
    }

    fn schedule(self: &Arc<Self>, app: &Shared) {
        if self.ready.get().is_some() || app.shutting_down.load(Ordering::Acquire) {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if self.scheduled.swap(true, Ordering::AcqRel) {
            return;
        }
        struct Scheduled(Arc<Facts>);
        impl Drop for Scheduled {
            fn drop(&mut self) {
                self.0.scheduled.store(false, Ordering::Release);
            }
        }
        let scheduled = Scheduled(self.clone());
        #[cfg(test)]
        let fixture = app._test_dir.clone();
        let app = Arc::downgrade(app);
        runtime.spawn(async move {
            #[cfg(test)]
            let _fixture = fixture;
            let scheduled = scheduled;
            if app
                .upgrade()
                .is_some_and(|app| !app.shutting_down.load(Ordering::Acquire))
                && let Ok(landed) = scheduled.0.resolve().await
                && let Some(app) = app.upgrade()
            {
                if !app.shutting_down.load(Ordering::Acquire) {
                    scheduled.0.publish(&app, landed);
                }
            }
        });
    }

    fn publish(&self, app: &App, landed: &HashSet<String>) {
        if !self.published.swap(true, Ordering::AcqRel) && (self.had_landed || !landed.is_empty()) {
            app.board_revision.fetch_add(1, Ordering::SeqCst);
            app.settled_revision.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn members(&self, landed: &HashSet<String>) -> Vec<String> {
        self.input
            .pins
            .iter()
            .filter(|pin| landed.contains(&pin.task))
            .map(|pin| pin.task.clone())
            .collect()
    }
}

// Synchronous projections only read completed facts. They never wait for git,
// including when a caller holds the board-cache lock.
pub(super) fn cached_members(app: &App, task: &TaskRecord) -> Result<Option<Vec<String>>> {
    let Some(input) = Input::capture(app, task)? else {
        return Ok(Some(Vec::new()));
    };
    let facts = FACTS
        .lock()
        .unwrap()
        .get(&(input.repo.clone(), input.host.clone()))
        .filter(|facts| facts.input == input)
        .cloned();
    let Some(facts) = facts else {
        return Ok(None);
    };
    if let Some(landed) = facts.ready.get() {
        return Ok(Some(facts.members(landed)));
    }
    let error = facts.error.lock().unwrap().clone();
    match error {
        Some(error) => Err(anyhow::anyhow!(error)),
        None => Ok(None),
    }
}

pub(super) fn schedule_views(app: &Shared) {
    if app.shutting_down.load(Ordering::Acquire) {
        return;
    }
    let hosts: Vec<_> = app
        .store
        .lock()
        .unwrap()
        .tasks
        .iter()
        .filter(|task| task.workspace.is_none())
        .cloned()
        .collect();
    for host in hosts {
        if let Ok(Some(input)) = Input::capture(app, &host) {
            facts(input).schedule(app);
        }
    }
}

pub(in crate::daemon) fn landed(app: &App, member: &TaskRecord) -> bool {
    if member.review_of.is_some()
        || member.merge_of.is_some()
        || member
            .review
            .as_ref()
            .is_none_or(|round| round.pin.head.is_none())
    {
        return false;
    }
    let host = match member.workspace.as_deref() {
        Some(id) => match app.task(id) {
            Ok(host) => host,
            Err(_) => return false,
        },
        None => member.clone(),
    };
    cached_members(app, &host)
        .ok()
        .flatten()
        .is_some_and(|landed| landed.contains(&member.id))
}

pub(super) async fn landed_members(app: &App, task: &TaskRecord) -> Result<Vec<String>> {
    let Some(input) = Input::capture(app, task)? else {
        return Ok(Vec::new());
    };
    let facts = facts(input);
    let landed = facts.resolve().await?;
    facts.publish(app, landed);
    Ok(facts.members(landed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::test_support::{TestDir, git_workspace};

    async fn pinned_guest(app: &Shared) -> TaskRecord {
        let mut guest = app.task("t1").unwrap();
        let head = git::head_sha(guest.worktree.as_ref().unwrap())
            .await
            .unwrap();
        guest.id = "guest".into();
        guest.workspace = Some("t1".into());
        guest.review = Some(crate::review::Review {
            reviewer: "reviewer".into(),
            state: crate::review::ReviewState::Passed,
            summary: None,
            at_steps: 0,
            requested_at: 1,
            finished_at: Some(2),
            pin: crate::review::Pin {
                head: Some(head),
                ..Default::default()
            },
            criteria: Vec::new(),
            visual: None,
        });
        app.store.lock().unwrap().tasks.push(guest.clone());
        guest
    }

    #[tokio::test]
    async fn synchronous_views_and_readiness_never_start_or_wait_for_git() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let guest = pinned_guest(&app).await;
        let before = git::git_calls(&app.repo);
        let _ = app.state_view();
        let _ = readiness(&app, &app.task("t1").unwrap(), true);
        assert_eq!(git::git_calls(&app.repo), before);
        assert!(!landed(&app, &guest));

        let host = app.task("t1").unwrap();
        landed_members(&app, &host).await.unwrap();
        git::run_git(
            &app.repo,
            &["merge", "--ff-only", host.branch.as_deref().unwrap()],
        )
        .await
        .unwrap();
        let before = git::git_calls(&app.repo);
        let _ = app.state_view();
        assert_eq!(
            git::git_calls(&app.repo),
            before,
            "changed refs must invalidate facts without synchronous git"
        );
        assert!(
            !landed(&app, &guest),
            "an unverified cache miss is not a landed result"
        );
        assert!(
            landed_members(&app, &host)
                .await
                .unwrap()
                .contains(&guest.id)
        );
        let before = git::git_calls(&app.repo);
        assert!(landed(&app, &guest));
        let _ = app.state_view();
        let _ = readiness(&app, &host, true);
        assert_eq!(git::git_calls(&app.repo), before);
    }

    #[tokio::test]
    async fn api_state_answers_while_ancestry_git_is_waiting() {
        const STATE_RESPONSE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(1);
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        pinned_guest(&app).await;
        std::fs::write(app.repo.join(".wait-for-ancestry"), "").unwrap();
        let worker = app.clone();
        let query =
            tokio::spawn(async move { landed_members(&worker, &worker.task("t1").unwrap()).await });
        crate::test_wait::timeout(async {
            while !app.repo.join(".ancestry-started").exists() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        // test-wait: state must answer within one second while the git child remains blocked.
        let response = tokio::time::timeout(
            STATE_RESPONSE_TIMEOUT,
            crate::daemon::views::get_state_conditional(
                State(app.clone()),
                axum::http::HeaderMap::new(),
            ),
        )
        .await;
        std::fs::write(app.repo.join(".ancestry-release"), "").unwrap();
        query.await.unwrap().unwrap();
        assert_eq!(
            response.expect("state waited for git").unwrap().status(),
            axum::http::StatusCode::OK
        );
    }

    #[tokio::test]
    async fn published_facts_refresh_cached_settled_rows_without_editing_records() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let guest = pinned_guest(&app).await;
        let host = app.task("t1").unwrap();
        git::run_git(
            &app.repo,
            &["merge", "--ff-only", host.branch.as_deref().unwrap()],
        )
        .await
        .unwrap();
        app.with_task(&guest.id, |task| {
            task.settled = true;
            Ok(())
        })
        .unwrap();
        let records = serde_json::to_value(&app.store.lock().unwrap().tasks).unwrap();
        let first = crate::daemon::views::get_state_conditional(
            State(app.clone()),
            axum::http::HeaderMap::new(),
        )
        .await
        .unwrap();
        let tag = first.headers()[axum::http::header::ETAG].clone();
        let body = axum::body::to_bytes(first.into_body(), usize::MAX)
            .await
            .unwrap();
        let first: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let row = first["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == guest.id)
            .unwrap();
        assert_ne!(row["workspace_status"]["merge"]["key"], "merged");

        landed_members(&app, &host).await.unwrap();
        assert_eq!(
            serde_json::to_value(&app.store.lock().unwrap().tasks).unwrap(),
            records
        );
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(axum::http::header::IF_NONE_MATCH, tag);
        let second = crate::daemon::views::get_state_conditional(State(app.clone()), headers)
            .await
            .unwrap();
        assert_eq!(second.status(), axum::http::StatusCode::OK);
        let body = axum::body::to_bytes(second.into_body(), usize::MAX)
            .await
            .unwrap();
        let second: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let row = second["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == guest.id)
            .unwrap();
        assert_eq!(row["workspace_status"]["merge"]["key"], "merged");
    }
}

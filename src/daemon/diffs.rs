use super::{ApiError, App, ROOT, Shared};
use crate::git;
use crate::model::{DiffStat, DiffView, TaskRecord};
#[cfg(test)]
use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::http::{HeaderMap, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use std::collections::{HashMap, HashSet, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

#[derive(Default)]
pub(super) struct Cache(
    Mutex<HashMap<String, Arc<tokio::sync::Mutex<Option<Cached>>>>>,
    /// The stat `refresh_diffs` last computed for each task and what it depended on.
    Mutex<HashMap<String, Refreshed>>,
);

struct Refreshed {
    key: RefreshKey,
    stat: DiffStat,
}

#[derive(PartialEq, Eq)]
struct RefreshKey {
    tree: TreeState,
    base: String,
    owns: Vec<String>,
    shares: Vec<String>,
}

/// Read from `.git` and file metadata only, so checking it spawns no Git.
#[derive(PartialEq, Eq)]
struct TreeState {
    head: String,
    index: Option<SystemTime>,
    /// Newest change among the worktree's directories and non-ignored files.
    worktree: Option<SystemTime>,
}

struct Cached {
    source: Vec<u8>,
    fingerprint: Option<git::DiffFingerprint>,
    view: DiffView,
    body: Bytes,
    etag: String,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct ConflictHunk {
    line: u32,
    end_line: u32,
    patch: String,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct FileConflict {
    path: String,
    // None denotes the base branch; peer identities are resolved by the client.
    with: Option<String>,
    hunks: Vec<ConflictHunk>,
}

#[derive(Debug)]
struct Hunk {
    old: u32,
    count: u32,
    new: u32,
    added: u32,
    patch: String,
}

fn hunks(patch: &str) -> Vec<Hunk> {
    let mut hunks: Vec<Hunk> = Vec::new();
    for line in patch.split_inclusive('\n') {
        if line.starts_with("@@ ") {
            let mut fields = line.split_whitespace().skip(1);
            let range = |text: &str| -> Option<(u32, u32)> {
                let (start, count) = text[1..].split_once(',').unwrap_or((&text[1..], "1"));
                Some((start.parse().ok()?, count.parse().ok()?))
            };
            if let (Some((old, count)), Some((new, added))) =
                (fields.next().and_then(range), fields.next().and_then(range))
            {
                hunks.push(Hunk {
                    old,
                    count,
                    new,
                    added,
                    patch: line.into(),
                });
            }
        } else if let Some(hunk) = hunks.last_mut() {
            hunk.patch.push_str(line);
        }
    }
    hunks
}

fn intersect(a: &Hunk, b: &Hunk) -> bool {
    // Git combines adjacent edits into one conflict region too. Insertions
    // occupy the boundary immediately before or after a modified source line.
    match (a.count, b.count) {
        (0, 0) => a.old == b.old,
        (0, _) => a.old.saturating_add(1) >= b.old && a.old < b.old.saturating_add(b.count),
        (_, 0) => b.old.saturating_add(1) >= a.old && b.old < a.old.saturating_add(a.count),
        _ => a.old <= b.old.saturating_add(b.count) && b.old <= a.old.saturating_add(a.count),
    }
}

async fn path_patch(path: &std::path::Path, base: &str, tip: Option<&str>, file: &str) -> String {
    let mut args = vec![
        "--literal-pathspecs",
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
        "--unified=0",
        base,
    ];
    args.extend(tip);
    args.extend(["--", file]);
    git::run_git(path, &args).await.unwrap_or_default()
}

async fn conflict_details(app: &Shared, task: &TaskRecord) -> Vec<FileConflict> {
    let Some(worktree) = task.worktree.as_deref().filter(|path| path.exists()) else {
        return Vec::new();
    };
    if task.settled {
        return Vec::new();
    }
    let mut sides: Vec<(Option<String>, PathBuf, Option<String>, Vec<String>)> = Vec::new();
    if task
        .merge
        .as_ref()
        .is_some_and(|record| record.state == crate::merge::State::Conflicts)
    {
        let base = task.base_branch.as_deref().unwrap_or("main");
        if let Ok(tip) =
            git::run_git(&app.repo, &["rev-parse", &format!("refs/heads/{base}")]).await
        {
            if let Ok(output) = git::git_output(
                &app.repo,
                &[
                    "merge-tree",
                    "--write-tree",
                    "--name-only",
                    "-z",
                    "--messages",
                    &tip,
                    task.branch.as_deref().unwrap_or("HEAD"),
                ],
            )
            .await
            {
                let mut paths = if output.status.code() == Some(1) {
                    String::from_utf8_lossy(&output.stdout)
                        .split('\0')
                        .skip(1)
                        .take_while(|path| !path.is_empty())
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                } else {
                    Vec::new()
                };
                // An in-progress resolve has authoritative unmerged index entries too.
                if let Ok(output) =
                    git::git_output(worktree, &["diff", "--name-only", "--diff-filter=U", "-z"])
                        .await
                {
                    paths.extend(
                        String::from_utf8_lossy(&output.stdout)
                            .split('\0')
                            .filter(|path| !path.is_empty())
                            .map(str::to_owned),
                    );
                }
                paths.sort();
                paths.dedup();
                sides.push((None, app.repo.clone(), Some(tip), paths));
            }
        }
    }
    let status = super::workspace_status::workspace_status(app, task);
    for context in status
        .context
        .iter()
        .filter(|context| context.conflict && !context.ignored)
    {
        let Some(peer) = context.peer.as_deref().and_then(|id| app.task(id).ok()) else {
            continue;
        };
        let Some(path) = peer.worktree.filter(|path| path.exists()) else {
            continue;
        };
        // Context paths can include clean files from a pair with one real conflict.
        let observations = app
            .collisions
            .observations(&task.id, crate::model::now_ms());
        let paths = observations
            .iter()
            .find(|observation| observation.peer.id == peer.id)
            .map(|observation| {
                observation
                    .own
                    .iter()
                    .filter(|place| {
                        matches!(
                            place.risk,
                            crate::collisions::detect::Risk::Hunks
                                | crate::collisions::detect::Risk::MergeTree
                        )
                    })
                    .map(|place| place.path.clone())
                    .collect()
            })
            .unwrap_or_else(|| context.paths.clone());
        sides.push((Some(peer.id), path, None, paths));
    }
    let mut conflicts = Vec::new();
    for (with, other_path, tip, paths) in sides {
        let other_head = match &tip {
            Some(tip) => tip.clone(),
            None => match git::head_sha(&other_path).await {
                Ok(head) => head,
                Err(_) => continue,
            },
        };
        let Ok(base) = git::run_git(worktree, &["merge-base", "HEAD", &other_head]).await else {
            continue;
        };
        for path in paths {
            if !crate::path_ownership::allowed(task, &path) {
                continue;
            }
            let own = hunks(&path_patch(worktree, &base, None, &path).await);
            let other = hunks(&path_patch(&other_path, &base, tip.as_deref(), &path).await);
            let mut detail = Vec::new();
            for own in &own {
                let patch = other
                    .iter()
                    .filter(|other| intersect(own, other))
                    .map(|other| other.patch.as_str())
                    .collect::<String>();
                if !patch.is_empty() {
                    detail.push(ConflictHunk {
                        line: own.new.max(1),
                        end_line: own.new.saturating_add(own.added.saturating_sub(1)).max(1),
                        patch,
                    });
                }
            }
            // Binary, rename and delete conflicts can have no common text hunk.
            conflicts.push(FileConflict {
                path,
                with: with.clone(),
                hunks: detail,
            });
        }
    }
    conflicts.sort_by(|a, b| (&a.path, &a.with).cmp(&(&b.path, &b.with)));
    conflicts.dedup_by(|a, b| a.path == b.path && a.with == b.with);
    conflicts
}

impl Cached {
    fn response(&self, headers: &HeaderMap) -> Response {
        let matched = headers.get_all(header::IF_NONE_MATCH).iter().any(|value| {
            value.to_str().is_ok_and(|value| {
                value.split(',').any(|tag| {
                    let tag = tag.trim().strip_prefix("W/").unwrap_or(tag.trim());
                    tag == self.etag || tag == "*"
                })
            })
        });
        let mut response = if matched {
            StatusCode::NOT_MODIFIED.into_response()
        } else {
            (
                [(header::CONTENT_TYPE, "application/json")],
                self.body.clone(),
            )
                .into_response()
        };
        response
            .headers_mut()
            .insert(header::ETAG, self.etag.parse().unwrap());
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, "private, no-cache".parse().unwrap());
        response
    }
}

#[derive(Default, serde::Deserialize)]
pub(super) struct Options {
    #[serde(default)]
    all: bool,
}

pub(super) async fn get_diff_options(
    app: State<Shared>,
    id: UrlPath<String>,
    Query(options): Query<Options>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    if !app.0.has_git() {
        return folder_diff(app.0, id.0, options.all).await;
    }
    if options.all {
        get_diff_impl(app, id, headers, true).await
    } else {
        get_diff(app, id, headers).await
    }
}

pub(super) async fn get_diff(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    if !app.has_git() {
        return folder_diff(app, id, false).await;
    }
    get_diff_impl(State(app), UrlPath(id), headers, false).await
}

async fn folder_diff(app: Shared, id: String, all: bool) -> Result<Response, ApiError> {
    let task = app.task(&id)?;
    let repo = app.repo.clone();
    let view =
        tokio::task::spawn_blocking(move || super::folder_workspaces::read(&repo, &task, all))
            .await
            .map_err(anyhow::Error::from)??;
    app.diffs.lock().unwrap().insert(id, view.stat);
    Ok(axum::Json(view).into_response())
}

async fn get_diff_impl(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    headers: HeaderMap,
    all: bool,
) -> Result<Response, ApiError> {
    if id.is_empty() {
        return Err(super::not_found("task"));
    }
    if id != ROOT
        && !app
            .store
            .lock()
            .unwrap()
            .tasks
            .iter()
            .any(|task| task.id == id)
    {
        if let Some(body) = super::archive::blob(
            &app.dot,
            &id,
            "diff",
            if all { "@diff-all" } else { "@diff" },
        )? {
            let view = serde_json::from_slice(&body).map_err(anyhow::Error::from)?;
            let mut hash = DefaultHasher::new();
            body.hash(&mut hash);
            return Ok(Cached {
                source: Vec::new(),
                fingerprint: None,
                view,
                body: Bytes::from(body),
                etag: format!("\"{:016x}\"", hash.finish()),
            }
            .response(&headers));
        }
    }
    app.require_git()?;
    let slot = app
        .diff_cache
        .0
        .lock()
        .unwrap()
        .entry(if all { format!("{id}:all") } else { id.clone() })
        .or_default()
        .clone();
    let mut cached = slot.lock().await;
    let task = if id == ROOT {
        None
    } else {
        Some(app.task(&id)?)
    };
    let mut task = task;
    if let Some(reviewer) = &mut task {
        if let Some(target) = reviewer
            .review_of
            .as_deref()
            .and_then(|id| app.task(id).ok())
        {
            reviewer.owns = target.owns;
            reviewer.shares = target.shares;
        }
    }
    if all {
        if let Some(task) = &mut task {
            task.owns.clear();
        }
    }
    let conflicts = if let Some(task) = &task {
        conflict_details(&app, task).await
    } else {
        Vec::new()
    };
    let source = serde_json::to_vec(&(
        task.as_ref().map(|task| {
            (
                &task.worktree,
                &task.base_sha,
                &task.branch,
                task.settled,
                &task.report_git,
                &task.owns,
                &task.shares,
                all,
            )
        }),
        &conflicts,
    ))
    .map_err(anyhow::Error::from)?;
    let worktree = if id == ROOT {
        Some(app.repo.as_path())
    } else {
        match task.as_ref() {
            Some(task) if task.settled => {
                if task
                    .worktree
                    .as_ref()
                    .is_some_and(|path| path.join(".git").exists())
                {
                    app.verified_worktree(task).await.ok().flatten()
                } else {
                    None
                }
            }
            Some(task) => task.worktree.as_deref().filter(|path| path.exists()),
            None => None,
        }
    };
    let fingerprint = if let Some(worktree) = worktree {
        let previous = cached
            .as_ref()
            .filter(|cached| cached.source == source)
            .and_then(|cached| cached.fingerprint.as_ref());
        match git::DiffFingerprint::read(worktree, previous).await {
            Ok(fingerprint) => Some(fingerprint),
            Err(_) if task.as_ref().is_some_and(|task| task.settled) => None,
            Err(error) if id == ROOT => {
                return Err(ApiError(
                    StatusCode::BAD_REQUEST,
                    format!("Make a first commit to compare changes. {error}"),
                ));
            }
            Err(error) => return Err(error.into()),
        }
    } else {
        None
    };
    if let Some(cached) = cached.as_mut()
        && cached.source == source
        && fingerprint.as_ref().map(|f| f.value) == cached.fingerprint.as_ref().map(|f| f.value)
        && (worktree.is_some()
            || task
                .as_ref()
                .is_some_and(|task| task.settled && task.report_git.is_some()))
    {
        cached.fingerprint = fingerprint;
        if !all {
            app.diffs.lock().unwrap().insert(id, cached.view.stat);
        }
        return Ok(cached.response(&headers));
    }
    let mut view = if let Some(task) = &task {
        if task.settled {
            settled_diff(&app, task).await
        } else if let (Some(wt), Some(base)) = (&task.worktree, &task.base_sha) {
            git::diff_scoped(wt, base, task).await?
        } else {
            DiffView::default()
        }
    } else {
        let head = git::head_sha(&app.repo).await?;
        git::diff(&app.repo, &head).await?
    };
    git::bound_untracked_list(&mut view);
    if !all {
        app.diffs.lock().unwrap().insert(id, view.stat);
    }
    #[derive(serde::Serialize)]
    struct ResponseView<'a> {
        #[serde(flatten)]
        view: &'a DiffView,
        conflicts: &'a [FileConflict],
    }
    let body = Bytes::from(
        serde_json::to_vec(&ResponseView {
            view: &view,
            conflicts: &conflicts,
        })
        .map_err(anyhow::Error::from)?,
    );
    let mut hash = DefaultHasher::new();
    body.hash(&mut hash);
    fingerprint.as_ref().map(|f| f.value).hash(&mut hash);
    let entry = Cached {
        source,
        fingerprint,
        view,
        body,
        etag: format!("\"{:016x}\"", hash.finish()),
    };
    let response = entry.response(&headers);
    *cached = Some(entry);
    Ok(response)
}

async fn settled_diff(app: &Shared, task: &TaskRecord) -> DiffView {
    if let (Ok(Some(wt)), Some(base)) = (app.verified_worktree(task).await, &task.base_sha) {
        if let Ok(mut view) = git::diff_scoped(wt, base, task).await {
            view.read_only = true;
            return view;
        }
    }
    // Cleanup records facts before removing the worktree; it may have finished
    // while the live diff was in flight.
    let facts = app.task(&task.id).ok().and_then(|task| task.report_git);
    match facts {
        Some(mut facts) => {
            facts
                .files
                .retain(|f| crate::path_ownership::allowed(task, &f.path));
            facts.diff = git::stat_of(&facts.files);
            let patch = if let Some(base) = &task.base_sha {
                git::patch_between_scoped(&app.repo, base, &facts.tip_sha, task)
                    .await
                    .unwrap_or_default()
            } else {
                String::new()
            };
            DiffView {
                stat: facts.diff,
                files: facts.files,
                patch,
                read_only: true,
                ..Default::default()
            }
        }
        None => DiffView {
            read_only: true,
            unavailable: true,
            ..Default::default()
        },
    }
}

/// The agent can't be changing its files: it exited or is hibernated.
fn agent_resting(app: &App, id: &str, hibernated: bool) -> bool {
    if app.starting.lock().unwrap().contains(id) {
        return false;
    }
    hibernated
        || app
            .term(id)
            .is_none_or(|term| term.paused() || term.exit_code().is_some())
}

struct Refresh {
    id: String,
    worktree: PathBuf,
    base: String,
    task: Option<TaskRecord>,
}

/// Keeps `app.diffs` current for live agents. A task whose agent rests keeps
/// its last stat, and an unchanged tree reuses the stored stat without Git.
pub(super) async fn refresh_diffs(app: &Shared) {
    let tasks: Vec<TaskRecord> = app
        .store
        .lock()
        .unwrap()
        .tasks
        .iter()
        .filter(|task| !task.settled)
        .cloned()
        .collect();
    let root = {
        let root = app.root.lock().unwrap();
        root.dispatched_at
            .map(|_| root.run.hibernated && root.run.session.is_some())
    };
    let mut resting = HashSet::new();
    // Another agent may share a resting task's worktree and keep changing it.
    let mut live = HashSet::new();
    for task in &tasks {
        if agent_resting(
            app,
            &task.id,
            task.run.hibernated && task.run.session.is_some(),
        ) {
            resting.insert(task.id.clone());
        } else if let Some(worktree) = &task.worktree {
            live.insert(worktree.clone());
        }
    }
    if let Some(hibernated) = root {
        if agent_resting(app, ROOT, hibernated) {
            resting.insert(ROOT.to_string());
        } else {
            live.insert(app.repo.clone());
        }
    }
    let skip = |id: &str, worktree: &Path| {
        resting.contains(id)
            && !live.contains(worktree)
            && app.diffs.lock().unwrap().contains_key(id)
    };
    if !app.has_git() {
        let tasks = tasks
            .into_iter()
            .filter(|task| {
                task.workspace.as_deref() != Some(ROOT)
                    && task
                        .worktree
                        .as_deref()
                        .is_some_and(|worktree| !skip(&task.id, worktree))
            })
            .collect();
        refresh_each(tasks, |task| async move {
            let repo = app.repo.clone();
            let id = task.id.clone();
            if let Ok(Ok(view)) = tokio::task::spawn_blocking(move || {
                super::folder_workspaces::read(&repo, &task, false)
            })
            .await
            {
                app.diffs.lock().unwrap().insert(id, view.stat);
            }
        })
        .await;
        return;
    }
    let work: Vec<Refresh> = tasks
        .into_iter()
        .filter_map(|task| {
            Some(Refresh {
                id: task.id.clone(),
                worktree: task.worktree.clone()?,
                base: task.base_sha.clone()?,
                task: Some(task),
            })
        })
        .chain(root.map(|_| Refresh {
            id: ROOT.to_string(),
            worktree: app.repo.clone(),
            base: "HEAD".to_string(),
            task: None,
        }))
        .collect();
    let ids: HashSet<_> = work.iter().map(|refresh| refresh.id.as_str()).collect();
    app.diff_cache
        .1
        .lock()
        .unwrap()
        .retain(|id, _| ids.contains(id.as_str()));
    drop(ids);
    let work = work
        .into_iter()
        .filter(|refresh| refresh.worktree.exists() && !skip(&refresh.id, &refresh.worktree))
        .collect();
    refresh_each(work, |refresh| refresh_one(app, refresh)).await;
}

const REFRESH_LIMIT: usize = 4;

/// Runs at most `REFRESH_LIMIT` refreshes at once, so a slow one holds no slot but its own.
async fn refresh_each<T, F>(items: Vec<T>, refresh: impl FnMut(T) -> F)
where
    F: std::future::Future<Output = ()>,
{
    use futures_util::StreamExt;
    futures_util::stream::iter(items)
        .for_each_concurrent(REFRESH_LIMIT, refresh)
        .await;
}

async fn refresh_one(app: &App, refresh: Refresh) {
    let Refresh {
        id,
        worktree,
        base,
        task,
    } = refresh;
    let path = worktree.clone();
    let key = tokio::task::spawn_blocking(move || tree_state(&path))
        .await
        .ok()
        .flatten()
        .map(|tree| RefreshKey {
            tree,
            base: base.clone(),
            owns: task.as_ref().map(|t| t.owns.clone()).unwrap_or_default(),
            shares: task.as_ref().map(|t| t.shares.clone()).unwrap_or_default(),
        });
    let cached = app
        .diff_cache
        .1
        .lock()
        .unwrap()
        .get(&id)
        .filter(|refreshed| key.as_ref() == Some(&refreshed.key))
        .map(|refreshed| refreshed.stat);
    let stat = match cached {
        Some(stat) => stat,
        None => {
            let files = match &task {
                Some(task) => git::diff_files_scoped(&worktree, &base, task).await,
                None => git::diff_files(&worktree, &base).await,
            };
            let Ok(files) = files else {
                return;
            };
            let stat = git::stat_of(&files);
            let mut refreshed = app.diff_cache.1.lock().unwrap();
            match key {
                Some(key) => refreshed.insert(id.clone(), Refreshed { key, stat }),
                None => refreshed.remove(&id),
            };
            stat
        }
    };
    app.diffs.lock().unwrap().insert(id, stat);
}

/// Read before Git runs, so a change during the diff shows up as a new state.
fn tree_state(worktree: &Path) -> Option<TreeState> {
    let dot = worktree.join(".git");
    let git_dir = if dot.is_file() {
        worktree.join(
            std::fs::read_to_string(&dot)
                .ok()?
                .trim()
                .strip_prefix("gitdir: ")?,
        )
    } else {
        dot
    };
    let common = std::fs::read_to_string(git_dir.join("commondir"))
        .map_or_else(|_| git_dir.clone(), |path| git_dir.join(path.trim()));
    let mut head = std::fs::read_to_string(git_dir.join("HEAD"))
        .ok()?
        .trim()
        .to_owned();
    for _ in 0..5 {
        let Some(name) = head.strip_prefix("ref: ") else {
            break;
        };
        head = std::fs::read_to_string(git_dir.join(name))
            .or_else(|_| std::fs::read_to_string(common.join(name)))
            .ok()
            .or_else(|| packed_ref(&common, name))?
            .trim()
            .to_owned();
    }
    if head.starts_with("ref: ") {
        return None;
    }
    let mut newest = None;
    let mut walker = ignore::WalkBuilder::new(worktree);
    walker
        .hidden(false)
        .parents(false)
        .ignore(false)
        .filter_entry(|entry| entry.file_name() != ".git" && entry.file_name() != ".treadle");
    for entry in walker.build() {
        newest = newest.max(Some(entry.ok()?.metadata().ok()?.modified().ok()?));
    }
    Some(TreeState {
        head,
        index: std::fs::symlink_metadata(git_dir.join("index"))
            .and_then(|metadata| metadata.modified())
            .ok(),
        worktree: newest,
    })
}

fn packed_ref(common: &Path, name: &str) -> Option<String> {
    std::fs::read_to_string(common.join("packed-refs"))
        .ok()?
        .lines()
        .find_map(|line| {
            let (sha, reference) = line.split_once(' ')?;
            (reference == name).then(|| sha.to_owned())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflict_hunks_keep_ranges_and_handle_insertions_and_deletions() {
        let own = hunks("@@ -4,0 +5,2 @@\n+one\n+two\n@@ -20,2 +22,0 @@\n-old\n-lines\n");
        let peer = hunks("@@ -4,0 +5 @@\n+peer\n@@ -20 +21 @@\n-old\n+changed\n");
        assert_eq!(own.len(), 2);
        assert_eq!((own[0].new, own[0].added), (5, 2));
        assert!(intersect(&own[0], &peer[0]));
        assert!(intersect(&own[1], &peer[1]));
        assert!(!intersect(&own[0], &peer[1]));
        assert!(peer[1].patch.contains("+changed"));
    }

    #[tokio::test]
    async fn an_empty_task_id_is_not_found_without_opening_the_archive() {
        use axum::{body::Body, http::Request, routing::get};
        use tower::ServiceExt;
        let app = super::super::test_support::app();
        super::super::archive::archive_settled(&app, "t1").await;
        let router = axum::Router::new()
            .route("/api/tasks/{id}/diff", get(get_diff_options))
            .with_state(app.clone());
        let before = super::super::archive::opens();
        for uri in ["/api/tasks//diff", "/api/tasks//diff?all=true"] {
            let response = router
                .clone()
                .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{uri}");
        }
        assert_eq!(super::super::archive::opens() - before, 0);
    }

    #[tokio::test]
    async fn conflict_diff_exposes_main_paths_hunks_and_invalidates_the_etag() {
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        std::fs::write(app.repo.join("file.txt"), "base side\n").unwrap();
        git::run_git(&app.repo, &["commit", "-am", "Main advances"])
            .await
            .unwrap();
        app.with_task("t1", |task| {
            task.base_branch = Some("main".into());
            task.merge = Some(crate::merge::Record {
                state: crate::merge::State::Conflicts,
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
        let response = super::get_diff(State(app.clone()), UrlPath("t1".into()), HeaderMap::new())
            .await
            .unwrap();
        let etag = response.headers()[header::ETAG].clone();
        let body: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(body["conflicts"][0]["path"], "file.txt");
        assert!(body["conflicts"][0]["with"].is_null());
        assert_eq!(body["conflicts"][0]["hunks"][0]["line"], 1);
        assert!(
            body["conflicts"][0]["hunks"][0]["patch"]
                .as_str()
                .unwrap()
                .contains("+base side")
        );
        app.with_task("t1", |task| {
            task.merge = None;
            Ok(())
        })
        .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(header::IF_NONE_MATCH, etag.clone());
        let response = super::get_diff(State(app.clone()), UrlPath("t1".into()), headers)
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_ne!(response.headers()[header::ETAG], etag);
        let body: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(body["conflicts"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn adjacent_git_conflicts_include_the_opposing_hunk() {
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        std::fs::write(app.repo.join("file.txt"), "a\nb\nc\n").unwrap();
        git::run_git(&app.repo, &["commit", "-am", "Shared base"])
            .await
            .unwrap();
        let task = app.task("t1").unwrap();
        let worktree = task.worktree.unwrap();
        git::run_git(&worktree, &["reset", "--hard", "main"])
            .await
            .unwrap();
        std::fs::write(worktree.join("file.txt"), "a\nB\nc\n").unwrap();
        git::run_git(&worktree, &["commit", "-am", "Selected side"])
            .await
            .unwrap();
        std::fs::write(app.repo.join("file.txt"), "A\nb\nc\n").unwrap();
        git::run_git(&app.repo, &["commit", "-am", "Main side"])
            .await
            .unwrap();
        app.with_task("t1", |task| {
            task.base_branch = Some("main".into());
            task.merge = Some(crate::merge::Record {
                state: crate::merge::State::Conflicts,
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
        let conflicts = conflict_details(&app, &app.task("t1").unwrap()).await;
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].hunks[0].line, 2);
        assert!(conflicts[0].hunks[0].patch.contains("+A"));
    }

    #[tokio::test]
    async fn conflict_diff_includes_dirty_peers_and_excludes_clean_and_ignored_paths() {
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        let peer_path = dir.0.join("peer");
        git::run_git(
            &app.repo,
            &[
                "worktree",
                "add",
                "-b",
                "report-pages",
                peer_path.to_str().unwrap(),
                "main",
            ],
        )
        .await
        .unwrap();
        std::fs::write(peer_path.join("file.txt"), "dirty peer\n").unwrap();
        // Identical add/add overlaps merge cleanly, despite the conflicting pair.
        std::fs::write(peer_path.join("new.txt"), "new\n").unwrap();
        git::run_git(&peer_path, &["add", "new.txt"]).await.unwrap();
        app.with_task("t1", |task| {
            task.dispatched_at = Some(1);
            task.base_branch = Some("main".into());
            Ok(())
        })
        .unwrap();
        let mut peer = app.task("t1").unwrap();
        peer.id = "t2".into();
        peer.branch = Some("report-pages".into());
        peer.worktree = Some(peer_path.clone());
        app.store.lock().unwrap().tasks.push(peer);
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            loop {
                super::super::collisions::schedule(&app);
                if super::super::workspace_status::workspace_status(&app, &app.task("t1").unwrap())
                    .context
                    .iter()
                    .any(|context| context.conflict)
                {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap();
        let conflicts = conflict_details(&app, &app.task("t1").unwrap()).await;
        assert_eq!(conflicts.len(), 1, "{conflicts:?}");
        assert_eq!(conflicts[0].path, "file.txt");
        assert_eq!(conflicts[0].with.as_deref(), Some("t2"));
        assert!(conflicts[0].hunks[0].patch.contains("+dirty peer"));
        std::fs::write(peer_path.join("file.txt"), "updated peer\n").unwrap();
        assert!(
            conflict_details(&app, &app.task("t1").unwrap()).await[0].hunks[0]
                .patch
                .contains("+updated peer")
        );
        let _ = super::super::collisions::ignore(
            State(app.clone()),
            UrlPath(("t1".into(), "t2".into())),
        )
        .await
        .unwrap();
        assert!(
            conflict_details(&app, &app.task("t1").unwrap())
                .await
                .is_empty()
        );
        app.collisions.stop();
    }

    #[tokio::test]
    async fn base_merges_exclude_main_from_live_scoped_and_settled_diffs() {
        use super::super::{merges, workspaces::get_report};
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        app.with_task("t1", |task| {
            task.add_step("Work".into(), None);
            task.steps[0].status = crate::model::StepStatus::Done;
            Ok(())
        })
        .unwrap();
        let initial = get_diff(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap()
            .0;
        assert_eq!(initial.stat.files, 2);
        let mut guest = app.task("t1").unwrap();
        guest.id = "t2".into();
        guest.workspace = Some("t1".into());
        app.store.lock().unwrap().tasks.push(guest);
        for path in ["app/main.rs", "src/main.rs"] {
            std::fs::create_dir_all(dir.0.join(path).parent().unwrap()).unwrap();
            std::fs::write(dir.0.join(path), "MAIN_ONLY\n").unwrap();
            git::run_git(&dir.0, &["add", path]).await.unwrap();
        }
        git::run_git(&dir.0, &["commit", "--quiet", "-m", "Main advances"])
            .await
            .unwrap();
        assert!(merges::prepare::before_review(&app, "t1").await.unwrap());
        // The agent rests, so only a missing stat is computed.
        app.diffs.lock().unwrap().clear();
        refresh_diffs(&app).await;
        assert_eq!(app.diffs.lock().unwrap()["t1"].files, 2);
        let live = get_diff(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap()
            .0;
        assert_eq!(live.patch, initial.patch);
        app.with_task("t1", |task| {
            task.owns = vec!["new.txt".into(), "src/".into()];
            Ok(())
        })
        .unwrap();
        let scoped = get_diff(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap()
            .0;
        assert_eq!(scoped.stat.files, 1);
        assert_eq!(scoped.files[0].path, "new.txt");
        app.with_task("t1", |task| {
            task.owns.clear();
            Ok(())
        })
        .unwrap();
        // Advance again at the queue turn, after the pre-review integration.
        std::fs::write(dir.0.join("vendor.txt"), "MAIN_VENDOR\n").unwrap();
        git::run_git(&dir.0, &["add", "vendor.txt"]).await.unwrap();
        git::run_git(&dir.0, &["commit", "--quiet", "-m", "Main advances again"])
            .await
            .unwrap();
        let base = git::head_sha(&dir.0).await.unwrap();
        let _ = merges::merge_task(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(merges::Request {
                settle: true,
                when_ready: false,
            }),
        )
        .await
        .unwrap();
        let task = app.task("t1").unwrap();
        assert!(task.settled);
        assert_eq!(task.base_sha.as_deref(), Some(base.as_str()));
        assert_eq!(
            app.task("t2").unwrap().base_sha.as_deref(),
            Some(base.as_str())
        );
        let facts = task.report_git.as_ref().unwrap();
        assert_eq!(facts.diff.files, 2);
        assert_eq!((facts.diff.insertions, facts.diff.deletions), (3, 1));
        assert!(
            facts
                .commits
                .iter()
                .all(|c| !c.subject.starts_with("Main advances"))
        );
        assert!(!task.worktree.unwrap().exists());
        let report = get_report(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap()
            .0;
        assert_eq!(report.diff.files, 2);
        let calls = git::git_calls(&app.repo);
        let settled = get_diff(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap()
            .0;
        assert!(settled.read_only);
        assert_eq!(settled.patch, initial.patch);
        assert_eq!(git::git_calls(&app.repo), calls, "settled cache stays warm");
    }

    #[tokio::test]
    async fn scoped_diffs_separate_owned_shared_and_all_paths_and_survive_cleanup() {
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        let task = app.task("t1").unwrap();
        let wt = task.worktree.unwrap();
        for directory in ["src", "app", "docs"] {
            std::fs::create_dir_all(wt.join(directory)).unwrap();
        }
        for (path, contents) in [
            ("src/a.rs", "OWNED_CONTENT\n"),
            ("app/view.rs", "PEER_CONTENT\n"),
            ("docs/contract.md", "SHARED_CONTENT\n"),
        ] {
            std::fs::write(wt.join(path), contents).unwrap();
        }
        git::run_git(&wt, &["add", "src/a.rs", "app/view.rs", "docs/contract.md"])
            .await
            .unwrap();
        git::run_git(&wt, &["commit", "--quiet", "-m", "Workspace work"])
            .await
            .unwrap();
        app.with_task("t1", |t| {
            t.owns = vec!["src/".into()];
            t.shares = vec!["docs/contract.md".into()];
            Ok(())
        })
        .unwrap();
        std::fs::write(wt.join("src/new file\n.rs"), "UNTRACKED_OWNED\n").unwrap();
        std::fs::write(wt.join("app/untracked.rs"), "UNTRACKED_PEER\n").unwrap();
        let own = get_diff(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap()
            .0;
        assert_eq!(own.files.len(), 3);
        assert!(own.files.iter().any(|f| f.path == "src/new file\n.rs"));
        assert!(
            own.patch.contains("OWNED_CONTENT")
                && own.patch.contains("SHARED_CONTENT")
                && own.patch.contains("UNTRACKED_OWNED")
        );
        assert!(!own.patch.contains("PEER_CONTENT") && !own.patch.contains("UNTRACKED_PEER"));
        let mut reviewer = app.task("t1").unwrap();
        reviewer.id = "t2".into();
        reviewer.review_of = Some("t1".into());
        reviewer.workspace = Some("t1".into());
        reviewer.owns.clear();
        reviewer.shares.clear();
        app.store.lock().unwrap().tasks.push(reviewer);
        let reviewed = get_diff(State(app.clone()), UrlPath("t2".into()))
            .await
            .unwrap()
            .0;
        assert_eq!(reviewed.patch, own.patch);

        let response = super::get_diff_options(
            State(app.clone()),
            UrlPath("t1".into()),
            Query(Options { all: true }),
            HeaderMap::new(),
        )
        .await
        .unwrap();
        let all: DiffView = serde_json::from_slice(
            &axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert!(all.files.len() > own.files.len());
        assert!(all.files.iter().any(|f| f.path == "app/view.rs"));
        assert!(all.files.iter().any(|f| f.path == "app/untracked.rs"));
        assert!(all.patch.contains("PEER_CONTENT"));
        let repeated = get_diff(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap()
            .0;
        assert_eq!(repeated.files.len(), 3);
        let task = app.task("t1").unwrap();
        let facts = git::report_facts(&app.repo, &wt, task.base_sha.as_deref().unwrap())
            .await
            .unwrap();
        app.with_task("t1", |t| {
            t.settled = true;
            t.report_git = Some(facts);
            Ok(())
        })
        .unwrap();
        git::run_git(
            &app.repo,
            &["worktree", "remove", "--force", &wt.to_string_lossy()],
        )
        .await
        .unwrap();
        app.diffs.lock().unwrap().clear();
        assert_eq!(app.view(&app.task("t1").unwrap()).diff.unwrap().files, 3);
        let retained = get_diff(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap()
            .0;
        assert!(retained.read_only && !retained.unavailable);
        assert!(!retained.patch.contains("PEER_CONTENT"));
        assert!(retained.files.iter().all(|f| !f.path.starts_with("app/")));
    }

    #[tokio::test]
    async fn stray_directories_use_saved_facts_without_reading_the_main_checkout() {
        use super::super::{tasks::cleanup_task, test_support::git_workspace};
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let task = app.task("t1").unwrap();
        let path = task.worktree.as_ref().unwrap();
        let tip = git::head_sha(path).await.unwrap();
        let facts = git::report_facts(&app.repo, path, task.base_sha.as_ref().unwrap())
            .await
            .unwrap();
        git::run_git(
            &app.repo,
            &[
                "merge",
                "--no-ff",
                "-m",
                "Merge t1: fixture",
                task.branch.as_ref().unwrap(),
            ],
        )
        .await
        .unwrap();
        let main_tip = git::head_sha(&app.repo).await.unwrap();
        assert_ne!(tip, main_tip);
        git::run_git(
            &app.repo,
            &["worktree", "remove", "--force", path.to_str().unwrap()],
        )
        .await
        .unwrap();
        std::fs::create_dir_all(path.join(".treadle")).unwrap();
        std::fs::write(path.join(".treadle/files-view.json"), "{}").unwrap();
        let bad = git::report_facts(&app.repo, path, task.base_sha.as_ref().unwrap())
            .await
            .unwrap();
        assert!(bad.files.is_empty());
        assert_eq!(bad.tip_sha, main_tip);
        app.with_task("t1", |task| {
            task.settled = true;
            task.report_git = Some(facts);
            Ok(())
        })
        .unwrap();
        let response = super::get_diff(State(app.clone()), UrlPath("t1".into()), HeaderMap::new())
            .await
            .unwrap();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let view: DiffView = serde_json::from_slice(&body).unwrap();
        assert!(view.read_only);
        assert_eq!(view.stat.files, 2);
        let cleanup = cleanup_task(&app, "t1", false).await.unwrap();
        assert!(!cleanup.remove_worktree);
        assert!(cleanup.remove_branch);
        assert!(!cleanup.reason.contains("kept"));
        assert!(path.join(".treadle/files-view.json").is_file());
        assert_eq!(app.task("t1").unwrap().report_git.unwrap().tip_sha, tip);
    }

    #[tokio::test]
    async fn settling_warms_an_immutable_diff_and_repeated_reads_spawn_no_git() {
        use super::super::{
            tasks::{Settle, settle},
            test_support::git_workspace,
        };
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let _ = settle(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(Settle {
                settled: true,
                force: false,
            }),
        )
        .await
        .unwrap();
        let calls = git::git_calls(&app.repo);
        let first = super::get_diff(State(app.clone()), UrlPath("t1".into()), HeaderMap::new())
            .await
            .unwrap();
        assert_eq!(
            git::git_calls(&app.repo),
            calls,
            "settle already built the diff"
        );
        let etag = first.headers()[header::ETAG].clone();
        let bytes = axum::body::to_bytes(first.into_body(), usize::MAX)
            .await
            .unwrap();
        let view: DiffView = serde_json::from_slice(&bytes).unwrap();
        assert!(view.read_only);
        assert_eq!(view.stat.files, 2);
        assert!(view.patch.contains("file.txt") && view.patch.contains("new.txt"));
        let mut headers = HeaderMap::new();
        headers.insert(header::IF_NONE_MATCH, etag.clone());
        let second = super::get_diff(State(app.clone()), UrlPath("t1".into()), headers)
            .await
            .unwrap();
        assert_eq!(second.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(second.headers()[header::ETAG], etag);
        assert_eq!(git::git_calls(&app.repo), calls);
    }
    use crate::git;

    use super::super::test_support::TestDir;

    async fn get_diff(app: State<Shared>, id: UrlPath<String>) -> Result<Json<DiffView>, ApiError> {
        let response = super::get_diff(app, id, HeaderMap::new()).await?;
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        Ok(Json(serde_json::from_slice(&body).unwrap()))
    }

    #[tokio::test]
    async fn untracked_patches_are_bounded_and_omissions_are_listed() {
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        let task = app.task("t1").unwrap();
        let wt = task.worktree.unwrap();
        std::fs::write(wt.join("000-text"), "included\nlast line").unwrap();
        std::fs::write(wt.join("001-binary"), b"binary\0content").unwrap();
        std::fs::write(wt.join("002-large"), vec![b'x'; 1_000_000]).unwrap();
        for n in 0..201 {
            std::fs::write(wt.join(format!("text-{n:03}")), format!("line {n}\n")).unwrap();
        }
        let before = git::git_calls(&wt);
        let view = git::diff(&wt, task.base_sha.as_ref().unwrap())
            .await
            .unwrap();
        assert_eq!(view.files.iter().filter(|file| file.untracked).count(), 204);
        assert_eq!(view.notes, ["4 more untracked files not shown"]);
        assert!(view.patch.contains("+included\n+last line"));
        assert!(view.patch.contains("001-binary: binary file, not shown"));
        assert!(
            view.patch
                .contains("002-large: large file, 1000000 bytes, not shown")
        );
        assert!(view.patch.contains("4 more untracked files not shown"));
        assert!(!view.patch.contains("+line 200"));
        assert!(
            view.files
                .iter()
                .find(|file| file.path == "002-large")
                .unwrap()
                .note
                .as_ref()
                .unwrap()
                .contains("1000000 bytes")
        );
        assert!(
            git::git_calls(&wt) - before <= 203,
            "only the first 200 untracked files may spawn a diff"
        );
    }

    #[tokio::test]
    async fn a_huge_untracked_folder_is_cut_from_the_list_without_hiding_new_files() {
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        let wt = app.task("t1").unwrap().worktree.unwrap();
        // Sorts before the real new files, like a leftover `.target.kache-removing-*`.
        let junk = wt.join(".target.junk");
        for n in 0..1_200 {
            let folder = junk.join(format!("deps-{}", n % 7));
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join(format!("{n:04}.o")), "x\n").unwrap();
        }
        std::fs::create_dir_all(wt.join("reports")).unwrap();
        std::fs::write(wt.join("reports/today.md"), "report line\n").unwrap();
        std::fs::create_dir_all(wt.join("notes/deep")).unwrap();
        std::fs::write(wt.join("notes/deep/idea.md"), "idea line\n").unwrap();

        let Json(view) = get_diff(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap();
        let listed: Vec<_> = view.files.iter().filter(|file| file.untracked).collect();
        assert_eq!(listed.len(), 1_000);
        let tracked = view.files.len() - listed.len();
        assert_eq!(
            view.stat.files,
            tracked + 1_202,
            "stat still counts every file"
        );
        assert!(listed.iter().any(|file| file.path == "reports/today.md"));
        assert!(listed.iter().any(|file| file.path == "notes/deep/idea.md"));
        assert!(view.patch.contains("+report line") && view.patch.contains("+idea line"));
        assert!(
            (0..7).all(|n| listed
                .iter()
                .any(|file| file.path.starts_with(&format!(".target.junk/deps-{n}/")))),
            "the kept junk spans every folder"
        );
        assert_eq!(
            view.notes,
            [
                "1002 more untracked files not shown",
                "202 more untracked files not listed"
            ]
        );
    }

    #[tokio::test]
    async fn cached_diff_spawns_no_git_and_matching_etag_returns_304() {
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        let wt = app.task("t1").unwrap().worktree.unwrap();
        let response = super::get_diff(State(app.clone()), UrlPath("t1".into()), HeaderMap::new())
            .await
            .unwrap();
        let etag = response.headers()[header::ETAG].clone();
        let calls = git::git_calls(&wt);
        let repeated = super::get_diff(State(app.clone()), UrlPath("t1".into()), HeaderMap::new())
            .await
            .unwrap();
        assert_eq!(repeated.status(), StatusCode::OK);
        assert_eq!(repeated.headers()[header::ETAG], etag);
        assert_eq!(git::git_calls(&wt), calls);
        let mut headers = HeaderMap::new();
        headers.insert(
            header::IF_NONE_MATCH,
            format!("\"other\", W/{}", etag.to_str().unwrap())
                .parse()
                .unwrap(),
        );
        let unchanged = super::get_diff(State(app.clone()), UrlPath("t1".into()), headers)
            .await
            .unwrap();
        assert_eq!(unchanged.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(unchanged.headers()[header::ETAG], etag);
        assert!(
            axum::body::to_bytes(unchanged.into_body(), usize::MAX)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(git::git_calls(&wt), calls);
        std::fs::write(wt.join("file.txt"), "dirty\n").unwrap();
        let dirty = super::get_diff(State(app.clone()), UrlPath("t1".into()), HeaderMap::new())
            .await
            .unwrap();
        let dirty_etag = dirty.headers()[header::ETAG].clone();
        assert_ne!(dirty_etag, etag);
        // Porcelain still says modified and the length stays the same.
        std::fs::write(wt.join("file.txt"), "other\n").unwrap();
        let edited = super::get_diff(State(app.clone()), UrlPath("t1".into()), HeaderMap::new())
            .await
            .unwrap();
        assert_ne!(edited.headers()[header::ETAG], dirty_etag);
        let body = axum::body::to_bytes(edited.into_body(), usize::MAX)
            .await
            .unwrap();
        let view: DiffView = serde_json::from_slice(&body).unwrap();
        assert!(view.patch.contains("+other"));
    }

    #[tokio::test]
    async fn concurrent_diff_requests_share_one_build() {
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        let wt = app.task("t1").unwrap().worktree.unwrap();
        let before = git::git_calls(&wt);
        let _ = get_diff(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap();
        let one_build = git::git_calls(&wt) - before;
        app.diff_cache.0.lock().unwrap().clear();
        let before = git::git_calls(&wt);
        let (a, b, c) = tokio::join!(
            super::get_diff(State(app.clone()), UrlPath("t1".into()), HeaderMap::new()),
            super::get_diff(State(app.clone()), UrlPath("t1".into()), HeaderMap::new()),
            super::get_diff(State(app.clone()), UrlPath("t1".into()), HeaderMap::new()),
        );
        let a = a.unwrap();
        assert_eq!(
            a.headers()[header::ETAG],
            b.unwrap().headers()[header::ETAG]
        );
        assert_eq!(
            a.headers()[header::ETAG],
            c.unwrap().headers()[header::ETAG]
        );
        assert_eq!(git::git_calls(&wt) - before, one_build);
    }

    #[tokio::test]
    async fn fingerprint_notices_new_deleted_staged_and_committed_files() {
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        let wt = app.task("t1").unwrap().worktree.unwrap();
        let initial = git::DiffFingerprint::read(&wt, None).await.unwrap();
        let path = wt.join("untracked file\nwith newline");
        std::fs::write(&path, "new\n").unwrap();
        let created = git::DiffFingerprint::read(&wt, Some(&initial))
            .await
            .unwrap();
        assert_ne!(created.value, initial.value);
        std::fs::write(&path, "edit\n").unwrap();
        let edited = git::DiffFingerprint::read(&wt, Some(&created))
            .await
            .unwrap();
        assert_ne!(edited.value, created.value);
        git::run_git(&wt, &["add", "."]).await.unwrap();
        let staged = git::DiffFingerprint::read(&wt, Some(&edited))
            .await
            .unwrap();
        assert_ne!(staged.value, edited.value);
        git::run_git(&wt, &["commit", "--quiet", "-m", "Add file"])
            .await
            .unwrap();
        let committed = git::DiffFingerprint::read(&wt, Some(&staged))
            .await
            .unwrap();
        assert_ne!(committed.value, staged.value);
        std::fs::remove_file(&path).unwrap();
        let deleted = git::DiffFingerprint::read(&wt, Some(&committed))
            .await
            .unwrap();
        assert_ne!(deleted.value, committed.value);
    }

    #[tokio::test]
    async fn settled_live_reads_win_and_git_failures_fall_back_quietly() {
        use super::super::test_support::git_workspace;
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let task = app.task("t1").unwrap();
        let wt = task.worktree.as_ref().unwrap();
        let facts = git::report_facts(&dir.0, wt, task.base_sha.as_ref().unwrap())
            .await
            .unwrap();
        app.with_task("t1", |task| {
            task.settled = true;
            task.report_git = Some(facts);
            Ok(())
        })
        .unwrap();
        std::fs::write(wt.join("live.txt"), "live\n").unwrap();
        let live = get_diff(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap()
            .0;
        assert!(live.read_only && !live.unavailable);
        assert_eq!(live.stat.files, 3);
        app.with_task("t1", |task| {
            task.base_sha = Some("missing-commit".into());
            Ok(())
        })
        .unwrap();
        let retained = get_diff(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap()
            .0;
        assert!(retained.read_only && !retained.unavailable);
        assert_eq!(retained.stat.files, 2);
        app.with_task("t1", |task| {
            task.report_git = None;
            Ok(())
        })
        .unwrap();
        let missing = get_diff(State(app), UrlPath("t1".into())).await.unwrap().0;
        assert!(missing.read_only && missing.unavailable);
    }

    #[tokio::test]
    async fn settled_diff_survives_removed_worktree_and_branch() {
        use super::super::tasks::{Settle, settle};
        use super::super::test_support::git_workspace;
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let task = app.task("t1").unwrap();
        let before = get_diff(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap()
            .0;
        assert!(!before.read_only);
        let _ = settle(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(Settle {
                settled: true,
                force: false,
            }),
        )
        .await
        .unwrap();
        assert!(!task.worktree.unwrap().exists());
        git::run_git(&dir.0, &["branch", "-D", task.branch.as_ref().unwrap()])
            .await
            .unwrap();
        let after = get_diff(State(app), UrlPath("t1".into())).await.unwrap().0;
        assert!(after.read_only);
        assert!(!after.unavailable);
        assert_eq!(
            serde_json::to_value(&after.files).unwrap(),
            serde_json::to_value(&before.files).unwrap()
        );
        assert_eq!(
            serde_json::to_value(after.stat).unwrap(),
            serde_json::to_value(before.stat).unwrap()
        );
    }

    #[tokio::test]
    async fn settled_diff_without_saved_facts_reports_unavailable() {
        use super::super::test_support::git_workspace;
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let task = app.task("t1").unwrap();
        git::run_git(
            &dir.0,
            &[
                "worktree",
                "remove",
                task.worktree.unwrap().to_str().unwrap(),
            ],
        )
        .await
        .unwrap();
        app.with_task("t1", |task| {
            task.settled = true;
            Ok(())
        })
        .unwrap();
        let missing = get_diff(State(app), UrlPath("t1".into())).await.unwrap().0;
        assert!(missing.read_only && missing.unavailable);
        assert!(missing.files.is_empty());
    }

    #[tokio::test]
    async fn diffs_and_dirty_counts_skip_treadle_even_when_state_is_tracked() {
        let dir = TestDir::new();
        let repo = dir.0.canonicalize().unwrap();
        let nested = repo.join(".treadle/worktrees/t1");
        std::fs::create_dir_all(&nested).unwrap();
        git::run_git(&repo, &["init", "--quiet"]).await.unwrap();
        for path in [repo.join("visible"), nested.join("tracked")] {
            std::fs::write(path, "initial\n").unwrap();
        }
        git::run_git(&repo, &["add", "-f", "--", "visible", ".treadle"])
            .await
            .unwrap();
        git::run_git(
            &repo,
            &[
                "-c",
                "user.name=Treadle",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--quiet",
                "-m",
                "fixture",
            ],
        )
        .await
        .unwrap();
        for path in [repo.join("visible"), nested.join("tracked")] {
            std::fs::write(path, "changed\n").unwrap();
        }
        std::fs::write(repo.join("new-file"), "new\n").unwrap();
        std::fs::write(nested.join("untracked"), "internal\n").unwrap();
        let base = git::head_sha(&repo).await.unwrap();
        assert_eq!(git::uncommitted_files(&repo).await.unwrap(), 2);
        let diff = git::diff(&repo, &base).await.unwrap();
        assert_eq!(diff.files.len(), 2);
        assert_eq!(diff.stat.files, 2);
        assert!(
            diff.files
                .iter()
                .all(|file| !file.path.contains(".treadle"))
        );
        assert!(!diff.patch.contains(".treadle"));
        assert!(diff.patch.contains("visible"));
        assert!(diff.patch.contains("new-file"));
    }

    async fn live(app: &Shared, id: &str) -> Arc<crate::pty::Terminal> {
        let term = super::super::test_support::test_terminal().await;
        app.terms.lock().unwrap().insert(id.into(), term.clone());
        term
    }

    async fn commit_nested_file(wt: &std::path::Path) {
        std::fs::create_dir_all(wt.join("src/deep")).unwrap();
        std::fs::write(wt.join("src/deep/committed.rs"), "one\ntwo\n").unwrap();
        git::run_git(wt, &["add", "."]).await.unwrap();
        git::run_git(wt, &["commit", "--quiet", "-m", "More work"])
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn an_unchanged_tree_reuses_the_stat_and_spawns_no_git() {
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        let wt = app.task("t1").unwrap().worktree.unwrap();
        let term = live(&app, "t1").await;
        refresh_diffs(&app).await;
        let before = git::git_calls(&wt);
        assert!(before > 0);
        assert_eq!(app.diffs.lock().unwrap()["t1"].files, 2);
        refresh_diffs(&app).await;
        assert_eq!(git::git_calls(&wt), before, "no tree change spawns no git");
        assert_eq!(app.diffs.lock().unwrap()["t1"].files, 2);
        std::fs::create_dir_all(wt.join("src/deep")).unwrap();
        std::fs::write(wt.join("src/deep/edit.rs"), "edit\n").unwrap();
        refresh_diffs(&app).await;
        assert!(
            git::git_calls(&wt) > before,
            "a nested new file is a change"
        );
        assert_eq!(app.diffs.lock().unwrap()["t1"].files, 3);
        let before = git::git_calls(&wt);
        std::fs::write(wt.join("src/deep/edit.rs"), "edit\nmore\n").unwrap();
        refresh_diffs(&app).await;
        assert!(
            git::git_calls(&wt) > before,
            "editing a nested file is a change"
        );
        assert_eq!(app.diffs.lock().unwrap()["t1"].insertions, 5);
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn resting_agents_keep_their_stat_until_they_wake() {
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        let wt = app.task("t1").unwrap().worktree.unwrap();
        // With no stat yet, a resting task is still computed once.
        refresh_diffs(&app).await;
        assert_eq!(app.diffs.lock().unwrap()["t1"].files, 2);
        std::fs::write(wt.join("untracked.txt"), "new\n").unwrap();
        commit_nested_file(&wt).await;
        let before = git::git_calls(&wt);
        // Exited: no terminal.
        refresh_diffs(&app).await;
        assert_eq!(git::git_calls(&wt), before);
        assert_eq!(app.diffs.lock().unwrap()["t1"].files, 2);
        // Exited: a terminal whose process ended.
        let term = live(&app, "t1").await;
        term.kill_and_wait().await;
        refresh_diffs(&app).await;
        assert_eq!(git::git_calls(&wt), before);
        // Hibernated, even with a terminal still open.
        let term = live(&app, "t1").await;
        app.with_task("t1", |task| {
            task.run.hibernated = true;
            task.run.session = Some(crate::model::Session {
                agent: crate::model::Agent::Claude,
                id: "saved".into(),
            });
            Ok(())
        })
        .unwrap();
        refresh_diffs(&app).await;
        assert_eq!(git::git_calls(&wt), before);
        assert_eq!(app.diffs.lock().unwrap()["t1"].files, 2);
        // Waking shows the new file and the commit on the next refresh.
        app.with_task("t1", |task| {
            task.run.hibernated = false;
            Ok(())
        })
        .unwrap();
        refresh_diffs(&app).await;
        assert!(git::git_calls(&wt) > before);
        assert_eq!(app.diffs.lock().unwrap()["t1"].files, 4);
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn a_live_agent_sharing_the_worktree_keeps_a_resting_task_fresh() {
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        let wt = app.task("t1").unwrap().worktree.unwrap();
        let mut guest = app.task("t1").unwrap();
        guest.id = "t2".into();
        guest.workspace = Some("t1".into());
        app.store.lock().unwrap().tasks.push(guest);
        refresh_diffs(&app).await;
        let term = live(&app, "t2").await;
        commit_nested_file(&wt).await;
        refresh_diffs(&app).await;
        assert_eq!(app.diffs.lock().unwrap()["t1"].files, 3);
        assert_eq!(app.diffs.lock().unwrap()["t2"].files, 3);
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn four_refreshes_run_at_once_and_a_slow_one_holds_none_back() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        let (running, peak, fast_done) = (
            &AtomicUsize::new(0),
            &AtomicUsize::new(0),
            &AtomicUsize::new(0),
        );
        refresh_each((0..10).collect(), |n: usize| async move {
            peak.fetch_max(running.fetch_add(1, SeqCst) + 1, SeqCst);
            if n == 0 {
                crate::test_wait::timeout(async {
                    while fast_done.load(SeqCst) < 9 {
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                })
                .await
                .expect("the other nine finish while the slow refresh runs");
            } else {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                fast_done.fetch_add(1, SeqCst);
            }
            running.fetch_sub(1, SeqCst);
        })
        .await;
        assert_eq!(peak.load(SeqCst), REFRESH_LIMIT);
        assert_eq!(fast_done.load(SeqCst), 9);
    }

    #[tokio::test]
    async fn untracked_files_are_read_off_the_runtime_thread() {
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        let task = app.task("t1").unwrap();
        let wt = task.worktree.clone().unwrap();
        std::fs::write(wt.join("untracked.txt"), "one\ntwo").unwrap();
        let files = git::diff_files_scoped(&wt, task.base_sha.as_ref().unwrap(), &task)
            .await
            .unwrap();
        let untracked = files.iter().find(|file| file.untracked).unwrap();
        assert_eq!(
            (untracked.path.as_str(), untracked.insertions),
            ("untracked.txt", 2)
        );
        let reader = git::untracked_read_thread(&wt).expect("untracked files were read");
        assert_ne!(reader, std::thread::current().id());
    }
}

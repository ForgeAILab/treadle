//! Review pins: the commit a round covers, and whether later commits change it.
//!
//! Treadle's own base integration (`Merge <base> into <branch> (treadle)`, a
//! plain merge of a base commit) never moves a pin. Only the task's own commits
//! can invalidate its pass or move a running round's pin. Unattributed commits
//! belong to the workspace owner. Landed peers stay finished.

use super::super::{App, Shared};
use crate::git;
use crate::model::TaskRecord;
use crate::review::{self, ReviewState};
use anyhow::{Context, Result};
use std::path::Path;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Commit {
    pub sha: String,
    pub subject: String,
    pub task: Option<String>,
}

/// The branch head and the task's stable diff id against `base`.
pub(super) async fn capture(worktree: &Path, base: &str) -> Result<review::Pin> {
    let head = git::head_sha(worktree).await?;
    Ok(review::Pin {
        diff_id: diff_id(worktree, base, &head).await?,
        head: Some(head),
        ..Default::default()
    })
}

/// Pins a round for the task's own worktree, or leaves it on the step rule.
pub(super) async fn capture_for(app: &App, task: &TaskRecord) -> Result<review::Pin> {
    if !app.has_git() {
        return Ok(review::Pin::default());
    }
    let Ok(host) = app.workspace_host(&task.id, "") else {
        return Ok(review::Pin::default());
    };
    let (Some(worktree), Some(base)) = (
        host.worktree.as_deref(),
        task.base_sha.as_deref().or(host.base_sha.as_deref()),
    ) else {
        return Ok(review::Pin::default());
    };
    let mut pin = capture(worktree, base).await?;
    pin.range = range_for(app, task, &host, pin.head.as_deref().unwrap()).await?;
    Ok(pin)
}

async fn range_for(
    app: &App,
    task: &TaskRecord,
    host: &TaskRecord,
    head: &str,
) -> Result<Option<review::range::Range>> {
    let continuing = task
        .review
        .as_ref()
        .filter(|round| round.state != ReviewState::Passed)
        .and_then(|round| round.pin.range.as_ref());
    let passed = task
        .review
        .iter()
        .chain(task.review_history.iter().rev())
        .find(|round| round.state == ReviewState::Passed && round.pin.head.is_some());
    if !shared(app, host) && continuing.is_none() && passed.is_none() {
        return Ok(None);
    }
    let passed = continuing
        .and_then(|range| range.passed.clone())
        .or_else(|| passed.and_then(|round| round.pin.head.clone()));
    let Some(base) = continuing
        .map(|range| range.base.clone())
        .or_else(|| passed.clone())
        .or_else(|| task.base_sha.clone())
        .or_else(|| host.base_sha.clone())
    else {
        anyhow::bail!("missing review range base for {}", task.id);
    };
    let worktree = host
        .worktree
        .as_deref()
        .context("missing review worktree")?;
    let branch = host.branch.as_deref().unwrap_or_default();
    let base_branch = host
        .base_branch
        .clone()
        .or_else(|| git::local_branch(&app.repo))
        .unwrap_or_default();
    let commits = task_commits(worktree, &base, head, &base_branch, branch)
        .await?
        .into_iter()
        .rev()
        .filter(|commit| owns_commit(task, host, commit))
        .map(|commit| commit.sha)
        .collect();
    Ok(Some(
        review::range::Range::capture(worktree, &task.id, base, head.into(), commits, passed)
            .await?,
    ))
}

/// `git patch-id --stable` of the branch's whole diff from its merge base with
/// `base`, so commits outside the task's owns still change it.
async fn diff_id(worktree: &Path, base: &str, head: &str) -> Result<Option<String>> {
    let fork = git::run_git(worktree, &["merge-base", base, head]).await?;
    let mut patch = git::patch_between(worktree, &fork, head).await?;
    if patch.is_empty() {
        return Ok(None);
    }
    patch.push('\n');
    let mut child = tokio::process::Command::new("git")
        .args(["patch-id", "--stable"])
        .current_dir(worktree)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .context("spawn git patch-id")?;
    let mut stdin = child.stdin.take().context("git patch-id stdin")?;
    let write = async move {
        use tokio::io::AsyncWriteExt;
        stdin.write_all(patch.as_bytes()).await?;
        stdin.shutdown().await
    };
    let (written, output) = tokio::join!(write, child.wait_with_output());
    written.context("write git patch-id input")?;
    let output = output.context("git patch-id")?;
    anyhow::ensure!(output.status.success(), "git patch-id failed");
    Ok(String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .next()
        .map(str::to_owned))
}

/// First-parent commits after `pin`, except Treadle's own base integration.
/// Errors when `pin..head` cannot be listed, for example after a rewrite.
pub(super) async fn task_commits(
    worktree: &Path,
    pin: &str,
    head: &str,
    base: &str,
    branch: &str,
) -> Result<Vec<Commit>> {
    let log = git::run_git(
        worktree,
        &[
            "log",
            "--first-parent",
            "--format=%H%x1f%P%x1f%T%x1f%s%x1f%(trailers:key=Treadle-Task,valueonly,separator=,)",
            &format!("{pin}..{head}"),
        ],
    )
    .await?;
    let mut commits = Vec::new();
    for line in log.lines().filter(|line| !line.is_empty()) {
        let mut fields = line.splitn(5, '\x1f');
        let (Some(sha), Some(parents), Some(tree), subject) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            anyhow::bail!("unexpected git log line");
        };
        let subject = subject.unwrap_or_default();
        let task = fields
            .next()
            .filter(|task| !task.is_empty())
            .map(str::to_owned);
        if !integration(worktree, parents, tree, subject, base, branch).await {
            commits.push(Commit {
                sha: sha.into(),
                subject: subject.into(),
                task,
            });
        }
    }
    Ok(commits)
}

/// A merge Treadle made to integrate the base: its message, a second parent on
/// the base branch, and the plain merge's tree with nothing beyond it.
async fn integration(
    worktree: &Path,
    parents: &str,
    tree: &str,
    subject: &str,
    base: &str,
    branch: &str,
) -> bool {
    let parents: Vec<_> = parents.split(' ').collect();
    let [ours, theirs] = parents[..] else {
        return false;
    };
    subject == format!("Merge {base} into {branch} (treadle)")
        && git::run_git(
            worktree,
            &[
                "merge-base",
                "--is-ancestor",
                theirs,
                &format!("refs/heads/{base}"),
            ],
        )
        .await
        .is_ok()
        && git::run_git(worktree, &["merge-tree", "--write-tree", ours, theirs])
            .await
            .is_ok_and(|merged| merged.lines().next() == Some(tree))
}

/// Compares each pinned round with its branch on the metadata tick: one ref
/// read per task, with commits and diff ids computed only when the head moved.
pub(in crate::daemon) async fn refresh(app: &Shared) {
    if !app.has_git() {
        return;
    }
    let tasks: Vec<_> = app
        .store
        .lock()
        .unwrap()
        .tasks
        .iter()
        .filter(|task| {
            !task.settled
                && task.review_of.is_none()
                && task.merge_of.is_none()
                && task.review.as_ref().is_some_and(|round| {
                    round.pin.head.is_some()
                        && matches!(round.state, ReviewState::Running | ReviewState::Passed)
                })
        })
        .cloned()
        .collect();
    for task in tasks {
        if let Err(error) = refresh_task(app, &task).await {
            eprintln!("treadle: {}: review pin: {error:#}", task.id);
        }
    }
}

async fn refresh_task(app: &Shared, task: &TaskRecord) -> Result<()> {
    let Some(round) = task.review.as_ref() else {
        return Ok(());
    };
    let Some(pin) = round.pin.head.as_deref() else {
        return Ok(());
    };
    let host = app
        .workspace_host(&task.id, "")
        .map_err(|error| anyhow::anyhow!(error.1))?;
    let Some(worktree) = host.worktree.as_deref().filter(|path| path.exists()) else {
        return Ok(());
    };
    if round.pin.landed {
        return Ok(());
    }
    if round.state == ReviewState::Passed && shared(app, &host) {
        let base = host
            .base_branch
            .clone()
            .or_else(|| git::local_branch(&app.repo));
        if let Some(base) = base
            && git::run_git(
                worktree,
                &[
                    "merge-base",
                    "--is-ancestor",
                    pin,
                    &format!("refs/heads/{base}"),
                ],
            )
            .await
            .is_ok()
        {
            update(app, task, round, |pin| {
                pin.landed = true;
                pin.stale = false;
                pin.moved_to = None;
            });
            return Ok(());
        }
    }
    let head = git::head_sha(worktree).await?;
    if head == pin {
        if round.pin.moved_to.is_some() || round.pin.stale {
            update(app, task, round, |pin| {
                pin.moved_to = None;
                pin.stale = false;
            });
        }
        return Ok(());
    }
    if round.pin.moved_to.as_deref() == Some(&head) {
        return Ok(());
    }
    let Some(moved) = changed(app, task, &host, worktree, pin, &head, round).await? else {
        update(app, task, round, |pin| {
            pin.moved_to = Some(head.clone());
            pin.stale = false;
        });
        return Ok(());
    };
    if round.state == ReviewState::Passed {
        update(app, task, round, |pin| {
            pin.moved_to = Some(head.clone());
            pin.stale = true;
        });
        return Ok(());
    }
    // A running reviewer hears about the commits once; its verdict then covers them.
    let branch = host.branch.as_deref().unwrap_or("HEAD");
    let range = range_for(app, task, &host, &head).await?;
    let mut message = moved_message(worktree, branch, &head, &moved.commits).await;
    if let Some(range) = &range {
        message.push('\n');
        message.push_str(&range.brief());
    }
    if tell(app, &round.reviewer, message).await {
        update(app, task, round, |pin| {
            *pin = review::Pin {
                head: Some(head.clone()),
                diff_id: moved.diff_id.clone(),
                range,
                ..Default::default()
            };
        });
    }
    Ok(())
}

struct Moved {
    commits: Vec<Commit>,
    diff_id: Option<String>,
}

/// The task commits past `pin` when they change the task's diff; `None` when
/// the move is Treadle's own integration or leaves the diff id unchanged.
async fn changed(
    app: &App,
    task: &TaskRecord,
    host: &TaskRecord,
    worktree: &Path,
    pin: &str,
    head: &str,
    round: &review::Review,
) -> Result<Option<Moved>> {
    let branch = host.branch.clone().unwrap_or_default();
    let base = host
        .base_branch
        .clone()
        .or_else(|| git::local_branch(&app.repo))
        .unwrap_or_default();
    let commits = match task_commits(worktree, pin, head, &base, &branch).await {
        Ok(commits) => {
            let commits = commits
                .into_iter()
                .filter(|commit| owns_commit(task, host, commit))
                .collect::<Vec<_>>();
            if commits.is_empty() {
                return Ok(None);
            }
            commits
        }
        Err(error) if task.id != host.id => return Err(error),
        Err(_) => Vec::new(),
    };
    let diff_id = match task.base_sha.as_deref().or(host.base_sha.as_deref()) {
        Some(base) => diff_id(worktree, base, head).await.ok().flatten(),
        None => None,
    };
    if !shared(app, host) && diff_id.is_some() && diff_id == round.pin.diff_id {
        return Ok(None);
    }
    Ok(Some(Moved { commits, diff_id }))
}

fn owns_commit(task: &TaskRecord, host: &TaskRecord, commit: &Commit) -> bool {
    commit
        .task
        .as_deref()
        .map_or(task.id == host.id, |id| id == task.id)
}

fn shared(app: &App, host: &TaskRecord) -> bool {
    app.store.lock().unwrap().tasks.iter().any(|peer| {
        peer.workspace.as_deref() == Some(&host.id)
            && peer.review_of.is_none()
            && peer.merge_of.is_none()
    })
}

fn short(sha: &str) -> &str {
    &sha[..sha.len().min(7)]
}

async fn moved_message(worktree: &Path, branch: &str, head: &str, commits: &[Commit]) -> String {
    let mut lines: Vec<_> = commits
        .iter()
        .take(5)
        .map(|commit| format!("{} {}", short(&commit.sha), commit.subject))
        .collect();
    if lines.is_empty() {
        let subject = git::run_git(worktree, &["log", "-1", "--format=%s", head])
            .await
            .unwrap_or_default();
        lines.push(format!("{} {subject}", short(head)));
    }
    format!(
        "New commits on {branch} since your review started:\n{}\nReview the branch at {} before your verdict.",
        lines.join("\n"),
        short(head)
    )
}

/// Queues the notice behind the reviewer's current tool call. False when the
/// reviewer is not running or nothing was typed, so the next tick tries again.
pub(super) async fn tell(app: &Shared, reviewer: &str, text: String) -> bool {
    use super::super::tell;
    if !app
        .term(reviewer)
        .is_some_and(|term| term.exit_code().is_none())
    {
        return false;
    }
    let wait = std::time::Duration::from_secs(5);
    let Ok(owner) = super::super::lifecycle::owner_lifecycle(app, reviewer) else {
        return false;
    };
    let _owner_guard = match &owner {
        Some(owner) => match tokio::time::timeout(wait, owner.lock()).await {
            Ok(guard) => Some(guard),
            Err(_) => return false,
        },
        None => None,
    };
    let Ok(_guard) = tokio::time::timeout(wait, app.lifecycle(reviewer).lock_owned()).await else {
        return false;
    };
    let request = tell::Request {
        sender: None,
        text,
        now: false,
        timeout: 5,
    };
    let report = tell::deliver_locked(
        app,
        reviewer,
        &request,
        tokio::time::Instant::now() + std::time::Duration::from_secs(request.timeout),
        false,
    )
    .await
    .unwrap_or_else(|error| tell::Report::failed(error.to_string()));
    tell::remember(app, reviewer, &request, &report);
    report.state != tell::DeliveryState::Failed
}

/// Edits the pin only while the round and its pinned head are as `seen`.
fn update(
    app: &App,
    task: &TaskRecord,
    seen: &review::Review,
    edit: impl FnOnce(&mut review::Pin),
) {
    let _ = app.with_task(&task.id, |task| {
        if let Some(round) = task.review.as_mut().filter(|round| {
            round.reviewer == seen.reviewer
                && round.requested_at == seen.requested_at
                && round.state == seen.state
                && round.pin.head == seen.pin.head
        }) {
            edit(&mut round.pin);
        }
        Ok(())
    });
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::daemon::test_support::{TestDir, git_workspace};
    use crate::model::{StepKind, StepStatus};

    async fn commit(path: &Path, name: &str, text: &str, message: &str) {
        std::fs::write(path.join(name), text).unwrap();
        git::run_git(path, &["add", name]).await.unwrap();
        git::run_git(path, &["commit", "--quiet", "-m", message])
            .await
            .unwrap();
    }

    fn lines(changed: usize, to: &str) -> String {
        (1..=12)
            .map(|line| {
                if line == changed {
                    format!("{to}\n")
                } else {
                    format!("line {line}\n")
                }
            })
            .collect()
    }

    /// A worker task with a pinned pass, and a 12-line file whose middle it edits.
    async fn passed(dir: &TestDir) -> (Shared, std::path::PathBuf) {
        let mut app = git_workspace(dir).await;
        crate::daemon::test_support::review_fixture(&mut app);
        let worktree = app.task("t1").unwrap().worktree.unwrap();
        commit(&app.repo, "context.txt", &lines(0, ""), "Context").await;
        git::run_git(
            &worktree,
            &[
                "merge",
                "--quiet",
                "--no-ff",
                "-m",
                "Merge main into treadle/t1 (treadle)",
                "main",
            ],
        )
        .await
        .unwrap();
        let base = git::head_sha(&app.repo).await.unwrap();
        commit(
            &worktree,
            "context.txt",
            &lines(6, "task line"),
            "Task hunk",
        )
        .await;
        let mut config = app.reload_config();
        config.review.enabled = true;
        config.review.profile = Some("codex".into());
        config.merge.check = Some(crate::merge::Checks::Command("true".into()));
        config.write_atomic(&app.config_file).unwrap();
        app.reload_config();
        app.with_task("t1", |task| {
            task.base_sha = Some(base.clone());
            task.base_branch = Some("main".into());
            task.dispatched_at = Some(1);
            task.add_step("Feature".into(), None);
            task.steps[0].status = StepStatus::Done;
            task.last_step_kind = Some(StepKind::Work);
            task.prepared_steps = 1;
            task.review_enabled = Some(true);
            Ok(())
        })
        .unwrap();
        let pin = capture(&worktree, &base).await.unwrap();
        assert!(pin.diff_id.is_some());
        app.with_task("t1", |task| {
            task.review = Some(review::Review {
                criteria: Vec::new(),
                visual: None,
                reviewer: "reviewer".into(),
                state: ReviewState::Passed,
                summary: Some("pass".into()),
                at_steps: 1,
                requested_at: 1,
                finished_at: Some(2),
                pin,
            });
            Ok(())
        })
        .unwrap();
        (app, worktree)
    }

    fn current(app: &App) -> bool {
        let task = app.task("t1").unwrap();
        review::pass_current(&task, task.review.as_ref().unwrap())
    }

    fn pin(app: &App) -> review::Pin {
        app.task("t1").unwrap().review.unwrap().pin
    }

    async fn subject(path: &Path) -> String {
        git::run_git(path, &["log", "-1", "--format=%s"])
            .await
            .unwrap()
    }

    fn add_peer(app: &App, id: &str) {
        let mut peer = app.task("t1").unwrap();
        peer.id = id.into();
        peer.workspace = Some("t1".into());
        app.store.lock().unwrap().tasks.push(peer);
    }

    #[tokio::test]
    async fn shared_passes_only_stale_for_the_committing_peer() {
        let dir = TestDir::new();
        let (app, worktree) = passed(&dir).await;
        add_peer(&app, "t2");
        add_peer(&app, "t3");
        commit(
            &worktree,
            "peer.txt",
            "peer work\n",
            "Peer work\n\nTreadle-Task: t2",
        )
        .await;
        refresh(&app).await;
        assert!(
            current(&app),
            "t2 must not stale the workspace owner's pass"
        );
        assert!(!super::super::automatic_ready(
            &app,
            &app.task("t1").unwrap()
        ));
        assert!(app.task("t2").unwrap().review.unwrap().stale());
        assert!(!app.task("t3").unwrap().review.unwrap().stale());
        let before_pin = format!("{}^1", pin(&app).head.unwrap());
        git::run_git(&worktree, &["reset", "--hard", &before_pin])
            .await
            .unwrap();
        commit(
            &worktree,
            "peer.txt",
            "rewritten peer\n",
            "Peer rewrite\n\nTreadle-Task: t2",
        )
        .await;
        refresh(&app).await;
        assert!(
            current(&app),
            "a peer's rewrite still contains no new owner commits"
        );
        assert!(!app.task("t3").unwrap().review.unwrap().stale());
        commit(
            &worktree,
            "owner.txt",
            "owner work\n",
            "Owner work\n\nTreadle-Task: t1",
        )
        .await;
        refresh(&app).await;
        assert!(!current(&app));
        assert!(!app.task("t3").unwrap().review.unwrap().stale());
    }

    #[tokio::test]
    async fn a_hand_landed_peer_never_gets_another_automatic_round() {
        let dir = TestDir::new();
        let (app, worktree) = passed(&dir).await;
        add_peer(&app, "t2");
        git::run_git(&app.repo, &["merge", "--quiet", "--ff-only", "treadle/t1"])
            .await
            .unwrap();
        commit(
            &worktree,
            "peer.txt",
            "later work\n",
            "Later work\n\nTreadle-Task: t2",
        )
        .await;
        refresh(&app).await;
        assert!(current(&app));
        assert!(!super::super::automatic_ready(
            &app,
            &app.task("t1").unwrap()
        ));
    }

    #[tokio::test]
    async fn follow_up_brief_patch_and_module_rulings_use_only_the_tasks_new_commits() {
        let dir = TestDir::new();
        let (app, worktree) = passed(&dir).await;
        add_peer(&app, "t2");
        let passed = pin(&app).head.unwrap();
        for (path, id, parent) in [
            ("src/SPEC.md", "core", "architecture"),
            ("src/review/SPEC.md", "review", "core"),
            ("src/board/SPEC.md", "board", "core"),
        ] {
            let path = app.repo.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(
                path,
                format!("---\nid: {id}\ntype: module-design\nparent: {parent}\n---\n"),
            )
            .unwrap();
        }
        app.with_task("t1", |task| {
            task.module = "review".into();
            Ok(())
        })
        .unwrap();
        std::fs::create_dir_all(worktree.join("src/board")).unwrap();
        commit(
            &worktree,
            "src/board/peer.rs",
            "peer\n",
            "Peer change\n\nTreadle-Task: t2",
        )
        .await;
        commit(
            &worktree,
            "src/board/own.rs",
            "own\n",
            "Own follow-up\n\nTreadle-Task: t1",
        )
        .await;
        let own = git::head_sha(&worktree).await.unwrap();
        commit(
            &worktree,
            "peer.txt",
            "later\n",
            "More peer work\n\nTreadle-Task: t2",
        )
        .await;
        refresh(&app).await;
        crate::daemon::test_support::await_review(&app, "t1").await;
        let task = app.task("t1").unwrap();
        let round = task.review.as_ref().unwrap();
        let range = round.pin.range.as_ref().unwrap();
        assert_eq!(range.base, passed);
        assert_eq!(range.commits, [own]);
        assert_eq!(range.files, ["src/board/own.rs"]);
        let patch = std::fs::read_to_string(&range.patch).unwrap();
        assert!(patch.contains("src/board/own.rs"));
        assert!(!patch.contains("src/board/peer.rs") && !patch.contains("peer.txt"));
        let prompt = app.task(&round.reviewer).unwrap().prompt;
        assert!(prompt.contains(&format!("earlier range already passed at {passed}")));
        assert!(prompt.contains(&format!("{passed}..{}", range.head)));
        assert!(!prompt.contains("Inspect the diff vs base"));
        let scope = review::module_scope::for_task(&app.repo, &task)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(scope.modules.len(), 1);
        assert_eq!(scope.modules[0].files, ["src/board/own.rs"]);
        let restored = restart(&app);
        assert_eq!(
            restored
                .task("t1")
                .unwrap()
                .review
                .unwrap()
                .pin
                .range
                .as_ref(),
            Some(range)
        );
        super::super::validate_module_verdict(&app, &round.reviewer, review::Verdict::Pass, "1. Non-blocking: src/board/own.rs (board), mechanical follow-on for changed signature.").await.unwrap();
    }

    #[tokio::test]
    async fn a_later_peers_first_round_starts_at_its_recorded_dispatch_head() {
        let dir = TestDir::new();
        let (app, worktree) = passed(&dir).await;
        add_peer(&app, "t2");
        let start = git::head_sha(&worktree).await.unwrap();
        app.with_task("t2", |task| {
            task.review = None;
            task.base_sha = Some(start.clone());
            Ok(())
        })
        .unwrap();
        commit(
            &worktree,
            "peer.txt",
            "peer\n",
            "Peer work\n\nTreadle-Task: t2",
        )
        .await;
        let own = git::head_sha(&worktree).await.unwrap();
        add_peer(&app, "t3");
        commit(
            &worktree,
            "third.txt",
            "third\n",
            "Third peer\n\nTreadle-Task: t3",
        )
        .await;
        commit(
            &worktree,
            "peer.txt",
            "third peer on the same path\n",
            "Overlapping peer work\n\nTreadle-Task: t3",
        )
        .await;
        refresh(&app).await;
        assert!(current(&app));
        crate::daemon::test_support::await_review(&app, "t2").await;
        let round = app.task("t2").unwrap().review.unwrap();
        let range = round.pin.range.unwrap();
        assert_eq!(range.base, start);
        assert_eq!(range.commits, [own]);
        assert_eq!(range.files, ["peer.txt"]);
        assert_eq!(range.passed, None);
        let prompt = app.task(&round.reviewer).unwrap().prompt;
        assert!(!prompt.contains("earlier range already passed"));
        let patch = std::fs::read_to_string(&range.patch).unwrap();
        assert!(!patch.contains("context.txt") && !patch.contains("third.txt"));
        assert!(!patch.contains("third peer on the same path"));
        let repeated = review::range::Range::capture(
            &worktree,
            "t2",
            range.head.clone(),
            range.head.clone(),
            Vec::new(),
            Some(range.head.clone()),
        )
        .await
        .unwrap();
        assert_ne!(
            repeated.patch, range.patch,
            "a later pass at the same head must retain the earlier diff"
        );
        assert_eq!(std::fs::read_to_string(range.patch).unwrap(), patch);
    }

    fn restart(app: &Shared) -> Shared {
        let state = serde_json::to_vec(&*app.store.lock().unwrap()).unwrap();
        let mut restored = crate::daemon::test_support::app();
        let inner = std::sync::Arc::get_mut(&mut restored).unwrap();
        inner.repo = app.repo.clone();
        inner.dot = app.dot.clone();
        inner.common = app.common.clone();
        inner.state_file = app.state_file.clone();
        inner.config_file = app.config_file.clone();
        inner.exe = app.exe.clone();
        inner
            .has_commits
            .store(true, std::sync::atomic::Ordering::Relaxed);
        *inner.store.lock().unwrap() = serde_json::from_slice(&state).unwrap();
        restored.reload_config();
        restored
    }

    #[tokio::test]
    async fn attribution_and_landed_pins_survive_a_fresh_daemon() {
        let dir = TestDir::new();
        let (app, worktree) = passed(&dir).await;
        add_peer(&app, "t2");
        commit(
            &worktree,
            "peer.txt",
            "peer\n",
            "Peer work\n\nTreadle-Task: t2",
        )
        .await;
        let restored = restart(&app);
        refresh(&restored).await;
        assert!(current(&restored));
        assert!(restored.task("t2").unwrap().review.unwrap().stale());
        commit(
            &worktree,
            "owner.txt",
            "owner\n",
            "Owner work\n\nTreadle-Task: t1",
        )
        .await;
        refresh(&restored).await;
        assert!(!current(&restored));
        git::run_git(&app.repo, &["merge", "--quiet", "--ff-only", "treadle/t1"])
            .await
            .unwrap();
        refresh(&restored).await;
        assert!(pin(&restored).landed);
        let restored = restart(&restored);
        commit(
            &worktree,
            "owner.txt",
            "more\n",
            "More work\n\nTreadle-Task: t1",
        )
        .await;
        refresh(&restored).await;
        assert!(pin(&restored).landed);
        assert!(!super::super::automatic_ready(
            &restored,
            &restored.task("t1").unwrap()
        ));
    }

    #[tokio::test]
    async fn unattributed_commits_belong_only_to_the_shared_workspace_owner() {
        let dir = TestDir::new();
        let (app, worktree) = passed(&dir).await;
        add_peer(&app, "t2");
        commit(&worktree, "manual.txt", "by hand\n", "Unattributed").await;
        refresh(&app).await;
        assert!(!current(&app));
        assert!(!app.task("t2").unwrap().review.unwrap().stale());
    }

    #[tokio::test]
    async fn a_single_task_keeps_its_diff_identity_rule_after_restart() {
        let dir = TestDir::new();
        let (app, worktree) = passed(&dir).await;
        let original = pin(&app).head.unwrap();
        commit(&worktree, "manual.txt", "work\n", "Unattributed").await;
        let restored = restart(&app);
        refresh(&restored).await;
        assert!(!current(&restored));
        git::run_git(&worktree, &["revert", "--no-edit", "HEAD"])
            .await
            .unwrap();
        refresh(&restored).await;
        assert!(current(&restored));
        assert_eq!(pin(&restored).head.as_deref(), Some(original.as_str()));
        assert!(!pin(&restored).landed);
    }

    #[tokio::test]
    async fn agent_and_human_rounds_pin_the_head_and_diff_id_they_start_from() {
        let dir = TestDir::new();
        let (app, worktree) = passed(&dir).await;
        let reviewed = pin(&app);
        commit(
            &worktree,
            "context.txt",
            &lines(10, "follow-up"),
            "Follow-up",
        )
        .await;
        app.with_task("t1", |task| {
            task.review = None;
            Ok(())
        })
        .unwrap();
        crate::daemon::test_support::await_review(&app, "t1").await;
        let head = git::head_sha(&worktree).await.unwrap();
        let round = app.task("t1").unwrap().review.unwrap();
        assert_ne!(round.reviewer, "you");
        assert_eq!(round.pin.head.as_deref(), Some(head.as_str()));
        assert!(round.pin.diff_id.is_some());
        assert_ne!(round.pin.diff_id, reviewed.diff_id);
        assert!(!round.pin.stale);

        commit(&worktree, "context.txt", &lines(11, "by hand"), "Hand fix").await;
        super::super::human_verdict(
            &app,
            "t1",
            review::Verdict::Pass,
            "Looked at it".into(),
            Vec::new(),
        )
        .await
        .unwrap();
        let round = app.task("t1").unwrap().review.unwrap();
        assert_eq!(round.reviewer, "you");
        assert_eq!(
            round.pin.head,
            Some(git::head_sha(&worktree).await.unwrap())
        );
        assert!(round.pin.diff_id.is_some());
    }

    #[tokio::test]
    async fn treadle_base_integration_keeps_a_pass_through_review_preparation_and_landing() {
        let dir = TestDir::new();
        let (app, worktree) = passed(&dir).await;
        let reviewed = pin(&app);
        // Line 8 sits in the task hunk's context, so the patch id changes.
        commit(
            &app.repo,
            "context.txt",
            &lines(8, "base line"),
            "Base next to the hunk",
        )
        .await;
        app.with_task("t1", |task| {
            task.prepared_steps = 0;
            Ok(())
        })
        .unwrap();
        assert!(
            crate::daemon::merges::prepare::before_review(&app, "t1")
                .await
                .unwrap()
        );
        assert_eq!(
            subject(&worktree).await,
            "Merge main into treadle/t1 (treadle)"
        );
        let task = app.task("t1").unwrap();
        let integrated = capture(&worktree, task.base_sha.as_deref().unwrap())
            .await
            .unwrap();
        assert_ne!(integrated.diff_id, reviewed.diff_id);
        refresh(&app).await;
        assert!(current(&app));
        assert_eq!(
            pin(&app).head,
            reviewed.head,
            "the reviewed commit stays pinned"
        );
        assert_eq!(pin(&app).moved_to, integrated.head);
        assert!(!pin(&app).stale);

        commit(
            &app.repo,
            "context.txt",
            &lines(4, "base again"),
            "Base before landing",
        )
        .await;
        let _ = crate::daemon::merges::merge_task(
            axum::extract::State(app.clone()),
            axum::extract::Path("t1".into()),
            axum::Json(Default::default()),
        )
        .await
        .unwrap();
        let task = app.task("t1").unwrap();
        assert_eq!(task.merge.unwrap().state, crate::merge::State::Merged);
        assert_eq!(
            subject(&worktree).await,
            "Merge main into treadle/t1 (treadle)"
        );
        refresh(&app).await;
        assert!(current(&app));
        assert!(!pin(&app).stale);
        assert!(!review::eligible(
            &app.task("t1").unwrap(),
            crate::model::TaskStatus::Idle,
            false,
            false
        ));
    }

    #[tokio::test]
    async fn a_task_commit_without_a_step_stales_the_pass_until_the_branch_returns() {
        let dir = TestDir::new();
        let (app, worktree) = passed(&dir).await;
        let reviewed = pin(&app).head.unwrap();
        refresh(&app).await;
        assert!(current(&app));

        commit(
            &worktree,
            "context.txt",
            &lines(10, "unreviewed"),
            "More work",
        )
        .await;
        let head = git::head_sha(&worktree).await.unwrap();
        refresh(&app).await;
        let task = app.task("t1").unwrap();
        assert_eq!(task.work_steps(), 1);
        assert!(!current(&app));
        assert!(task.review.as_ref().unwrap().stale());
        assert_eq!(pin(&app).moved_to.as_deref(), Some(head.as_str()));
        assert_eq!(pin(&app).head.as_deref(), Some(reviewed.as_str()));
        let view = serde_json::to_value(app.view(&task)).unwrap();
        assert_eq!(view["review"]["head"], reviewed[..7]);
        assert_eq!(view["review"]["moved_to"], head[..7]);
        assert_eq!(view["review"]["stale"], true);
        let shown: crate::model::TaskView = serde_json::from_value(view).unwrap();
        assert!(crate::client::task_text(&shown).contains(&format!(
            "\nreview: passed at {}, stale (branch is at {})\n",
            &reviewed[..7],
            &head[..7]
        )));

        git::run_git(&worktree, &["reset", "--quiet", "--hard", &reviewed])
            .await
            .unwrap();
        refresh(&app).await;
        assert!(current(&app));
        assert_eq!(pin(&app).moved_to, None);
    }

    #[tokio::test]
    async fn a_stale_pass_holds_merge_when_ready_and_starts_one_new_round() {
        use crate::daemon::merges::{queue, readiness, reason};
        use std::sync::atomic::Ordering;
        let dir = TestDir::new();
        let (app, worktree) = passed(&dir).await;
        let task = app.task("t1").unwrap();
        assert!(readiness(&app, &task, true).is_empty());
        assert!(!review::eligible(
            &task,
            crate::model::TaskStatus::Idle,
            false,
            false
        ));

        commit(
            &worktree,
            "context.txt",
            &lines(10, "unreviewed"),
            "Unreviewed",
        )
        .await;
        let unreviewed = git::head_sha(&worktree).await.unwrap();
        refresh(&app).await;
        let task = app.task("t1").unwrap();
        let blockers = readiness(&app, &task, true);
        assert!(
            blockers
                .iter()
                .any(|reason| reason.ends_with("review has not passed for the latest work.")),
            "{blockers:?}"
        );
        assert_eq!(
            reason(&app, &task, &blockers).as_deref(),
            Some("Waiting for review")
        );
        assert!(review::eligible(
            &task,
            crate::model::TaskStatus::Idle,
            false,
            false
        ));

        app.merge_running.store(true, Ordering::SeqCst);
        let _ = queue::enqueue(
            axum::extract::State(app.clone()),
            axum::Json(queue::Enqueue {
                tasks: vec!["t1".into()],
                settle: false,
                when_ready: true,
            }),
        )
        .await
        .unwrap();
        app.merge_running.store(false, Ordering::SeqCst);
        queue::schedule(&app);
        crate::test_wait::timeout(async {
            while app.merge_running.load(Ordering::SeqCst) {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let task = app.task("t1").unwrap();
        assert_ne!(task.merge.unwrap().state, crate::merge::State::Merged);
        assert!(
            git::run_git(
                &app.repo,
                &["merge-base", "--is-ancestor", &unreviewed, "main"]
            )
            .await
            .is_err(),
            "the unreviewed commit must not land"
        );

        let history = app.task("t1").unwrap().review_history.len();
        crate::daemon::test_support::await_review(&app, "t1").await;
        let task = app.task("t1").unwrap();
        assert_eq!(task.review_history.len(), history + 1);
        assert!(task.review_history.last().unwrap().stale());
        let round = task.review.as_ref().unwrap();
        assert_eq!(round.pin.head.as_deref(), Some(unreviewed.as_str()));
        assert_eq!(task.work_steps(), 1);
    }

    #[tokio::test]
    async fn a_commit_during_review_tells_the_reviewer_once_and_the_verdict_covers_it() {
        use crate::model::{Agent, AgentEvent, AgentState};
        let dir = TestDir::new();
        let (app, worktree) = passed(&dir).await;
        let started = pin(&app);
        let mut reviewer = crate::daemon::test_support::task();
        reviewer.id = "r1".into();
        reviewer.review_of = Some("t1".into());
        reviewer.agent = Some(Agent::Codex);
        reviewer.worktree = Some(worktree.clone());
        reviewer.dispatched_at = Some(1);
        reviewer.run.running = true;
        app.store.lock().unwrap().tasks.push(reviewer);
        app.with_task("t1", |task| {
            let round = task.review.as_mut().unwrap();
            round.reviewer = "r1".into();
            round.state = ReviewState::Running;
            round.summary = None;
            round.finished_at = None;
            Ok(())
        })
        .unwrap();
        let (received, _transport, term) =
            crate::daemon::tell::message_fixture(Agent::Codex, "idle").await;
        app.terms.lock().unwrap().insert("r1".into(), term.clone());
        app.agent_states.lock().unwrap().insert(
            "r1".into(),
            crate::monitor::HookState::new(AgentState::Idle, crate::model::now_ms()),
        );
        let told = || std::fs::read_to_string(received.0.join("events")).unwrap_or_default();
        let notices = || told().matches("New commits on treadle/t1").count();

        // Treadle's own base integration reaches the branch silently.
        commit(&app.repo, "base.txt", "base\n", "Base").await;
        git::run_git(
            &worktree,
            &[
                "merge",
                "--quiet",
                "--no-ff",
                "-m",
                "Merge main into treadle/t1 (treadle)",
                "main",
            ],
        )
        .await
        .unwrap();
        let integrated = git::head_sha(&worktree).await.unwrap();
        refresh(&app).await;
        assert_eq!(notices(), 0);
        assert_eq!(pin(&app).head, started.head);
        assert_eq!(pin(&app).moved_to.as_deref(), Some(integrated.as_str()));

        add_peer(&app, "t2");
        app.with_task("t2", |task| {
            task.review = None;
            Ok(())
        })
        .unwrap();
        commit(
            &worktree,
            "peer.txt",
            "peer\n",
            "Other peer change\n\nTreadle-Task: t2",
        )
        .await;
        refresh(&app).await;
        assert_eq!(
            notices(),
            0,
            "another peer must not notify the running reviewer"
        );
        assert_eq!(pin(&app).head, started.head);
        commit(&worktree, "context.txt", &lines(10, "late"), "Late fix").await;
        let late = git::head_sha(&worktree).await.unwrap();
        refresh(&app).await;
        assert_eq!(notices(), 1, "{}", told());
        let text = told();
        assert!(text.contains(&format!("{} Late fix", &late[..7])), "{text}");
        assert!(text.contains(&format!(
            "Review the branch at {} before your verdict.",
            &late[..7]
        )));
        assert!(!text.contains("(treadle)"));
        assert!(!text.contains("Other peer change"));
        let moved = pin(&app);
        assert_eq!(moved.head.as_deref(), Some(late.as_str()));
        assert!(moved.diff_id.is_some());
        assert_ne!(moved.diff_id, started.diff_id);
        assert_eq!(moved.moved_to, None);
        refresh(&app).await;
        assert_eq!(notices(), 1, "one notice per move");

        // The scripted reviewer submits its verdict the way the CLI does.
        let events = app.task("r1").unwrap().events_file().unwrap();
        std::fs::create_dir_all(events.parent().unwrap()).unwrap();
        let verdict = AgentEvent::Review {
            verdict: review::Verdict::Pass,
            summary: "Reviewed the late fix".into(),
            criteria: Vec::new(),
        };
        std::fs::write(
            &events,
            format!("{}\n", serde_json::to_string(&verdict).unwrap()),
        )
        .unwrap();
        crate::daemon::monitor::apply_events(&app).await.unwrap();
        let round = app.task("t1").unwrap().review.unwrap();
        assert_eq!(round.state, ReviewState::Passed);
        assert_eq!(round.pin.head.as_deref(), Some(late.as_str()));
        refresh(&app).await;
        assert!(current(&app));
        assert_eq!(notices(), 1);
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn only_treadles_plain_base_merge_counts_as_integration() {
        let dir = TestDir::new();
        let (app, worktree) = passed(&dir).await;
        let reviewed = pin(&app).head.unwrap();
        commit(&app.repo, "base.txt", "base\n", "Base").await;
        // Treadle's message, but the merge carries a change of its own.
        git::run_git(
            &worktree,
            &["merge", "--quiet", "--no-ff", "--no-commit", "main"],
        )
        .await
        .unwrap();
        std::fs::write(worktree.join("new.txt"), "slipped in\n").unwrap();
        git::run_git(&worktree, &["add", "new.txt"]).await.unwrap();
        git::run_git(
            &worktree,
            &[
                "commit",
                "--quiet",
                "-m",
                "Merge main into treadle/t1 (treadle)",
            ],
        )
        .await
        .unwrap();
        let head = git::head_sha(&worktree).await.unwrap();
        let commits = task_commits(&worktree, &reviewed, &head, "main", "treadle/t1")
            .await
            .unwrap();
        assert_eq!(commits.len(), 1);
        refresh(&app).await;
        assert!(!current(&app));

        // A commit outside the task's owns still changes the branch it lands.
        git::run_git(&worktree, &["reset", "--quiet", "--hard", &reviewed])
            .await
            .unwrap();
        refresh(&app).await;
        assert!(current(&app));
        app.with_task("t1", |task| {
            task.owns = vec!["context.txt".into()];
            Ok(())
        })
        .unwrap();
        commit(&worktree, "other.txt", "outside\n", "Outside owns").await;
        refresh(&app).await;
        assert!(!current(&app));

        // An empty commit leaves the task's diff id, and so the pass, unchanged.
        git::run_git(&worktree, &["reset", "--quiet", "--hard", &reviewed])
            .await
            .unwrap();
        git::run_git(
            &worktree,
            &["commit", "--quiet", "--allow-empty", "-m", "Note"],
        )
        .await
        .unwrap();
        refresh(&app).await;
        assert!(current(&app));
    }
}

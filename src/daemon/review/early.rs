//! Early review: the reviewer starts once review prep has merged the base,
//! while the prep check still runs. A pass waits for that check.

use super::super::{App, ROOT, Shared};
use super::owner_lifecycle;
use crate::merge::CheckReport;
use crate::model::{TaskRecord, now_ms};
use crate::review::{PrepChecks, ReviewState};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// Workspace members whose review prep merged the base and is now checking
/// `tree` for their current steps, and reviewers being told or closed.
#[derive(Default)]
pub(super) struct Marks(HashMap<String, Mark>, HashSet<String>);

struct Mark {
    steps: usize,
    tree: String,
}

/// Lets the members' reviews start while prep checks `tree`. Prep holds the
/// workspace check lock while this lives; dropping it ends the early start.
pub(in crate::daemon) struct Checking<'a> {
    app: &'a App,
    ids: Vec<String>,
}

impl Drop for Checking<'_> {
    fn drop(&mut self) {
        let mut starts = self.app.review_starting.lock().unwrap();
        for id in &self.ids {
            starts.early.0.remove(id);
        }
    }
}

pub(in crate::daemon) fn checking<'a>(
    app: &'a App,
    members: &[TaskRecord],
    tree: &str,
) -> Checking<'a> {
    let mut starts = app.review_starting.lock().unwrap();
    for member in members {
        starts.early.0.insert(
            member.id.clone(),
            Mark {
                steps: member.steps.len(),
                tree: tree.to_owned(),
            },
        );
    }
    Checking {
        app,
        ids: members.iter().map(|member| member.id.clone()).collect(),
    }
}

/// The tree review prep is checking, when `task`'s review may start before
/// that check ends.
pub(super) fn checking_tree(app: &App, task: &TaskRecord) -> Option<String> {
    app.review_starting
        .lock()
        .unwrap()
        .early
        .0
        .get(&task.id)
        .filter(|mark| mark.steps == task.steps.len())
        .map(|mark| mark.tree.clone())
}

/// Review prep has finished for the task's steps, or does not apply.
pub(super) fn prepared(app: &App, task: &TaskRecord) -> bool {
    !app.has_git()
        || task.prepared_steps == task.steps.len()
        || task.workspace.as_deref() == Some(ROOT)
}

/// The status detail of a task in review whose pass waits for its checks.
pub(in crate::daemon) fn status_detail(task: &TaskRecord) -> Option<&'static str> {
    task.review
        .as_ref()
        .filter(|round| round.held() && round.at_steps == task.work_steps())
        .map(|_| "Passed, waiting for checks.")
}

/// A round that started before its review-prep checks finished and still
/// waits for them.
pub(in crate::daemon) fn waiting(task: &TaskRecord) -> bool {
    task.review.as_ref().is_some_and(|round| {
        round.state == ReviewState::Running
            && round.at_steps == task.work_steps()
            && matches!(
                round.pin.checks,
                Some(PrepChecks::Running | PrepChecks::Held)
            )
    })
}

/// Runs review prep until the base is merged and its check is running, or
/// until prep finishes. Returns prep's refusal, if any.
pub(super) async fn prepare(app: &Shared, id: &str) -> anyhow::Result<Option<String>> {
    let host = app
        .workspace_host(id, "")
        .map_err(|error| anyhow::anyhow!(error.1))?
        .id;
    let started = |app: &Shared| -> anyhow::Result<bool> {
        let task = app.task(id).map_err(|error| anyhow::anyhow!(error.1))?;
        Ok(prepared(app, &task) || checking_tree(app, &task).is_some())
    };
    loop {
        if started(app)? {
            return Ok(None);
        }
        // Another prep for this workspace is running; wait for its mark or end.
        if !app.merge_preparing.lock().unwrap().insert(host.clone()) {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        }
        let (prep_app, prep_id, prep_host) = (app.clone(), id.to_owned(), host.clone());
        let mut prep = tokio::spawn(async move {
            let result = super::super::merges::prepare::prepare(&prep_app, &prep_id).await;
            prep_app.merge_preparing.lock().unwrap().remove(&prep_host);
            result
        });
        loop {
            tokio::select! {
                result = &mut prep => return result?,
                _ = tokio::time::sleep(Duration::from_millis(50)) => {
                    if started(app)? {
                        return Ok(None);
                    }
                }
            }
        }
    }
}

/// Settles the rounds that started before this prep's check finished:
/// `report` is the passing check, or `None` when the check failed.
pub(in crate::daemon) async fn checks_finished(
    app: &Shared,
    host: &str,
    report: Option<&CheckReport>,
) {
    let members: Vec<_> = app
        .store
        .lock()
        .unwrap()
        .tasks
        .iter()
        .filter(|task| {
            (task.id == host || task.workspace.as_deref() == Some(host)) && waiting(task)
        })
        .map(|task| task.id.clone())
        .collect();
    let worktree = app.task(host).ok().and_then(|host| host.worktree);
    for id in members {
        // Lock as start_review does, so a reviewer that is still launching
        // has its round recorded first.
        let Ok(owner) = owner_lifecycle(app, &id) else {
            continue;
        };
        let _owner_guard = match &owner {
            Some(owner) => Some(owner.lock().await),
            None => None,
        };
        let _guard = app.lifecycle(&id).lock_owned().await;
        let Ok(task) = app.task(&id) else { continue };
        let Some(round) = task.review.clone().filter(|_| waiting(&task)) else {
            continue;
        };
        let outcome = match report {
            Some(report) => {
                let pinned = match (round.pin.head.as_deref(), worktree.as_deref()) {
                    (Some(head), Some(path)) => crate::git::run_git(
                        path,
                        &["rev-parse", &format!("{head}^{{tree}}")],
                    )
                    .await
                    .is_ok_and(|tree| tree == report.tree),
                    _ => true,
                };
                if !pinned {
                    Outcome::Ended(
                        "Review stopped without a verdict: the checks passed on a different tree than this review covers. A new review starts.",
                    )
                } else if round.held() {
                    Outcome::Passed
                } else {
                    Outcome::Tell
                }
            }
            None => Outcome::Ended(
                "Review stopped without a verdict: the review-prep checks failed. A new review starts after the worker fixes them.",
            ),
        };
        let _ = app.with_task(&id, |task| {
            if let Some(current) = task.review.as_mut().filter(|current| {
                current.reviewer == round.reviewer
                    && current.requested_at == round.requested_at
                    && current.state == ReviewState::Running
            }) {
                match outcome {
                    Outcome::Passed => {
                        current.state = ReviewState::Passed;
                        current.pin.checks = None;
                    }
                    Outcome::Tell => current.pin.checks = Some(PrepChecks::Passed),
                    Outcome::Ended(summary) => {
                        current.state = ReviewState::Failed;
                        current.pin.checks = Some(PrepChecks::Failed);
                        current.summary = Some(summary.into());
                        current.criteria.clear();
                        current.finished_at = Some(now_ms());
                    }
                }
            }
            Ok(())
        });
    }
    let _ = app.flush_store().await;
    schedule(app);
}

/// Tells running reviewers their passed checks and closes reviewers whose
/// checks failed. Runs each tick; a failed notice is tried again.
pub(super) fn schedule(app: &Shared) {
    let rounds: Vec<_> = app
        .store
        .lock()
        .unwrap()
        .tasks
        .iter()
        .filter_map(|task| Some((task.id.clone(), task.review.clone()?)))
        .filter(|(_, round)| {
            matches!(
                (round.state, round.pin.checks),
                (ReviewState::Running, Some(PrepChecks::Passed))
                    | (ReviewState::Failed, Some(PrepChecks::Failed))
            ) && app
                .term(&round.reviewer)
                .is_some_and(|term| term.exit_code().is_none())
        })
        .collect();
    for (target, round) in rounds {
        if !app
            .review_starting
            .lock()
            .unwrap()
            .early
            .1
            .insert(round.reviewer.clone())
        {
            continue;
        }
        let app = app.clone();
        tokio::spawn(async move {
            if round.state == ReviewState::Failed {
                close(&app, &round.reviewer).await;
            } else {
                notify(&app, &target, &round).await;
            }
            app.review_starting
                .lock()
                .unwrap()
                .early
                .1
                .remove(&round.reviewer);
        });
    }
}

/// Sends the passed checks to the running reviewer once.
async fn notify(app: &Shared, target: &str, round: &crate::review::Review) {
    let Some(check) = app.task(target).ok().and_then(|task| task.check) else {
        return;
    };
    if !super::pin::tell(
        app,
        &round.reviewer,
        crate::review::checks_passed_message(&check),
    )
    .await
    {
        return;
    }
    let _ = app.with_task(target, |task| {
        if let Some(current) = task.review.as_mut().filter(|current| {
            current.reviewer == round.reviewer
                && current.requested_at == round.requested_at
                && current.pin.checks == Some(PrepChecks::Passed)
        }) {
            current.pin.checks = None;
        }
        Ok(())
    });
}

/// Closes a reviewer whose round ended because its checks failed.
async fn close(app: &Shared, reviewer: &str) {
    let Ok(owner) = owner_lifecycle(app, reviewer) else {
        return;
    };
    let _owner_guard = match &owner {
        Some(owner) => Some(owner.lock().await),
        None => None,
    };
    let _guard = app.lifecycle(reviewer).lock_owned().await;
    if let Err(error) = super::close_reviewer(app, reviewer).await {
        eprintln!("treadle: close reviewer {reviewer}: {}", error.1);
    }
}

#[derive(Clone, Copy)]
enum Outcome {
    /// A held pass applies.
    Passed,
    /// The running reviewer hears the result.
    Tell,
    /// The round ends without a verdict.
    Ended(&'static str),
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::super::merges::{self, prepare};
    use super::super::super::monitor::apply_events;
    use super::super::super::test_support::{TestDir, git_workspace, review_fixture};
    use super::super::{fix, schedule_reviews};
    use crate::daemon::Shared;
    use crate::git;
    use crate::merge::Checks;
    use crate::model::{AgentEvent, StepKind, StepStatus};
    use crate::review::{PrepChecks, ReviewState, Verdict};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    /// Files that release and pass the blocking prep check.
    struct Gate {
        open: PathBuf,
        pass: PathBuf,
    }

    impl Gate {
        fn finish(&self, pass: bool) {
            if pass {
                std::fs::write(&self.pass, "").unwrap();
            }
            std::fs::write(&self.open, "").unwrap();
        }
    }

    /// A finished work step on t1, main moved past its base, and a prep check
    /// that blocks until the test opens the gate.
    async fn fixture(dir: &TestDir) -> (Shared, Gate) {
        let mut app = git_workspace(dir).await;
        review_fixture(&mut app);
        let gate = Gate {
            open: dir.0.join("check-open"),
            pass: dir.0.join("check-pass"),
        };
        let mut config = app.reload_config();
        config.review.enabled = true;
        config.review.profile = Some("codex".into());
        // Bounded, so a failing test never leaves the check running. Without
        // the pass file only the task's tree fails; main has no new.txt.
        config.merge.check = Some(Checks::Command(format!(
            "i=0; until [ -e '{}' ] || [ $i -ge 2400 ]; do sleep 0.05; i=$((i+1)); done; test -e '{}' || test ! -e new.txt",
            gate.open.display(),
            gate.pass.display()
        )));
        config.write_atomic(&app.config_file).unwrap();
        app.reload_config();
        app.with_task("t1", |task| {
            task.dispatched_at = Some(1);
            task.add_step("Work".into(), None);
            task.steps[0].status = StepStatus::Done;
            task.last_step_kind = Some(StepKind::Work);
            Ok(())
        })
        .unwrap();
        std::fs::write(app.repo.join("base.txt"), "base moved\n").unwrap();
        git::run_git(&app.repo, &["add", "base.txt"]).await.unwrap();
        git::run_git(&app.repo, &["commit", "--quiet", "-m", "Base moved"])
            .await
            .unwrap();
        (app, gate)
    }

    /// Runs the ticker's prep and review scheduling until the reviewer starts.
    async fn start(app: &Shared) -> crate::review::Review {
        prepare::schedule(app);
        crate::test_wait::timeout(async {
            loop {
                schedule_reviews(app);
                let task = app.task("t1").unwrap();
                if let Some(round) = task.review
                    && !app.review_starting.lock().unwrap().contains("t1")
                {
                    break round;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the reviewer starts while the prep check runs")
    }

    fn preparing(app: &Shared) -> bool {
        app.merge_preparing.lock().unwrap().contains("t1")
    }

    async fn prepared(app: &Shared) {
        crate::test_wait::timeout(async {
            while preparing(app) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the prep check finishes");
    }

    fn verdict(app: &Shared, reviewer: &str, verdict: Verdict, summary: &str) {
        let file = app.task(reviewer).unwrap().events_file().unwrap();
        crate::client::append_event(
            file.parent().unwrap(),
            file.file_name().unwrap().to_str().unwrap(),
            &AgentEvent::Review {
                verdict,
                summary: summary.into(),
                criteria: Vec::new(),
            },
        )
        .unwrap();
    }

    fn checks(round: &crate::review::Review) -> serde_json::Value {
        serde_json::to_value(round).unwrap()["checks"].clone()
    }

    async fn kill(app: &Shared, id: &str) {
        if let Some(term) = app.term(id) {
            term.kill_and_wait().await;
        }
    }

    /// An idle Codex-like agent for `id` that records each message it receives.
    async fn message_agent(
        app: &Shared,
        id: &str,
        cwd: &Path,
        received: &Path,
    ) -> std::sync::Arc<crate::pty::Terminal> {
        let term = crate::pty::Terminal::spawn_hosted(
            crate::pty::Spawn {
                program: "/usr/bin/python3",
                args: &[
                    Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("tests/data/message_agent.py")
                        .display()
                        .to_string(),
                    "codex".into(),
                    "idle".into(),
                    received.display().to_string(),
                ],
                cwd,
                env: &[("PATH".into(), "/usr/bin:/bin".into())],
                cols: 160,
                rows: 40,
            },
            |_| {},
        )
        .unwrap();
        crate::test_wait::timeout(async {
            while !term.read_screen(0, 0).bracketed_paste {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        app.terms.lock().unwrap().insert(id.into(), term.clone());
        app.agent_states.lock().unwrap().insert(
            id.into(),
            crate::monitor::HookState::new(crate::model::AgentState::Idle, crate::model::now_ms()),
        );
        term
    }

    async fn contains_base(path: &Path, repo: &Path, head: &str) -> bool {
        let base = git::head_sha(repo).await.unwrap();
        git::run_git(path, &["merge-base", "--is-ancestor", &base, head])
            .await
            .is_ok()
    }

    #[tokio::test]
    async fn the_reviewer_starts_after_the_base_merge_while_the_prep_check_runs() {
        let dir = TestDir::new();
        let (app, gate) = fixture(&dir).await;
        let round = start(&app).await;
        let task = app.task("t1").unwrap();
        assert!(preparing(&app), "the prep check is still running");
        assert_eq!(task.prepared_steps, 0);
        assert_eq!(round.state, ReviewState::Running);
        assert_eq!(checks(&round), "running");
        let path = task.worktree.clone().unwrap();
        let head = round.pin.head.clone().expect("the round is pinned");
        assert!(
            contains_base(&path, &app.repo, &head).await,
            "the reviewer reads the integrated tree"
        );
        let prompt = app.task(&round.reviewer).unwrap().prompt;
        let tree = crate::merge::tree(&path).await.unwrap();
        assert!(prompt.contains(&format!("Review-prep checks for tree {tree} are running")));
        assert!(prompt.contains("passed, waiting for checks"));
        assert!(!prompt.contains("Recorded checks for tree"));
        gate.finish(true);
        prepared(&app).await;
        assert_eq!(app.task("t1").unwrap().prepared_steps, 1);
        kill(&app, &round.reviewer).await;
    }

    #[tokio::test]
    async fn a_running_reviewer_is_told_when_the_prep_check_passes() {
        let dir = TestDir::new();
        let (app, gate) = fixture(&dir).await;
        let round = start(&app).await;
        kill(&app, &round.reviewer).await;
        let received = dir.0.join("reviewer-received");
        let reviewer = message_agent(&app, &round.reviewer, &dir.0, &received).await;
        schedule_reviews(&app);
        assert!(
            !std::fs::read_to_string(&received)
                .unwrap_or_default()
                .contains("Review-prep checks passed"),
            "nothing is sent while the check runs"
        );
        gate.finish(true);
        prepared(&app).await;
        crate::test_wait::timeout(async {
            while !std::fs::read_to_string(&received)
                .unwrap_or_default()
                .contains("Review-prep checks passed")
            {
                schedule_reviews(&app);
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the reviewer hears the check result");
        let tree = app.task("t1").unwrap().check.unwrap().tree;
        assert!(
            std::fs::read_to_string(&received)
                .unwrap()
                .contains(&format!("Recorded checks for tree {tree}: passed"))
        );
        crate::test_wait::timeout(async {
            while app.task("t1").unwrap().review.unwrap().pin.checks.is_some() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the notice is recorded once");
        let round = app.task("t1").unwrap().review.unwrap();
        assert_eq!(round.state, ReviewState::Running);
        // Told once, a later pass applies at once.
        verdict(&app, &round.reviewer, Verdict::Pass, "Checked.");
        apply_events(&app).await.unwrap();
        assert_eq!(
            app.task("t1").unwrap().review.unwrap().state,
            ReviewState::Passed
        );
        reviewer.kill_and_wait().await;
    }

    #[tokio::test]
    async fn a_pass_before_the_check_finishes_waits_and_applies_when_it_passes() {
        let dir = TestDir::new();
        let (app, gate) = fixture(&dir).await;
        let round = start(&app).await;
        verdict(&app, &round.reviewer, Verdict::Pass, "Looks right.");
        apply_events(&app).await.unwrap();
        let task = app.task("t1").unwrap();
        let held = task.review.clone().unwrap();
        assert!(preparing(&app));
        assert_eq!(held.state, ReviewState::Running);
        assert_eq!(checks(&held), "held");
        assert_eq!(held.summary.as_deref(), Some("Looks right."));
        assert_eq!(app.phase(&task), "reviewing");
        // The row shows the running prep check once its shell opens; `treadle
        // show` shows the hold.
        let view = crate::test_wait::timeout(async {
            loop {
                let view = app.view(&app.task("t1").unwrap());
                if view.workspace_status.key == "checking" {
                    break view;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the prep check shows on the row");
        let head = held.pin.head.as_deref().unwrap();
        assert!(crate::client::task_text(&view).contains(&format!(
            "\nreview: passed, waiting for checks at {}\n",
            &head[..7]
        )));
        assert!(
            merges::readiness(&app, &task, true)
                .iter()
                .any(|reason| reason.contains("review has not passed"))
        );
        gate.finish(true);
        prepared(&app).await;
        let task = app.task("t1").unwrap();
        let round = task.review.clone().unwrap();
        assert_eq!(task.prepared_steps, 1);
        assert_eq!(round.state, ReviewState::Passed);
        assert_eq!(checks(&round), serde_json::Value::Null);
        assert_eq!(round.summary.as_deref(), Some("Looks right."));
        assert_eq!(app.phase(&task), "done");
        kill(&app, &round.reviewer).await;
    }

    #[tokio::test]
    async fn a_held_pass_reads_passed_waiting_for_checks_once_no_check_runs() {
        let dir = TestDir::new();
        let (app, _gate) = fixture(&dir).await;
        app.with_task("t1", |task| {
            task.review = Some(crate::review::Review {
                criteria: Vec::new(),
                visual: None,
                reviewer: "t2".into(),
                state: ReviewState::Running,
                summary: Some("Looks right.".into()),
                at_steps: 1,
                requested_at: 1,
                finished_at: Some(2),
                pin: crate::review::Pin {
                    checks: Some(PrepChecks::Held),
                    ..Default::default()
                },
            });
            Ok(())
        })
        .unwrap();
        let status = app.view(&app.task("t1").unwrap()).workspace_status;
        assert_eq!(status.key, "reviewing");
        assert_eq!(status.name, "In review");
        assert_eq!(status.detail, "Passed, waiting for checks.");
        assert!(!app.review_queued(&app.task("t1").unwrap()));
    }

    #[tokio::test]
    async fn a_failed_prep_check_closes_the_review_without_a_verdict_and_adds_the_fix_step() {
        let dir = TestDir::new();
        let (app, gate) = fixture(&dir).await;
        let round = start(&app).await;
        assert!(app.term(&round.reviewer).is_some());
        gate.finish(false);
        prepared(&app).await;
        crate::test_wait::timeout(async {
            while app.term(&round.reviewer).is_some() {
                schedule_reviews(&app);
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the reviewer is closed");
        let task = app.task("t1").unwrap();
        let ended = task.review.clone().unwrap();
        assert_eq!(ended.reviewer, round.reviewer);
        assert_eq!(ended.state, ReviewState::Failed);
        assert_eq!(checks(&ended), "failed");
        assert!(ended.criteria.is_empty());
        assert!(!ended.evidence_rejected());
        let fix = task.steps.last().unwrap();
        assert_eq!(fix.title, "Fix checks");
        assert_eq!(fix.kind, StepKind::Merge);
        assert_ne!(fix.status, StepStatus::Done);
        // The worker fixes the checks; a new review starts after that step.
        std::fs::write(&gate.pass, "").unwrap();
        app.with_task("t1", |task| {
            task.steps.last_mut().unwrap().status = StepStatus::Done;
            task.last_step_kind = Some(StepKind::Merge);
            Ok(())
        })
        .unwrap();
        let next = crate::test_wait::timeout(async {
            loop {
                prepare::schedule(&app);
                schedule_reviews(&app);
                if let Some(next) = app
                    .task("t1")
                    .unwrap()
                    .review
                    .filter(|next| next.reviewer != round.reviewer)
                    && !app.review_starting.lock().unwrap().contains("t1")
                {
                    break next;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("a new review starts after the fix step");
        assert_eq!(next.state, ReviewState::Running);
        prepared(&app).await;
        kill(&app, &next.reviewer).await;
    }

    #[tokio::test]
    async fn requested_changes_reach_the_worker_before_the_check_finishes() {
        let dir = TestDir::new();
        let (app, gate) = fixture(&dir).await;
        let received = dir.0.join("received");
        let worker = message_agent(&app, "t1", &dir.0, &received).await;
        app.with_task("t1", |task| {
            task.agent = Some(crate::model::Agent::Codex);
            task.run.running = true;
            task.run.session = Some(crate::model::Session {
                agent: crate::model::Agent::Codex,
                id: "saved-worker".into(),
            });
            Ok(())
        })
        .unwrap();
        let round = start(&app).await;
        verdict(
            &app,
            &round.reviewer,
            Verdict::Changes,
            "Blocking: rename the missing helper.",
        );
        apply_events(&app).await.unwrap();
        assert_eq!(
            app.task("t1").unwrap().review.unwrap().state,
            ReviewState::Changes
        );
        crate::test_wait::timeout(async {
            while !std::fs::read_to_string(&received)
                .unwrap_or_default()
                .contains("rename the missing helper")
            {
                fix::schedule(&app);
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the findings reach the worker");
        assert!(preparing(&app), "the prep check is still running");
        assert_eq!(app.task("t1").unwrap().prepared_steps, 0);
        gate.finish(true);
        prepared(&app).await;
        kill(&app, &round.reviewer).await;
        worker.kill_and_wait().await;
    }
}

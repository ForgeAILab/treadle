use super::*;

pub(in crate::daemon) fn schedule(app: &Shared) {
    if !app.has_git() {
        return;
    }
    let tasks = { app.store.lock().unwrap().tasks.clone() };
    for task in tasks {
        let repaired = finished_conflict_repair(&task);
        if task.settled
            || task.workspace.is_some()
            || task.review_of.is_some()
            || task.dispatched_at.is_none()
            || !repaired && !prep_readiness(app, &task).is_empty()
        {
            continue;
        }
        let unprepared = members(app, &task)
            .into_iter()
            .filter(|member| member.prepared_steps != member.steps.len())
            .collect::<Vec<_>>();
        // A round that started early waits for this prep, even after a restart.
        let review_due = unprepared.iter().any(|member| {
            super::super::review::automatic_ready(app, member)
                || super::super::review::early::waiting(member)
        });
        let merge_done = unprepared
            .iter()
            .any(|member| member.id == task.id && member.last_step_kind == Some(StepKind::Merge));
        if !review_due && !merge_done && !repaired {
            continue;
        }
        if !app.merge_preparing.lock().unwrap().insert(task.id.clone()) {
            continue;
        }
        let app = app.clone();
        tokio::spawn(async move {
            if let Err(error) = before_review(&app, &task.id).await {
                eprintln!("treadle: prepare {}: {error}", task.id);
            }
            app.merge_preparing.lock().unwrap().remove(&task.id);
        });
    }
}

fn finished_conflict_repair(task: &TaskRecord) -> bool {
    !super::delivery::repairing(task)
        && task.merge.as_ref().is_some_and(|record| {
            record.state == MergeState::Conflicts
                && !record.held
                && record.stage != "cancelled"
                && task.steps.iter().any(|step| {
                    Some(&step.id) == record.resolve_step.as_ref()
                        && step.status == StepStatus::Done
                })
        })
}

async fn release_finished_conflict(app: &Shared, task: &TaskRecord) -> Result<bool> {
    if !finished_conflict_repair(task) {
        return Ok(true);
    }
    let path = task
        .worktree
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("task has no worktree"))?;
    if git::run_git(path, &["rev-parse", "--verify", "MERGE_HEAD"])
        .await
        .is_ok()
    {
        return Ok(false);
    }
    ensure!(task.branch.is_some(), "task has no branch");
    let files = queue::prediction(app, task).await?;
    if !files.is_empty() {
        let base = base(app, task)?;
        resolve(
            app,
            task,
            &base,
            MergeState::Conflicts,
            &format!("Conflicted files:\n{}", files.join("\n")),
            false,
            None,
        )
        .await?;
        update(app, &task.id, |record| record.changed_files = files)?;
        return Ok(false);
    }
    update(app, &task.id, |record| {
        record.state = MergeState::Queued;
        record.stage = "resolved".into();
        record.error = None;
        record.reason = None;
        record.blockers.clear();
        record.resolve_message = None;
    })?;
    Ok(true)
}

pub(in crate::daemon) async fn before_review(app: &Shared, id: &str) -> Result<bool> {
    Ok(prepare(app, id).await?.is_none())
}

pub(in crate::daemon) async fn prepare(app: &Shared, id: &str) -> Result<Option<String>> {
    prepare_kind(app, id, crate::workspace_status::CheckKind::Worker).await
}

pub(super) async fn before_landing(app: &Shared, id: &str) -> Result<bool> {
    Ok(
        prepare_kind(app, id, crate::workspace_status::CheckKind::Landing)
            .await?
            .is_none(),
    )
}

async fn prepare_kind(
    app: &Shared,
    id: &str,
    kind: crate::workspace_status::CheckKind,
) -> Result<Option<String>> {
    queue::release_finished_repairs(app);
    if !app.has_git() {
        return Ok(None);
    }
    let task = app
        .workspace_host(id, "")
        .map_err(|error| anyhow::anyhow!(error.1))?;
    if task.id == super::super::ROOT {
        return Ok(None);
    }
    let _guard = app.check_lock(&task.id).lock_owned().await;
    let gate = app.merge_gate.lock().await;
    let task = app
        .workspace_host(&task.id, "")
        .map_err(|error| anyhow::anyhow!(error.1))?;
    if !release_finished_conflict(app, &task).await? {
        return Ok(Some(
            "base merge needs resolution; finish the open merge step".into(),
        ));
    }
    let refused = kind_blockers(app, &task, kind).await?;
    if !refused.is_empty() {
        return Ok(Some(refused.join("; ")));
    }
    let config = app.reload_config().merge;
    let base = base(app, &task)?;
    let path = task.worktree.as_deref().unwrap();
    // Merge the base only for the work completion that is about to be reviewed.
    // Repairs are checked as committed, then regain the front of the queue.
    let new_work = members(app, &task).iter().any(|member| {
        member.prepared_steps != member.steps.len()
            && member
                .last_step_kind
                .or_else(|| member.steps.last().map(|step| step.kind))
                == Some(StepKind::Work)
    });
    if new_work {
        let sha = git::run_git(&app.repo, &["rev-parse", &format!("refs/heads/{base}")]).await?;
        if !merge_base(app, &task, &base, &sha).await? {
            return Ok(Some(
                "base merge needs resolution; finish the open merge step".into(),
            ));
        }
    }
    let tree = merge::tree(path).await?;
    let commands = merge::commands(path, &base, &config, false).await?;
    // Stopped at a failing main, the same work under the same check runs
    // nothing again until an explicit merge re-queues it.
    if task
        .merge
        .as_ref()
        .filter(|record| record.held)
        .and_then(|record| record.main_failure.as_ref())
        .is_some_and(|failure| failure.task_tree == tree && commands.contains(&failure.command))
    {
        return Ok(Some(super::main_check::FAILING.into()));
    }
    let proof = { merge::proof(&app.store.lock().unwrap().checks, &tree, &commands) };
    drop(gate);
    // The base is merged: reviews may start while the check runs.
    let checking = (proof.is_none()
        && !commands.is_empty()
        && kind == crate::workspace_status::CheckKind::Worker)
        .then(|| super::super::review::early::checking(app, &members(app, &task), &tree));
    let report = if let Some(proof) = proof {
        proof
    } else {
        check_locked(app, &task, &config, &commands, kind).await?
    };
    let _gate = app.merge_gate.lock().await;
    ensure!(
        report.tree == tree && tree == merge::tree(path).await?,
        "task worktree changed during preparation"
    );
    let task = app
        .workspace_host(&task.id, "")
        .map_err(|error| anyhow::anyhow!(error.1))?;
    let refused = kind_blockers(app, &task, kind).await?;
    if !refused.is_empty() {
        return Ok(Some(refused.join("; ")));
    }
    if !report.passed() {
        drop(_gate);
        let sha = git::run_git(&app.repo, &["rev-parse", &format!("refs/heads/{base}")]).await?;
        if super::main_check::stop(app, &task, &sha, &config, &report).await? {
            return Ok(Some(super::main_check::FAILING.into()));
        }
        let tail = report
            .entries
            .iter()
            .filter(|entry| !entry.passed)
            .map(|entry| format!("{}\n{}", entry.command, entry.tail))
            .collect::<Vec<_>>()
            .join("\n");
        update(app, &task.id, |record| {
            record.log = Some(report.log.clone())
        })?;
        if config.auto != merge::Auto::Off {
            update(app, &task.id, |record| {
                record.automatic = true;
                record.auto_stopped = true;
            })?;
            queue::hold(app, &task.id, MergeState::CheckFailed, &tail)?;
        } else {
            resolve(
                app,
                &task,
                &base,
                MergeState::CheckFailed,
                &tail,
                true,
                None,
            )
            .await?;
        }
        // End the early start before settling rounds, so none launches after.
        drop(checking);
        super::super::review::early::checks_finished(app, &task.id, None).await;
        return Ok(Some(format!("checks failed: {tail}")));
    }
    if !report.reusable {
        return Ok(Some(
            "check passed but cannot be reused; commit the worktree and run treadle check".into(),
        ));
    }
    record_proof(app, &task, &report);
    drop(_gate);
    super::super::review::early::checks_finished(app, &task.id, Some(&report)).await;
    drop(checking);
    Ok(None)
}

/// Review prep may run while a reviewer reads the tree; landing may not.
async fn kind_blockers(
    app: &Shared,
    task: &TaskRecord,
    kind: crate::workspace_status::CheckKind,
) -> Result<Vec<String>> {
    if kind == crate::workspace_status::CheckKind::Worker {
        prep_blockers(app, task).await
    } else {
        blockers(app, task, false).await
    }
}

/// Records the passing check for every workspace member and marks their steps
/// prepared.
fn record_proof(app: &Shared, task: &TaskRecord, report: &merge::CheckReport) {
    let mut store = app.store.lock().unwrap();
    let queued = store.merge_queue.iter().any(|item| item.task == task.id);
    let mut rejoin = None;
    for member in store
        .tasks
        .iter_mut()
        .filter(|member| member.id == task.id || member.workspace.as_deref() == Some(&task.id))
    {
        member.check = Some(report.clone());
        if member.id == task.id {
            if let Some(record) = &mut member.merge {
                if record.resolve_step.is_some() {
                    record.stage = "resolved".into();
                    record.error = None;
                    // A repair the queue added takes its old place back.
                    rejoin = record.requeue.take().filter(|_| !queued && !record.held);
                    if queued || rejoin.is_some() {
                        record.queued = true;
                        record.state = MergeState::Queued;
                        record.reason = None;
                        record.blockers.clear();
                        record.resolve_message = None;
                    }
                }
            }
        }
        member.prepared_steps = member.steps.len();
    }
    if let Some(place) = rejoin {
        let at = place.at.min(store.merge_queue.len());
        store.merge_queue.insert(
            at,
            crate::merge::QueueItem {
                task: task.id.clone(),
                when_ready: place.when_ready,
                settle: place.settle,
                waiting_resolution: false,
            },
        );
    }
    app.persist(&store);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::test_support::{TestDir, git_workspace};
    use crate::merge::Checks;

    fn finished(app: &App) {
        app.with_task("t1", |task| {
            task.dispatched_at = Some(1);
            task.add_step("Feature".into(), None);
            task.steps[0].status = StepStatus::Done;
            task.last_step_kind = Some(StepKind::Work);
            Ok(())
        })
        .unwrap();
    }

    #[tokio::test]
    async fn base_merge_before_runner_review_sends_host_repair_to_the_runner() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        finished(&app);
        let (events, term) = queue::resolver_tests::runner(&app, "idle").await;
        std::fs::write(app.repo.join("file.txt"), "conflicting main\n").unwrap();
        git::run_git(&app.repo, &["commit", "--quiet", "-am", "Move main"])
            .await
            .unwrap();
        assert!(!before_review(&app, "t2").await.unwrap());
        queue::resolver_tests::wait_resolution(&app).await;
        let host = app.task("t1").unwrap();
        assert_eq!(host.merge.as_ref().unwrap().resolver.as_deref(), Some("t2"));
        queue::resolver_tests::assert_short(&queue::resolver_tests::received_text(&events));
        assert_eq!(host.steps.last().unwrap().kind, StepKind::Merge);
        assert_eq!(app.task("t2").unwrap().steps.len(), 1);
        assert!(host.run.hibernated);
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn stale_completion_merges_base_before_review_without_contacting_an_agent() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        finished(&app);
        let mut config = app.reload_config();
        config.merge.check = Some(Checks::Command("echo checked >> .treadle/runs".into()));
        config.write_atomic(&app.config_file).unwrap();
        std::fs::write(dir.0.join("base.txt"), "base\n").unwrap();
        git::run_git(&dir.0, &["add", "base.txt"]).await.unwrap();
        git::run_git(&dir.0, &["commit", "--quiet", "-m", "Base moved"])
            .await
            .unwrap();
        let base = git::head_sha(&dir.0).await.unwrap();
        assert!(before_review(&app, "t1").await.unwrap());
        let task = app.task("t1").unwrap();
        let path = task.worktree.as_deref().unwrap();
        assert!(
            git::run_git(path, &["merge-base", "--is-ancestor", &base, "HEAD"])
                .await
                .is_ok()
        );
        assert_eq!(
            git::run_git(path, &["log", "-1", "--format=%s"])
                .await
                .unwrap(),
            "Merge main into treadle/t1 (treadle)"
        );
        assert!(app.merge_resolving.lock().unwrap().is_empty());
        assert_eq!(task.prepared_steps, 1);
        assert_eq!(task.check.as_ref().unwrap().result, "passed");
        let prompt = crate::review::prompt(&task, &app.exe, None);
        assert!(prompt.contains("Recorded checks for tree"));
        assert!(prompt.contains("Do not rebuild or re-run the suites"));
        assert!(before_review(&app, "t1").await.unwrap());
        assert_eq!(
            std::fs::read_to_string(path.join(".treadle/runs"))
                .unwrap()
                .lines()
                .count(),
            1
        );
        assert_eq!(git::head_sha(&dir.0).await.unwrap(), base);
    }

    #[tokio::test]
    async fn automatic_check_failure_adds_fix_checks_instead_of_review() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        finished(&app);
        let mut config = app.reload_config();
        config.merge.check = Some(Checks::Command(
            "test ! -e new.txt || { echo initial-failure; exit 1; }".into(),
        ));
        config.write_atomic(&app.config_file).unwrap();
        assert!(!before_review(&app, "t1").await.unwrap());
        let task = app.task("t1").unwrap();
        assert!(
            std::path::Path::new(task.merge.as_ref().unwrap().log.as_deref().unwrap()).exists()
        );
        assert!(task.review.is_none());
        assert_eq!(task.steps.last().unwrap().title, "Fix checks");
        assert_eq!(task.steps.last().unwrap().kind, StepKind::Merge);
        assert!(
            task.steps
                .last()
                .unwrap()
                .note
                .as_deref()
                .unwrap()
                .contains("initial-failure")
        );
    }

    #[tokio::test]
    async fn merge_completion_checks_without_starting_review_or_invalidating_passed_work() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        finished(&app);
        app.with_task("t1", |task| {
            task.review = Some(crate::review::Review {
                criteria: Vec::new(),
                visual: None,
                reviewer: "reviewer".into(),
                state: crate::review::ReviewState::Passed,
                summary: Some("pass".into()),
                at_steps: 1,
                requested_at: 1,
                finished_at: Some(2),
                pin: Default::default(),
            });
            let step = task.add_step("Resolve merge with main".into(), None);
            let step = task.step_mut(&step.id).unwrap();
            step.kind = StepKind::Merge;
            step.status = StepStatus::Done;
            task.last_step_kind = Some(StepKind::Merge);
            Ok(())
        })
        .unwrap();
        assert!(before_review(&app, "t1").await.unwrap());
        let task = app.task("t1").unwrap();
        assert_eq!(task.prepared_steps, 2);
        assert_eq!(task.work_steps(), 1);
        assert!(!crate::review::eligible(
            &task,
            TaskStatus::Idle,
            false,
            false
        ));
        assert!(readiness(&app, &task, true).is_empty());
        assert_eq!(
            task.review.unwrap().state,
            crate::review::ReviewState::Passed
        );
        crate::daemon::review::schedule_reviews(&app);
        tokio::task::yield_now().await;
        assert!(
            app.store
                .lock()
                .unwrap()
                .tasks
                .iter()
                .all(|task| task.review_of.is_none())
        );
    }

    #[tokio::test]
    async fn scheduler_checks_a_finished_merge_step_even_when_review_is_off() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        finished(&app);
        app.with_task("t1", |task| {
            task.steps[0].kind = StepKind::Merge;
            task.last_step_kind = Some(StepKind::Merge);
            Ok(())
        })
        .unwrap();
        schedule(&app);
        crate::test_wait::timeout(async {
            while app.task("t1").unwrap().prepared_steps == 0 {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        assert!(app.task("t1").unwrap().check.is_some());
        assert!(app.task("t1").unwrap().review.is_none());
    }

    async fn repaired_conflict(dir: &TestDir) -> Shared {
        let app = git_workspace(dir).await;
        finished(&app);
        app.merge_resolving.lock().unwrap().insert("t1".into());
        let mut config = app.reload_config();
        config.merge.check = Some(Checks::Command("true".into()));
        config.write_atomic(&app.config_file).unwrap();
        app.with_task("t1", |task| {
            task.review_enabled = Some(true);
            task.review = Some(crate::review::Review {
                criteria: Vec::new(),
                visual: None,
                reviewer: "reviewer".into(),
                state: crate::review::ReviewState::Passed,
                summary: Some("pass".into()),
                at_steps: 1,
                requested_at: 1,
                finished_at: Some(2),
                pin: Default::default(),
            });
            Ok(())
        })
        .unwrap();
        std::fs::write(app.repo.join("file.txt"), "main side\n").unwrap();
        git::run_git(&app.repo, &["commit", "--quiet", "-am", "Conflicting base"])
            .await
            .unwrap();
        assert!(!before_review(&app, "t1").await.unwrap());
        let task = app.task("t1").unwrap();
        assert_eq!(task.merge.as_ref().unwrap().state, MergeState::Conflicts);
        git::run_git(
            task.worktree.as_deref().unwrap(),
            &[
                "merge", "--quiet", "--no-ff", "-X", "ours", "-m", "Repair", "main",
            ],
        )
        .await
        .unwrap();
        app.with_task("t1", |task| {
            task.steps.last_mut().unwrap().status = StepStatus::Done;
            task.last_step_kind = Some(StepKind::Merge);
            Ok(())
        })
        .unwrap();
        app
    }

    async fn await_preparation(app: &Shared) {
        crate::test_wait::timeout(async {
            while app.merge_preparing.lock().unwrap().contains("t1") {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
    }

    // Never queued, so the passing repair has no queue place to take back.
    #[tokio::test]
    async fn repaired_unqueued_conflict_shows_ready_even_if_already_prepared() {
        let dir = TestDir::new();
        let app = repaired_conflict(&dir).await;
        assert!(app.task("t1").unwrap().merge.unwrap().requeue.is_none());
        std::fs::write(app.repo.join("moved.txt"), "clean base movement\n").unwrap();
        git::run_git(&app.repo, &["add", "moved.txt"])
            .await
            .unwrap();
        git::run_git(&app.repo, &["commit", "--quiet", "-m", "Moved base"])
            .await
            .unwrap();
        let path = app.task("t1").unwrap().worktree.unwrap();
        let repaired_head = git::head_sha(&path).await.unwrap();
        app.with_task("t1", |task| {
            task.prepared_steps = task.steps.len();
            let record = task.merge.as_mut().unwrap();
            record.stage = "resolved".into();
            record.error = None;
            record.reason = Some("Resolve the merge conflicts before continuing".into());
            record.blockers = vec!["stale conflict".into()];
            Ok(())
        })
        .unwrap();
        assert_eq!(
            app.view(&app.task("t1").unwrap()).workspace_status.name,
            "Conflicts with main"
        );
        schedule(&app);
        await_preparation(&app).await;
        let task = app.task("t1").unwrap();
        let record = task.merge.as_ref().unwrap();
        assert_eq!(record.state, MergeState::Queued);
        assert_eq!(record.stage, "resolved");
        assert!(!record.queued);
        assert_eq!(record.position, None);
        assert!(record.error.is_none());
        assert!(record.reason.is_none());
        assert!(record.blockers.is_empty());
        assert!(record.resolve_message.is_none());
        assert!(record.requeue.is_none());
        assert!(app.store.lock().unwrap().merge_queue.is_empty());
        assert_eq!(git::head_sha(&path).await.unwrap(), repaired_head);
        let status = app.view(&task).workspace_status;
        assert_eq!(status.name, "Ready to merge");
        assert!(!status.detail.contains("file.txt"));
        assert_eq!(
            task.review.unwrap().state,
            crate::review::ReviewState::Passed
        );
    }

    #[tokio::test]
    async fn repaired_unqueued_conflict_against_moved_base_keeps_current_files() {
        let dir = TestDir::new();
        let app = repaired_conflict(&dir).await;
        let path = app.task("t1").unwrap().worktree.unwrap();
        std::fs::write(path.join("new.txt"), "task repair\n").unwrap();
        git::run_git(&path, &["commit", "--quiet", "-am", "Repair detail"])
            .await
            .unwrap();
        std::fs::write(app.repo.join("new.txt"), "main moved\n").unwrap();
        git::run_git(&app.repo, &["add", "new.txt"]).await.unwrap();
        git::run_git(&app.repo, &["commit", "--quiet", "-m", "Moved base"])
            .await
            .unwrap();
        schedule(&app);
        await_preparation(&app).await;
        let task = app.task("t1").unwrap();
        let record = task.merge.as_ref().unwrap();
        assert_eq!(record.state, MergeState::Conflicts);
        assert!(!record.queued);
        assert_eq!(record.changed_files, ["new.txt"]);
        assert!(app.store.lock().unwrap().merge_queue.is_empty());
        let status = app.view(&task).workspace_status;
        assert_eq!(status.name, "Conflicts with main");
        assert!(status.detail.contains("new.txt"));
        assert!(!status.detail.contains("file.txt"));
        assert_ne!(task.steps.last().unwrap().status, StepStatus::Done);
    }

    #[tokio::test]
    async fn repaired_conflict_leaves_other_open_work_visible() {
        let dir = TestDir::new();
        let app = repaired_conflict(&dir).await;
        app.with_task("t1", |task| {
            task.add_step("More work".into(), None);
            task.last_step_kind = Some(StepKind::Work);
            Ok(())
        })
        .unwrap();
        let path = app.task("t1").unwrap().worktree.unwrap();
        std::fs::write(path.join("new.txt"), "unfinished work\n").unwrap();
        schedule(&app);
        await_preparation(&app).await;
        let task = app.task("t1").unwrap();
        assert_eq!(task.merge.as_ref().unwrap().state, MergeState::Queued);
        assert_eq!(app.view(&task).workspace_status.key, "exited");
        assert_ne!(task.steps.last().unwrap().status, StepStatus::Done);
        assert!(task.check.is_none());
    }

    #[tokio::test]
    async fn repaired_queued_conflict_keeps_its_queue_position() {
        let dir = TestDir::new();
        let app = repaired_conflict(&dir).await;
        let protected = app.task("t1").unwrap().merge.unwrap().changed_files;
        app.with_task("t1", |task| {
            let record = task.merge.as_mut().unwrap();
            record.queued = true;
            record.position = Some(1);
            Ok(())
        })
        .unwrap();
        app.store
            .lock()
            .unwrap()
            .merge_queue
            .push(crate::merge::QueueItem {
                task: "t1".into(),
                when_ready: true,
                settle: true,
                waiting_resolution: true,
            });
        assert!(before_landing(&app, "t1").await.unwrap());
        let task = app.task("t1").unwrap();
        let record = task.merge.as_ref().unwrap();
        assert_eq!(record.state, MergeState::Queued);
        assert_eq!(record.changed_files, protected);
        assert!(record.queued);
        assert_eq!(record.position, Some(1));
        assert_eq!(app.store.lock().unwrap().merge_queue.len(), 1);
        assert_eq!(app.view(&task).workspace_status.name, "Queued #1");
    }

    #[tokio::test]
    async fn failed_conflict_probe_does_not_release_a_repair() {
        let dir = TestDir::new();
        let app = repaired_conflict(&dir).await;
        app.with_task("t1", |task| {
            task.branch = Some("missing-branch".into());
            Ok(())
        })
        .unwrap();
        assert!(before_review(&app, "t1").await.is_err());
        let record = app.task("t1").unwrap().merge.unwrap();
        assert_eq!(record.state, MergeState::Conflicts);
        assert!(!record.changed_files.is_empty());
    }
}

#[cfg(test)]
mod pending_review_tests {
    use super::*;
    use crate::daemon::test_support::{TestDir, git_workspace};
    use crate::merge::Checks;

    #[tokio::test]
    async fn repaired_initial_gate_starts_its_missing_work_review() {
        let dir = TestDir::new();
        let mut app = git_workspace(&dir).await;
        crate::daemon::test_support::review_fixture(&mut app);
        let mut config = app.reload_config();
        config.review.enabled = true;
        config.review.profile = Some("codex".into());
        config.merge.check = Some(Checks::Command("false".into()));
        config.write_atomic(&app.config_file).unwrap();
        app.with_task("t1", |task| {
            task.dispatched_at = Some(1);
            task.add_step("Work".into(), None);
            task.steps[0].status = StepStatus::Done;
            task.last_step_kind = Some(StepKind::Work);
            Ok(())
        })
        .unwrap();
        assert!(!before_review(&app, "t1").await.unwrap());
        config.merge.check = Some(Checks::Command("true".into()));
        config.write_atomic(&app.config_file).unwrap();
        std::fs::write(app.repo.join("moved.txt"), "moved while fixing checks").unwrap();
        git::run_git(&app.repo, &["add", "moved.txt"])
            .await
            .unwrap();
        git::run_git(&app.repo, &["commit", "--quiet", "-m", "Moved base"])
            .await
            .unwrap();
        app.with_task("t1", |task| {
            task.steps.last_mut().unwrap().status = StepStatus::Done;
            task.last_step_kind = Some(StepKind::Merge);
            Ok(())
        })
        .unwrap();
        assert!(before_review(&app, "t1").await.unwrap());
        let task = app.task("t1").unwrap();
        assert!(task.review.is_none());
        assert!(crate::review::eligible(
            &task,
            TaskStatus::Idle,
            false,
            false
        ));
        crate::daemon::test_support::await_review(&app, "t1").await;
    }

    // t121: the resolve step lands on the owner after its last work step, so
    // the review that never ran is refused once that merge step closes.
    #[tokio::test]
    async fn resolve_step_after_unreviewed_work_still_lets_the_review_start() {
        let dir = TestDir::new();
        let mut app = git_workspace(&dir).await;
        crate::daemon::test_support::review_fixture(&mut app);
        let mut config = app.reload_config();
        config.review.enabled = true;
        config.review.profile = Some("codex".into());
        config.merge.check = Some(Checks::Command("true".into()));
        config.write_atomic(&app.config_file).unwrap();
        // No resolver agent: this test closes the merge step itself.
        app.merge_resolving.lock().unwrap().insert("t1".into());
        app.with_task("t1", |task| {
            task.dispatched_at = Some(1);
            task.add_step("Work".into(), None);
            task.steps[0].status = StepStatus::Done;
            task.last_step_kind = Some(StepKind::Work);
            Ok(())
        })
        .unwrap();
        std::fs::write(app.repo.join("file.txt"), "base moved\n").unwrap();
        git::run_git(&app.repo, &["commit", "--quiet", "-am", "Conflicting base"])
            .await
            .unwrap();
        assert!(!before_review(&app, "t1").await.unwrap());
        let task = app.task("t1").unwrap();
        let step = task.steps.last().unwrap();
        assert_eq!(step.title, "Resolve merge with main");
        assert_eq!(step.kind, StepKind::Merge);
        let path = task.worktree.clone().unwrap();
        git::run_git(
            &path,
            &[
                "-c",
                "core.hooksPath=/dev/null",
                "merge",
                "--quiet",
                "--no-ff",
                "-X",
                "ours",
                "-m",
                "Resolve",
                "main",
            ],
        )
        .await
        .unwrap();
        app.with_task("t1", |task| {
            task.steps.last_mut().unwrap().status = StepStatus::Done;
            task.last_step_kind = Some(StepKind::Merge);
            Ok(())
        })
        .unwrap();
        assert!(before_review(&app, "t1").await.unwrap());
        let task = app.task("t1").unwrap();
        // The counter is current; only the last-step-kind rule refuses.
        assert_eq!(task.prepared_steps, task.steps.len());
        assert!(task.review.is_none());
        assert!(crate::review::eligible(
            &task,
            TaskStatus::Idle,
            false,
            false
        ));
        crate::daemon::test_support::await_review(&app, "t1").await;
    }

    // t119: preparation runs per owner, on the owner's own steps and review
    // policy, so a guest's later work step is never prepared.
    #[tokio::test]
    async fn guest_work_step_after_owner_preparation_is_prepared_for_its_review() {
        let dir = TestDir::new();
        let mut app = git_workspace(&dir).await;
        crate::daemon::test_support::review_fixture(&mut app);
        let mut config = app.reload_config();
        config.review.enabled = true;
        config.review.profile = Some("codex".into());
        config.merge.check = Some(Checks::Command("true".into()));
        config.write_atomic(&app.config_file).unwrap();
        app.reload_config();
        app.with_task("t1", |task| {
            task.review_enabled = Some(false);
            task.dispatched_at = Some(1);
            task.add_step("Research".into(), None);
            task.steps[0].status = StepStatus::Done;
            let merge = task.add_step("Resolve merge".into(), None);
            let merge = task.step_mut(&merge.id).unwrap();
            merge.kind = StepKind::Merge;
            merge.status = StepStatus::Done;
            task.last_step_kind = Some(StepKind::Merge);
            Ok(())
        })
        .unwrap();
        {
            let mut guest = crate::daemon::test_support::task();
            guest.id = "t2".into();
            guest.workspace = Some("t1".into());
            guest.dispatched_at = Some(1);
            guest.add_step("Fix".into(), None);
            guest.steps[0].status = StepStatus::Done;
            guest.last_step_kind = Some(StepKind::Work);
            app.store.lock().unwrap().tasks.push(guest);
        }
        assert!(before_review(&app, "t2").await.unwrap());
        assert_eq!(app.task("t2").unwrap().prepared_steps, 1);
        std::fs::write(app.repo.join("moved.txt"), "new base\n").unwrap();
        git::run_git(&app.repo, &["add", "moved.txt"])
            .await
            .unwrap();
        git::run_git(&app.repo, &["commit", "--quiet", "-m", "Move base"])
            .await
            .unwrap();
        app.with_task("t2", |task| {
            let step = task.add_step("Settled reports".into(), None);
            task.step_mut(&step.id).unwrap().status = StepStatus::Done;
            task.last_step_kind = Some(StepKind::Work);
            Ok(())
        })
        .unwrap();
        let guest = app.task("t2").unwrap();
        assert!(app.review_enabled(&guest));
        assert!(crate::review::eligible(
            &guest,
            TaskStatus::Idle,
            false,
            false
        ));
        schedule(&app);
        crate::test_wait::timeout(async {
            while app.task("t2").unwrap().prepared_steps != 2 {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the guest's new work step is prepared so its review can start");
        assert!(
            app.task("t1")
                .unwrap()
                .worktree
                .unwrap()
                .join("moved.txt")
                .exists(),
            "the guest's work merges the base even after the owner's merge step"
        );
        crate::daemon::test_support::await_review(&app, "t2").await;
    }
}

#[cfg(test)]
mod review_policy_merge_tests {
    use super::*;
    use crate::daemon::test_support::{TestDir, git_workspace};
    use crate::merge::Checks;

    #[tokio::test]
    async fn automatic_check_obeys_task_and_profile_review_policy() {
        for (project, profile, override_, should_check) in [
            (false, None, Some(true), true),
            (true, Some(false), None, false),
            (false, Some(true), None, true),
            (true, Some(true), Some(false), false),
        ] {
            let dir = TestDir::new();
            let app = git_workspace(&dir).await;
            let mut config = app.reload_config();
            config.review.enabled = project;
            config.review.profile = Some("codex".into());
            config.profiles.get_mut("codex").unwrap().review =
                profile.map(crate::review::ProfileReview::Enabled);
            config.merge.check = Some(Checks::Command(
                "echo checked > .treadle/policy-check".into(),
            ));
            config.write_atomic(&app.config_file).unwrap();
            app.reload_config();
            app.with_task("t1", |task| {
                task.profile = Some("codex".into());
                task.review_enabled = override_;
                task.dispatched_at = Some(1);
                task.add_step("Work".into(), None);
                task.steps[0].status = StepStatus::Done;
                task.last_step_kind = Some(StepKind::Work);
                Ok(())
            })
            .unwrap();
            let task = app.task("t1").unwrap();
            assert_eq!(
                readiness(&app, &task, true)
                    .iter()
                    .any(|reason| reason.contains("review has not passed")),
                should_check
            );
            super::schedule(&app);
            if should_check {
                crate::test_wait::timeout(async {
                    while app.task("t1").unwrap().prepared_steps != 1 {
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    }
                })
                .await
                .unwrap();
                assert!(app.task("t1").unwrap().check.as_ref().unwrap().passed());
            } else {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                assert_eq!(app.task("t1").unwrap().prepared_steps, 0);
            }
            assert_eq!(
                task.worktree
                    .unwrap()
                    .join(".treadle/policy-check")
                    .exists(),
                should_check
            );
        }
    }
}

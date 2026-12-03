use super::{App, Shared};
use crate::model::{SpecInputState, TaskRecord};

pub(super) fn schedule(app: &Shared) {
    if app.shutting_down.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let Ok(guard) = app.lifecycle("spec-inputs").try_lock_owned() else {
        return;
    };
    let app = app.clone();
    tokio::spawn(async move {
        let _guard = guard;
        let tasks = app.store.lock().unwrap().tasks.clone();
        for task in tasks {
            if task.settled
                || task.dispatched_at.is_some()
                || task.spec.is_none()
                || task.spec_inputs.after.is_empty()
                || !task.spec_inputs.approved
                || task.run.queued_dispatch.is_some()
            {
                continue;
            }
            let Ok(guard) = app.lifecycle(&task.id).try_lock_owned() else {
                continue;
            };
            let task = match app.task(&task.id) {
                Ok(task) => task,
                Err(_) => continue,
            };
            if task.dispatched_at.is_some() || task.settled || task.run.queued_dispatch.is_some() {
                continue;
            }
            if task.spec_inputs.attempted {
                if task.spec_inputs.error.is_none() {
                    let error = task.warnings.iter().rev()
                        .find_map(|warning| warning.strip_prefix("Queued dispatch could not start: "))
                        .unwrap_or("Automatic dispatch was interrupted before it started; Dispatch to try again").to_owned();
                    let _ = app.with_task(&task.id, |saved| {
                        saved.spec_inputs.error = Some(error);
                        Ok(())
                    });
                }
                continue;
            }
            let app = app.clone();
            tokio::spawn(async move {
                let guard = std::sync::Arc::new(guard);
                let check_app = app.clone();
                let checked = task.clone();
                let ready = tokio::task::spawn_blocking(move || {
                    let path = checked.spec.as_ref()?;
                    let text = crate::specs::read_text(&check_app.repo, path).ok()?;
                    let parsed =
                        crate::specs::parse_task(&text, &check_app.specs.lock().unwrap()).ok()?;
                    // A newer edit belongs to metadata refresh before it can authorize a start.
                    let current = crate::model::SpecInputs::from_spec(&parsed, &text);
                    (current.revision == checked.spec_inputs.revision && current.approved)
                        .then(|| view(&check_app, &checked).0)
                })
                .await;
                if !matches!(ready, Ok(Some(SpecInputState::Ready))) {
                    return;
                }
                let claimed = app.with_task(&task.id, |saved| {
                    saved.spec_inputs.attempted = true;
                    saved.spec_inputs.error = None;
                    Ok(())
                });
                if claimed.is_err() || app.flush_store_durable().await.is_err() {
                    return;
                }
                let body =
                    serde_json::from_value(serde_json::json!({"fresh": true, "sender": task.lead}))
                        .unwrap();
                let result = super::dispatch::dispatch_locked(
                    app.clone(),
                    task.id.clone(),
                    body,
                    None,
                    std::time::Duration::from_secs(120),
                    guard.clone(),
                )
                .await;
                let _ = app.with_task(&task.id, |saved| {
                    saved.spec_inputs.error = result.err().map(|error| error.1);
                    Ok(())
                });
                let _ = app.flush_store().await;
            });
        }
    });
}

pub(super) fn view(app: &App, task: &TaskRecord) -> (SpecInputState, Vec<String>) {
    if task.spec_inputs.after.is_empty() {
        return (SpecInputState::None, Vec::new());
    }
    let mut state = SpecInputState::Ready;
    let mut ids = Vec::new();
    for input in &task.spec_inputs.after {
        let next = match resolve(app, input) {
            Ok(Some(record)) => {
                ids.push(record.id.clone());
                let name = crate::task_name::display(
                    record.label.as_deref(),
                    record.branch.as_deref(),
                    &record.title,
                )
                .to_owned();
                if !record.settled {
                    SpecInputState::Waiting { name }
                } else {
                    match landed(app, &record) {
                        Ok(true) => SpecInputState::Ready,
                        Ok(false) => SpecInputState::Blocked {
                            reason: format!("{name} was settled without merging"),
                        },
                        Err(error) => SpecInputState::Blocked {
                            reason: format!("{error:#}"),
                        },
                    }
                }
            }
            Ok(None) => SpecInputState::Waiting {
                name: input.clone(),
            },
            Err(error) => SpecInputState::Blocked {
                reason: format!("{error:#}"),
            },
        };
        if state == SpecInputState::Ready {
            state = next;
        }
    }
    if task.dispatched_at.is_none()
        && task.run.queued_dispatch.is_none()
        && let Some(error) = &task.spec_inputs.error
    {
        state = SpecInputState::Blocked {
            reason: error.clone(),
        };
    }
    if task.spec_inputs.attempted
        && let Some(error) = task.setup.as_ref().and_then(|setup| setup.error.as_ref())
    {
        state = SpecInputState::Blocked {
            reason: error.clone(),
        };
    }
    (state, ids)
}

fn resolve(app: &App, input: &str) -> anyhow::Result<Option<TaskRecord>> {
    let tasks = app.store.lock().unwrap().tasks.clone();
    if let Some(task) = tasks.iter().find(|task| task.spec_inputs.id == input) {
        return Ok(Some(task.clone()));
    }
    let parents = app.specs.lock().unwrap().clone();
    let path = crate::task_specs::input_spec(&app.repo, input, &parents)?;
    let matches = |task: &TaskRecord| {
        task.spec_inputs.id == input
            || path.as_ref().is_some_and(|path| {
                task.spec_file.as_ref() == Some(path)
                    || task.spec_archive.iter().any(|entry| &entry.to == path)
            })
    };
    if let Some(task) = tasks.iter().find(|task| matches(task)) {
        return Ok(Some(task.clone()));
    }
    // Only this named input may consult archived summaries/records. Ordinary spec
    // lookups continue using the inbox and never acquire an archive fallback.
    for row in super::archive::summary_records(&app.dot)?.iter() {
        let candidate = row.spec_inputs.id == input
            || path.as_ref().is_some_and(|path| {
                row.spec_file.as_ref().is_some_and(|original| {
                    original == path || {
                        let stem = original
                            .file_stem()
                            .and_then(|stem| stem.to_str())
                            .unwrap_or_default();
                        let archived = path
                            .file_stem()
                            .and_then(|stem| stem.to_str())
                            .unwrap_or_default();
                        archived == stem
                            || archived.strip_prefix(stem).is_some_and(|suffix| {
                                suffix.starts_with('-')
                                    && suffix[1..].bytes().all(|byte| byte.is_ascii_digit())
                            })
                    }
                })
            });
        if candidate
            && let Some(task) = super::archive::record(&app.dot, &row.id)?
            && matches(&task)
        {
            return Ok(Some(task));
        }
    }
    Ok(None)
}

fn landed(app: &App, task: &TaskRecord) -> anyhow::Result<bool> {
    if !task.settled {
        return Ok(false);
    }
    if task
        .merge
        .as_ref()
        .is_some_and(|record| record.state == crate::merge::State::Merged)
    {
        return Ok(true);
    }
    let commit = task
        .report_git
        .as_ref()
        .map(|git| git.tip_sha.as_str())
        .filter(|sha| !sha.is_empty())
        .or_else(|| {
            task.merge
                .as_ref()
                .and_then(|record| record.commit.as_deref())
        });
    let Some(commit) = commit else {
        return Ok(false);
    };
    let base = task
        .base_branch
        .clone()
        .or_else(|| app.root.lock().unwrap().branch.clone())
        .unwrap_or_else(|| "HEAD".into());
    let output = std::process::Command::new("git")
        .args(["merge-base", "--is-ancestor", commit, &base])
        .current_dir(&app.repo)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => anyhow::bail!(
            "check input {} landing: {}",
            task.id,
            String::from_utf8_lossy(&output.stderr).trim()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn fixture(
        profile: &str,
        status: &str,
        with_inputs: bool,
    ) -> (super::super::test_support::TestDir, Shared, String) {
        let dir = super::super::test_support::TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        std::fs::write(
            app.repo.join("SPEC.md"),
            "---\nid: core\ntype: module-design\n---\n",
        )
        .unwrap();
        *app.specs.lock().unwrap() = crate::specs::scan(&app.repo);
        std::fs::create_dir_all(app.dot.join("tasks")).unwrap();
        std::fs::write(app.dot.join("tasks/upstream.md"), "---\nid: upstream\ntype: task-spec\ntitle: Upstream\nparent: core\nstatus: active\n---\n").unwrap();
        app.with_task("t1", |task| {
            task.spec_file = Some(".treadle/tasks/upstream.md".into());
            task.spec_inputs.id = "upstream".into();
            task.dispatched_at = Some(1);
            Ok(())
        })
        .unwrap();
        let after = if with_inputs {
            "after: [upstream]\n"
        } else {
            ""
        };
        std::fs::write(app.dot.join("tasks/downstream.md"), format!("---\nid: downstream\ntype: task-spec\ntitle: Downstream\nparent: core\nprofile: {profile}\nstatus: {status}\n{after}---\n## Request\nUse the finished input.\n## Steps\n1. Implement\n")).unwrap();
        let mut config = crate::config::Config::default();
        let mut shell = config.profiles["codex"].clone();
        shell.agent = crate::model::Agent::Shell;
        shell.args = vec!["-c".into(), "printf started >> .start-count".into()];
        config.profiles.insert("spec-shell".into(), shell);
        config.write_atomic(&app.config_file).unwrap();
        super::super::tasks::TaskSpecSync::default()
            .refresh(&app)
            .await;
        let id = app
            .store
            .lock()
            .unwrap()
            .tasks
            .iter()
            .find(|task| task.spec_inputs.id == "downstream")
            .unwrap()
            .id
            .clone();
        (dir, app, id)
    }

    fn finish_input(app: &Shared) {
        app.with_task("t1", |task| {
            task.settled = true;
            task.merge = Some(crate::merge::Record {
                state: crate::merge::State::Merged,
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
    }

    async fn drain(app: &Shared, id: &str) {
        crate::test_wait::timeout(async {
            let cycle = app.lifecycle("spec-inputs").lock_owned().await;
            drop(cycle);
            let _task = app.lifecycle(id).lock_owned().await;
        })
        .await
        .expect("input scheduler finishes");
    }

    async fn restarted(app: Shared) -> Shared {
        app.flush_store().await.unwrap();
        let mut fresh = super::super::test_support::app();
        let inner = std::sync::Arc::get_mut(&mut fresh).unwrap();
        inner.repo = app.repo.clone();
        inner.dot = app.dot.clone();
        inner.common = app.common.clone();
        inner.state_file = app.state_file.clone();
        inner.config_file = app.config_file.clone();
        inner.exe = app.exe.clone();
        *inner.specs.lock().unwrap() = app.specs.lock().unwrap().clone();
        *inner.store.lock().unwrap() =
            serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
        drop(app);
        fresh
    }

    async fn assert_one_launch(app: &Shared, id: &str) {
        let task = app.task(id).unwrap();
        assert!(task.dispatched_at.is_some());
        assert!(task.workspace.is_none());
        assert_ne!(task.worktree.as_ref().unwrap(), &app.repo);
        assert_eq!(
            task.base_sha,
            Some(crate::git::head_sha(&app.repo).await.unwrap())
        );
        assert_eq!(task.profile.as_deref(), Some("spec-shell"));
        let term = app.term(id).unwrap();
        crate::test_wait::timeout(async {
            while term.exit_code().is_none() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("fixture shell exits");
        assert_eq!(
            std::fs::read_to_string(task.worktree.unwrap().join(".start-count")).unwrap(),
            "started"
        );
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn waiting_spec_starts_once_after_restart_and_overlapping_ticks() {
        let (_dir, app, id) = fixture("spec-shell", "active", true).await;
        app.with_task(&id, |task| {
            task.lead = Some("root".into());
            Ok(())
        })
        .unwrap();
        let held = app.lifecycle(&id).lock_owned().await;
        schedule(&app);
        let cycle = app.lifecycle("spec-inputs").lock_owned().await;
        drop(cycle);
        assert!(app.task(&id).unwrap().dispatched_at.is_none());
        drop(held);
        schedule(&app);
        drain(&app, &id).await;
        assert!(app.task(&id).unwrap().dispatched_at.is_none());
        let app = restarted(app).await;
        finish_input(&app);
        for _ in 0..20 {
            schedule(&app);
        }
        drain(&app, &id).await;
        assert_one_launch(&app, &id).await;
        assert_eq!(app.task(&id).unwrap().lead.as_deref(), Some("root"));
        let before = app.task(&id).unwrap().dispatched_at;
        for _ in 0..20 {
            schedule(&app);
        }
        drain(&app, &id).await;
        assert_eq!(app.task(&id).unwrap().dispatched_at, before);
        let app = restarted(app).await;
        schedule(&app);
        drain(&app, &id).await;
        assert_eq!(app.task(&id).unwrap().dispatched_at, before);
        assert!(app.term(&id).is_none());
    }

    #[tokio::test]
    async fn drafts_and_specs_without_after_do_not_start_and_dispatch_overrides_waits() {
        for (status, inputs) in [("draft", true), ("active", false)] {
            let (_dir, app, id) = fixture("spec-shell", status, inputs).await;
            finish_input(&app);
            schedule(&app);
            drain(&app, &id).await;
            assert!(!app.task(&id).unwrap().spec_inputs.attempted);
            assert!(app.task(&id).unwrap().dispatched_at.is_none());
        }
        let (_dir, app, id) = fixture("spec-shell", "active", true).await;
        assert!(matches!(
            view(&app, &app.task(&id).unwrap()).0,
            SpecInputState::Waiting { .. }
        ));
        super::super::dispatch::dispatch(
            axum::extract::State(app.clone()),
            axum::extract::Path(id.clone()),
            axum::Json(serde_json::from_value(serde_json::json!({})).unwrap()),
        )
        .await
        .unwrap();
        assert_one_launch(&app, &id).await;
    }

    #[tokio::test]
    async fn failed_start_survives_restart_without_retry_and_a_spec_edit_allows_retry() {
        let (_dir, app, id) = fixture("unknown-profile", "active", true).await;
        finish_input(&app);
        schedule(&app);
        drain(&app, &id).await;
        let failed = app.task(&id).unwrap();
        assert!(failed.spec_inputs.attempted);
        assert!(
            failed
                .spec_inputs
                .error
                .as_ref()
                .unwrap()
                .contains("unknown profile")
        );
        assert!(matches!(
            view(&app, &failed).0,
            SpecInputState::Blocked { .. }
        ));
        let app = restarted(app).await;
        for _ in 0..10 {
            schedule(&app);
        }
        drain(&app, &id).await;
        assert_eq!(
            app.task(&id).unwrap().spec_inputs.error,
            failed.spec_inputs.error
        );
        assert!(app.task(&id).unwrap().dispatched_at.is_none());
        let path = app.dot.join("tasks/downstream.md");
        let text = std::fs::read_to_string(&path)
            .unwrap()
            .replace("unknown-profile", "spec-shell");
        std::fs::write(&path, text).unwrap();
        // Scheduling before metadata refresh cannot dispatch using stale inputs/profile.
        schedule(&app);
        drain(&app, &id).await;
        assert!(app.task(&id).unwrap().dispatched_at.is_none());
        super::super::tasks::TaskSpecSync::default()
            .refresh(&app)
            .await;
        assert!(!app.task(&id).unwrap().spec_inputs.attempted);
        schedule(&app);
        drain(&app, &id).await;
        assert_one_launch(&app, &id).await;
    }

    #[tokio::test]
    async fn durable_interrupted_attempt_is_blocked_and_only_explicit_dispatch_retries() {
        let (_dir, app, id) = fixture("spec-shell", "active", true).await;
        finish_input(&app);
        app.with_task(&id, |task| {
            task.spec_inputs.attempted = true;
            Ok(())
        })
        .unwrap();
        let app = restarted(app).await;
        schedule(&app);
        drain(&app, &id).await;
        assert!(
            app.task(&id)
                .unwrap()
                .spec_inputs
                .error
                .unwrap()
                .contains("interrupted")
        );
        assert!(app.task(&id).unwrap().dispatched_at.is_none());
        super::super::dispatch::dispatch(
            axum::extract::State(app.clone()),
            axum::extract::Path(id.clone()),
            axum::Json(serde_json::from_value(serde_json::json!({})).unwrap()),
        )
        .await
        .unwrap();
        assert_one_launch(&app, &id).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn automatic_start_uses_the_slot_queue_and_preserves_queue_failure() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, mut app, id) = fixture("claude", "active", true).await;
        let inner = std::sync::Arc::get_mut(&mut app).unwrap();
        inner.exe = inner.dot.join("treadle");
        let stub = inner.dot.join("claude");
        std::fs::write(&stub, "#!/bin/sh\nwhile IFS= read -r line; do :; done\n").unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut config = crate::config::Config::load(&app.config_file).unwrap();
        config.max_workers = 1;
        config.write_atomic(&app.config_file).unwrap();
        let holder = super::super::test_support::test_terminal().await;
        app.store.lock().unwrap().tasks.push(TaskRecord {
            id: "t99".into(),
            agent: Some(crate::model::Agent::Codex),
            dispatched_at: Some(1),
            ..Default::default()
        });
        app.terms
            .lock()
            .unwrap()
            .insert("t99".into(), holder.clone());
        finish_input(&app);
        schedule(&app);
        drain(&app, &id).await;
        let queued = app.task(&id).unwrap();
        assert!(queued.spec_inputs.attempted);
        assert!(queued.run.queued_dispatch.is_some());
        assert_eq!(
            queued.starting_reason.as_deref(),
            Some(super::super::dispatch::WAITING_FOR_SLOT)
        );
        assert!(app.term(&id).is_none());
        schedule(&app);
        drain(&app, &id).await;
        assert_eq!(
            app.task(&id)
                .unwrap()
                .run
                .queued_dispatch
                .unwrap()
                .requested_at,
            queued.run.queued_dispatch.unwrap().requested_at
        );
        assert_eq!(queued.profile.as_deref(), Some("claude"));
        let path = app.dot.join("tasks/downstream.md");
        let draft = std::fs::read_to_string(&path)
            .unwrap()
            .replace("status: active", "status: draft");
        std::fs::write(&path, draft).unwrap();
        holder.kill_and_wait().await;
        super::super::dispatch::schedule_queued(&app);
        crate::test_wait::timeout(async {
            while app.task(&id).unwrap().run.queued_dispatch.is_some() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("normal queue records its launch failure");
        schedule(&app);
        drain(&app, &id).await;
        assert!(
            app.task(&id)
                .unwrap()
                .spec_inputs
                .error
                .unwrap()
                .contains("is draft")
        );
    }

    #[test]
    fn no_inputs_never_opens_archive_and_states_include_all_resolved_ids() {
        let app = super::super::test_support::app();
        std::fs::write(app.dot.join("archive.db"), "must not open").unwrap();
        let mut dependent = TaskRecord::default();
        assert_eq!(view(&app, &dependent), (SpecInputState::None, vec![]));
        let mut first = TaskRecord {
            id: "t10".into(),
            title: "First input".into(),
            label: Some("B3".into()),
            ..Default::default()
        };
        first.spec_inputs.id = "first".into();
        let mut last = first.clone();
        last.id = "t11".into();
        last.spec_inputs.id = "last".into();
        last.settled = true;
        last.merge = Some(crate::merge::Record {
            state: crate::merge::State::Merged,
            ..Default::default()
        });
        app.store.lock().unwrap().tasks = vec![first, last];
        dependent.spec_inputs.after = vec!["first".into(), "last".into()];
        let (state, ids) = view(&app, &dependent);
        assert_eq!(state, SpecInputState::Waiting { name: "B3".into() });
        assert_eq!(ids, ["t10", "t11"]);
        app.with_task("t10", |task| {
            task.settled = true;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            view(&app, &dependent).0,
            SpecInputState::Blocked {
                reason: "B3 was settled without merging".into()
            }
        );
        app.with_task("t10", |task| {
            task.merge = Some(crate::merge::Record {
                state: crate::merge::State::Merged,
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
        assert_eq!(view(&app, &dependent).0, SpecInputState::Ready);
    }

    #[tokio::test]
    async fn archived_inputs_resolve_by_spec_id_and_keep_landing_evidence() {
        let dir = super::super::test_support::TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        app.with_task("t1", |task| {
            task.spec_inputs.id = "finished".into();
            task.settled = true;
            task.merge = Some(crate::merge::Record {
                state: crate::merge::State::Merged,
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
        super::super::archive::archive_tasks(&app, &["t1".into()])
            .await
            .unwrap();
        assert!(app.store.lock().unwrap().tasks.is_empty());
        let mut dependent = TaskRecord::default();
        dependent.spec_inputs.after = vec!["finished".into()];
        assert_eq!(
            view(&app, &dependent),
            (SpecInputState::Ready, vec!["t1".into()])
        );
        let row = app.view(&dependent);
        assert_eq!(row.input_state, SpecInputState::Ready);
        assert_eq!(row.input_task_ids, ["t1"]);
    }

    #[tokio::test]
    async fn finished_inputs_require_settlement_and_landing() {
        let dir = super::super::test_support::TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        let mut task = app.task("t1").unwrap();
        task.merge = Some(crate::merge::Record {
            state: crate::merge::State::Merged,
            ..Default::default()
        });
        assert!(!landed(&app, &task).unwrap());
        task.settled = true;
        assert!(landed(&app, &task).unwrap());
        task.merge = None;
        assert!(!landed(&app, &task).unwrap());
        let head = crate::git::head_sha(&app.repo).await.unwrap();
        task.report_git = Some(crate::model::ReportGit {
            tip_sha: head,
            ..Default::default()
        });
        assert!(landed(&app, &task).unwrap());
        crate::git::run_git(
            task.worktree.as_ref().unwrap(),
            &["commit", "--allow-empty", "-m", "Unlanded work"],
        )
        .await
        .unwrap();
        task.report_git.as_mut().unwrap().tip_sha =
            crate::git::head_sha(task.worktree.as_ref().unwrap())
                .await
                .unwrap();
        assert!(!landed(&app, &task).unwrap());
    }
}

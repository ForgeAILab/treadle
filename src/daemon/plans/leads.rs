use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Deserialize, serde::Serialize)]
pub(super) struct Choice {
    pub peer: String,
    pub files: Vec<String>,
    pub lead: String,
}

#[derive(serde::Serialize)]
pub(super) struct SharedFiles {
    pub peer: String,
    pub title: String,
    pub branch: Option<String>,
    pub files: Vec<String>,
    pub lead: String,
}

fn host(task: &TaskRecord) -> &str {
    task.workspace.as_deref().unwrap_or(&task.id)
}

fn scope(task: &TaskRecord, file: &str) -> bool {
    crate::path_ownership::matches(&task.owns, file)
        || crate::path_ownership::matches(&task.shares, file)
}

fn files(app: &Shared, tasks: &[TaskRecord]) -> Result<BTreeSet<String>, ApiError> {
    let mut paths = BTreeSet::new();
    let roots: BTreeSet<_> = std::iter::once(&app.repo)
        .chain(tasks.iter().filter_map(|task| task.worktree.as_ref()))
        .collect();
    for root in roots {
        if !root.join(".git").exists() {
            continue;
        }
        let output = std::process::Command::new("git")
            .args([
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
            ])
            .current_dir(root)
            .output()
            .map_err(anyhow::Error::from)?;
        if !output.status.success() {
            return Err(conflict("could not read shared-file paths"));
        }
        paths.extend(output.stdout.split(|byte| *byte == 0).filter_map(|path| {
            (!path.is_empty()).then(|| String::from_utf8_lossy(path).into_owned())
        }));
    }
    for task in tasks {
        paths.extend(
            task.owns
                .iter()
                .chain(&task.shares)
                .filter(|path| !path.contains(['*', '?', '[', '{']))
                .cloned(),
        );
    }
    Ok(paths)
}

pub(super) fn shared_files(app: &Shared, task: &TaskRecord) -> Result<Vec<SharedFiles>, ApiError> {
    let tasks = app.store.lock().unwrap().tasks.clone();
    overlaps(task, &tasks, &files(app, &tasks)?)
}

fn overlaps(
    task: &TaskRecord,
    tasks: &[TaskRecord],
    files: &BTreeSet<String>,
) -> Result<Vec<SharedFiles>, ApiError> {
    let mut result = Vec::new();
    for peer in tasks.iter().filter(|peer| {
        !peer.settled
            && peer.workspace.is_none()
            && host(peer) != host(task)
            && peer.worktree.is_some()
            && peer.review_of.is_none()
            && peer.merge_of.is_none()
    }) {
        let shared: Vec<_> = files
            .iter()
            .filter(|file| {
                scope(task, file)
                    && tasks.iter().any(|member| {
                        !member.settled && host(member) == peer.id && scope(member, file)
                    })
            })
            .cloned()
            .collect();
        if shared.is_empty() {
            continue;
        }
        for file in shared {
            let lead = tasks
                .iter()
                .filter(|candidate| {
                    !candidate.settled
                        && candidate.workspace.is_none()
                        && candidate.worktree.is_some()
                        && candidate.review_of.is_none()
                        && candidate.merge_of.is_none()
                        && tasks.iter().any(|member| {
                            !member.settled && host(member) == candidate.id && scope(member, &file)
                        })
                })
                .min_by_key(|candidate| {
                    let owns = tasks.iter().any(|member| {
                        !member.settled
                            && host(member) == candidate.id
                            && crate::path_ownership::matches(&member.owns, &file)
                    });
                    (
                        !owns,
                        candidate.dispatched_at.unwrap_or(u64::MAX),
                        &candidate.id,
                    )
                })
                .map(|candidate| candidate.id.clone())
                .unwrap_or_else(|| host(task).into());
            result.push(SharedFiles {
                peer: peer.id.clone(),
                title: peer.title.clone(),
                branch: peer.branch.clone(),
                files: vec![file],
                lead,
            });
        }
    }
    Ok(result)
}

pub(super) async fn apply(
    app: &Shared,
    task: &TaskRecord,
    choices: Vec<Choice>,
) -> Result<(), ApiError> {
    let _guard = app.lifecycle("plan-file-leads").lock_owned().await;
    let before = app.store.lock().unwrap().tasks.clone();
    let paths = files(app, &before)?;
    let overlaps = overlaps(task, &before, &paths)?;
    let mut selected = BTreeMap::new();
    for choice in &choices {
        if !overlaps.iter().any(|row| row.peer == choice.peer) {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "unknown shared-file peer".into(),
            ));
        }
        if choice.files.is_empty()
            || choice.files.iter().any(|file| {
                !overlaps
                    .iter()
                    .any(|row| row.peer == choice.peer && row.files.contains(file))
                    || (choice.lead != host(task)
                        && !overlaps
                            .iter()
                            .any(|row| row.peer == choice.lead && row.files.contains(file)))
            })
        {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "unknown shared file or lead".into(),
            ));
        }
        for file in &choice.files {
            if selected
                .insert(file.clone(), choice.lead.clone())
                .is_some_and(|old| old != choice.lead)
            {
                return Err(ApiError(
                    StatusCode::BAD_REQUEST,
                    "shared file has conflicting leads".into(),
                ));
            }
        }
    }
    for row in &overlaps {
        for file in &row.files {
            selected
                .entry(file.clone())
                .or_insert_with(|| row.lead.clone());
        }
    }
    if selected.is_empty() {
        return Ok(());
    }
    let mut changed = Vec::new();
    {
        let mut store = app.store.lock().unwrap();
        for member in store.tasks.iter_mut().filter(|member| {
            !member.settled
                && (host(member) == host(task)
                    || overlaps.iter().any(|row| row.peer == host(member)))
        }) {
            let applicable: Vec<_> = selected
                .iter()
                .filter(|(file, _)| scope(member, file))
                .collect();
            if applicable.is_empty() {
                continue;
            }
            let transferred: BTreeSet<_> =
                applicable.iter().map(|(file, _)| file.as_str()).collect();
            let mut owns = BTreeSet::new();
            for pattern in &member.owns {
                if transferred
                    .iter()
                    .any(|file| crate::path_ownership::matches(&[pattern.clone()], file))
                {
                    owns.extend(
                        paths
                            .iter()
                            .filter(|file| {
                                !transferred.contains(file.as_str())
                                    && crate::path_ownership::matches(&[pattern.clone()], file)
                            })
                            .cloned(),
                    );
                } else {
                    owns.insert(pattern.clone());
                }
            }
            for (file, lead) in applicable {
                if host(member) == lead {
                    owns.insert(file.clone());
                    member.shares.retain(|path| path != file);
                } else if !member.shares.contains(file) {
                    member.shares.push(file.clone());
                }
            }
            member.owns = owns.into_iter().collect();
            changed.push(member.id.clone());
        }
        app.persist(&store);
    }
    // Save the source of truth before publishing derived hook policies.
    app.flush_store().await?;
    let tasks = app.store.lock().unwrap().tasks.clone();
    let roots: BTreeSet<_> = tasks
        .iter()
        .filter(|task| changed.contains(&task.id))
        .filter_map(|task| task.worktree.clone())
        .collect();
    for root in roots {
        let _hooks = app
            .lifecycle(&format!("hooks:{}", root.display()))
            .lock_owned()
            .await;
        std::fs::create_dir_all(root.join(".treadle")).map_err(anyhow::Error::from)?;
        crate::commit_guard::install(&app.repo, &root, &tasks, &app.exe).await?;
    }
    for id in changed {
        refresh_brief(app, &id)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::test_support::{TestDir, git_workspace, task};

    #[test]
    fn three_workspaces_use_one_existing_lead_for_the_same_file() {
        let mut source = task();
        source.owns = vec!["file.txt".into()];
        source.worktree = Some("/source".into());
        let peer = TaskRecord {
            id: "t2".into(),
            dispatched_at: Some(1),
            worktree: Some("/peer".into()),
            owns: vec!["file.txt".into()],
            ..task()
        };
        let third = TaskRecord {
            id: "t3".into(),
            dispatched_at: Some(2),
            worktree: Some("/third".into()),
            owns: vec!["file.txt".into()],
            ..task()
        };
        let rows = overlaps(
            &source,
            &[source.clone(), peer, third],
            &BTreeSet::from(["file.txt".into()]),
        )
        .unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| row.lead == "t2"));
    }

    async fn fixture() -> (TestDir, Shared) {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let peer_path = dir.0.join("peer");
        crate::git::run_git(
            &dir.0,
            &[
                "worktree",
                "add",
                "-b",
                "peer",
                peer_path.to_str().unwrap(),
                "main",
            ],
        )
        .await
        .unwrap();
        app.with_task("t1", |task| {
            task.owns = vec!["*.txt".into()];
            task.add_step("Build".into(), None);
            task.plan.state = PlanState::Pending;
            Ok(())
        })
        .unwrap();
        app.store.lock().unwrap().tasks.push(TaskRecord {
            id: "t2".into(),
            worktree: Some(peer_path),
            branch: Some("peer".into()),
            owns: vec!["file.txt".into()],
            dispatched_at: Some(1),
            ..task()
        });
        (dir, app)
    }

    #[tokio::test]
    async fn default_lead_persists_scopes_and_both_guard_policies() {
        let (_dir, app) = fixture().await;
        let snapshot = shared_files(&app, &app.task("t1").unwrap()).unwrap();
        assert_eq!(snapshot[0].lead, "t2");
        let _ = super::super::approve_revision(app.clone(), "t1".into(), None)
            .await
            .unwrap();
        let source = app.task("t1").unwrap();
        assert!(!source.owns.contains(&"file.txt".into()));
        assert!(source.owns.contains(&"new.txt".into()));
        assert_eq!(source.shares, ["file.txt"]);
        assert_eq!(
            source.plan.input.as_deref(),
            Some("Plan approved. Start step 1.")
        );
        app.flush_store().await.unwrap();
        let stored: crate::model::Store =
            serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
        assert_eq!(stored.tasks[0].shares, ["file.txt"]);
        for id in ["t1", "t2"] {
            let task = app.task(id).unwrap();
            let admin = crate::git::run_git(
                task.worktree.as_ref().unwrap(),
                &["rev-parse", "--absolute-git-dir"],
            )
            .await
            .unwrap();
            let policy: serde_json::Value = serde_json::from_slice(
                &std::fs::read(std::path::Path::new(&admin).join("treadle-hooks/ownership.json"))
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(policy["tasks"][0]["owns"], serde_json::json!(task.owns));
            assert_eq!(policy["tasks"][0]["shares"], serde_json::json!(task.shares));
        }
    }

    #[tokio::test]
    async fn selected_lead_and_invalid_choices_are_validated_before_mutation() {
        let (_dir, app) = fixture().await;
        app.store.lock().unwrap().tasks.push(TaskRecord {
            id: "draft".into(),
            owns: vec!["file.txt".into()],
            ..task()
        });
        for (peer, files, lead) in [
            ("draft", vec!["file.txt"], "t1"),
            ("missing", vec!["file.txt"], "t1"),
            ("t2", vec!["outside.txt"], "t1"),
            ("t2", vec!["file.txt"], "missing"),
        ] {
            let error = apply(
                &app,
                &app.task("t1").unwrap(),
                vec![Choice {
                    peer: peer.into(),
                    files: files.into_iter().map(String::from).collect(),
                    lead: lead.into(),
                }],
            )
            .await
            .unwrap_err();
            assert_eq!(error.0, StatusCode::BAD_REQUEST);
            assert_eq!(app.task("t1").unwrap().owns, ["*.txt"]);
        }
        apply(
            &app,
            &app.task("t1").unwrap(),
            vec![Choice {
                peer: "t2".into(),
                files: vec!["file.txt".into()],
                lead: "t1".into(),
            }],
        )
        .await
        .unwrap();
        assert!(app.task("t1").unwrap().owns.contains(&"file.txt".into()));
        assert!(app.task("t2").unwrap().owns.is_empty());
        assert_eq!(app.task("t2").unwrap().shares, ["file.txt"]);
        assert_eq!(app.task("draft").unwrap().owns, ["file.txt"]);
        assert!(app.task("draft").unwrap().shares.is_empty());
        let snapshot = shared_files(&app, &app.task("t1").unwrap()).unwrap();
        assert_eq!(
            snapshot[0].lead, "t1",
            "the persisted owner remains the default base side"
        );
    }
}

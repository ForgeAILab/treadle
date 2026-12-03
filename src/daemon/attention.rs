use super::*;
use sha2::{Digest, Sha256};

fn revision(kind: &str, value: impl Serialize) -> String {
    format!(
        "{kind}:{:x}",
        Sha256::digest(serde_json::to_vec(&value).unwrap())
    )
}

fn identity(task: &TaskView) -> Option<(String, Option<u64>)> {
    if task.settled {
        return None;
    }
    let status = &task.workspace_status;
    let need = || {
        task.need_id
            .as_ref()
            .map(|id| (format!("need:{id}"), task.need_since))
    };
    let own = if status.is_source(&task.id) {
        status.needs.as_ref()
    } else {
        status
            .agents
            .iter()
            .find(|a| a.task == task.id)
            .and_then(|a| a.needs.as_ref())
    };
    if own.is_some_and(|n| !matches!(n, crate::workspace_status::Need::Review)) {
        return need();
    }
    if let Some(merge) = task.merge.as_ref().filter(|m| {
        m.held
            || matches!(
                m.state,
                crate::merge::State::Conflicts | crate::merge::State::CheckFailed
            )
    }) {
        return Some((
            revision(
                "merge",
                (
                    &merge.state,
                    merge.held,
                    merge.at,
                    merge.attempt,
                    &merge.error,
                    &merge.reason,
                ),
            ),
            merge.at,
        ));
    }
    if let Some(review) = task.review.as_ref().filter(|r| {
        r.state != crate::review::ReviewState::Running
            && r.at_steps
                == task
                    .steps
                    .iter()
                    .filter(|s| s.kind == StepKind::Work)
                    .count()
    }) {
        return Some((
            revision(
                "review",
                (
                    &review.reviewer,
                    review.state,
                    &review.summary,
                    review.at_steps,
                    review.requested_at,
                    &review.criteria,
                    &review.visual,
                ),
            ),
            review.finished_at,
        ));
    }
    if task.need_id.is_some() {
        return need();
    }
    if matches!(status.key.as_str(), "ready" | "done")
        && task.progress.total > 0
        && task.progress.done == task.progress.total
    {
        return Some((
            revision("finished", (&task.steps, &task.session, task.dispatched_at)),
            None,
        ));
    }
    None
}

pub(super) fn attach(app: &App, task: &mut TaskView) {
    let current = identity(task);
    let mut store = app.store.lock().unwrap();
    let entry = store.attention.entry(task.id.clone()).or_default();
    let next = current.as_ref().map(|(id, _)| id.clone());
    let changed = entry.identity != next;
    if changed {
        entry.identity = next;
        entry.since = current
            .as_ref()
            .and_then(|(_, at)| *at)
            .unwrap_or_else(now_ms);
    }
    task.attention_id = entry.identity.clone();
    task.attention_since = entry.identity.as_ref().map(|_| entry.since);
    task.unseen = entry.identity.is_some() && entry.identity != entry.seen;
    task.last_seen_at = entry.seen_at;
    if changed {
        app.persist(&store);
    }
}

/// Archived tasks are settled and never get attention again; drop their entries.
pub(super) fn forget(store: &mut Store, ids: &[String]) {
    store.attention.retain(|id, _| !ids.contains(id));
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Seen {
    attention_id: String,
    seen: bool,
}

pub(super) async fn seen(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Json(request): Json<Seen>,
) -> ApiResult<TaskView> {
    let task = views::task_view(&app, &id)?;
    if task.attention_id.as_deref() != Some(&request.attention_id) {
        return Err(conflict(
            "Attention changed; refresh before marking it seen",
        ));
    }
    {
        let mut store = app.store.lock().unwrap();
        let entry = store.attention.get_mut(&id).unwrap();
        if entry.identity.as_deref() != Some(&request.attention_id) {
            return Err(conflict(
                "Attention changed; refresh before marking it seen",
            ));
        }
        entry.seen = request.seen.then_some(request.attention_id);
        if request.seen {
            entry.seen_at = Some(now_ms());
        }
        app.persist(&store);
    }
    Ok(Json(views::task_view(&app, &id)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn seen_identity_survives_restart_and_new_attention_is_unseen() {
        let app = test_support::app();
        let mut task = test_support::task();
        task.plan.required = true;
        task.plan.state = PlanState::Pending;
        app.store.lock().unwrap().tasks.push(task);
        let view = views::task_view(&app, "t1").unwrap();
        assert!(view.unseen);
        let id = view.attention_id.clone().unwrap();
        assert!(
            !seen(
                State(app.clone()),
                UrlPath("t1".into()),
                Json(Seen {
                    attention_id: id.clone(),
                    seen: true
                })
            )
            .await
            .unwrap()
            .0
            .unseen
        );
        app.flush_store().await.unwrap();
        let restarted = test_support::app();
        *restarted.store.lock().unwrap() =
            serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
        let restored = views::task_view(&restarted, "t1").unwrap();
        assert!(restored.last_seen_at.is_some());
        let last_seen_at = restored.last_seen_at;
        assert_eq!(restored.attention_id, Some(id.clone()));
        assert_eq!(restored.need_since, view.need_since);
        assert!(!restored.unseen);
        assert!(
            seen(
                State(restarted.clone()),
                UrlPath("t1".into()),
                Json(Seen {
                    attention_id: id.clone(),
                    seen: false
                })
            )
            .await
            .unwrap()
            .0
            .unseen
        );
        assert_eq!(
            views::task_view(&restarted, "t1").unwrap().last_seen_at,
            last_seen_at
        );
        restarted
            .with_task("t1", |t| {
                t.plan.state = PlanState::Approved;
                Ok(())
            })
            .unwrap();
        let changed = views::task_view(&restarted, "t1").unwrap();
        assert_ne!(changed.attention_id, Some(id.clone()));
        assert!(
            seen(
                State(restarted),
                UrlPath("t1".into()),
                Json(Seen {
                    attention_id: id,
                    seen: true
                })
            )
            .await
            .is_err()
        );
    }

    #[test]
    fn absent_saved_values_do_not_mark_ordinary_work_unseen() {
        let app = test_support::app();
        let task = TaskRecord {
            manual: true,
            ..test_support::task()
        };
        assert!(!app.view(&task).unseen);
        let mut view = app.view(&task);
        view.workspace_status = crate::workspace_status::WorkspaceStatus::new("done");
        view.progress = Progress { done: 1, total: 1 };
        attach(&app, &mut view);
        assert!(view.unseen);
        let old = view.attention_id.clone();
        view.workspace_status = crate::workspace_status::WorkspaceStatus::new("working");
        attach(&app, &mut view);
        assert!(!view.unseen);
        assert!(view.attention_id.is_none());
        assert!(old.is_some());
    }

    #[test]
    fn review_and_merge_revisions_reopen_attention_without_poll_noise() {
        let app = test_support::app();
        let mut view = app.view(&TaskRecord {
            manual: true,
            ..test_support::task()
        });
        view.review = Some(crate::review::Review {
            reviewer: "reviewer".into(),
            state: crate::review::ReviewState::Passed,
            summary: Some("Verified".into()),
            at_steps: 0,
            requested_at: 10,
            finished_at: Some(20),
            pin: Default::default(),
            criteria: vec![],
            visual: None,
        });
        attach(&app, &mut view);
        assert!(view.unseen);
        let id = view.attention_id.clone();
        app.store
            .lock()
            .unwrap()
            .attention
            .get_mut(&view.id)
            .unwrap()
            .seen = id.clone();
        attach(&app, &mut view);
        assert!(!view.unseen);
        assert_eq!(view.attention_since, Some(20));
        // A derived failure's observed stop time can differ after a restart.
        view.review.as_mut().unwrap().finished_at = Some(21);
        attach(&app, &mut view);
        assert!(!view.unseen);
        assert_eq!(view.attention_id, id);
        view.review.as_mut().unwrap().requested_at = 25;
        view.review.as_mut().unwrap().finished_at = Some(30);
        attach(&app, &mut view);
        assert!(view.unseen);
        assert_ne!(view.attention_id, id);
        view.merge = Some(crate::merge::Record {
            held: true,
            at: Some(40),
            attempt: 1,
            ..Default::default()
        });
        attach(&app, &mut view);
        let id = view.attention_id.clone();
        app.store
            .lock()
            .unwrap()
            .attention
            .get_mut(&view.id)
            .unwrap()
            .seen = id.clone();
        view.merge.as_mut().unwrap().position = Some(4);
        attach(&app, &mut view);
        assert!(!view.unseen);
        assert_eq!(view.attention_id, id);
        view.merge.as_mut().unwrap().attempt = 2;
        attach(&app, &mut view);
        assert!(view.unseen);
        assert_ne!(view.attention_id, id);
    }

    #[tokio::test]
    async fn archiving_a_task_drops_its_attention_and_the_board_does_not_recreate_it() {
        let app = test_support::app();
        let mut settled = test_support::task();
        settled.settled = true;
        settled.settled_at = Some(1);
        let mut live = test_support::task();
        live.id = "t2".into();
        {
            let mut store = app.store.lock().unwrap();
            store.tasks.extend([settled, live]);
            for id in ["t1", "t2", "t3"] {
                store.attention.insert(
                    id.into(),
                    crate::model::Attention {
                        identity: Some(format!("finished:{id}")),
                        seen: None,
                        since: 1,
                        seen_at: None,
                    },
                );
            }
        }
        super::super::archive::archive_tasks(&app, &["t1".into()])
            .await
            .unwrap();
        let _ = app.state_view();
        let attention = app.store.lock().unwrap().attention.clone();
        assert!(!attention.contains_key("t1"));
        assert!(attention.contains_key("t2") && attention.contains_key("t3"));
        app.flush_store().await.unwrap();
        let saved: Store =
            serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
        assert!(!saved.attention.contains_key("t1"));
    }

    #[test]
    fn forgetting_keeps_other_tasks_entries() {
        let mut store = Store::default();
        for id in ["t1", "t2", "t3"] {
            store.attention.insert(id.into(), Default::default());
        }
        forget(&mut store, &["t1".into(), "t3".into()]);
        assert_eq!(store.attention.keys().collect::<Vec<_>>(), ["t2"]);
    }
}

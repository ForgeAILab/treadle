use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Action {
    request_id: String,
    project_id: String,
    target: String,
    action: String,
    expected: serde_json::Map<String, Value>,
    body: Value,
}
pub(super) struct Entry {
    request: Value,
    created: u64,
    outcome: Option<(u16, Value)>,
}
struct Guard {
    server: std::sync::Weak<Server>,
    device: String,
    project: String,
    target: String,
    epoch: String,
    expected: serde_json::Map<String, Value>,
    checked: AtomicBool,
    generation: u64,
}
tokio::task_local! { static GUARD: Guard; }

pub(in crate::daemon) fn verify(app: &App, id: &str) -> std::result::Result<(), ApiError> {
    GUARD
        .try_with(|g| {
            if id != g.target {
                return Err(conflict("stale_context"));
            }
            let server = g.server.upgrade().ok_or_else(|| conflict("unauthorized"))?;
            if !server.remote.active(&g.device)
                || *server.remote.generation.borrow() != g.generation
            {
                return Err(conflict("unauthorized"));
            }
            let tenants = server
                .tenants
                .try_lock()
                .map_err(|_| conflict("stale_context"))?;
            if !tenants
                .get(&g.project)
                .is_some_and(|t| std::ptr::eq(t.app.as_ref(), app))
            {
                return Err(not_found("project"));
            }
            drop(tenants);
            if !g.checked.load(Ordering::SeqCst) {
                let task = views::task_view(app, id)?;
                let context = state::context(&g.epoch, app, &task);
                if g.expected.iter().any(|(k, v)| context.get(k) != Some(v)) {
                    return Err(conflict("stale_context"));
                }
                g.checked.store(true, Ordering::SeqCst);
            }
            Ok(())
        })
        .unwrap_or(Ok(()))
}
pub(in crate::daemon) fn ongoing(app: &App, id: &str) -> anyhow::Result<()> {
    verify(app, id).map_err(|e| anyhow::anyhow!(e.1))
}
fn valid_uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| {
            if [8, 13, 18, 23].contains(&i) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}
fn fields(v: &Value, required: &[&str], optional: &[&str]) -> bool {
    v.as_object().is_some_and(|v| {
        required.iter().all(|k| v.contains_key(*k))
            && v.keys()
                .all(|k| required.contains(&k.as_str()) || optional.contains(&k.as_str()))
    })
}
fn validate(a: &Action) -> bool {
    let expected: &[&str] = match a.action.as_str() {
        "answer_need" | "tell" => &["task_revision", "run_id", "need_id"],
        "plan_approve" | "plan_send_back" => &["task_revision", "plan_revision"],
        "review_verdict" => &[
            "task_revision",
            "review_revision",
            "work_revision",
            "head_sha",
            "base_sha",
        ],
        "merge" | "merge_when_ready" | "retry" => &[
            "task_revision",
            "merge_revision",
            "preview_revision",
            "head_sha",
            "base_sha",
        ],
        "cancel" => &["task_revision", "merge_revision"],
        _ => return false,
    };
    if a.expected.len() != expected.len()
        || expected.iter().any(|k| !a.expected.contains_key(*k))
        || a.expected.values().any(|v| !v.is_null() && !v.is_string())
    {
        return false;
    }
    let nonblank = |k: &str| a.body[k].as_str().is_some_and(|s| !s.trim().is_empty());
    match a.action.as_str() {
        "answer_need" => {
            (fields(&a.body, &["option_id"], &[]) && nonblank("option_id"))
                || (fields(&a.body, &["text"], &[]) && nonblank("text"))
        }
        "tell" => {
            fields(&a.body, &["text"], &["now", "timeout"])
                && nonblank("text")
                && a.body.get("now").is_none_or(Value::is_boolean)
                && a.body.get("timeout").is_none_or(Value::is_u64)
        }
        "plan_approve" | "cancel" => fields(&a.body, &[], &[]),
        "plan_send_back" => fields(&a.body, &["note"], &[]) && nonblank("note"),
        "review_verdict" => {
            fields(&a.body, &["verdict"], &["note", "comments"])
                && matches!(a.body["verdict"].as_str(), Some("pass" | "changes"))
                && (a.body["verdict"] != "changes"
                    || nonblank("note")
                    || a.body["comments"]
                        .as_array()
                        .is_some_and(|comments| !comments.is_empty()))
                && a.body.get("note").is_none_or(Value::is_string)
                && a.body.get("comments").is_none_or(|v| {
                    v.as_array().is_some_and(|rows| {
                        rows.iter().all(|r| {
                            fields(r, &["note"], &["step", "evidence"])
                                && r["note"].as_str().is_some_and(|s| !s.trim().is_empty())
                                && r.get("step").is_none_or(Value::is_string)
                                && r.get("evidence").is_none_or(Value::is_string)
                        })
                    })
                })
        }
        "merge" | "merge_when_ready" => {
            fields(&a.body, &["settle"], &[]) && a.body["settle"].is_boolean()
        }
        "retry" => {
            fields(&a.body, &["settle", "when_ready"], &[])
                && a.body["settle"].is_boolean()
                && a.body["when_ready"].is_boolean()
        }
        _ => false,
    }
}
fn outcome(a: &Action, result: Option<Value>) -> Value {
    json!({"request_id":a.request_id,"project_id":a.project_id,"target":a.target,"action":a.action,"state":if result.is_some(){"completed"}else{"pending"},"result":result})
}
fn cached(entry: &Entry) -> Response {
    if let Some((status, v)) = &entry.outcome {
        (StatusCode::from_u16(*status).unwrap(), Json(v.clone())).into_response()
    } else {
        (
            StatusCode::ACCEPTED,
            Json(outcome(
                &serde_json::from_value(entry.request.clone()).unwrap(),
                None,
            )),
        )
            .into_response()
    }
}
pub(super) async fn handle(
    server: Machine,
    device: Device,
    request: Request,
    project: Option<String>,
) -> std::result::Result<Response, Response> {
    let prefix = format!("{PREFIX}/actions");
    if request.uri().query().is_some() {
        return Err(error(400, "invalid_request"));
    }
    if request.method() == Method::GET {
        if project.is_some() {
            return Err(error(400, "invalid_request"));
        }
        let id = request
            .uri()
            .path()
            .strip_prefix(&format!("{prefix}/"))
            .ok_or_else(|| error(404, "route_not_allowed"))?;
        let cache = server.remote.cache.lock().unwrap();
        let entry = cache
            .get(&(device.device_id.clone(), id.to_owned()))
            .filter(|e| e.outcome.is_none() || now_ms().saturating_sub(e.created) < 600000)
            .ok_or_else(|| error(404, "result_unknown"))?;
        return Ok(cached(entry));
    }
    if request.method() != Method::POST || request.uri().path() != prefix {
        return Err(error(404, "route_not_allowed"));
    }
    let action: Action = body(request).await?;
    if !valid_uuid(&action.request_id)
        || !ACTIONS.contains(&action.action.as_str())
        || details::segment(&action.target).is_err()
        || action.project_id.is_empty()
    {
        return Err(error(400, "invalid_request"));
    }
    if project.as_ref().is_some_and(|p| p != &action.project_id) {
        return Err(error(400, "invalid_request"));
    }
    let normalized = serde_json::to_value(&action).unwrap();
    let key = (device.device_id.clone(), action.request_id.clone());
    {
        let mut cache = server.remote.cache.lock().unwrap();
        cache.retain(|_, e| e.outcome.is_none() || now_ms().saturating_sub(e.created) < 600000);
        if let Some(entry) = cache.get(&key) {
            return if entry.request == normalized {
                Ok(cached(entry))
            } else {
                Err(error(409, "request_id_reused"))
            };
        }
        if cache
            .keys()
            .filter(|(id, _)| id == &device.device_id)
            .count()
            >= 256
        {
            return Err(error(429, "request_cache_full"));
        }
        cache.insert(
            key.clone(),
            Entry {
                request: normalized,
                created: now_ms(),
                outcome: None,
            },
        );
    }
    let pending = outcome(&action, None);
    tokio::spawn(async move {
        let r = execute(&server, &device, &action).await;
        let (status, v) = match r {
            Ok(result) => (200, outcome(&action, Some(result))),
            Err(r) => {
                let status = r.status().as_u16();
                let v = to_bytes(r.into_body(), 2 * 1024 * 1024)
                    .await
                    .ok()
                    .and_then(|b| serde_json::from_slice(&b).ok())
                    .unwrap_or(
                        json!({"error":{"code":"internal_error","message":"internal error"}}),
                    );
                (status, v)
            }
        };
        let result = v["result"]["delivery"]["state"]
            .as_str()
            .or(v["error"]["code"].as_str())
            .unwrap_or("accepted");
        let (project, target) = {
            let tenants = server.tenants.lock().await;
            tenants
                .get(&action.project_id)
                .map_or((None, None), |tenant| {
                    let target = (action.target == ROOT || tenant.app.task(&action.target).is_ok())
                        .then_some(action.target.as_str());
                    (Some(action.project_id.as_str()), target)
                })
        };
        server.remote.audit(
            &device.device_id,
            project,
            target,
            Some(&action.request_id),
            &action.action,
            result,
        );
        if let Some(entry) = server.remote.cache.lock().unwrap().get_mut(&key) {
            entry.outcome = Some((status, v));
        }
    });
    Ok((StatusCode::ACCEPTED, Json(pending)).into_response())
}
async fn current(server: &Machine, a: &Action, app: &App) -> Value {
    let epoch = server.remote.feed.lock().await.epoch.clone();
    let owner = if ["merge", "merge_when_ready", "retry", "cancel"].contains(&a.action.as_str()) {
        app.task(&a.target).ok().and_then(|t| t.workspace)
    } else {
        None
    };
    let target = owner.as_deref().unwrap_or(&a.target);
    let task = views::task_view(app, target).ok();
    task.map(|t|json!({"project_id":a.project_id,"task_id":target,"context":state::context(&epoch,app,&t),"workspace_status":t.workspace_status,"need":state::need(&epoch,app,&a.project_id,&t,&state::run_id(&epoch,app,&a.target))})).unwrap_or(Value::Null)
}
async fn refusal(server: &Machine, a: &Action, app: &App, status: u16, code: &str) -> Response {
    (StatusCode::from_u16(status).unwrap(),Json(json!({"error":{"code":code,"message":code.replace('_'," "),"current":current(server,a,app).await}}))).into_response()
}
async fn execute(
    server: &Machine,
    device: &Device,
    a: &Action,
) -> std::result::Result<Value, Response> {
    if !server.remote.active(&device.device_id) {
        return Err(error(401, "unauthorized"));
    }
    let (app, _) = details::tenant(server, &a.project_id).await?;
    if views::task_view(&app, &a.target).is_err() {
        return Err(error(404, "not_found"));
    }
    if !validate(a) {
        return Err(error(400, "invalid_request"));
    }
    if ["merge", "merge_when_ready", "retry", "cancel"].contains(&a.action.as_str())
        && app
            .task(&a.target)
            .ok()
            .is_some_and(|t| t.workspace.is_some())
    {
        return Err(refusal(server, a, &app, 422, "action_refused").await);
    }
    let epoch = server.remote.feed.lock().await.epoch.clone();
    let view = views::task_view(&app, &a.target).map_err(|_| error(404, "not_found"))?;
    let observed = state::context(&epoch, &app, &view);
    if a.expected
        .iter()
        .any(|(key, value)| observed.get(key) != Some(value))
    {
        return Err(refusal(server, a, &app, 409, "stale_context").await);
    }
    let guard = Guard {
        server: Arc::downgrade(server),
        device: device.device_id.clone(),
        project: a.project_id.clone(),
        target: a.target.clone(),
        epoch: epoch.clone(),
        expected: a.expected.clone(),
        checked: AtomicBool::new(false),
        generation: *server.remote.generation.borrow(),
    };
    let result = GUARD.scope(guard, perform(&app, &epoch, a)).await;
    match result {
        Ok(v) => Ok(v),
        Err(e) => {
            let (status, code) = match e.1.as_str() {
                "stale_context" => (409, "stale_context"),
                "unauthorized" => (401, "unauthorized"),
                "unsupported_option" => (422, "unsupported_option"),
                _ if e.0 == 404 => (404, "not_found"),
                _ => (422, "action_refused"),
            };
            Err(
                if status == 409 || status == 422 && code == "action_refused" {
                    refusal(server, a, &app, status, code).await
                } else {
                    error(status, code)
                },
            )
        }
    }
}
async fn perform(app: &Shared, epoch: &str, a: &Action) -> std::result::Result<Value, ApiError> {
    let state = State(app.clone());
    let path = UrlPath(a.target.clone());
    match a.action.as_str() {
        "plan_approve" => {
            let revision = views::task_view(app, &a.target)?.plan.revision;
            let body = serde_json::from_value(json!({"revision":revision})).unwrap();
            let _ = plans::approve_with_agent(state, path, Ok(Some(Json(body)))).await?;
        }
        "plan_send_back" => {
            let mut body = a.body.clone();
            body["revision"] = json!(views::task_view(app, &a.target)?.plan.revision);
            let _ =
                plans::send_back(state, path, Json(serde_json::from_value(body).unwrap())).await?;
        }
        "review_verdict" => {
            let _ = review::request_review(
                state,
                path,
                Ok(Some(Json(
                    serde_json::from_value(a.body.clone())
                        .map_err(|_| conflict("action_refused"))?,
                ))),
            )
            .await?;
        }
        "cancel" => {
            let _ = merges::queue::cancel(state, path).await?;
            return Ok(
                json!({"kind":"merge","task_id":a.target,"merge":merge_view(&app,&a.target)}),
            );
        }
        "merge" | "merge_when_ready" | "retry" => {
            if app.task(&a.target)?.workspace.is_some() {
                return Err(conflict("action_refused"));
            }
            let _ = merges::queue::enqueue_one(
                state,
                path,
                Json(merges::Request {
                    settle: a.body["settle"].as_bool().unwrap(),
                    when_ready: if a.action == "retry" {
                        a.body["when_ready"].as_bool().unwrap()
                    } else {
                        a.action == "merge_when_ready"
                    },
                }),
            )
            .await?;
            return Ok(
                json!({"kind":"merge","task_id":a.target,"merge":merge_view(&app,&a.target)}),
            );
        }
        "tell" | "answer_need" => {
            if a.action == "answer_need" && a.body.get("option_id").is_some() {
                let lifecycle = app.lifecycle(&a.target);
                let _lock = lifecycle.lock().await;
                verify(&app, &a.target)?;
                let t = views::task_view(&app, &a.target)?;
                let need = state::need(
                    &epoch,
                    &app,
                    &a.project_id,
                    &t,
                    &state::run_id(&epoch, &app, &a.target),
                );
                let need = need.ok_or_else(|| conflict("stale_context"))?;
                if need["kind"] == "unsupported" {
                    return Err(conflict("unsupported_option"));
                }
                let term = app.term(&a.target).ok_or_else(|| not_found("terminal"))?;
                let catalog = app
                    .question_catalog(&a.target)
                    .ok_or_else(|| conflict("stale_context"))?;
                let option = need["options"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .position(|o| o["option_id"] == a.body["option_id"])
                    .ok_or_else(|| conflict("unsupported_option"))?;
                let selected = catalog
                    .options
                    .get(option)
                    .ok_or_else(|| conflict("stale_context"))?;
                if let Some((question, identity)) = &catalog.queued {
                    crate::daemon::away::submit_queued_question(
                        &app,
                        &a.target,
                        question,
                        identity,
                        &selected.label,
                    )
                    .await
                    .map_err(|error| conflict(error.to_string()))?;
                    return Ok(json!({"kind":"answer","accepted":true}));
                }
                ongoing(&app, &a.target).map_err(|_| conflict("unauthorized"))?;
                term.typed_input(selected.keys.as_bytes())
                    .map_err(anyhow::Error::from)?;
                state::invalidate_need(&app, &a.target);
                return Ok(json!({"kind":"answer","accepted":true}));
            }
            if a.action == "answer_need" {
                let t = views::task_view(&app, &a.target)?;
                if state::need(
                    &epoch,
                    &app,
                    &a.project_id,
                    &t,
                    &state::run_id(&epoch, &app, &a.target),
                )
                .is_none_or(|n| n["text_reply"] != true)
                {
                    return Err(conflict("unsupported_option"));
                }
            }
            let report = tell::tell(
                state,
                path,
                Json(
                    serde_json::from_value(a.body.clone())
                        .map_err(|_| conflict("action_refused"))?,
                ),
            )
            .await
            .0;
            if !GUARD.with(|g| g.checked.load(Ordering::SeqCst)) {
                verify(&app, &a.target)?;
            }
            return Ok(
                json!({"kind":"tell","delivery":{"state":report.state,"reason":report.reason}}),
            );
        }
        _ => return Err(conflict("action_refused")),
    }
    let t = views::task_view(&app, &a.target)?;
    Ok(
        json!({"kind":"task","task_id":a.target,"task_revision":state::context(&epoch,&app,&t)["task_revision"]}),
    )
}
fn merge_view(app: &App, id: &str) -> Value {
    let Ok(t) = app.task(id) else {
        return Value::Null;
    };
    let status = app.view(&t).workspace_status.merge;
    let queue = app
        .store
        .lock()
        .unwrap()
        .merge_queue
        .iter()
        .find(|q| q.task == id)
        .map(|q| (q.when_ready, q.settle))
        .unwrap_or_default();
    json!({"key":status.key,"position":status.position,"reason":t.merge.and_then(|m|m.reason),"when_ready":queue.0,"settle":queue.1})
}

#[cfg(test)]
#[tokio::test]
async fn queued_question_remote_option_uses_the_same_guarded_panel_submission() {
    let (app, term, journal) = crate::daemon::away::tests::queued_agent("normal").await;
    let view = views::task_view(&app, "t1").unwrap();
    let need = state::need(
        "phone",
        &app,
        "project",
        &view,
        &state::run_id("phone", &app, "t1"),
    )
    .unwrap();
    assert_eq!(need["options"][1]["label"], "Blue");
    let action = Action {
        request_id: uuid(),
        project_id: "project".into(),
        target: "t1".into(),
        action: "answer_need".into(),
        expected: Default::default(),
        body: json!({"option_id": need["options"][1]["option_id"]}),
    };
    let result = perform(&app, "phone", &action).await.unwrap();
    assert_eq!(result, json!({"kind":"answer", "accepted":true}));
    let inputs = crate::daemon::away::tests::inputs(&journal);
    assert!(
        inputs
            .iter()
            .any(|row| row["event"] == "answer" && row["value"] == "Blue")
    );
    assert!(!inputs.iter().any(|row| row["event"] == "paste"));
    assert_eq!(inputs.iter().filter(|row| row["value"] == "\r").count(), 1);
    term.kill_and_wait().await;
}

#[cfg(test)]
#[path = "action_tests.rs"]
mod tests;

#[cfg(test)]
#[test]
fn change_verdict_accepts_comments_without_a_note_and_rejects_blank_comments() {
    let mut action = Action {
        request_id: uuid(),
        project_id: "project".into(),
        target: "t1".into(),
        action: "review_verdict".into(),
        expected: [
            "task_revision",
            "review_revision",
            "work_revision",
            "head_sha",
            "base_sha",
        ]
        .into_iter()
        .map(|key| (key.into(), Value::Null))
        .collect(),
        body: json!({"verdict":"changes", "comments":[{"step":"1", "note":"Keep the assertions"}]}),
    };
    assert!(validate(&action));
    action.body["note"] = json!("  ");
    assert!(validate(&action));
    action.body["comments"][0]["note"] = json!("  ");
    assert!(!validate(&action));
    action.body["comments"] = json!([]);
    assert!(!validate(&action));
    action.body["note"] = json!("Keep the assertions");
    assert!(validate(&action));
}

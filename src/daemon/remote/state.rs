use super::*;
use axum::extract::{
    FromRequestParts,
    ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade},
};
use futures_util::StreamExt;

const ENTITIES: [(&str, &str, &str); 4] = [
    ("projects", "project", "project_id"),
    ("tasks", "task", "id"),
    ("needs", "need", "need_id"),
    ("terminals", "terminal", "id"),
];
pub(super) struct Feed {
    pub epoch: String,
    seq: u64,
    current: Value,
    ring: VecDeque<Value>,
    bytes: usize,
    scopes: HashMap<String, Value>,
}
impl Default for Feed {
    fn default() -> Self {
        Self {
            epoch: uuid(),
            seq: 0,
            current: json!({"projects":[],"tasks":[],"needs":[],"terminals":[]}),
            ring: Default::default(),
            bytes: 0,
            scopes: Default::default(),
        }
    }
}
impl Feed {
    pub fn cursor(&self) -> Value {
        json!({"epoch":self.epoch,"seq":self.seq})
    }
    fn publish(&mut self, next: Value, machine: &str) {
        let mut event = json!({"type":"changes","at":now_ms(),"projects":[],"tasks":[],"needs":[],"terminals":[],"removed":[],"attention":[]});
        let mut changed = false;
        for (array, entity, id) in ENTITIES {
            let before = self.current[array].as_array().unwrap();
            let after = next[array].as_array().unwrap();
            let same = |a: &Value, b: &Value| a["project_id"] == b["project_id"] && a[id] == b[id];
            let replacements: Vec<_> = after
                .iter()
                .filter(|a| crate::watch::previous(before, *a, |a, b| same(a, b)) != Some(*a))
                .cloned()
                .collect();
            for a in &replacements {
                if entity == "need" && !before.iter().any(|b| same(a, b)) {
                    let kind = match a["kind"].as_str() {
                        Some("review") => "review",
                        Some("merge_held") => "merge_held",
                        _ => "need",
                    };
                    let task = &a["task_id"];
                    let project = &a["project_id"];
                    let context = next["tasks"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|t| t["project_id"] == *project && t["id"] == *task)
                        .map(|t| t["context"].clone())
                        .unwrap_or(Value::Null);
                    let identity = match kind {
                        "review" => json!({"review_revision":context["review_revision"]}),
                        "merge_held" => json!({"merge_revision":context["merge_revision"]}),
                        _ => json!({"need_id":a["need_id"]}),
                    };
                    let target = json!({"version":1,"machine_id":machine,"project_id":project,"task_id":task,"need_id":a["need_id"]});
                    event["attention"].as_array_mut().unwrap().push(json!({"version":1,"event_id":digest(&format!("{machine}:{project}:{task}:{identity}")),"machine_id":machine,"project_id":project,"task_id":task,"kind":kind,"at":now_ms(),"identity":identity,"target":URL_SAFE_NO_PAD.encode(target.to_string())}));
                }
            }
            for old in before.iter().filter(|b| !after.iter().any(|a| same(a, b))) {
                event["removed"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"entity":entity,"project_id":old["project_id"],"id":old[id]}));
                changed = true;
            }
            changed |= !replacements.is_empty();
            event[array] = json!(replacements);
        }
        self.current = next;
        if changed {
            if self.seq >= 9_007_199_254_740_990 {
                self.epoch = uuid();
                self.seq = 0;
                self.ring.clear();
                self.bytes = 0;
                self.scopes.clear();
            }
            self.seq += 1;
            event["cursor"] = self.cursor();
            self.bytes += event.to_string().len();
            self.ring.push_back(event);
        }
        while self.ring.len() > 1000
            || self.bytes > 8 * 1024 * 1024
            || self
                .ring
                .front()
                .is_some_and(|v| v["at"].as_u64().unwrap_or(0) + 300000 < now_ms())
        {
            if let Some(v) = self.ring.pop_front() {
                self.bytes = self.bytes.saturating_sub(v.to_string().len());
            } else {
                break;
            }
        }
    }
    fn replay(&self, since: &str) -> std::result::Result<u64, &'static str> {
        let (epoch, seq) = since.rsplit_once(':').ok_or("invalid_cursor")?;
        if epoch != self.epoch {
            return Err("epoch_changed");
        }
        if seq.is_empty() || !seq.bytes().all(|b| b.is_ascii_digit()) {
            return Err("invalid_cursor");
        }
        let seq = seq.parse::<u64>().map_err(|_| "invalid_cursor")?;
        if seq > self.seq {
            return Err("invalid_cursor");
        }
        if seq < self.seq
            && self
                .ring
                .front()
                .is_none_or(|e| e["cursor"]["seq"].as_u64().unwrap() > seq + 1)
        {
            return Err("cursor_expired");
        }
        Ok(seq)
    }
}
fn revision(epoch: &str, v: &impl Serialize) -> String {
    digest(&format!("{epoch}:{}", serde_json::to_string(v).unwrap()))
}
pub(in crate::daemon) fn run_id(epoch: &str, app: &App, id: &str) -> Option<String> {
    let run = app.run(id).ok();
    let term = app.term(id).or_else(|| app.shell_term(id));
    if term.is_none() && run.as_ref().is_none_or(|r| r.session.is_none()) {
        return None;
    }
    Some(revision(
        epoch,
        &json!([
            id,
            run.as_ref().map(|r| &r.session),
            term.as_ref().map(|t| Arc::as_ptr(t) as usize)
        ]),
    ))
}
pub(super) fn context(epoch: &str, app: &App, t: &TaskView) -> Value {
    let run = run_id(epoch, app, &t.id);
    let task = revision(
        epoch,
        &json!([
            t.id,
            t.workspace,
            t.settled,
            t.branch,
            t.agent,
            t.profile,
            t.approval,
            t.plan.state,
            run,
            t.dispatched_at,
            t.setup_error,
            t.paused,
            app.run(&t.id).ok().map(|r| r.hibernated)
        ]),
    );
    let plan = revision(epoch, &json!([t.plan, t.steps]));
    let head = if let Some(branch) = &t.branch {
        crate::git::local_object_id(&app.repo, &format!("refs/heads/{branch}"))
    } else if t.id == ROOT {
        crate::git::local_object_id(&app.repo, "HEAD")
    } else {
        None
    };
    let base_branch = app
        .task(&t.id)
        .ok()
        .and_then(|t| t.base_branch)
        .or_else(|| crate::git::local_branch(&app.repo));
    let base = base_branch
        .and_then(|b| crate::git::local_object_id(&app.repo, &format!("refs/heads/{b}")));
    let content = t
        .worktree
        .as_deref()
        .filter(|_| head.is_some())
        .and_then(super::work::revision);
    let work = revision(epoch, &json!([t.steps, head, content]));
    let review = revision(
        epoch,
        &json!([
            t.review,
            t.review_history,
            t.review_fix,
            t.acceptance,
            t.workspace_status.gate
        ]),
    );
    let queue = app.store.lock().unwrap().merge_queue.clone();
    let merge = revision(epoch, &json!([t.merge, queue]));
    let preview = revision(
        epoch,
        &json!([
            head,
            base,
            content,
            t.steps,
            t.review,
            t.workspace_status,
            queue,
            app.config.lock().unwrap().merge
        ]),
    );
    let need = need(epoch, app, "", t, &run).map(|v| v["need_id"].clone());
    json!({"task_revision":task,"run_id":run,"need_id":need,"plan_revision":plan,"review_revision":review,"work_revision":work,"head_sha":head,"base_sha":base,"preview_revision":preview,"merge_revision":merge})
}
pub(in crate::daemon) fn invalidate_need(app: &App, id: &str) {
    let mut store = app.store.lock().unwrap();
    if store.need_identities.remove(id).is_some() {
        app.persist(&store);
    }
}

fn clear_observed_need(app: &App, task: &TaskView) {
    // A restart briefly removes live terminals while their saved runs resume.
    if app.run(&task.id).is_ok_and(|run| run.hibernated)
        || app.starting.lock().unwrap().contains(&task.id)
    {
        return;
    }
    invalidate_need(app, &task.id);
}

pub(in crate::daemon) fn need(
    epoch: &str,
    app: &App,
    project: &str,
    t: &TaskView,
    run: &Option<String>,
) -> Option<Value> {
    let status = if t.workspace_status.is_source(&t.id)
        || t.merge.as_ref().is_some_and(|m| {
            m.held
                || matches!(
                    m.state,
                    crate::merge::State::Conflicts | crate::merge::State::CheckFailed
                )
        }) {
        &t.workspace_status
    } else if let Some(agent) = t
        .workspace_status
        .agents
        .iter()
        .find(|a| a.task == t.id && a.needs.is_some())
    {
        &agent.status
    } else {
        clear_observed_need(app, t);
        return None;
    };
    let n = serde_json::to_value(&status.needs).unwrap();
    let (kind, prompt, text, options) = if let Some(kind) = n["kind"].as_str() {
        let prompt = n["prompt"]
            .as_str()
            .or(n["reason"].as_str())
            .unwrap_or(&status.detail)
            .to_owned();
        if kind == "reply" {
            let text = app
                .run_agent(&t.id)
                .is_some_and(|a| crate::agent_message::MessageAdapter::new(a).is_some())
                && app
                    .term(&t.id)
                    .is_some_and(|term| app.blocking_prompt(&t.id, &term).is_none());
            if text {
                ("reply".to_owned(), prompt, true, Vec::new())
            } else {
                (
                    "unsupported".to_owned(),
                    prompt,
                    false,
                    vec![
                        json!({"option_id":revision(epoch,&json!([run,"terminal"])),"label":"Open terminal","semantic":"open_terminal","action":null}),
                    ],
                )
            }
        } else {
            (kind.to_owned(), prompt, false, Vec::new())
        }
    } else if matches!(
        t.workspace_status.merge.key.as_str(),
        "held" | "conflicts" | "check_failed" | "queue_stopped"
    ) {
        (
            "merge_held".to_owned(),
            t.workspace_status.detail.clone(),
            false,
            Vec::new(),
        )
    } else {
        clear_observed_need(app, t);
        return None;
    };
    let (kind, prompt, text, options) = if let Some(catalog) = app.question_catalog(&t.id) {
        let options=catalog.options.iter().map(|o|json!({"option_id":revision(epoch,&json!([run,catalog.prompt,o])),"label":o.label,"semantic":o.semantic,"action":"answer_need"})).collect();
        let text_reply = catalog.queued.is_some();
        (catalog.kind, catalog.prompt, text_reply, options)
    } else {
        (kind, prompt, text, options)
    };
    let question_identity = app
        .queued_codex_question(&t.id)
        .map(|(_, at)| at)
        .or_else(|| {
            t.session
                .as_ref()
                .filter(|s| s.agent == Agent::Codex)
                .and_then(|s| {
                    let questions = app.codex_questions.lock().unwrap();
                    (questions.cached_question(&s.id).as_deref() == Some(prompt.as_str()))
                        .then(|| questions.cached_question_at(&s.id).map(Value::from))
                        .flatten()
                })
        });
    let fingerprint = revision(
        "",
        &json!([
            t.id,
            t.session,
            t.dispatched_at,
            kind,
            matches!(
                kind.as_str(),
                "reply" | "unsupported" | "permission" | "selection"
            )
            .then_some(&prompt),
            options
                .iter()
                .map(|o| json!([o["label"], o["semantic"], o["action"]]))
                .collect::<Vec<_>>(),
            question_identity,
            text,
            t.plan,
            t.review.as_ref().map(|r| (
                &r.reviewer,
                r.state,
                &r.summary,
                r.at_steps,
                r.requested_at,
                &r.criteria,
                &r.visual
            )),
            t.merge
                .as_ref()
                .map(|m| (m.state, m.held, m.at, m.attempt, &m.error, &m.reason))
        ]),
    );
    let question_at = question_identity.as_ref().and_then(|identity| {
        identity
            .as_u64()
            .or_else(|| identity.get(1).and_then(Value::as_u64))
    });
    let (id, since) = {
        let mut store = app.store.lock().unwrap();
        let entry = store.need_identities.entry(t.id.clone()).or_default();
        let changed = entry.fingerprint != fingerprint;
        if changed {
            entry.fingerprint = fingerprint;
            entry.id = uuid();
            entry.since = question_at.unwrap_or_else(now_ms);
        }
        let result = (entry.id.clone(), entry.since);
        if changed {
            app.persist(&store);
        }
        result
    };
    Some(
        json!({"project_id":project,"task_id":t.id,"workspace_id":t.workspace.as_deref().unwrap_or(&t.id),"need_id":id,"since":since,"run_id":run,"kind":kind,"prompt":prompt,"text_reply":text,"options":options}),
    )
}

#[cfg(test)]
mod need_age_tests {
    use super::*;

    #[tokio::test]
    async fn guest_agent_needs_keep_the_guest_as_source_in_the_workspace() {
        let app = crate::daemon::test_support::app();
        let host = crate::daemon::test_support::task();
        let child = crate::model::TaskRecord {
            id: "t2".into(),
            workspace: Some(host.id.clone()),
            label: Some("Checkout".into()),
            manual: true,
            agent: Some(crate::model::Agent::Claude),
            dispatched_at: Some(1),
            ..Default::default()
        };
        app.store.lock().unwrap().tasks = vec![host.clone(), child.clone()];
        let term = crate::daemon::test_support::test_terminal().await;
        app.terms
            .lock()
            .unwrap()
            .insert(child.id.clone(), term.clone());
        app.agent_states.lock().unwrap().insert(
            child.id.clone(),
            crate::monitor::HookState::from_hook(crate::model::AgentState::Waiting, now_ms()),
        );
        let owner = app.view(&host);
        assert_eq!(
            owner.workspace_status.source_task.as_deref(),
            Some(child.id.as_str())
        );
        let view = app.view(&child);
        let pending = need("epoch", &app, "project", &view, &None).unwrap();
        assert_eq!(pending["task_id"], child.id);
        assert_eq!(pending["workspace_id"], host.id);
        assert_eq!(pending["kind"], "reply");
        term.kill_and_wait().await;
    }

    #[test]
    fn elapsed_status_detail_and_sleeping_restore_do_not_restart_a_need() {
        let app = crate::daemon::test_support::app();
        let task = crate::daemon::test_support::task();
        app.store.lock().unwrap().tasks.push(task.clone());
        let mut view = app.view(&task);
        view.workspace_status = crate::workspace_status::WorkspaceStatus::new("stuck");
        view.workspace_status.source_task = Some(view.id.clone());
        view.workspace_status.needs = Some(crate::workspace_status::Need::Stuck);
        view.workspace_status.detail = "No output for 4m".into();
        let first = need("", &app, "", &view, &None).unwrap();
        view.workspace_status.detail = "No output for 5m".into();
        let next = need("remote", &app, "", &view, &None).unwrap();
        assert_eq!(first["need_id"], next["need_id"]);
        assert_eq!(first["since"], next["since"]);
        app.with_task(&view.id, |t| {
            t.run.hibernated = true;
            Ok(())
        })
        .unwrap();
        let mut asleep = view.clone();
        asleep.workspace_status = crate::workspace_status::WorkspaceStatus::new("hibernated");
        assert!(need("", &app, "", &asleep, &None).is_none());
        let restored = need("", &app, "", &view, &None).unwrap();
        assert_eq!(restored["need_id"], first["need_id"]);
        assert_eq!(restored["since"], first["since"]);
    }

    #[test]
    fn owners_keep_their_own_need_when_another_agent_is_the_workspace_source() {
        let app = crate::daemon::test_support::app();
        let mut view = app.view(&crate::daemon::test_support::task());
        let mut own = crate::workspace_status::WorkspaceStatus::new("waiting");
        own.needs = Some(crate::workspace_status::Need::Reply {
            prompt: "Owner question?".into(),
        });
        view.workspace_status.source_task = Some("guest".into());
        view.workspace_status
            .agents
            .push(crate::workspace_status::AgentStatus {
                task: view.id.clone(),
                who: "Codex".into(),
                now: "Needs you".into(),
                needs: own.needs.clone(),
                colour: own.colour,
                status: own,
            });
        assert_eq!(
            need("", &app, "", &view, &None).unwrap()["prompt"],
            "Owner question?"
        );
    }

    #[test]
    fn local_and_remote_polls_share_age_until_the_need_changes() {
        let app = crate::daemon::test_support::app();
        let task = crate::daemon::test_support::task();
        let mut view = app.view(&task);
        view.workspace_status = crate::workspace_status::WorkspaceStatus::new("waiting");
        view.workspace_status.source_task = Some(view.id.clone());
        view.workspace_status.needs = Some(crate::workspace_status::Need::Reply {
            prompt: "First?".into(),
        });
        let first = need("local", &app, "", &view, &None).unwrap();
        let again = need("remote", &app, "project", &view, &Some("remote-run".into())).unwrap();
        assert_eq!(first["need_id"], again["need_id"]);
        assert_eq!(first["since"], again["since"]);
        assert!(first["since"].as_u64().unwrap() <= now_ms());
        view.workspace_status.needs = Some(crate::workspace_status::Need::Reply {
            prompt: "Second?".into(),
        });
        let next = need("remote", &app, "project", &view, &None).unwrap();
        assert_ne!(first["need_id"], next["need_id"]);
        view.workspace_status = crate::workspace_status::WorkspaceStatus::new("idle");
        assert!(need("", &app, "", &view, &None).is_none());
        assert!(
            !app.store
                .lock()
                .unwrap()
                .need_identities
                .contains_key(&view.id)
        );
    }

    #[test]
    fn undispatched_plan_requirement_stays_draft_without_a_need() {
        let app = crate::daemon::test_support::app();
        let mut task = crate::daemon::test_support::task();
        task.plan.required = true;
        task.dispatched_at = None;
        app.store.lock().unwrap().tasks.push(task);
        let state = app.state_view();
        let task = &state.tasks[0];
        assert!(task.plan.required);
        assert_eq!(task.plan.state, PlanState::Planning);
        assert_eq!(task.status, crate::model::TaskStatus::Draft);
        assert_eq!(task.phase, "draft");
        assert_eq!(task.workspace_status.key, "draft");
        assert!(task.workspace_status.needs.is_none());
        assert!(task.need_id.is_none());
        assert!(need("remote", &app, "project", task, &None).is_none());
        assert_eq!(state.totals.waiting, 0);
    }

    #[test]
    fn api_state_attaches_the_same_need_metadata() {
        let app = crate::daemon::test_support::app();
        let mut task = crate::daemon::test_support::task();
        task.plan.required = true;
        task.plan.state = PlanState::Pending;
        app.store.lock().unwrap().tasks.push(task);
        let state = app.state_view();
        let task = &state.tasks[0];
        let remote = need("remote", &app, "project", task, &None).unwrap();
        assert_eq!(task.need_id.as_deref(), remote["need_id"].as_str());
        assert_eq!(task.need_since, remote["since"].as_u64());
    }
}
async fn capture(server: &Machine, feed: &mut Feed) -> Value {
    if feed.seq >= 9_007_199_254_740_990 {
        feed.epoch = uuid();
        feed.seq = 0;
        feed.ring.clear();
        feed.bytes = 0;
        feed.scopes.clear();
        feed.current = json!({"projects":[],"tasks":[],"needs":[],"terminals":[]});
    }
    let apps: Vec<_> = server
        .tenants
        .lock()
        .await
        .iter()
        .map(|(id, t)| (id.clone(), t.app.clone()))
        .collect();
    let epoch = feed.epoch.clone();
    let next=tokio::task::spawn_blocking(move || {
        let mut out=json!({"projects":[],"tasks":[],"needs":[],"terminals":[]});
        for (id,app) in apps {
            let state=app.state_view();
            out["projects"].as_array_mut().unwrap().push(json!({"project_id":id,"name":state.name,"git":state.git,"progress":state.progress}));
            for t in std::iter::once(&state.root).chain(state.tasks.iter()).filter(|t|!t.settled || t.merge.as_ref().is_some_and(|m|m.queued)) {
                let ctx=context(&epoch,&app,t);
                if let Some(n)=need(&epoch,&app,&id,t,&run_id(&epoch,&app,&t.id)) {out["needs"].as_array_mut().unwrap().push(n);}
                let check=app.task(&t.id).ok().and_then(|t|t.check).map(|c|json!({"state":c.result,"command":c.entries.iter().map(|e|e.command.as_str()).collect::<Vec<_>>().join("\n"),"log_available":!c.log.is_empty()}));
                let queued={let store=app.store.lock().unwrap();store.merge_queue.iter().find(|m|m.task==t.id).map(|m|(m.when_ready,m.settle)).unwrap_or_default()};
                out["tasks"].as_array_mut().unwrap().push(json!({"project_id":id,"id":t.id,"title":t.title,"label":t.label,"workspace":t.workspace,"branch":t.branch,"settled":t.settled,"status":t.status,"activity_status":t.activity_status,"phase":t.phase,"workspace_status":t.workspace_status,"progress":t.progress,"steps":t.steps,"has_terminal":t.has_terminal,"context":ctx,"plan":{"required":t.plan.required,"state":t.plan.state},"review":t.review.as_ref().map(|r|json!({"state":r.state,"summary":r.summary,"requested_at":r.requested_at,"finished_at":r.finished_at})),"merge":{"key":t.workspace_status.merge.key,"position":t.workspace_status.merge.position,"reason":t.merge.as_ref().and_then(|m|m.reason.as_ref()),"when_ready":queued.0,"settle":queued.1},"check":check}));
                let row = out["tasks"].as_array_mut().unwrap().last_mut().unwrap();
                row["unseen"] = json!(t.unseen);
                if let Some(title) = &t.chat_title {
                    row["chat_title"] = json!(title);
                }
                // Whole minutes: screen redraws move last_progress_at many times a second.
                row["last_progress_at"] = json!(t.last_progress_at.map(|at| at / 60_000 * 60_000));
                if t.has_terminal || t.saved_screen {
                    let size=app.term(&t.id).map(|t|t.size()).unwrap_or_else(||{let (c,r)=*app.term_size.lock().unwrap();(r,c)});
                    out["terminals"].as_array_mut().unwrap().push(json!({"project_id":id,"id":t.id,"workspace_id":t.workspace.as_deref().unwrap_or(&t.id),"kind":"agent","title":t.title,"status":t.status,"run_id":run_id(&epoch,&app,&t.id).unwrap_or_else(||revision(&epoch,&t.id)),"saved_screen":t.saved_screen,"control":terminal::summary(&app,&t.id,size)}));
                }
                for shell in &t.shells {
                    if let Some(term)=app.shell_term(&shell.id) {let (rows,cols)=term.size();out["terminals"].as_array_mut().unwrap().push(json!({"project_id":id,"id":shell.id,"workspace_id":shell.task,"kind":"shell","title":shell.title,"status":if term.exit_code().is_some(){"exited"}else{"running"},"run_id":run_id(&epoch,&app,&shell.id),"saved_screen":false,"control":terminal::summary(&app,&shell.id,(rows,cols))}));}
                }
            }
        }
        for (array,_,id) in ENTITIES {out[array].as_array_mut().unwrap().sort_by_key(|v|format!("{}:{}",v["project_id"],v[id]));}
        out
    }).await.expect("snapshot worker");
    let machine = server.remote.data.lock().unwrap().config.machine_id.clone();
    let previous = feed.seq;
    feed.publish(next, &machine);
    if previous != feed.seq {
        server
            .remote
            .changed
            .send_modify(|n| *n = n.wrapping_add(1));
    }
    feed.current.clone()
}
fn selected(value: &Value, scope: &Value) -> Value {
    let mut out = value.clone();
    if let Some(projects) = scope["projects"].as_array() {
        for key in [
            "projects",
            "tasks",
            "needs",
            "terminals",
            "removed",
            "attention",
        ] {
            if let Some(rows) = out[key].as_array_mut() {
                rows.retain(|v| projects.contains(&v["project_id"]));
            }
        }
    }
    out
}
async fn read_scope(
    server: &Machine,
    q: &HashMap<String, String>,
) -> std::result::Result<Value, Response> {
    if q.keys().any(|k| k != "projects" && k != "since") {
        return Err(error(400, "invalid_request"));
    }
    if let Some(s) = q.get("projects") {
        let mut ids: Vec<_> = s.split(',').collect();
        ids.sort();
        ids.dedup();
        let tenants = server.tenants.lock().await;
        if ids
            .iter()
            .any(|id| id.is_empty() || !tenants.contains_key(*id))
        {
            return Err(error(404, "not_found"));
        }
        Ok(json!({"projects":ids}))
    } else {
        Ok(json!({"projects":"all_open"}))
    }
}
fn snapshot(server: &Machine, feed: &Feed, scope: &Value) -> Value {
    let mut v = selected(&feed.current, scope);
    v["version"] = json!(1);
    v["machine_id"] = json!(server.remote.data.lock().unwrap().config.machine_id);
    v["captured_at"] = json!(now_ms());
    v["scope"] = scope.clone();
    v["cursor"] = feed.cursor();
    v
}
pub(super) async fn handle(
    server: Machine,
    device: Device,
    mut request: Request,
) -> std::result::Result<Response, Response> {
    if request.headers().contains_key("x-treadle-project") {
        return Err(error(400, "invalid_request"));
    }
    let q = query(&request)?;
    let scope = read_scope(&server, &q).await?;
    let is_snapshot = request.uri().path() == format!("{PREFIX}/snapshot");
    if is_snapshot && q.contains_key("since") {
        return Err(error(400, "invalid_request"));
    }
    {
        let mut feed = server.remote.feed.lock().await;
        capture(&server, &mut feed).await;
        let v = snapshot(&server, &feed, &scope);
        if v.to_string().len() > 8 * 1024 * 1024 {
            return Err((StatusCode::PAYLOAD_TOO_LARGE,Json(json!({"error":{"code":"snapshot_too_large","message":"select fewer projects","details":{"projects":feed.current["projects"].as_array().unwrap().iter().map(|v|v["project_id"].clone()).collect::<Vec<_>>()}}}))).into_response());
        }
        if is_snapshot {
            feed.scopes.insert(device.device_id.clone(), scope.clone());
            return Ok(response(v));
        }
    }
    let (mut parts, b) = request.into_parts();
    let ws = WebSocketUpgrade::from_request_parts(&mut parts, &())
        .await
        .map_err(|_| error(400, "invalid_request"))?;
    request = Request::from_parts(parts, b);
    drop(request);
    let slot = Connection::event(&server, &device.device_id)?;
    let since = q.get("since").cloned();
    Ok(ws.on_upgrade(move |socket| events(server, device, scope, since, socket, slot)))
}
pub(super) struct Connection {
    gateway: Arc<Gateway>,
    device: String,
}
impl Connection {
    fn event(server: &Machine, device: &str) -> std::result::Result<Self, Response> {
        let mut slots = server.remote.events.lock().unwrap();
        if !slots.insert(device.into()) {
            return Err(error(429, "connection_limit"));
        }
        if !server
            .remote
            .sampling
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            let weak = Arc::downgrade(server);
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    let Some(server) = weak.upgrade() else {
                        return;
                    };
                    {
                        let slots = server.remote.events.lock().unwrap();
                        if slots.is_empty() {
                            server
                                .remote
                                .sampling
                                .store(false, std::sync::atomic::Ordering::SeqCst);
                            return;
                        }
                    }
                    let mut feed = server.remote.feed.lock().await;
                    let previous = feed.seq;
                    capture(&server, &mut feed).await;
                    if previous != feed.seq {
                        server
                            .remote
                            .changed
                            .send_modify(|n| *n = n.wrapping_add(1));
                    }
                }
            });
        }
        Ok(Self {
            gateway: server.remote.clone(),
            device: device.into(),
        })
    }
}
impl Drop for Connection {
    fn drop(&mut self) {
        self.gateway.events.lock().unwrap().remove(&self.device);
    }
}
async fn send(socket: &mut WebSocket, value: &Value) -> bool {
    tokio::time::timeout(
        Duration::from_secs(5),
        socket.send(Message::Text(value.to_string().into())),
    )
    .await
    .is_ok_and(|v| v.is_ok())
}
async fn close(socket: &mut WebSocket, code: u16) {
    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code,
            reason: "remote session closed".into(),
        })))
        .await;
}
async fn events(
    server: Machine,
    device: Device,
    scope: Value,
    since: Option<String>,
    mut socket: WebSocket,
    _slot: Connection,
) {
    let mut revocations = server.remote.generation.subscribe();
    let opened = *revocations.borrow_and_update();
    if !server.remote.active(&device.device_id) {
        close(&mut socket, 4001).await;
        return;
    }
    let mut changed = server.remote.changed.subscribe();
    let mut heartbeat = tokio::time::interval(Duration::from_secs(30));
    heartbeat.tick().await;
    let mut cursor;
    let epoch;
    {
        let mut feed = server.remote.feed.lock().await;
        capture(&server, &mut feed).await;
        let replay = since.as_deref().map(|s| feed.replay(s));
        let invalid = if since.is_some()
            && feed
                .scopes
                .get(&device.device_id)
                .is_some_and(|v| v != &scope)
        {
            Some("scope_changed")
        } else {
            replay.as_ref().and_then(|r| r.as_ref().err()).copied()
        };
        if let Some(reason) = invalid {
            let v = json!({"type":"snapshot_required","reason":reason,"cursor":feed.cursor()});
            drop(feed);
            send(&mut socket, &v).await;
            close(&mut socket, 4009).await;
            return;
        }
        feed.scopes.insert(device.device_id.clone(), scope.clone());
        cursor = feed.seq;
        epoch = feed.epoch.clone();
        let initial = if let Some(Ok(from)) = replay {
            let mut v = vec![
                json!({"type":"ready","version":1,"machine_id":server.remote.data.lock().unwrap().config.machine_id,"scope":scope,"from":{"epoch":feed.epoch,"seq":from},"head":feed.cursor()}),
            ];
            v.extend(
                feed.ring
                    .iter()
                    .filter(|v| v["cursor"]["seq"].as_u64().unwrap() > from)
                    .map(|v| selected(v, &scope)),
            );
            v
        } else {
            vec![json!({"type":"snapshot","snapshot":snapshot(&server,&feed,&scope)})]
        };
        drop(feed);
        for v in initial {
            if !send(&mut socket, &v).await {
                return;
            }
        }
    }
    loop {
        tokio::select! {
            _=revocations.changed()=>{if !server.remote.active(&device.device_id) || *revocations.borrow()!=opened {close(&mut socket,4001).await;return;}},
            msg=socket.next()=>{if !matches!(msg,Some(Ok(Message::Ping(_)|Message::Pong(_)))) {return;}},
            _=heartbeat.tick()=>{let feed=server.remote.feed.lock().await;let v=json!({"type":"heartbeat","at":now_ms(),"cursor":{"epoch":epoch,"seq":cursor}});drop(feed);if !send(&mut socket,&v).await{return;}},
            _=changed.changed()=>{
                let feed=server.remote.feed.lock().await;
                if feed.epoch!=epoch || feed.replay(&format!("{epoch}:{cursor}")).is_err() {let v=json!({"type":"snapshot_required","reason":if feed.epoch!=epoch{"epoch_changed"}else{"slow_consumer"},"cursor":feed.cursor()});drop(feed);send(&mut socket,&v).await;close(&mut socket,4009).await;return;}
                let rows:Vec<_>=feed.ring.iter().filter(|v|v["cursor"]["seq"].as_u64().unwrap()>cursor).map(|v|selected(v,&scope)).collect();drop(feed);
                for v in rows {if !send(&mut socket,&v).await {return;}cursor=v["cursor"]["seq"].as_u64().unwrap();}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{phone, server};
    use super::*;
    #[test]
    fn replay_replacement_removal_and_scope_match_fixtures() {
        let baseline: Value =
            serde_json::from_str(include_str!("../../../docs/mobile/snapshots/all-open.json"))
                .unwrap();
        let event: Value = serde_json::from_str(include_str!(
            "../../../docs/mobile/events/replacements.json"
        ))
        .unwrap();
        let mut next = baseline.clone();
        for (array, _, id) in ENTITIES {
            for item in event[array].as_array().unwrap() {
                let rows = next[array].as_array_mut().unwrap();
                rows.retain(|v| v["project_id"] != item["project_id"] || v[id] != item[id]);
                rows.push(item.clone());
            }
        }
        let mut feed = Feed::default();
        feed.current = baseline;
        feed.publish(next, "machine");
        assert_eq!(feed.seq, 1);
        assert_eq!(feed.ring.len(), 1);
        let e = feed.ring.back().unwrap();
        for (array, _, _) in ENTITIES {
            for row in e[array].as_array().unwrap() {
                assert!(event[array].as_array().unwrap().contains(row));
            }
        }
        let selected = selected(e, &json!({"projects":["unrelated"]}));
        for (array, _, _) in ENTITIES {
            assert!(selected[array].as_array().unwrap().is_empty());
        }
        assert_eq!(selected["cursor"], e["cursor"]);
        assert_eq!(feed.replay(&format!("{}:0", feed.epoch)), Ok(0));
        assert_eq!(feed.replay("other:0"), Err("epoch_changed"));
        assert_eq!(
            feed.replay(&format!("{}:99", feed.epoch)),
            Err("invalid_cursor")
        );
        feed.ring.clear();
        assert_eq!(
            feed.replay(&format!("{}:0", feed.epoch)),
            Err("cursor_expired")
        );
    }
    #[tokio::test]
    async fn snapshot_is_canonical_scoped_and_has_no_local_paths() {
        let dir = super::super::super::super::test_support::TestDir::new();
        let s = server(&dir.0);
        {
            s.remote.data.lock().unwrap().config.enabled = true;
        }
        let token = secret();
        let device = Device {
            device_id: uuid(),
            name: "Phone".into(),
            scope: scope(),
            created_at: now_ms(),
            last_seen_at: None,
            revoked_at: None,
            digest: digest(&token),
        };
        s.remote.data.lock().unwrap().devices.push(device);
        for id in ["1111222233334444", "aaaabbbbccccdddd"] {
            let app = super::super::super::super::test_support::app();
            app.store
                .lock()
                .unwrap()
                .tasks
                .push(super::super::super::super::test_support::task());
            s.tenants.lock().await.insert(
                id.into(),
                Tenant {
                    app: app.clone(),
                    router: Router::new(),
                },
            );
        }
        let (status, v) = phone(
            &s,
            "GET",
            &format!("{PREFIX}/snapshot?projects=1111222233334444"),
            None,
            Some(&token),
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(v["projects"].as_array().unwrap().len(), 1);
        let rows = v["tasks"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        let tenants = s.tenants.lock().await;
        let app = &tenants["1111222233334444"].app;
        let canonical = app.state_view();
        let task = rows.iter().find(|v| v["id"] == "t1").unwrap();
        assert_eq!(
            task["workspace_status"],
            serde_json::to_value(canonical.tasks[0].workspace_status.clone()).unwrap()
        );
        assert!(task.get("worktree").is_none());
        assert!(task.get("prompt").is_none());
        assert!(!s.remote.sampling.load(std::sync::atomic::Ordering::SeqCst));
    }
    // 2026-11-08 12:34:56.789 and 12:34:00.000 UTC.
    const AT_12_34_56_789: u64 = 1_794_141_296_789;
    const AT_12_34: u64 = 1_794_141_240_000;
    async fn progress_server(dir: &Path) -> (Machine, Shared) {
        let s = server(dir);
        let app = super::super::super::super::test_support::app();
        let mut active = super::super::super::super::test_support::task();
        active.run.last_progress_at = Some(AT_12_34_56_789);
        let mut quiet = super::super::super::super::test_support::task();
        quiet.id = "t2".into();
        quiet.run.last_progress_at = None;
        app.store.lock().unwrap().tasks.extend([active, quiet]);
        s.tenants.lock().await.insert(
            "1111222233334444".into(),
            Tenant {
                app: app.clone(),
                router: Router::new(),
            },
        );
        (s, app)
    }
    fn task_row<'a>(snapshot: &'a Value, id: &str) -> &'a Value {
        snapshot["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == id)
            .unwrap()
    }
    #[tokio::test]
    async fn snapshot_task_carries_last_progress_rounded_down_to_the_minute() {
        let dir = super::super::super::super::test_support::TestDir::new();
        let (s, app) = progress_server(&dir.0).await;
        let mut feed = Feed::default();
        let snapshot = capture(&s, &mut feed).await;
        assert_eq!(
            task_row(&snapshot, "t1")["last_progress_at"],
            json!(AT_12_34)
        );
        let quiet = task_row(&snapshot, "t2");
        assert!(quiet.get("last_progress_at").is_some());
        assert!(quiet["last_progress_at"].is_null());
        let local = app.state_view();
        let local = local.tasks.iter().find(|t| t.id == "t1").unwrap();
        assert_eq!(local.last_progress_at, Some(AT_12_34_56_789));
    }
    #[tokio::test]
    async fn progress_within_a_minute_sends_no_task_replacement() {
        let dir = super::super::super::super::test_support::TestDir::new();
        let (s, app) = progress_server(&dir.0).await;
        let mut feed = Feed::default();
        capture(&s, &mut feed).await;
        let seq = feed.seq;
        app.with_run("t1", |run| run.last_progress_at = Some(AT_12_34 + 59_999))
            .unwrap();
        capture(&s, &mut feed).await;
        assert_eq!(feed.seq, seq);
        app.with_run("t1", |run| run.last_progress_at = Some(AT_12_34 + 60_000))
            .unwrap();
        let snapshot = capture(&s, &mut feed).await;
        assert_eq!(feed.seq, seq + 1);
        let event = feed.ring.back().unwrap();
        let tasks = event["tasks"].as_array().unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0]["id"], "t1");
        assert_eq!(tasks[0]["last_progress_at"], json!(AT_12_34 + 60_000));
        assert_eq!(
            task_row(&snapshot, "t1")["last_progress_at"],
            json!(AT_12_34 + 60_000)
        );
    }
    async fn chat_title_server(dir: &Path) -> (Machine, Shared, Arc<crate::pty::Terminal>) {
        let (s, app) = progress_server(dir).await;
        {
            let mut store = app.store.lock().unwrap();
            let task = &mut store.tasks[0];
            task.agent = Some(crate::model::Agent::Claude);
            task.dispatched_at = Some(1);
            task.run.started_at = Some(1);
        }
        let term = crate::daemon::test_support::test_terminal().await;
        app.terms.lock().unwrap().insert("t1".into(), term.clone());
        term.fixture_output("\x1b]0;\u{2733} Fix lease expiry\x07".as_bytes());
        (s, app, term)
    }
    #[tokio::test]
    async fn snapshot_task_carries_chat_title_only_when_present() {
        let dir = crate::daemon::test_support::TestDir::new();
        let (s, app, term) = chat_title_server(&dir.0).await;
        let local = serde_json::to_value(app.state_view()).unwrap();
        assert_eq!(task_row(&local, "t1")["chat_title"], "Fix lease expiry");
        let mut feed = Feed::default();
        capture(&s, &mut feed).await;
        let snapshot = snapshot(&s, &feed, &json!({"projects":"all_open"}));
        term.kill_and_wait().await;
        assert_eq!(
            task_row(&snapshot, "t1")["chat_title"],
            task_row(&local, "t1")["chat_title"]
        );
        assert!(task_row(&snapshot, "t2").get("chat_title").is_none());
        assert!(task_row(&snapshot, "root").get("chat_title").is_none());
    }
    #[tokio::test]
    async fn chat_title_changes_send_one_task_replacement_and_unchanged_titles_send_none() {
        let dir = crate::daemon::test_support::TestDir::new();
        let (s, _app, term) = chat_title_server(&dir.0).await;
        let mut feed = Feed::default();
        capture(&s, &mut feed).await;
        let seq = feed.seq;
        let events = feed.ring.len();
        term.fixture_output("\x1b]2;\u{2734} Fix lease expiry\x07".as_bytes());
        capture(&s, &mut feed).await;
        assert_eq!(feed.seq, seq);
        assert_eq!(feed.ring.len(), events);
        term.fixture_output(b"\x1b]2;Test lease expiry\x07");
        let snapshot = capture(&s, &mut feed).await;
        term.kill_and_wait().await;
        assert_eq!(feed.seq, seq + 1);
        assert_eq!(feed.ring.len(), events + 1);
        let event = feed.ring.back().unwrap();
        let tasks = event["tasks"].as_array().unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0]["id"], "t1");
        assert_eq!(tasks[0]["chat_title"], "Test lease expiry");
        assert_eq!(tasks[0], *task_row(&snapshot, "t1"));
        for array in ["projects", "needs", "terminals", "removed", "attention"] {
            assert!(event[array].as_array().unwrap().is_empty());
        }
    }
}

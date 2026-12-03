use super::super::tests::{json_response, local, phone, request, server};
use super::*;

async fn fixture() -> (
    super::super::super::super::test_support::TestDir,
    Machine,
    Shared,
    String,
) {
    let dir = super::super::super::super::test_support::TestDir::new();
    let s = server(&dir.0);
    let app = super::super::super::super::test_support::app();
    let mut task = super::super::super::super::test_support::task();
    task.manual = true;
    task.plan.state = PlanState::Pending;
    task.add_step("Build".into(), None);
    app.store.lock().unwrap().tasks.push(task);
    let router = Router::new()
        .route("/api/tasks/{id}", get(views::get_task))
        .with_state(app.clone());
    s.tenants.lock().await.insert(
        "1111222233334444".into(),
        Tenant {
            app: app.clone(),
            router,
        },
    );
    let token = secret();
    let mut d = s.remote.data.lock().unwrap();
    d.config.enabled = true;
    d.devices.push(Device {
        device_id: uuid(),
        name: "Phone".into(),
        scope: scope(),
        created_at: now_ms(),
        last_seen_at: None,
        revoked_at: None,
        digest: digest(&token),
    });
    drop(d);
    (dir, s, app, token)
}
async fn action(s: &Machine, app: &App) -> Value {
    let epoch = s.remote.feed.lock().await.epoch.clone();
    let ctx = state::context(&epoch, app, &views::task_view(app, "t1").unwrap());
    json!({"request_id":uuid(),"project_id":"1111222233334444","target":"t1","action":"plan_approve","expected":{"task_revision":ctx["task_revision"],"plan_revision":ctx["plan_revision"]},"body":{}})
}

#[tokio::test]
async fn snapshots_share_need_age_and_publish_seen_changes_without_new_needs() {
    let (_dir, server, app, token) = fixture().await;
    let (code, first) = phone(
        &server,
        "GET",
        &format!("{PREFIX}/snapshot"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(code, 200);
    let local = views::task_view(&app, "t1").unwrap();
    let remote = first["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "t1")
        .unwrap();
    assert_eq!(remote["unseen"], true);
    let need = first["needs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["task_id"] == "t1")
        .unwrap();
    assert_eq!(need["since"].as_u64(), local.need_since);
    assert_eq!(need["need_id"].as_str(), local.need_id.as_deref());
    app.store
        .lock()
        .unwrap()
        .attention
        .get_mut("t1")
        .unwrap()
        .seen = local.attention_id;
    let (code, next) = phone(
        &server,
        "GET",
        &format!("{PREFIX}/snapshot"),
        None,
        Some(&token),
    )
    .await;
    assert_eq!(code, 200);
    assert_eq!(
        next["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == "t1")
            .unwrap()["unseen"],
        false
    );
    let same = next["needs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["task_id"] == "t1")
        .unwrap();
    assert_eq!(same["need_id"], need["need_id"]);
    assert_eq!(same["since"], need["since"]);
}
async fn completed(s: &Machine, token: &str, id: &str) -> (u16, Value) {
    crate::test_wait::timeout(async {
        loop {
            let r = phone(
                s,
                "GET",
                &format!("{PREFIX}/actions/{id}"),
                None,
                Some(token),
            )
            .await;
            if r.0 != 202 {
                return r;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap()
}

async fn plan_read(s: &Machine, token: &str) -> (u16, Value) {
    phone(
        s,
        "GET",
        "/p/1111222233334444/api/tasks/t1/plan",
        None,
        Some(token),
    )
    .await
}

fn plan_files(app: &App, names: &[&str]) {
    app.with_task("t1", |task| {
        task.worktree = Some(app.repo.clone());
        task.plan.documents = names.iter().map(|s| s.to_string()).collect();
        Ok(())
    })
    .unwrap();
}

#[test]
fn shared_plan_fixtures_decode_as_full_task_snapshots() {
    for fixture in [
        include_str!("../../../docs/mobile/plans/two-documents.json"),
        include_str!("../../../docs/mobile/plans/unavailable.json"),
    ] {
        let value: Value = serde_json::from_str(fixture).unwrap();
        let task: crate::model::TaskView = serde_json::from_value(value["task"].clone()).unwrap();
        assert_eq!(task.id, "t44");
        assert_eq!(task.plan.state, PlanState::Pending);
        assert!(value["task"]["remote_context"]["plan_revision"].is_string());
        assert_eq!(
            task.plan.documents.len(),
            value["documents"].as_array().unwrap().len()
        );
    }
}

#[tokio::test]
async fn remote_plan_documents_share_the_inspected_revision_and_refuse_stale_decisions() {
    let (_dir, s, app, token) = fixture().await;
    std::fs::write(
        app.repo.join("plan.md"),
        "# Proposal\n\nRead **this** plan.\n",
    )
    .unwrap();
    std::fs::write(app.repo.join("notes.md"), "## Notes\n\n- Keep revisions\n").unwrap();
    plan_files(&app, &["plan.md", "notes.md"]);
    let (status, inspected) = plan_read(&s, &token).await;
    assert_eq!(status, 200);
    assert_eq!(
        inspected["documents"][0]["body"],
        "# Proposal\n\nRead **this** plan.\n"
    );
    assert_eq!(inspected["documents"][1]["path"], "notes.md");
    let (_, detail) = phone(
        &s,
        "GET",
        "/p/1111222233334444/api/tasks/t1",
        None,
        Some(&token),
    )
    .await;
    assert_eq!(
        inspected["task"]["remote_context"],
        detail["remote_context"]
    );
    assert_eq!(
        inspected["task"]["plan"]["revision"],
        detail["plan"]["revision"]
    );
    assert!(inspected["task"]["plan"]["unavailable"].is_null());
    let mut decision = action(&s, &app).await;
    decision["expected"] = json!({"task_revision":inspected["task"]["remote_context"]["task_revision"],"plan_revision":inspected["task"]["remote_context"]["plan_revision"]});
    std::fs::write(app.repo.join("plan.md"), "# Changed proposal\n").unwrap();
    for send_back in [false, true] {
        decision["request_id"] = json!(uuid());
        decision["action"] = json!(if send_back {
            "plan_send_back"
        } else {
            "plan_approve"
        });
        decision["body"] = if send_back {
            json!({"note":"Rework it"})
        } else {
            json!({})
        };
        assert_eq!(
            phone(
                &s,
                "POST",
                "/api/remote/v1/actions",
                Some(decision.clone()),
                Some(&token)
            )
            .await
            .0,
            202
        );
        let refused = completed(&s, &token, decision["request_id"].as_str().unwrap()).await;
        assert_eq!(refused.0, 409);
        assert_eq!(refused.1["error"]["code"], "stale_context");
    }
    assert_eq!(app.task("t1").unwrap().plan.state, PlanState::Pending);
    assert!(app.task("t1").unwrap().plan.input.is_none());
    assert!(app.task("t1").unwrap().plan.notes.is_empty());
    let (_, current) = plan_read(&s, &token).await;
    assert_ne!(
        current["task"]["remote_context"]["plan_revision"],
        inspected["task"]["remote_context"]["plan_revision"]
    );
    let good = action(&s, &app).await;
    assert_eq!(
        phone(
            &s,
            "POST",
            "/api/remote/v1/actions",
            Some(good.clone()),
            Some(&token)
        )
        .await
        .0,
        202
    );
    assert_eq!(
        completed(&s, &token, good["request_id"].as_str().unwrap())
            .await
            .0,
        200
    );
    assert_eq!(app.task("t1").unwrap().plan.state, PlanState::Approved);
    assert_eq!(plan_read(&s, &token).await.0, 409);
}

#[tokio::test]
async fn remote_plan_documents_enforce_byte_caps_and_report_missing_files() {
    use crate::daemon::plans::{PLAN_DOCUMENT_BYTES, PLAN_TOTAL_BYTES};
    let (_dir, s, app, token) = fixture().await;
    let names = [
        "one.md",
        "two.md",
        "three.md",
        "four.md",
        "total.md",
        "huge.md",
        "missing.md",
    ];
    for name in &names[..4] {
        std::fs::write(app.repo.join(name), vec![b'x'; PLAN_DOCUMENT_BYTES]).unwrap();
    }
    std::fs::write(app.repo.join("total.md"), "x").unwrap();
    std::fs::write(
        app.repo.join("huge.md"),
        vec![b'x'; PLAN_DOCUMENT_BYTES + 1],
    )
    .unwrap();
    plan_files(&app, &names);
    let (status, plan) = plan_read(&s, &token).await;
    assert_eq!(status, 200);
    let docs = plan["documents"].as_array().unwrap();
    assert_eq!(
        docs.iter()
            .map(|d| d["body"].as_str().unwrap().len())
            .sum::<usize>(),
        PLAN_TOTAL_BYTES
    );
    assert!(docs[..4].iter().all(|d| d["error"].is_null()));
    for (index, error) in [
        (4, "plan_too_large"),
        (5, "document_too_large"),
        (6, "document_unavailable"),
    ] {
        assert_eq!(docs[index]["body"], "");
        assert_eq!(docs[index]["error"], error);
    }
    assert_eq!(
        plan["task"]["plan"]["unavailable"],
        "A plan document is unavailable"
    );
    let decision = action(&s, &app).await;
    phone(
        &s,
        "POST",
        "/api/remote/v1/actions",
        Some(decision.clone()),
        Some(&token),
    )
    .await;
    assert_eq!(
        completed(&s, &token, decision["request_id"].as_str().unwrap())
            .await
            .0,
        422
    );
    assert_eq!(app.task("t1").unwrap().plan.state, PlanState::Pending);
}

#[tokio::test]
async fn remote_plan_reads_require_an_open_project_and_never_expose_other_files_or_writes() {
    let (_dir, s, app, token) = fixture().await;
    let outside = app
        .repo
        .parent()
        .unwrap()
        .join(format!("secret-{}", uuid()));
    std::fs::write(&outside, "secret").unwrap();
    std::os::unix::fs::symlink(&outside, app.repo.join("link.md")).unwrap();
    plan_files(&app, &["../secret.md", "link.md"]);
    let (status, plan) = plan_read(&s, &token).await;
    assert_eq!(status, 200);
    assert!(
        plan["documents"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["body"] == "" && d["error"] == "document_unavailable")
    );
    std::fs::remove_file(&outside).unwrap();
    for (method, path, expected) in [
        ("GET", "/p/aaaabbbbccccdddd/api/tasks/t1/plan", 404),
        ("GET", "/p/1111222233334444/api/tasks/missing/plan", 404),
        ("GET", "/api/tasks/t1/plan", 400),
        (
            "GET",
            "/p/1111222233334444/api/tasks/t1/plan?path=secret",
            400,
        ),
        ("POST", "/p/1111222233334444/api/tasks/t1/plan", 404),
        ("POST", "/p/1111222233334444/api/tasks/t1/plan/approve", 404),
    ] {
        assert_eq!(
            phone(&s, method, path, None, Some(&token)).await.0,
            expected,
            "{method} {path}"
        );
    }
    assert_eq!(
        phone(
            &s,
            "GET",
            "/p/1111222233334444/api/tasks/t1/plan",
            None,
            None
        )
        .await
        .0,
        401
    );
    s.tenants.lock().await.remove("1111222233334444");
    assert_eq!(plan_read(&s, &token).await.0, 404);
    assert_eq!(app.task("t1").unwrap().plan.state, PlanState::Pending);
}
#[tokio::test]
async fn stale_and_duplicate_authorizations_have_one_canonical_effect() {
    let (_dir, s, app, token) = fixture().await;
    let a = action(&s, &app).await;
    app.with_task("t1", |t| {
        t.steps[0].title = "Revised".into();
        Ok(())
    })
    .unwrap();
    assert_eq!(
        phone(
            &s,
            "POST",
            &format!("{PREFIX}/actions"),
            Some(a.clone()),
            Some(&token)
        )
        .await
        .0,
        202
    );
    let stale = completed(&s, &token, a["request_id"].as_str().unwrap()).await;
    assert_eq!(stale.0, 409);
    assert_eq!(stale.1["error"]["code"], "stale_context");
    assert!(stale.1["error"].get("current").is_some());
    assert_eq!(app.task("t1").unwrap().plan.state, PlanState::Pending);
    assert_eq!(
        phone(
            &s,
            "POST",
            &format!("{PREFIX}/actions"),
            Some(a.clone()),
            Some(&token)
        )
        .await,
        stale
    );
    let good = action(&s, &app).await;
    let id = good["request_id"].as_str().unwrap();
    let (one, two) = tokio::join!(
        phone(
            &s,
            "POST",
            "/api/remote/v1/actions",
            Some(good.clone()),
            Some(&token)
        ),
        phone(
            &s,
            "POST",
            "/api/remote/v1/actions",
            Some(good.clone()),
            Some(&token)
        )
    );
    assert!([200, 202].contains(&one.0));
    assert!([200, 202].contains(&two.0));
    let result = completed(&s, &token, id).await;
    assert_eq!(result.0, 200);
    assert_eq!(app.task("t1").unwrap().plan.state, PlanState::Approved);
    assert_eq!(
        phone(
            &s,
            "POST",
            &format!("{PREFIX}/actions"),
            Some(good.clone()),
            Some(&token)
        )
        .await,
        result
    );
    let mut reused = good.clone();
    reused["action"] = json!("cancel");
    assert_eq!(
        phone(
            &s,
            "POST",
            &format!("{PREFIX}/actions"),
            Some(reused),
            Some(&token)
        )
        .await
        .0,
        409
    );
    let audit = std::fs::read_to_string(s.remote.dir.join("actions.jsonl")).unwrap();
    assert_eq!(audit.lines().count(), 2);
    assert!(!audit.contains("Revised"));
}
#[tokio::test]
async fn revocation_while_waiting_for_lifecycle_prevents_approval() {
    let (_dir, s, app, token) = fixture().await;
    let a = action(&s, &app).await;
    let lock = app.lifecycle("t1").lock_owned().await;
    assert_eq!(
        phone(
            &s,
            "POST",
            &format!("{PREFIX}/actions"),
            Some(a.clone()),
            Some(&token)
        )
        .await
        .0,
        202
    );
    tokio::task::yield_now().await;
    let device = s.remote.data.lock().unwrap().devices[0].device_id.clone();
    assert_eq!(
        local(&s, "DELETE", &format!("/api/remote/devices/{device}"), None)
            .await
            .0,
        200
    );
    drop(lock);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(app.task("t1").unwrap().plan.state, PlanState::Pending);
    assert_eq!(
        phone(
            &s,
            "GET",
            &format!("{PREFIX}/actions/{}", a["request_id"].as_str().unwrap()),
            None,
            Some(&token)
        )
        .await
        .0,
        401
    );
}
#[tokio::test]
async fn alias_scope_and_remote_detail_context_are_checked() {
    let (_dir, s, app, token) = fixture().await;
    let (status, v) = phone(
        &s,
        "GET",
        "/p/1111222233334444/api/tasks/t1",
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, 200);
    assert!(v.get("remote_context").is_some());
    let mut r = request(
        "GET",
        "/p/1111222233334444/api/tasks/t1",
        None,
        Some(&token),
    );
    r.headers_mut()
        .insert("x-treadle-project", "aaaabbbbccccdddd".parse().unwrap());
    assert_eq!(
        json_response(remote(State(s.clone()), r).await).await.0,
        400
    );
    let (status, _) = phone(
        &s,
        "GET",
        "/p/aaaabbbbccccdddd/api/tasks/t1",
        None,
        Some(&token),
    )
    .await;
    assert_eq!(status, 404);
    assert_eq!(
        phone(
            &s,
            "GET",
            "/p/1111222233334444/api/remote/v1/snapshot",
            None,
            Some(&token)
        )
        .await
        .0,
        400
    );
    assert_eq!(
        phone(
            &s,
            "POST",
            "/p/1111222233334444/api/tasks/t1/plan/approve",
            Some(json!({})),
            Some(&token)
        )
        .await
        .0,
        404
    );
    assert_eq!(app.task("t1").unwrap().plan.state, PlanState::Pending);
}
#[test]
fn wire_bodies_are_closed_and_require_null_preconditions() {
    let fixture: Value =
        serde_json::from_str(include_str!("../../../docs/mobile/actions/dispatch.json")).unwrap();
    assert!(fixture.is_object());
    let a:Action=serde_json::from_value(json!({"request_id":uuid(),"project_id":"1111222233334444","target":"t1","action":"tell","expected":{"task_revision":"a","run_id":null,"need_id":null},"body":{"text":"hello"}})).unwrap();
    assert!(validate(&a));
    let mut bad = a.clone();
    bad.expected.remove("need_id");
    assert!(!validate(&bad));
    bad = a;
    bad.body["force"] = json!(true);
    assert!(!validate(&bad));
}
#[tokio::test]
async fn adapter_options_are_exact_and_a_changed_live_prompt_is_stale() {
    let (_dir, s, app, token) = fixture().await;
    let rule = json!({"command":"fixture","screens":{"approval":["Do fixture action"]},"remote_prompts":[{"pattern":"(?s)^Do fixture action\\?.*$","kind":"permission","options":[{"label":"Approve once","semantic":"approve_once","keys":"y"},{"label":"Approve for session","semantic":"approve_session","keys":"s"},{"label":"Deny","semantic":"deny","keys":"n"}]}]});
    let mut config = app.config.lock().unwrap().clone();
    config.agents.insert("fixture".into(), rule);
    config.write_atomic(&app.config_file).unwrap();
    app.reload_config();
    app.with_task("t1", |t| {
        t.plan.state = PlanState::Approved;
        t.agent = Some("fixture".parse().unwrap());
        t.dispatched_at = Some(now_ms());
        Ok(())
    })
    .unwrap();
    let term=Terminal::spawn_hosted(crate::pty::Spawn{program:"/bin/sh",args:&["-c".into(),"stty raw -echo; printf 'Do fixture action?\r\n› 1. Approve once\r\n  2. Approve for session\r\n  3. Deny'; answer=$(dd bs=1 count=1 2>/dev/null); printf '\\033[2J\\033[Haccepted:%s' \"$answer\"; exec sleep 30".into()],cwd:Path::new("/"),env:&[("PATH".into(),"/usr/bin:/bin".into())],cols:91,rows:27},|_|{}).unwrap();
    app.terms.lock().unwrap().insert("t1".into(), term.clone());
    crate::test_wait::timeout(async {
        while !term.lines(30).join("\n").contains("3. Deny") {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let epoch = s.remote.feed.lock().await.epoch.clone();
    let t = views::task_view(&app, "t1").unwrap();
    let ctx = state::context(&epoch, &app, &t);
    let need = state::need(
        &epoch,
        &app,
        "1111222233334444",
        &t,
        &state::run_id(&epoch, &app, "t1"),
    )
    .unwrap();
    assert_eq!(need["kind"], "permission");
    assert_eq!(need["options"].as_array().unwrap().len(), 3);
    let a = json!({"request_id":uuid(),"project_id":"1111222233334444","target":"t1","action":"answer_need","expected":{"task_revision":ctx["task_revision"],"run_id":ctx["run_id"],"need_id":ctx["need_id"]},"body":{"option_id":need["options"][0]["option_id"]}});
    assert_eq!(
        phone(
            &s,
            "POST",
            "/api/remote/v1/actions",
            Some(a.clone()),
            Some(&token)
        )
        .await
        .0,
        202
    );
    let result = completed(&s, &token, a["request_id"].as_str().unwrap()).await;
    assert_eq!(result.0, 200, "{:?}", result.1);
    assert_eq!(result.1["result"]["kind"], "answer");
    crate::test_wait::timeout(async {
        while !term.lines(30).join("\n").contains("accepted:y") {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let mut stale = a;
    stale["request_id"] = json!(uuid());
    assert_eq!(
        phone(
            &s,
            "POST",
            "/api/remote/v1/actions",
            Some(stale.clone()),
            Some(&token)
        )
        .await
        .0,
        202
    );
    let result = completed(&s, &token, stale["request_id"].as_str().unwrap()).await;
    assert_eq!(result.0, 409);
    assert_eq!(result.1["error"]["code"], "stale_context");
    term.kill_and_wait().await;
}
#[tokio::test]
async fn reviewed_content_changes_without_a_commit_invalidate_work_revision() {
    let (dir, s, _app, token) = fixture().await;
    let app = super::super::super::super::test_support::git_workspace(&dir).await;
    app.with_task("t1", |t| {
        t.add_step("Review work".into(), None);
        t.steps[0].status = StepStatus::Done;
        Ok(())
    })
    .unwrap();
    s.tenants.lock().await.insert(
        "1111222233334444".into(),
        Tenant {
            app: app.clone(),
            router: Router::new(),
        },
    );
    let epoch = s.remote.feed.lock().await.epoch.clone();
    let view = views::task_view(&app, "t1").unwrap();
    let before = state::context(&epoch, &app, &view);
    std::fs::write(
        app.task("t1").unwrap().worktree.unwrap().join("file.txt"),
        "different reviewed content\n",
    )
    .unwrap();
    let after = state::context(&epoch, &app, &view);
    assert_ne!(before["work_revision"], after["work_revision"]);
    assert_eq!(before["task_revision"], after["task_revision"]);
    let mut expected = serde_json::Map::new();
    for field in [
        "task_revision",
        "review_revision",
        "work_revision",
        "head_sha",
        "base_sha",
    ] {
        expected.insert(field.into(), before[field].clone());
    }
    let a = json!({"request_id":uuid(),"project_id":"1111222233334444","target":"t1","action":"review_verdict","expected":expected,"body":{"verdict":"pass"}});
    assert_eq!(
        phone(
            &s,
            "POST",
            "/api/remote/v1/actions",
            Some(a.clone()),
            Some(&token)
        )
        .await
        .0,
        202
    );
    let result = completed(&s, &token, a["request_id"].as_str().unwrap()).await;
    assert_eq!(result.0, 409);
    assert_eq!(result.1["error"]["code"], "stale_context");
}

#[tokio::test]
async fn unknown_action_targets_cannot_put_arbitrary_text_in_the_audit_log() {
    let (_dir, s, app, token) = fixture().await;
    for field in ["project_id", "target"] {
        let mut a = action(&s, &app).await;
        a[field] = json!("private-message-not-an-id");
        assert_eq!(
            phone(
                &s,
                "POST",
                "/api/remote/v1/actions",
                Some(a.clone()),
                Some(&token)
            )
            .await
            .0,
            202
        );
        assert_eq!(
            completed(&s, &token, a["request_id"].as_str().unwrap())
                .await
                .0,
            404
        );
    }
    let audit = std::fs::read_to_string(s.remote.dir.join("actions.jsonl")).unwrap();
    assert!(!audit.contains("private-message-not-an-id"));
    assert_eq!(audit.lines().count(), 2);
}

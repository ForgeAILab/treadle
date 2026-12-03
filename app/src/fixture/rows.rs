use super::*;

pub(super) fn seed(project: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let path = project.join(".treadle/state.json");
    let mut state: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    let now = crate::workspace_report::now_ms();
    let checks = std::env::var("TREADLE_FIXTURE_ROWS").as_deref() == Ok("checks");
    let tasks = state["tasks"].as_array_mut().unwrap();
    tasks.retain(|task| {
        matches!(
            task["id"].as_str(),
            Some("workspace" | "held" | "review-held")
        ) || checks && matches!(task["id"].as_str(), Some("changes" | "done"))
    });
    for task in tasks.iter_mut() {
        let reviewer = task["id"] == "review-held";
        task["label"] = json!(if reviewer {
            "Finished reviewer"
        } else if task["id"] == "workspace" {
            "Queued branch"
        } else if task["id"] == "changes" {
            "Failed check"
        } else if task["id"] == "done" {
            "Passed check"
        } else {
            "Checking branch"
        });
        task["review_enabled"] = json!(false);
        task["review"] = serde_json::Value::Null;
        task["merge"] = serde_json::Value::Null;
        task["steps"] = json!([{"id":"1", "title":"Verify row marks", "status":"done"}]);
        task["profile"] = json!(if reviewer { "codex-review" } else { "codex" });
        if reviewer {
            task["workspace"] = json!("workspace");
            task["review_of"] = json!("workspace");
        } else {
            let worktree = PathBuf::from(task["worktree"].as_str().unwrap());
            git(&worktree, &["reset", "--hard", "main"])?;
        }
    }
    let owner = tasks
        .iter_mut()
        .find(|task| task["id"] == "workspace")
        .unwrap();
    owner["review"] = json!({"reviewer":"review-held", "state":"passed", "at_steps":1, "requested_at":now, "finished_at":now});
    let head = tasks.iter().find(|task| task["id"] == "held").unwrap();
    let head_tree = PathBuf::from(head["worktree"].as_str().unwrap());
    fs::write(
        head_tree.join("head-check.txt"),
        "Fixture check stays open for capture\n",
    )
    .map_err(|e| e.to_string())?;
    git(&head_tree, &["add", "head-check.txt"])?;
    git(&head_tree, &["commit", "-m", "Add fixture check"])?;
    if checks {
        for (id, file) in [("changes", "fail-check.txt"), ("done", "pass-check.txt")] {
            let task = tasks.iter().find(|task| task["id"] == id).unwrap();
            let tree = PathBuf::from(task["worktree"].as_str().unwrap());
            fs::write(tree.join(file), "Fixture check result\n").map_err(|e| e.to_string())?;
            git(&tree, &["add", file])?;
            git(&tree, &["commit", "-m", "Add fixture result"])?;
        }
    }
    fs::write(path, serde_json::to_vec_pretty(&state).unwrap()).map_err(|e| e.to_string())?;
    let stub = project.join(".treadle/row-agent.sh");
    fs::write(&stub, "#!/bin/sh\ncase \"$TREADLE_TASK\" in review-held) printf 'Review finished\\n'; exit 0;; esac\nprintf 'Ready\\n'\nprintf '%s\\n' '{\"type\":\"agent_state\",\"state\":\"idle\",\"source\":\"fixture:idle\"}' >> .treadle/events.jsonl\nexec sleep 600\n").map_err(|e| e.to_string())?;
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    let config_path = project.join(".treadle/config.json");
    let mut config: serde_json::Value =
        serde_json::from_slice(&fs::read(&config_path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    config["agents"]["codex"]["command"] = json!(stub);
    config["agents"]["codex"]["session"] = json!({"strategy":"assigned","id":"uuid","launch":["--fixture-session","{id}"],"resume":["--fixture-resume","{id}"],"scanner":null,"command":[],"pattern":null});
    config["profiles"]["codex-review"] = json!({"agent":"codex","approval":"ask"});
    config["hibernate"] = json!("pause");
    config["merge"]["check"] = json!([
        {"paths":["head-check.txt"],"run":"sleep 120"},
        {"paths":["fail-check.txt"],"run":"false"},
        {"paths":["pass-check.txt"],"run":"true"}
    ]);
    config["workspaces"]["run"] = json!("sleep 600");
    fs::write(config_path, serde_json::to_vec_pretty(&config).unwrap()).map_err(|e| e.to_string())
}

pub(super) fn start(endpoint: &Endpoint) -> Result<(), String> {
    for (id, profile) in [("workspace", "codex"), ("review-held", "codex-review")] {
        daemon::request_json::<serde_json::Value>(
            endpoint,
            "POST",
            &format!("/api/tasks/{id}/dispatch"),
            Some(json!({"profile":profile})),
        )?;
    }
    let started = Instant::now();
    loop {
        let state: State = daemon::request_json(endpoint, "GET", "/api/state", None)?;
        let agent = state
            .workspace("workspace")
            .ok_or("fixture owner is missing")?;
        if agent.paused || agent.activity_status.as_deref() == Some("idle") {
            break;
        }
        if started.elapsed() > Duration::from_secs(20) {
            return Err("fixture agent did not become idle for Pause".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_millis(1600));
    let paused: daemon::TaskInfo = daemon::request_json(
        endpoint,
        "POST",
        "/api/tasks/workspace/hibernate",
        Some(json!({})),
    )?;
    if !paused.paused {
        return Err("fixture agent did not pause".into());
    }
    if std::env::var("TREADLE_FIXTURE_ROWS").as_deref() == Ok("checks") {
        let state: State = daemon::request_json(endpoint, "GET", "/api/state", None)?;
        let project = PathBuf::from(&state.repo);
        let binary = std::env::var_os("TREADLE_BIN").ok_or("check fixture needs TREADLE_BIN")?;
        for (id, passed) in [("changes", false), ("done", true)] {
            let output = Command::new(&binary)
                .current_dir(&project)
                .args(["check", "--task", id])
                .env_remove("TREADLE_TASK")
                .env_remove("TREADLE_CHECK_LEASE")
                .output()
                .map_err(|e| e.to_string())?;
            fs::write(
                project.join(format!(".treadle/{id}-check-fixture.log")),
                &output.stdout,
            )
            .map_err(|e| e.to_string())?;
            if output.status.success() != passed {
                return Err(format!(
                    "fixture check {id} returned an unexpected result: {}",
                    String::from_utf8_lossy(&output.stderr)
                ));
            }
            let task: serde_json::Value =
                daemon::request_json(endpoint, "GET", &format!("/api/tasks/{id}"), None)?;
            let check = task["shells"]
                .as_array()
                .and_then(|shells| {
                    shells
                        .iter()
                        .find_map(|shell| shell.get("check").filter(|check| check.is_object()))
                })
                .ok_or("fixture check has no published terminal result")?;
            if check["passed"].as_bool() != Some(passed)
                || check["command"] != if passed { "true" } else { "false" }
            {
                return Err(format!(
                    "fixture check {id} did not record the expected command and result"
                ));
            }
        }
        for body in [
            json!({"title":"Shell idle"}),
            json!({"title":"Shell running","command":"sleep 600; exec /bin/sh -i"}),
        ] {
            daemon::request_json::<serde_json::Value>(
                endpoint,
                "POST",
                "/api/tasks/held/shells",
                Some(body),
            )?;
        }
        daemon::request_json::<serde_json::Value>(
            endpoint,
            "POST",
            "/api/tasks/held/run",
            Some(json!({"action":"start"})),
        )?;
    }
    daemon::request_json::<serde_json::Value>(
        endpoint,
        "POST",
        "/api/merges",
        Some(json!({"tasks":["held","workspace"],"when_ready":false})),
    )?;
    let started = Instant::now();
    loop {
        let state: State = daemon::request_json(endpoint, "GET", "/api/state", None)?;
        if state
            .workspace("workspace")
            .is_some_and(|task| task.workspace_status.key == "merge_queued")
        {
            return Ok(());
        }
        if started.elapsed() > Duration::from_secs(20) {
            return Err("fixture branch did not enter the merge queue".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

use super::*;

pub(super) fn enabled() -> bool {
    std::env::var("TREADLE_FIXTURE_COLLISIONS").as_deref() == Ok("1")
}

fn source(value: u8, second: u8) -> String {
    format!(
        "fn live_status_at() {{\n    let value = {value};\n    println!(\"{{value}}\");\n}}\n{}\nfn report_context() {{\n    let second = {second};\n    println!(\"{{second}}\");\n}}\n",
        "\n".repeat(16)
    )
}

pub(super) fn base(project: &Path) -> Result<(), String> {
    for folder in ["src/daemon", "src/app"] {
        fs::create_dir_all(project.join(folder)).map_err(|error| error.to_string())?;
        fs::write(project.join(folder).join("views.rs"), source(1, 1))
            .map_err(|error| error.to_string())?;
    }
    git(project, &["add", "src/daemon/views.rs", "src/app/views.rs"])?;
    Ok(())
}

pub(super) fn tasks(
    project: &Path,
    base: &str,
    tasks: &mut Vec<serde_json::Value>,
) -> Result<(), String> {
    let worker = tasks
        .iter_mut()
        .find(|task| task["id"] == "workspace")
        .unwrap();
    worker["title"] = json!("Status reasons");
    worker["label"] = json!("Status reasons");
    worker["base_branch"] = json!("main");
    worker["review_enabled"] = json!(false);
    let worktree = PathBuf::from(worker["worktree"].as_str().unwrap());
    for path in ["src/daemon/views.rs", "src/app/views.rs"] {
        fs::write(worktree.join(path), source(2, 1)).map_err(|error| error.to_string())?;
    }
    for (id, label, value, second) in [
        ("t247", "Live status", 3, 1),
        ("t248", "Report context", 1, 2),
    ] {
        let branch = format!("treadle/fixture-{id}");
        let path = project
            .join(".treadle/worktrees")
            .join(format!("fixture-{id}"));
        git(
            project,
            &[
                "worktree",
                "add",
                "-b",
                &branch,
                path.to_str().ok_or("non-UTF8 fixture path")?,
                base,
            ],
        )?;
        for file in ["src/daemon/views.rs", "src/app/views.rs"] {
            fs::write(path.join(file), source(value, second)).map_err(|error| error.to_string())?;
        }
        if id == "t247" {
            git(&path, &["commit", "-am", "Update live status fixture"])?;
        }
        tasks.push(json!({
            "id":id,"title":label,"label":label,"module":"fixture-app",
            "prompt":"Disposable collision fixture; no vendor agent is running.",
            "worktree":path,"branch":branch,"base_sha":base,"base_branch":"main",
            "created_at":1700000000000u64,"dispatched_at":1700000001000u64,
            "review_enabled":false,"steps":[{"id":"1","title":"Inspect collision fixture","status":"in_progress"}]
        }));
    }
    Ok(())
}

pub(super) fn start(run: &Path, endpoint: &Endpoint) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let bin = run.join("bin");
    fs::create_dir_all(&bin).map_err(|error| error.to_string())?;
    let agent = bin.join("collision_agent.py");
    let script = include_str!("../../../tests/data/message_agent.py").replace(
        "agent, mode, journal = sys.argv[1:]",
        &format!(
            "agent, mode, journal = 'codex', 'busy', {}",
            serde_json::to_string(&run.join("collision-inputs.jsonl")).unwrap()
        ),
    );
    fs::write(&agent, format!("#!/usr/bin/python3\n{script}"))
        .map_err(|error| error.to_string())?;
    fs::set_permissions(&agent, fs::Permissions::from_mode(0o755))
        .map_err(|error| error.to_string())?;
    let config = run.join("treadle/.treadle/config.json");
    let mut value: serde_json::Value =
        serde_json::from_slice(&fs::read(&config).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    value["agents"]["codex"]["command"] = json!(agent);
    value["agents"]["codex"]["session"] = json!({"strategy":"assigned","id":"uuid","launch":["--fixture-session","{id}"],"resume":["--fixture-resume","{id}"],"scanner":null,"command":[],"pattern":null});
    fs::write(config, serde_json::to_vec_pretty(&value).unwrap())
        .map_err(|error| error.to_string())?;
    daemon::request_json::<serde_json::Value>(
        endpoint,
        "POST",
        "/api/tasks/workspace/dispatch",
        Some(json!({"agent":"codex"})),
    )?;
    Ok(())
}

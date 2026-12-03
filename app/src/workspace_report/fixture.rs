use crate::{
    daemon::{self, Endpoint},
    workspace_report::now_ms,
};
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

fn git(path: &Path, args: &[&str]) -> Result<(), String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(path)
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).into_owned())
    }
}

pub(crate) fn enabled() -> bool {
    std::env::var_os("TREADLE_FIXTURE_AWAY").is_some()
        && std::env::var_os("TREADLE_FIXTURE_RUN").is_some()
}

pub(crate) fn seed(project: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let path = project.join(".treadle/state.json");
    let mut state: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).map_err(|error| error.to_string())?)
            .map_err(|error| error.to_string())?;
    let now = now_ms();
    let empty = std::env::var("TREADLE_FIXTURE_AWAY").as_deref() == Ok("empty");
    let tasks = state["tasks"].as_array_mut().unwrap();
    tasks.retain(|task| task["id"] == "workspace");
    let host = &mut tasks[0];
    let tree = PathBuf::from(host["worktree"].as_str().unwrap());
    host["title"] = json!("Workspace report fixture");
    host["manual"] = json!(true);
    host["review_enabled"] = json!(false);
    host["created_at"] = json!(now - 3_600_000);
    host["steps"] = json!([
        {"id":"1","title":"Reproduce the login race","status":"done","completed_at":now - 1_200_000,"summary":"Reproduced with delayed session responses."},
        {"id":"2","title":"Wait for the session response","status":"done","completed_at":now - 600_000,"summary":"Kept the existing assertions."}
    ]);
    if !empty {
        host["steps"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"3","title":"Choose the final verification","status":"pending"}));
        host["review_history"] = json!([{"reviewer":"you","state":"passed","at_steps":2,"requested_at":now - 500_000,"finished_at":now - 300_000,"head":"3f2a91c","moved_to":"fdd1441","stale":true,"summary":"Focused checks passed. Existing assertions remain.\nFixture review detail."}]);
        host["check"] = json!({"tree":"fixture","reusable":true,"result":"passed","entries":[{"command":"cargo test login","passed":true,"at":now - 400_000,"tail":"4 passed"}],"log":""});
        for (file, text, subject) in [
            (
                "login.txt",
                "Wait for the session response\n",
                "Wait for the login session response",
            ),
            (
                "login-check.txt",
                "Keep the existing assertions\n",
                "Verify the login assertions",
            ),
        ] {
            fs::write(tree.join(file), text).map_err(|error| error.to_string())?;
            git(&tree, &["add", file])?;
            git(&tree, &["commit", "-m", subject])?;
        }
        let guest = json!({"id":"question","title":"Verification question","module":"fixture-app","manual":true,"prompt":"","workspace":"workspace","worktree":tree,"branch":host["branch"],"agent":"fixture-question","profile":"fixture-question","steps":[],"created_at":now});
        tasks.push(guest);
    } else {
        host["manual"] = json!(false);
        host["dispatched_at"] = json!(now - 1_500_000);
        host["exit_code"] = json!(0);
        host["stopped"] = json!(true);
    }
    let cutoff = if empty { now } else { now - 1_800_000 };
    state["attention"] = json!({"workspace":{"identity":null,"seen":null,"since":0,"seen_at":cutoff},"question":{"identity":null,"seen":null,"since":0,"seen_at":cutoff}});
    fs::write(path, serde_json::to_vec_pretty(&state).unwrap())
        .map_err(|error| error.to_string())?;
    let composer = project.join(".treadle/away-composer.py");
    fs::write(&composer, "#!/usr/bin/python3\nimport os, tty\ntty.setraw(0)\nos.write(1,b'\\x1b[?2004h')\ndraft = b''\nbuffer = b''\nreceipt = b''\ndef draw():\n rows = receipt + b'\\r\\n' if receipt else b''\n rows += '❯ '.encode() + draft + b'\\r\\nenter submit'\n row = 2 if receipt else 1\n os.write(1,b'\\x1b[2J\\x1b[H' + rows + ('\\x1b[%d;%dH' % (row,3 + len(draft))).encode())\ndraw()\nwhile True:\n buffer += os.read(0,65536)\n if buffer.startswith(b'\\x1b[200~'):\n  end = buffer.find(b'\\x1b[201~')\n  if end < 0: continue\n  draft = buffer[6:end]\n  buffer = buffer[end+6:]\n  draw()\n while buffer.startswith(b'\\r'):\n  buffer = buffer[1:]\n  receipt = '❯ '.encode() + draft\n  draft = b''\n  draw()\n").map_err(|error| error.to_string())?;
    fs::set_permissions(&composer, fs::Permissions::from_mode(0o755))
        .map_err(|error| error.to_string())?;
    let question = project.join(".treadle/away-question.sh");
    fs::write(&question, "#!/bin/sh\nstty raw -echo\nprintf 'Which checks should I run?\\r\\n1. Focused checks\\r\\n2. Full suite'\nanswer=$(dd bs=1 count=1 2>/dev/null)\nprintf '\\033[2J\\033[HAnswer recorded: %s' \"$answer\"\nexec sleep 600\n").map_err(|error| error.to_string())?;
    fs::set_permissions(&question, fs::Permissions::from_mode(0o755))
        .map_err(|error| error.to_string())?;
    let config_path = project.join(".treadle/config.json");
    let mut config: serde_json::Value =
        serde_json::from_slice(&fs::read(&config_path).map_err(|error| error.to_string())?)
            .map_err(|error| error.to_string())?;
    config["agents"]["claude"]["command"] = json!(composer);
    config["agents"]["claude"]["session"] = json!({"strategy":"assigned","id":"uuid","launch":["--fixture-session","{id}"],"resume":["--fixture-resume","{id}"],"scanner":null,"command":[],"pattern":null});
    config["agents"]["fixture-question"] = json!({"command":question,"screens":{"approval":["Which checks should I run"]},"remote_prompts":[{"pattern":"(?s)^Which checks should I run\\?.*$","kind":"permission","options":[{"label":"Focused checks","semantic":"approve_once","keys":"f"},{"label":"Full suite","semantic":"approve_once","keys":"s"}]}]});
    config["agents"]["fixture-question"]["approval"]["ask"] = json!([]);
    config["profiles"]["fixture-claude"] = json!({"agent":"claude","approval":"ask"});
    config["profiles"]["fixture-question"] = json!({"agent":"fixture-question","approval":"ask"});
    fs::write(config_path, serde_json::to_vec_pretty(&config).unwrap())
        .map_err(|error| error.to_string())
}

pub(crate) fn start(endpoint: &Endpoint) -> Result<(), String> {
    if std::env::var("TREADLE_FIXTURE_AWAY").as_deref() == Ok("empty") {
        let task: serde_json::Value =
            daemon::request_json(endpoint, "GET", "/api/tasks/workspace", None)?;
        let identity = task["attention_id"]
            .as_str()
            .ok_or("Empty fixture has no finished attention")?;
        for seen in [true, false] {
            daemon::request_json::<serde_json::Value>(
                endpoint,
                "POST",
                "/api/tasks/workspace/seen",
                Some(json!({"attention_id":identity,"seen":seen})),
            )?;
        }
        return retain_events(endpoint, true);
    }
    for (task, profile) in [
        ("workspace", "fixture-claude"),
        ("question", "fixture-question"),
    ] {
        daemon::request_json::<serde_json::Value>(
            endpoint,
            "POST",
            &format!("/api/tasks/{task}/dispatch"),
            Some(json!({"profile":profile})),
        )?;
    }
    let start = Instant::now();
    loop {
        let response: serde_json::Value =
            daemon::request_json(endpoint, "GET", "/api/tasks/question/screen?lines=30", None)?;
        if response.to_string().contains("Full suite") {
            break;
        }
        if start.elapsed() > Duration::from_secs(15) {
            return Err("Fixture question did not appear".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let response: serde_json::Value = daemon::request_json(
        endpoint,
        "POST",
        "/api/tasks/workspace/tell",
        Some(json!({"text":"Keep the existing assertions.","sender":null,"timeout":10})),
    )?;
    if !matches!(
        response["state"].as_str(),
        Some("delivered" | "steered" | "queued")
    ) {
        return Err(format!("Fixture instruction was not verified: {response}"));
    }
    retain_events(endpoint, false)
}

fn retain_events(endpoint: &Endpoint, empty: bool) -> Result<(), String> {
    let task: serde_json::Value =
        daemon::request_json(endpoint, "GET", "/api/tasks/workspace", None)?;
    let since = task["last_seen_at"]
        .as_u64()
        .ok_or("Fixture has no last-seen cutoff")?;
    let events: serde_json::Value = daemon::request_json(
        endpoint,
        "GET",
        &format!("/api/tasks/workspace/events?since={since}"),
        None,
    )?;
    if empty
        && (task["unseen"] != true
            || events["events"]
                .as_array()
                .is_none_or(|rows| !rows.is_empty()))
    {
        return Err("Empty fixture must be unseen with no newer events".into());
    }
    let state: serde_json::Value = daemon::request_json(endpoint, "GET", "/api/state", None)?;
    let repo = state["repo"].as_str().ok_or("Fixture has no repository")?;
    fs::write(
        Path::new(repo).join(".treadle/away-fixture-events.json"),
        serde_json::to_vec_pretty(&events).unwrap(),
    )
    .map_err(|error| error.to_string())
}

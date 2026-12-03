#[allow(dead_code)]
#[path = "../src/test_wait.rs"]
mod test_wait;
use serde_json::{Value, json};
use std::io::{Read, Write};
mod support;
use std::process::Command;
use support::Listener;

fn presentation(key: &str, name: &str, colour: &str) -> Value {
    json!({"key":key,"name":name,"detail":"Fixture status detail.","colour":colour,"queue_position":null})
}

fn fixture() -> Value {
    let task = |id, title, settled| {
        json!({
            "id": id, "title": title, "module": "ui", "prompt": "",
            "steps": [], "settled": settled, "status": "done",
            "workspace_status": presentation("done", "Done", "green"),
            "progress": {"done": 1, "total": 1}, "created_at": 1,
            "last_lines": [], "has_terminal": false
        })
    };
    json!({
        "build_id": env!("TREADLE_BUILD_ID"),
        "repo": "/repo", "name": "Product", "progress": {"done": 2, "total": 2},
        "modules": [{
            "id": "ui", "title": "UI", "parent": null,
            "progress": {"done": 2, "total": 2}, "task_ids": ["t1", "t2"]
        }],
        "tasks": [task("t1", "Settled work", true), task("t2", "Unsettled work", false)],
        "root": task("root", "Orchestrator", false), "roles": []
    })
}

fn status(flags: &[&str]) -> String {
    status_fixture(flags, fixture())
}

#[test]
fn status_decodes_and_prints_state_totals_without_moved_usage_fields() {
    let mut state = fixture();
    state["totals"] = json!({"agents_running":2,"waiting":1,"stuck":0,"hibernated":3});
    let output: Value = serde_json::from_str(&status_fixture(&["--json"], state)).unwrap();
    assert_eq!(output["totals"]["agents_running"], 2);
    assert_eq!(output["totals"]["waiting"], 1);
    assert!(output["totals"].get("rss_mb").is_none());
    assert!(output["totals"].get("usage").is_none());
}

#[test]
fn unanswered_question_is_printed_by_compact_long_and_selected_status() {
    let prompt = "Which verification should I run?\n- Run focused tests\n- Run full checks";
    let mut state = fixture();
    state["tasks"][1]["workspace_status"] = presentation("waiting", "Needs you", "amber");
    state["tasks"][1]["workspace_status"]["detail"] = json!(prompt);
    state["tasks"][1]["workspace_status"]["needs"] = json!({"kind":"reply","prompt":prompt});
    for flags in [vec![], vec!["--long"], vec!["--task", "t2"]] {
        let text = status_fixture(&flags, state.clone());
        for line in prompt.lines() {
            assert!(text.contains(line), "{text}");
        }
        assert!(text.contains("Needs you"));
    }
}

#[test]
fn status_prints_pending_plans_and_each_agents_daemon_line() {
    let mut state = fixture();
    state["tasks"][1]["workspace_status"] =
        presentation("plan_pending", "Plan ready · approve", "amber");
    state["tasks"][1]["workspace_status"]["agents"] = json!([
        {"task":"t2","who":"research","now":"Plan ready","needs":{"kind":"approve_plan"},"colour":"amber"},
        {"task":"t3","who":"codex","now":"Working · step 2","needs":null,"colour":"accent"}
    ]);
    let text = status_fixture(&[], state);
    assert!(text.contains("Plan ready · approve"));
    assert!(text.contains("research · Plan ready"));
    assert!(text.contains("codex · Working · step 2"));
}

#[test]
fn status_uses_canonical_status_even_when_worker_status_is_done_or_hibernated() {
    for (phase, mark, label) in [
        ("reviewing", "", "In review"),
        ("changes", "◐", "Changes requested"),
        ("done", "✓", "Done"),
        ("held", "◐", "Held"),
    ] {
        for worker in ["done", "hibernated"] {
            let mut state = fixture();
            state["tasks"][1]["phase"] = json!(phase);
            state["tasks"][1]["status"] = json!(worker);
            state["tasks"][1]["workspace_status"] = presentation(
                phase,
                label,
                if phase == "done" {
                    "green"
                } else if phase == "reviewing" {
                    "accent"
                } else {
                    "amber"
                },
            );
            let text = status_fixture(&[], state.clone());
            let line = text
                .lines()
                .find(|line| line.contains("t2 Unsettled work"))
                .unwrap();
            assert!(line.contains(&format!("{mark} t2")), "{line}");
            assert!(line.contains(label), "{line}");
            let json: Value = serde_json::from_str(&status_fixture(&["--json"], state)).unwrap();
            assert_eq!(json["tasks"][1]["phase"], phase);
        }
    }
}

#[test]
fn passed_workers_remain_visible_as_hibernated_until_settled() {
    let mut state = fixture();
    state["tasks"][1]["status"] = json!("hibernated");
    state["tasks"][1]["workspace_status"] = presentation("hibernated", "Hibernated", "muted");
    state["tasks"][1]["review"] = json!({
        "reviewer":"r1", "state":"passed", "summary":"Ready", "at_steps":0,
        "requested_at":1, "finished_at":2
    });
    let text = status_fixture(&[], state);
    let worker = text
        .lines()
        .find(|line| line.contains("t2 Unsettled work"))
        .unwrap();
    assert!(worker.contains("Hibernated"));
    assert!(!text.contains("review  passed"));
}

fn status_fixture(flags: &[&str], state: Value) -> String {
    let listener = Listener::bind().unwrap();
    let address = listener.path();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(test_wait::LIMIT)).unwrap();
        let mut request = Vec::new();
        let mut chunk = [0; 1024];
        while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
            let count = stream.read(&mut chunk).unwrap();
            assert!(count > 0, "request ended before its headers");
            request.extend_from_slice(&chunk[..count]);
        }
        assert!(request.starts_with(b"GET /api/state HTTP/1.1\r\n"));
        let body = state.to_string();
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    });
    let output = Command::new(env!("CARGO_BIN_EXE_treadle"))
        .arg("status")
        .args(flags)
        .env("TREADLE_SOCKET", address)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    server.join().unwrap();
    assert!(output.stderr.is_empty());
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn status_uses_branch_slugs_as_short_names() {
    let mut state = fixture();
    state["tasks"][0]["branch"] = json!("treadle/t1");
    state["tasks"][1]["branch"] = json!("treadle/settings-zed");
    let text = status_fixture(&["--all"], state);
    assert!(text.contains("t1 t1"));
    assert!(text.contains("t2 settings-zed"));
    assert!(!text.contains("Unsettled work"));
    assert!(!text.contains("treadle/t1"));
}

#[test]
fn status_short_names_and_long_titles_cover_labels_branches_and_title_fallbacks() {
    for (label, branch, short) in [
        (Some("Login fix"), Some("treadle/login-retry"), "Login fix"),
        (None, Some("treadle/login-retry"), "login-retry"),
        (None, None, "Unsettled work"),
    ] {
        let mut state = fixture();
        state["tasks"][1]["label"] = json!(label);
        state["tasks"][1]["branch"] = json!(branch);
        let compact = status_fixture(&[], state.clone());
        assert!(compact.contains(&format!("t2 {short}  1/1")), "{compact}");
        if short != "Unsettled work" {
            assert!(!compact.contains("Unsettled work"));
        }
        let long = status_fixture(&["--long"], state.clone());
        let mut lines = long.lines().skip_while(|line| !line.contains("t2 "));
        assert!(lines.next().unwrap().contains(short));
        assert_eq!(lines.next().unwrap().trim(), "Unsettled work");
        assert!(!long.contains("Settled work"));
        let all = status_fixture(&["--all", "--long"], state.clone());
        assert!(all.contains("Settled work"));
        let selected = status_fixture(&["--task", "t2", "--long"], state.clone());
        assert_eq!(selected, format!("t2  {short}  Done\n  Unsettled work\n"));
        let json: Value =
            serde_json::from_str(&status_fixture(&["--json", "--long"], state)).unwrap();
        assert_eq!(json["tasks"][1]["title"], "Unsettled work");
        assert_eq!(json["tasks"][1]["label"], json!(label));
    }
}

#[test]
fn setup_states_and_failure_reason_are_visible_in_text_and_json() {
    let mut state = fixture();
    state["tasks"][0]["settled"] = json!(false);
    state["tasks"][0]["status"] = json!("setting_up");
    state["tasks"][1]["status"] = json!("setup_failed");
    state["tasks"][0]["workspace_status"] = presentation("setting_up", "Setting up", "accent");
    state["tasks"][1]["workspace_status"] = presentation("setup_failed", "Setup failed", "amber");
    state["tasks"][1]["setup_error"] = json!("worktree_setup exited with exit status: 7");
    let text = status_fixture(&[], state.clone());
    assert!(text.contains("Setting up"));
    assert!(text.contains("Setup failed"));
    assert!(text.contains("exit status: 7"));
    let json: Value = serde_json::from_str(&status_fixture(&["--json"], state)).unwrap();
    assert_eq!(json["tasks"][0]["status"], "setting_up");
    assert_eq!(json["tasks"][1]["status"], "setup_failed");
}

#[test]
fn status_all_controls_text_history_and_json_keeps_the_full_state() {
    let active = status(&[]);
    assert!(!active.contains("t1 Settled work"));
    assert!(active.contains("t2 Unsettled work"));
    assert!(!active.contains("2/2"));
    let all = status(&["--all"]);
    assert!(all.contains("t1 Settled work"));
    assert!(all.contains("t2 Unsettled work"));
    assert!(!all.contains("2/2"));
    for flags in [&["--json"][..], &["--all", "--json"][..]] {
        let state: Value = serde_json::from_str(&status(flags)).unwrap();
        assert_eq!(state["tasks"].as_array().unwrap().len(), 2);
        assert_eq!(state["tasks"][0]["settled"], true);
        assert_eq!(state["progress"], fixture()["progress"]);
    }
}

#[test]
fn status_spec_lines_have_names_only_and_tasks_keep_their_own_counts() {
    for flags in [
        vec![],
        vec!["--long"],
        vec!["--all"],
        vec!["--all", "--long"],
    ] {
        let text = status(&flags);
        let mut lines = text.lines();
        assert_eq!(lines.next(), Some("Product"));
        assert_eq!(lines.next(), Some("  UI"));
        assert!(!text.contains(['▓', '░']));
        assert!(!text.contains("2/2"));
        assert!(
            text.lines()
                .any(|line| line.contains("t2 Unsettled work  1/1"))
        );
        if flags.contains(&"--all") {
            assert!(
                text.lines()
                    .any(|line| line.contains("t1 Settled work  1/1"))
            );
        }
    }
}

#[test]
fn status_json_preserves_path_declarations_and_defaults_legacy_tasks() {
    let mut state = fixture();
    state["tasks"][0]["owns"] = json!(["src/**"]);
    state["tasks"][0]["shares"] = json!(["docs/contract.md"]);
    let result: Value = serde_json::from_str(&status_fixture(&["--json"], state)).unwrap();
    assert_eq!(result["tasks"][0]["owns"], json!(["src/**"]));
    assert_eq!(result["tasks"][0]["shares"], json!(["docs/contract.md"]));
    assert_eq!(result["tasks"][1]["owns"], json!([]));
}

#[test]
fn status_shows_discovery_waits_and_later_launch_warnings() {
    let mut state = fixture();
    state["tasks"][1]["status"] = json!("starting");
    state["tasks"][1]["starting_reason"] = json!("waiting for t81's session");
    state["tasks"][1]["warnings"] = json!(["session discovery timed out"]);
    let text = status_fixture(&[], state);
    assert!(text.contains("waiting for t81's session"));
    assert!(text.contains("warning: session discovery timed out"));
}

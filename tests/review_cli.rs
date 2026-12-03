use serde_json::json;
use std::process::Command;

#[test]
fn module_scope_pass_requires_each_file_and_accepts_scope_lead_step_or_mechanical() {
    for permission in [
        "scope",
        "lead",
        "step",
        "worker-step",
        "legacy-step",
        "mechanical",
    ] {
        let dir = std::env::temp_dir().join(format!(
            "treadle-module-cli-{}-{permission}",
            std::process::id()
        ));
        let dot = dir.join(".treadle");
        let _cleanup = support::FixtureRoot::new(dir.clone()).unwrap();
        support::create_fixture_dirs(&dot).unwrap();
        for (path, id, parent) in [
            ("src/SPEC.md", "core", "architecture"),
            ("src/review/SPEC.md", "review", "core"),
            ("src/board/SPEC.md", "board", "core"),
        ] {
            let path = dir.join(path);
            support::create_fixture_dirs(path.parent().unwrap()).unwrap();
            std::fs::write(
                path,
                format!("---\nid: {id}\ntype: module-design\nparent: {parent}\n---\n"),
            )
            .unwrap();
        }
        let git = |args: &[&str]| {
            let output = Command::new("git")
                .args(args)
                .current_dir(&dir)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        };
        git(&["init", "-q"]);
        git(&["config", "user.name", "Test"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["add", "src"]);
        git(&["commit", "-qm", "base"]);
        let base = git(&["rev-parse", "HEAD"]);
        std::fs::write(dir.join("src/board/b.rs"), "changed\n").unwrap();
        std::fs::write(
            dot.join("task.json"),
            json!({"task_id":"t2","repo":dir}).to_string(),
        )
        .unwrap();
        std::fs::write(dot.join("TASK.md"), "Review the task.\n").unwrap();
        let mut state = json!({"next_task":2,"tasks":[
            {"id":"t1","title":"Work","module":"review","prompt":"","steps":[],"created_at":1,"worktree":dir,"base_sha":base,"review":{"reviewer":"t2","state":"running","summary":null,"at_steps":1,"requested_at":1,"finished_at":null}},
            {"id":"t2","title":"Review","module":"review","prompt":"","steps":[],"created_at":1,"review_of":"t1"}
        ]});
        let save = |state: &serde_json::Value| {
            std::fs::write(dot.join("state.json"), state.to_string()).unwrap()
        };
        let run = |summary: &str| {
            Command::new(env!("CARGO_BIN_EXE_treadle"))
                .args(["review", "pass", "--summary", summary])
                .current_dir(&dir)
                .env("TREADLE_TASK", "t2")
                .env("TREADLE_WORKTREE", &dir)
                .env("TREADLE_SOCKET", "/tmp/treadle-no-daemon.sock")
                .output()
                .unwrap()
        };
        save(&state);
        let output = run("Pass.\nVerified: tests.");
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("missing cross-module ruling for src/board/b.rs")
        );
        assert!(
            std::fs::read(dot.join("events.jsonl"))
                .unwrap_or_default()
                .is_empty()
        );
        let output = run("1. Non-blocking: src/board/b.rs (board), reviewed.");
        assert!(!output.status.success());
        match permission {
            "scope" => state["tasks"][0]["prompt"] = json!("## Scope\n- `src/board/`\n"),
            "lead" => {
                support::create_fixture_dirs(dot.join("reviews")).unwrap();
                std::fs::write(dot.join("reviews/module-allowances-t1.jsonl"), format!("{}\n", json!({"from":"root","message":"Allow src/board/b.rs: shared plumbing","at":1}))).unwrap();
            }
            "step" | "worker-step" | "legacy-step" => {
                state["tasks"][0]["steps"] = json!([{"id":"2","title":"Allow src/board/b.rs for the plumbing","status":"pending","summary":null,"verification":null,"note":null}]);
                if permission == "step" {
                    state["tasks"][0]["steps"][0]["origin"] = json!("root");
                } else if permission == "worker-step" {
                    state["tasks"][0]["steps"][0]["origin"] = json!({"worker": "t1"});
                }
            }
            _ => {}
        }
        save(&state);
        let reason = if permission == "mechanical" {
            "mechanical call-site update for the changed signature"
        } else {
            "authorized by the recorded scope or lead allowance"
        };
        let output = run(&format!(
            "Passed.\n1. Non-blocking: `src/board/b.rs` (board), {reason}.\nVerified: tests."
        ));
        if matches!(permission, "worker-step" | "legacy-step") {
            assert!(!output.status.success(), "accepted {permission}");
            assert!(
                String::from_utf8_lossy(&output.stderr)
                    .contains("requires Scope or lead allowance")
            );
            assert!(
                std::fs::read(dot.join("events.jsonl"))
                    .unwrap_or_default()
                    .is_empty()
            );
            support::cleanup_fixture(&dir).unwrap();
            continue;
        }
        assert!(
            output.status.success(),
            "{permission}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let events = std::fs::read_to_string(dot.join("events.jsonl")).unwrap();
        assert_eq!(events.lines().count(), 1);
        support::cleanup_fixture(&dir).unwrap();
    }
}

#[test]
fn late_verdict_fails_before_and_after_daemon_consumption() {
    let dir = std::env::temp_dir().join(format!("treadle-review-cli-{}", std::process::id()));
    let _cleanup = support::FixtureRoot::new(dir.clone()).unwrap();
    let dot = dir.join(".treadle");
    support::create_fixture_dirs(&dot).unwrap();
    let result = std::panic::catch_unwind(|| {
        std::fs::write(
            dot.join("task.json"),
            json!({"task_id":"t2", "repo":dir}).to_string(),
        )
        .unwrap();
        let mut state = json!({"next_task":3, "tasks":[
            {"id":"t1", "title":"Work", "module":"core", "prompt":"", "steps":[], "created_at":1, "review":{"reviewer":"t2", "state":"running", "summary":null,
                "at_steps":1,"requested_at":1,"finished_at":null}},
            {"id":"t2", "title":"Review", "module":"core", "prompt":"", "steps":[], "created_at":1, "review_of":"t1"}
        ]});
        let save = |state: &serde_json::Value| {
            std::fs::write(dot.join("state.json"), state.to_string()).unwrap()
        };
        let review = |verdict| {
            Command::new(env!("CARGO_BIN_EXE_treadle"))
                .args(["review", verdict, "--summary", "Code reviewed"])
                .current_dir(&dir)
                .env("TREADLE_TASK", "t2")
                .env("TREADLE_SOCKET", "/tmp/treadle-no-daemon.sock")
                .output()
                .unwrap()
        };
        save(&state);
        let output = review("changes");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let first = std::fs::read(dot.join("events.jsonl")).unwrap();
        for consumed in [false, true] {
            if consumed {
                state["tasks"][0]["review"]["state"] = json!("changes");
                state["tasks"][0]["review"]["finished_at"] = json!(2);
                save(&state);
                // Even if the event log is gone, the persisted round rejects the retry.
                std::fs::write(dot.join("events.jsonl"), "").unwrap();
            }
            let before = std::fs::read(dot.join("events.jsonl")).unwrap();
            let output = review("pass");
            assert!(!output.status.success());
            assert!(String::from_utf8_lossy(&output.stderr).contains(
                "this round already has a verdict; ask the manager to start a new round (POST /api/tasks/t1/review)"
            ));
            assert_eq!(std::fs::read(dot.join("events.jsonl")).unwrap(), before);
        }
        assert_eq!(first.iter().filter(|&&byte| byte == b'\n').count(), 1);
    });
    support::cleanup_fixture(&dir).unwrap();
    result.unwrap();
}

#[test]
fn acceptance_rulings_are_required_in_owner_and_guest_reviewer_briefs() {
    for guest in [false, true] {
        let dir = std::env::temp_dir().join(format!(
            "treadle-review-ac-cli-{}-{guest}",
            std::process::id()
        ));
        let dot = dir.join(".treadle");
        let _cleanup = support::FixtureRoot::new(dir.clone()).unwrap();
        support::create_fixture_dirs(&dot).unwrap();
        let owner = if guest { "t1" } else { "t2" };
        std::fs::write(
            dot.join("task.json"),
            json!({"task_id":owner,"repo":dir}).to_string(),
        )
        .unwrap();
        std::fs::write(dot.join(if guest { "TASK-t2.md" } else { "TASK.md" }), "Review.\n## Acceptance\n- AC1: Works.\n- AC2: Persists.\n\n## Review scope\nInspect.\n").unwrap();
        let state = json!({"next_task":2,"tasks":[
            {"id":"t1","title":"Work","module":"core","prompt":"","steps":[],"created_at":1,"acceptance":[{"id":"AC1","text":"Works."},{"id":"AC2","text":"Persists."}],"review":{"reviewer":"t2","state":"running","summary":null,"at_steps":1,"requested_at":1,"finished_at":null}},
            {"id":"t2","title":"Review","module":"core","prompt":"","steps":[],"created_at":1,"review_of":"t1"}
        ]});
        std::fs::write(dot.join("state.json"), state.to_string()).unwrap();
        let event_path = dot.join(if guest {
            "events-t2.jsonl"
        } else {
            "events.jsonl"
        });
        let run = |verdict: &str, args: &[&str]| {
            Command::new(env!("CARGO_BIN_EXE_treadle"))
            .args(["review", verdict, "--summary", "Changes requested.\n1. Blocking: restart loses state.\nVerified: restart test."])
            .args(args).current_dir(&dir).env("TREADLE_TASK", "t2").env("TREADLE_WORKTREE", &dir)
            .env("TREADLE_SOCKET", "/tmp/treadle-no-daemon.sock").output().unwrap()
        };
        for (verdict, args) in [
            ("pass", vec![]),
            ("pass", vec!["--capture", "t1=checks"]),
            ("changes", vec!["--pass", "AC1"]),
            (
                "changes",
                vec!["--pass", "AC1", "--pass", "AC1", "--pass", "AC2"],
            ),
            ("changes", vec!["--pass", "AC1", "--pass", "AC3"]),
            (
                "pass",
                vec!["--pass", "AC1", "--fail", "AC2: restart failed"],
            ),
            ("changes", vec!["--pass", "AC1", "--fail", "AC2"]),
        ] {
            let output = run(verdict, &args);
            assert!(!output.status.success(), "accepted {verdict} {args:?}");
            if args.contains(&"--capture") {
                assert!(String::from_utf8_lossy(&output.stderr).contains("missing ruling for AC1"));
            }
            assert!(!event_path.exists(), "invalid verdict wrote an event");
        }
        for (verdict, args) in [
            (
                "changes",
                vec!["--pass", "AC1", "--fail", "AC2: restart failed"],
            ),
            ("changes", vec!["--pass", "AC1", "--pass", "AC2"]),
            ("pass", vec!["--pass", "AC1", "--pass", "AC2"]),
        ] {
            let output = run(verdict, &args);
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let event: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&event_path).unwrap()).unwrap();
            assert_eq!(event["criteria"].as_array().unwrap().len(), 2);
            assert_eq!(event["criteria"][0]["id"], "AC1");
            std::fs::remove_file(&event_path).unwrap();
        }
        support::cleanup_fixture(&dir).unwrap();
    }
}

#[allow(dead_code)]
mod support;

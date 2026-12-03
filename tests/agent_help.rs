use std::process::Command;

#[allow(dead_code)]
mod support;

#[test]
fn guide_and_command_help_work_without_a_daemon() {
    let exe = std::path::Path::new(env!("CARGO_BIN_EXE_treadle"));
    for args in [
        vec!["help", "agent"],
        vec!["help", "agent", "setup"],
        vec!["help", "agent", "drive"],
    ] {
        let output = Command::new(exe)
            .args(args)
            .current_dir(std::env::temp_dir())
            .env("TREADLE_SOCKET", "/tmp/treadle-no-daemon.sock")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(text.contains(&exe.display().to_string()));
        assert!(text.contains("### Existing specs"));
        assert!(text.contains("### An empty or nearly empty repository"));
        assert!(text.contains("### Source code without specs"));
        assert!(text.contains("unconfirmed next to the claim"));
        assert!(text.contains("status: draft"));
        assert!(text.contains("spec validate"));
    }
    let drive = Command::new(exe)
        .args(["help", "agent", "drive"])
        .env("TREADLE_SOCKET", "/tmp/treadle-no-daemon.sock")
        .output()
        .unwrap();
    assert!(drive.status.success(), "{drive:?}");
    let text = String::from_utf8(drive.stdout).unwrap();
    assert!(text.contains("dispatch root --profile <name>"));
    assert!(text.contains("without a task brief or kickoff"));
    assert!(text.contains("Edit only your module's"));
    assert!(text.contains("stop and ask the lead first"));
    assert!(text.contains("every cross-module edit"));
    assert!(!text.contains("ROOT.md"));
    assert!(
        Command::new(exe)
            .args(["help", "task", "create"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        !Command::new(exe)
            .args(["help", "agent", "unknown"])
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[test]
fn memory_topic_explains_search_write_rules_and_sandbox_events() {
    let output = Command::new(env!("CARGO_BIN_EXE_treadle"))
        .args(["help", "agent", "memory"])
        .env("TREADLE_SOCKET", "/tmp/missing-memory.sock")
        .output()
        .unwrap();
    assert!(output.status.success());
    let guide = String::from_utf8(output.stdout).unwrap();
    for required in [
        "Search before",
        "events file",
        "--user",
        "preference",
        "environment",
        "git history",
        "memory promote",
        "secrets",
    ] {
        assert!(guide.contains(required), "missing {required}");
    }
}

#[test]
fn plan_and_drive_are_available_as_topics_and_in_the_index() {
    let exe = env!("CARGO_BIN_EXE_treadle");
    let all = Command::new(exe).args(["help", "agent"]).output().unwrap();
    let all = String::from_utf8(all.stdout).unwrap();
    for (topic, checks) in [
        (
            "plan",
            vec![
                ".treadle/tasks/",
                ".treadle/tasks/settled/",
                ".treadle/tasks/superseded/",
                "spec archive <name> --superseded",
                "--spec <path>",
                "approve-plan: inherit",
                "--approve-plan on|off",
                "Invalid values name their line",
                "freezes at first\ndispatch",
                "2–6 verifiable",
                "--prompt",
                "--name",
                "settings-zed",
                "## Acceptance",
                "status: active",
                "inputs exist",
                "For a research, diagnosis or plan task, make the last step \"Plan the next work\"",
                "Propose implementation steps for the same branch",
                "plan ready",
                "plan ready --doc <repo-relative path>",
                "and stop for approval",
                "Put follow-up on the board; never leave it only in a doc",
            ],
        ),
        (
            "drive",
            vec![
                "WAITING",
                "--name",
                "show <task>",
                "recorded branch",
                "STUCK",
                "review gate",
                "hibernate",
                "wake",
                "merge <task>",
                "--when-ready",
                "check --list",
                "### Terminals",
                "Side work belonging to your task",
                "trying a tool, running a server and reproducing a bug",
                "shell new $TREADLE_TASK --title <what>",
                "Only unrelated work gets a new workspace",
                "--separate",
                "Everything the Treadle app shows",
                "Do not use cua on the Treadle app",
                "Use cua for testing GUI apps launched as fixtures",
                "status --json",
                "peek --json",
                "terminals --json",
                "shell new t2",
                "shell close <id>",
                "peek <target> --scrollback 200",
                "--key esc --key ctrl-c",
                "--key shift-left",
                "--key shift-tab",
                "`shift-`, `alt-` and `ctrl-`",
                "--paste",
                "--gone <regex>",
                "--idle",
                "--ready",
                "--force",
                "agents versions",
                "agents update codex|claude",
                "--fresh",
                "tell <task>",
                "--now",
                "failed: <reason>",
                "(?m)^done [0-9]+$",
                "3 for daemon or request",
                "When writing a research, diagnosis or plan task, add \"Plan the next work\"",
                "Require `plan ready` and approval before implementation",
                "plan ready --doc <repo-relative path>",
                "same branch in the same workspace",
                "alongside the agents already in that workspace",
                "Members work in parallel",
                "work cannot share a tree or must land separately",
                "explicit cross-workspace dependency",
                "workspace wait <task> --after",
                "Only the finished branch goes through review",
                "Do not queue\n`merge --when-ready` on a research task whose branch will continue",
            ],
        ),
        (
            "computer-use",
            vec![
                "cua launch",
                "cua close <pid>",
                "cua close --all",
                "Close what you launch",
                "cua screenshot",
                "cua click",
                "cua key",
                "computer_use: true",
                "localhost HTTP",
                "Accessibility",
                ".treadle/cua/",
            ],
        ),
        (
            "review",
            vec![
                "--fixture",
                "--screen report",
                "--screen specs",
                "--screen settings",
                "cua apps",
                "cua launch",
                "cua close",
                "Close what you launch",
                "cua screenshot --pid",
                "cua click",
                "layout",
                "alignment",
                "clipping",
                "app/DESIGN.md",
                ".treadle/reviews/<task>/",
                "visual check skipped: no Screen Recording permission",
                "Agents do not request grants or open System Settings",
                "normally the merge-base of the base branch and HEAD",
                "Base-branch work merged into the task branch\nis outside the review.",
                "Reuse the executables the recorded checks built and launch without",
                "Only when the release app for this tree is missing, add",
                "`--build \"cd app && cargo build --release --offline\"` to the launch below",
                "take a priority check slot, so they do not wait behind worker checks",
                "cua launch \"$PWD/app/target/release/treadle-app\" --env \"TREADLE_BIN=",
                "has no visual check",
            ],
        ),
    ] {
        let output = Command::new(exe)
            .args(["help", "agent", topic])
            .current_dir(std::env::temp_dir())
            .output()
            .unwrap();
        assert!(output.status.success());
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(all.contains(&text));
        assert!(text.contains(exe));
        for check in checks {
            assert!(text.contains(check), "missing {check}");
        }
    }
}

#[test]
fn sub_is_unknown_and_help_guides_and_skills_omit_sub_agents() {
    let exe = env!("CARGO_BIN_EXE_treadle");
    let run = |args: &[&str]| {
        Command::new(exe)
            .args(args)
            .env("TREADLE_SOCKET", "/tmp/no-flows.sock")
            .current_dir(std::env::temp_dir())
            .output()
            .unwrap()
    };
    let check_text = |text: &str| {
        let text = text.replace(exe, "treadle").to_ascii_lowercase();
        for advert in [
            "flows:",
            "sub-agent",
            "subagent",
            "sub agent",
            "sub start",
            "sub results",
        ] {
            assert!(!text.contains(advert), "mentions {advert}: {text}");
        }
    };
    for args in [vec!["sub"], vec!["sub", "--help"]] {
        let output = run(&args);
        assert!(!output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("unrecognized subcommand 'sub'"),
            "{output:?}"
        );
    }
    let flows = run(&["help", "agent", "flows"]);
    assert!(!flows.status.success());
    assert!(
        String::from_utf8_lossy(&flows.stderr).contains(
            "unknown agent topic \"flows\"; expected setup, work, plan, drive, review, computer-use or memory"
        ),
        "{flows:?}"
    );
    let guide = run(&["help", "agent"]);
    assert!(guide.status.success());
    let guide = String::from_utf8(guide.stdout)
        .unwrap()
        .replace(exe, "treadle");
    for topic in [
        "setup",
        "work",
        "plan",
        "drive",
        "review",
        "computer-use",
        "memory",
    ] {
        let text = String::from_utf8(run(&["help", "agent", topic]).stdout)
            .unwrap()
            .replace(exe, "treadle");
        for text in [&guide, &text] {
            check_text(text);
        }
    }
    let help = String::from_utf8(run(&["help"]).stdout).unwrap();
    check_text(&help);
    check_text(&String::from_utf8(run(&["--help"]).stdout).unwrap());
    assert!(help.contains("label"), "{help}");
    assert!(
        !help
            .lines()
            .any(|line| line.trim_start().starts_with("sub ")),
        "{help}"
    );
    let sub = run(&["help", "sub"]);
    assert!(!sub.status.success(), "{sub:?}");

    struct SkillHome(std::path::PathBuf);
    impl Drop for SkillHome {
        fn drop(&mut self) {
            let _ = support::cleanup_fixture(&self.0);
        }
    }
    let home = SkillHome(std::env::temp_dir().join(format!(
        "treadle-agent-help-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    )));
    support::create_fixture_dirs(&home.0).unwrap();
    let installed = Command::new(exe)
        .args(["skills", "install", "--claude", "--dir"])
        .arg(&home.0)
        .env("TREADLE_SOCKET", "/tmp/no-flows.sock")
        .output()
        .unwrap();
    assert!(installed.status.success(), "{installed:?}");
    let skills = home.0.join(".claude/skills");
    assert_eq!(std::fs::read_dir(&skills).unwrap().count(), 3);
    for topic in ["setup", "plan", "drive"] {
        let text =
            std::fs::read_to_string(skills.join(format!("treadle-{topic}/SKILL.md"))).unwrap();
        check_text(&text);
    }
}

#[test]
fn shared_workspace_help_has_no_start_queue_commands() {
    let output = Command::new(env!("CARGO_BIN_EXE_treadle"))
        .args(["help", "agent", "drive"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    for removed in [
        "workspace add <owner> --after",
        "--workspace <owner> --after",
        "remove-stage",
        "Before you",
    ] {
        assert!(
            !text.contains(removed),
            "obsolete workspace queue guidance: {removed}"
        );
    }
}

#[test]
fn work_and_setup_topics_teach_focused_and_scoped_checks() {
    let exe = env!("CARGO_BIN_EXE_treadle");
    let topic = |name: &str| {
        let output = Command::new(exe)
            .args(["help", "agent", name])
            .env("TREADLE_SOCKET", "/tmp/treadle-no-daemon.sock")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let work = topic("work");
    for required in [
        "check --focused",
        "focused (not a landing proof)",
        "full `",
        "once, at the last step",
        "reused pass from <age> (tree <short>)",
        "check --list",
    ] {
        assert!(work.contains(required), "work is missing {required}");
    }
    let all = Command::new(exe).args(["help", "agent"]).output().unwrap();
    assert!(String::from_utf8(all.stdout).unwrap().contains(&work));
    let setup = topic("setup");
    for required in [
        "## Project checks",
        "\"focused\":",
        "one per package\nor crate",
        "TREADLE_CHECK_BASE",
        "TREADLE_CHANGED_FILES",
        "TREADLE_CHECK_KIND",
        "CI=true",
        "pnpm vitest related --run $(cat \"$TREADLE_CHANGED_FILES\")",
        "pnpm --filter \"...[$TREADLE_CHECK_BASE]\" test",
        "cargo test -p <crate>",
    ] {
        assert!(setup.contains(required), "setup is missing {required}");
    }
    assert!(topic("plan").contains("`treadle check --focused`\nwhile working"));
}

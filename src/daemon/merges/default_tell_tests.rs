//! The Default agent hears once per dirty file list that its checkout holds
//! up a queued merge, and not at all while it is hibernated.
use super::tests::queue;
use super::*;
use crate::daemon::ROOT;
use crate::daemon::test_support::{TestDir, git_workspace};
use crate::model::Agent;
use crate::pty::{Spawn, Terminal};

const TOLD: &str = "A queued merge (t1 Workspace) is waiting because the Default checkout has uncommitted changes: ";

fn told(events: &std::path::Path) -> Vec<String> {
    super::resolver_tests::received_text(events)
        .split(TOLD)
        .skip(1)
        .map(|rest| rest.split(". Commit").next().unwrap().to_owned())
        .collect()
}

async fn settle(events: &std::path::Path, count: usize) {
    crate::test_wait::timeout(async {
        while !events.exists() || told(events).len() < count {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn running_default_hears_once_per_file_set_and_hibernated_default_hears_nothing() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    let events = dir.0.join(".treadle/default.jsonl");
    let term = Terminal::spawn_hosted(
        Spawn {
            program: "/usr/bin/python3",
            args: &[
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/data/message_agent.py")
                    .display()
                    .to_string(),
                "codex".into(),
                "idle".into(),
                events.display().to_string(),
            ],
            cwd: &dir.0,
            env: &[("PATH".into(), "/usr/bin:/bin".into())],
            cols: 160,
            rows: 40,
        },
        |_| {},
    )
    .unwrap();
    app.root.lock().unwrap().agent = Some(Agent::Codex);
    app.terms.lock().unwrap().insert(ROOT.into(), term.clone());
    crate::test_wait::timeout(async {
        while !term.read_screen(0, 0).bracketed_paste {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    queue(&app, &["t1"], true).await;

    std::fs::write(dir.0.join("file.txt"), "Default's edit\n").unwrap();
    for _ in 0..3 {
        drain(&app).await.unwrap();
    }
    settle(&events, 1).await;
    std::fs::write(dir.0.join(".gitignore"), "target/\nmore/\n").unwrap();
    for _ in 0..3 {
        drain(&app).await.unwrap();
    }
    settle(&events, 2).await;
    // Spawned sends would have arrived well within this.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(told(&events), ["file.txt", ".gitignore, file.txt"]);
    assert!(
        super::resolver_tests::received_text(&events).contains(&format!(
            "{TOLD}file.txt. Commit or stash them so it can land."
        ))
    );
    let record = app.task("t1").unwrap().merge.unwrap();
    assert_eq!(record.default_told.as_deref(), Some(".gitignore, file.txt"));

    app.with_run(ROOT, |run| run.hibernated = true).unwrap();
    git::run_git(&app.repo, &["checkout", "--", ".gitignore"])
        .await
        .unwrap();
    for _ in 0..3 {
        drain(&app).await.unwrap();
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(told(&events).len(), 2, "hibernated Default is not told");
    let record = app.task("t1").unwrap().merge.unwrap();
    assert_eq!(record.state, MergeState::Queued);
    assert_eq!(
        record.blockers,
        ["Default has uncommitted changes: file.txt"],
        "the board still shows it"
    );
    assert_eq!(record.default_told.as_deref(), Some(".gitignore, file.txt"));
    term.kill_and_wait().await;
}

//! What a child of the server inherits. Every probe records variable names only, never values.
#![cfg(unix)]
#[allow(dead_code)]
#[path = "../src/test_wait.rs"]
mod test_wait;

use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Instant;

/// Prints the names in its own environment, one per line.
const NAMES: &str = "awk 'BEGIN { for (name in ENVIRON) print name }'";
const BLOCKED: [&str; 5] = [
    "SUPABASE_ANON_KEY",
    "TWENTYFIRST_API_KEY",
    "FOO_TOKEN",
    "CMUX_X",
    "CLAUDECODE",
];
const PASSED: [&str; 3] = ["SSH_AUTH_SOCK", "RUSTC_WRAPPER", "ZDOTDIR"];
const TASK_MARKERS: [&str; 3] = ["TREADLE_TASK", "TREADLE_SOCKET", "TREADLE_WORKTREE"];
const CHECK_VARIABLES: [&str; 5] = [
    "CI",
    "TREADLE_CHECK_LEASE",
    "TREADLE_CHECK_KIND",
    "TREADLE_CHECK_BASE",
    "TREADLE_CHANGED_FILES",
];

struct Fixture {
    root: PathBuf,
    repo: PathBuf,
    worktree: PathBuf,
    daemon: Child,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        unsafe {
            libc::kill(self.daemon.id() as i32, libc::SIGTERM);
        }
        let deadline = test_wait::deadline();
        while self.daemon.try_wait().is_ok_and(|result| result.is_none())
            && Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
        let _ = support::cleanup_fixture(&self.root);
    }
}

fn git(path: &Path, args: &[&str]) -> String {
    let result = Command::new("git")
        .current_dir(path)
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "git {}: {}",
        args.join(" "),
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8_lossy(&result.stdout).trim().to_owned()
}

fn commit(path: &Path, file: &str) {
    support::create_fixture_dirs(path.join(file).parent().unwrap()).unwrap();
    std::fs::write(path.join(file), format!("{file}\n")).unwrap();
    git(path, &["add", file]);
    git(path, &["commit", "--quiet", "-m", file]);
}

fn executable(path: &Path, contents: &str) {
    std::fs::write(path, contents).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl Fixture {
    /// A project whose server runs with `env` on top of the test's own environment.
    fn start(global: Value, project: Value, env: &[&str]) -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let root = PathBuf::from("/tmp").join(format!(
            "treadle-agent-env-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let repo = root.join("project");
        let home = root.join("home");
        let bin = root.join("bin");
        let names = root.join("names");
        for dir in [
            repo.join(".treadle"),
            home.join(".treadle"),
            bin.clone(),
            names.clone(),
        ] {
            support::create_fixture_dirs(dir).unwrap();
        }
        let root = root.canonicalize().unwrap();
        let names = root.join("names");
        // A stand-in codex: answers probes, otherwise records the names it was started with.
        executable(
            &bin.join("codex"),
            &format!(
                "#!/bin/sh\ncase \"$1\" in --version) printf '1.0.0\\n'; exit 0;; config|sessions) exit 0;; esac\n{NAMES} > {}\nexec sleep 120\n",
                names.join("codex").display()
            ),
        );
        git(&repo, &["init", "--quiet", "-b", "main"]);
        git(&repo, &["config", "user.name", "Fixture"]);
        git(&repo, &["config", "user.email", "fixture@example.invalid"]);
        git(&repo, &["config", "commit.gpgsign", "false"]);
        commit(&repo, "README.txt");
        std::fs::write(repo.join(".git/info/exclude"), ".treadle/\n").unwrap();
        let base = git(&repo, &["rev-parse", "HEAD"]);
        let worktree = repo.join(".treadle/worktrees/t1");
        git(
            &repo,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "treadle/t1",
                worktree.to_str().unwrap(),
                &base,
            ],
        );
        support::create_fixture_dirs(worktree.join(".treadle")).unwrap();
        std::fs::write(
            worktree.join(".treadle/task.json"),
            json!({"task_id": "t1", "repo": repo}).to_string(),
        )
        .unwrap();
        commit(&worktree, "src/a.rs");
        let tasks = json!([
            {"id": "t1", "title": "Checked work", "module": "core", "profile": "sh",
             "prompt": "Work", "worktree": worktree, "branch": "treadle/t1",
             "base_branch": "main", "base_sha": base, "created_at": 1, "dispatched_at": 1,
             "steps": [{"id": "1", "title": "Work", "status": "in_progress", "kind": "work"}]},
            {"id": "t2", "title": "Shell agent", "module": "core", "profile": "sh",
             "prompt": "Work", "created_at": 1,
             "steps": [{"id": "1", "title": "Work", "status": "pending", "kind": "work"}]},
        ]);
        std::fs::write(
            repo.join(".treadle/state.json"),
            json!({"next_task": 3, "tasks": tasks}).to_string(),
        )
        .unwrap();
        let mut config = json!({
            "profiles": {"sh": {"agent": "shell", "args": [
                "-c", format!("{NAMES} > {}; exec sleep 120", names.join("agent").display()),
            ]}},
            "review": {"enabled": false},
            "hibernate": "off",
            "merge": {"check": [{"paths": ["src/**"], "run": format!(
                "{NAMES} > {}", names.join("check").display()
            )}]},
        });
        for (key, value) in project.as_object().unwrap() {
            config[key] = value.clone();
        }
        std::fs::write(repo.join(".treadle/config.json"), config.to_string()).unwrap();
        std::fs::write(home.join(".treadle/config.json"), global.to_string()).unwrap();
        let log = std::fs::File::create(root.join("daemon.log")).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_treadle"));
        command
            .args([
                "server",
                "--no-lease",
                "--no-root",
                "--no-restore",
                "--repo",
            ])
            .arg(&repo)
            .env("HOME", &home)
            .env("TREADLE_HOME", home.join(".treadle"))
            .env("TREADLE_FIXTURE_RUN", "1")
            .env("SHELL", "/bin/sh")
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", root.join("bin").display()),
            )
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log);
        for name in env {
            command.env(name, "fixture-value");
        }
        let daemon = command.spawn().unwrap();
        let mut fixture = Self {
            repo: root.join("project"),
            worktree: root.join("project/.treadle/worktrees/t1"),
            root,
            daemon,
        };
        let deadline = test_wait::deadline();
        while !fixture.repo.join(".treadle/daemon.json").exists() {
            assert!(
                fixture.daemon.try_wait().unwrap().is_none(),
                "{}",
                std::fs::read_to_string(fixture.root.join("daemon.log")).unwrap()
            );
            assert!(Instant::now() < deadline, "daemon did not start");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        fixture
    }

    fn treadle(&self, path: &Path, args: &[&str]) -> String {
        let result = Command::new(env!("CARGO_BIN_EXE_treadle"))
            .current_dir(path)
            .args(args)
            .env_remove("TREADLE_SOCKET")
            .env_remove("TREADLE_TASK")
            .env_remove("TREADLE_WORKTREE")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&result.stdout).into_owned();
        assert!(
            result.status.success(),
            "treadle {}:\n{stdout}{}",
            args.join(" "),
            String::from_utf8_lossy(&result.stderr)
        );
        stdout
    }

    /// The names one child recorded, once it has written them.
    fn names(&self, child: &str) -> BTreeSet<String> {
        let path = self.root.join("names").join(child);
        test_wait::until(&format!("{child} to record its names"), || {
            let text = std::fs::read_to_string(&path).ok()?;
            // The writer may still be flushing; take the list once two reads agree.
            std::thread::sleep(std::time::Duration::from_millis(50));
            (std::fs::read_to_string(&path).ok()? == text && !text.is_empty()).then_some(text)
        })
        .lines()
        .map(str::to_owned)
        .collect()
    }

    /// A shell agent, a shell tab, a check and codex, each started once.
    fn children(&self) -> [(&'static str, BTreeSet<String>); 4] {
        self.treadle(&self.repo, &["dispatch", "t2", "--skip-setup"]);
        let tab = names_command(&self.root.join("names").join("tab"));
        self.treadle(&self.repo, &["shell", "new", "t1", "--command", &tab]);
        self.treadle(&self.worktree, &["check", "--focused"]);
        self.treadle(&self.repo, &["dispatch", "root", "--agent", "codex"]);
        [
            ("agent", self.names("agent")),
            ("tab", self.names("tab")),
            ("check", self.names("check")),
            ("codex", self.names("codex")),
        ]
    }
}

fn names_command(path: &Path) -> String {
    format!("{NAMES} > {}; exec sleep 120", path.display())
}

fn missing<'a>(names: &BTreeSet<String>, expected: &[&'a str]) -> Vec<&'a str> {
    expected
        .iter()
        .copied()
        .filter(|name| !names.contains(*name))
        .collect()
}

fn present<'a>(names: &BTreeSet<String>, unexpected: &[&'a str]) -> Vec<&'a str> {
    unexpected
        .iter()
        .copied()
        .filter(|name| names.contains(*name))
        .collect()
}

#[test]
fn secrets_and_parent_markers_reach_no_agent_or_check_while_shell_settings_do() {
    let mut env = BLOCKED.to_vec();
    env.extend(PASSED);
    env.extend(["FORGE_SERVER", "OPENAI_API_KEY", "XDG_CONFIG_HOME"]);
    let fixture = Fixture::start(json!({}), json!({}), &env);
    let children = fixture.children();
    for (child, names) in &children {
        assert_eq!(present(names, &BLOCKED), Vec::<&str>::new(), "{child}");
        assert_eq!(
            missing(
                names,
                &[&PASSED[..], &["FORGE_SERVER", "XDG_CONFIG_HOME"]].concat()
            ),
            Vec::<&str>::new(),
            "{child}"
        );
    }
    let [(_, agent), (_, tab), (_, check), (_, codex)] = children;
    assert!(
        codex.contains("OPENAI_API_KEY"),
        "codex keeps its own credential"
    );
    for (child, names) in [("agent", &agent), ("tab", &tab), ("check", &check)] {
        assert!(
            !names.contains("OPENAI_API_KEY"),
            "{child} gets no codex key"
        );
    }
    // A check sees what a shell agent sees, minus the task markers and git's variables,
    // plus its own.
    let mut expected = agent.clone();
    expected.retain(|name| !TASK_MARKERS.contains(&name.as_str()) && !name.starts_with("GIT_"));
    expected.extend(CHECK_VARIABLES.map(str::to_owned));
    assert_eq!(
        check.difference(&expected).collect::<Vec<_>>(),
        Vec::<&String>::new(),
        "only in the check"
    );
    assert_eq!(
        expected.difference(&check).collect::<Vec<_>>(),
        Vec::<&String>::new(),
        "only in the shell agent"
    );
    assert_eq!(present(&check, &["GIT_DIR"]), Vec::<&str>::new());
}

#[test]
fn agent_env_lists_combine_across_scopes_and_allow_beats_block() {
    let global = json!({"agent_env": {"allow": ["BAR_TOKEN"], "block": ["FORGE_*"]}});
    let project = json!({"agent_env": {
        "allow": ["FOO_TOKEN", "openai_api_key"],
        "block": ["FOO_*", "EXTRA_SETTING"],
    }});
    let env = [
        "FOO_TOKEN",
        "BAR_TOKEN",
        "FORGE_SERVER",
        "EXTRA_SETTING",
        "OPENAI_API_KEY",
        "SSH_AUTH_SOCK",
    ];
    let fixture = Fixture::start(global, project, &env);
    for (child, names) in fixture.children() {
        assert_eq!(
            missing(
                &names,
                &["FOO_TOKEN", "BAR_TOKEN", "OPENAI_API_KEY", "SSH_AUTH_SOCK"]
            ),
            Vec::<&str>::new(),
            "{child}: allowed in either scope"
        );
        assert_eq!(
            present(&names, &["FORGE_SERVER", "EXTRA_SETTING"]),
            Vec::<&str>::new(),
            "{child}: blocked in either scope"
        );
    }
}

#[allow(dead_code)]
mod support;

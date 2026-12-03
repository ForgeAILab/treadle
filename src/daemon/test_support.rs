use super::shells::Shells;
use super::{App, RootRecord, Shared};
use crate::config::{Approval, Config};
use crate::model::{Agent, RunRecord, Session, Store, TaskRecord};
use crate::profiles;
use crate::pty::{Spawn, Terminal};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub(super) fn app() -> Shared {
    let directory = TestDir::new();
    let repo = directory.0.clone();
    let dot = repo.join(".treadle");
    crate::fixture_cleanup::create_fixture_dirs(&dot).unwrap();
    let native_import = profiles::cache::Cache::default().tenant(&repo, dot.join("daemon.log"));
    Arc::new(App {
        remote_controls: Default::default(),
        memory: Mutex::default(),
        machine_peers: Default::default(),
        open_files: Mutex::default(),
        git: std::sync::atomic::AtomicBool::new(true),
        common: repo.join(".git"),
        state_file: dot.join("state.json"),
        board_revision: Default::default(),
        settled_revision: Default::default(),
        board_cache: Default::default(),
        persistence: Mutex::default(),
        board_write_error: Default::default(),
        root_persistence: Mutex::default(),
        has_commits: std::sync::atomic::AtomicBool::new(false),
        busy_agents: Default::default(),
        input_attempted: std::sync::atomic::AtomicU64::new(0),
        config_file: dot.join("config.json"),
        global_config_file: dot.join("global-config.json"),
        exe: repo.join("treadle"),
        repo,
        dot,
        config: Mutex::new(Config::default()),
        merge_gate: tokio::sync::Mutex::new(()),
        merge_running: std::sync::atomic::AtomicBool::new(false),
        merge_resolving: Mutex::default(),
        merge_preparing: Mutex::default(),
        terminal_settings: Arc::default(),
        processes: Mutex::default(),
        cua: crate::cua::Service::default(),
        native_profiles: Mutex::new(std::collections::BTreeMap::new()),
        native_config_paths: Mutex::new(std::collections::BTreeMap::new()),
        native_import,
        models: Mutex::new(profiles::Models::default()),
        wake_inputs: Mutex::new(HashMap::new()),
        review_exits: Mutex::new(HashMap::new()),
        review_starting: Mutex::default(),
        recent_tells: Mutex::default(),
        agent_errors: Default::default(),
        compacting: Mutex::new(HashSet::new()),
        activity: Mutex::new(HashMap::new()),
        snapshots: Mutex::new(HashMap::new()),
        snapshot_tails: Mutex::new(HashMap::new()),
        snapshot_persistence: Default::default(),
        discovering: Mutex::new(HashSet::new()),
        shutting_down: std::sync::atomic::AtomicBool::new(false),
        root: Mutex::new(RootRecord::default()),
        store: Mutex::new(Store::default()),
        terms: Mutex::new(HashMap::new()),
        starting: Mutex::default(),
        setups: Mutex::default(),
        shells: Mutex::new(Shells::default()),
        lifecycle: Mutex::new(HashMap::new()),
        check_locks: Mutex::default(),
        cua_locks: Mutex::default(),
        stop_cleanups: Mutex::new(Vec::new()),
        agent_states: Mutex::new(HashMap::new()),
        codex_questions: Mutex::default(),
        collisions: super::collisions::Cache::default(),
        diffs: Mutex::new(HashMap::new()),
        diff_cache: super::diffs::Cache::default(),
        specs: Mutex::new(Vec::new()),
        term_size: Mutex::new((91, 27)),
        _test_dir: Some(directory),
    })
}

pub(super) fn task() -> TaskRecord {
    TaskRecord {
        archive_files_removed: false,
        spec_inputs: Default::default(),
        merge_message_times: Vec::new(),
        merge_updated_at: None,
        review_history: Vec::new(),
        stage: None,
        plan: Default::default(),
        approve_plan: None,
        review_fix: Default::default(),
        spec_archive: Vec::new(),
        spec_file: None,
        spec: None,
        acceptance: Vec::new(),
        merge_of: None,
        check: None,
        prepared_steps: 0,
        review_blocked: None,
        last_step_kind: None,
        merge: None,
        base_branch: None,
        review_enabled: None,
        setup: None,
        review: None,
        review_of: None,
        run: RunRecord::default(),
        id: "t1".into(),
        title: "Workspace".into(),
        label: None,
        module: "manual".into(),

        prompt: String::new(),
        manual: false,
        agent: None,
        profile: None,
        approval: Approval::Ask,
        steps: Vec::new(),
        settled: false,
        settled_at: None,
        workspace: None,
        owns: Vec::new(),
        starting_reason: None,
        warnings: Vec::new(),
        shares: Vec::new(),
        worktree: None,
        branch: None,
        base_sha: None,
        report_git: None,
        cleanup: None,
        created_at: 0,
        dispatched_at: None,
        lead: None,
        lead_need: None,
        exit_code: None,
        events_offset: 0,
    }
}

pub(super) async fn git_workspace(dir: &TestDir) -> Shared {
    git_workspace_named(dir, "t1").await
}

#[cfg(unix)]
pub(super) fn review_fixture(app: &mut Shared) {
    use std::os::unix::fs::PermissionsExt;
    let inner = Arc::get_mut(app).unwrap();
    inner.exe = inner.dot.join("treadle");
    let path = inner.dot.join("codex");
    std::fs::write(
        &path,
        "#!/bin/sh\nprintf ready\nwhile IFS= read -r line; do :; done\n",
    )
    .unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

pub(super) async fn await_review(app: &Shared, id: &str) {
    super::review::schedule_reviews(app);
    crate::test_wait::timeout(async {
        while app.task(id).unwrap().review.is_none()
            || app.review_starting.lock().unwrap().contains(id)
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("automatic reviewer starts");
    let reviewer = app.task(id).unwrap().review.unwrap().reviewer;
    app.term(&reviewer).unwrap().kill_and_wait().await;
}

pub(super) async fn git_workspace_named(dir: &TestDir, name: &str) -> Shared {
    use crate::git;
    git::run_git(&dir.0, &["init", "--quiet", "-b", "main"])
        .await
        .unwrap();
    git::run_git(&dir.0, &["config", "user.name", "Test"])
        .await
        .unwrap();
    git::run_git(&dir.0, &["config", "user.email", "test@example.invalid"])
        .await
        .unwrap();
    std::fs::write(dir.0.join("file.txt"), "before\n").unwrap();
    std::fs::write(dir.0.join(".gitignore"), "target/\n").unwrap();
    git::run_git(&dir.0, &["add", "."]).await.unwrap();
    git::run_git(&dir.0, &["commit", "--quiet", "-m", "Base"])
        .await
        .unwrap();
    let base = git::head_sha(&dir.0).await.unwrap();
    let mut app = app();
    let config = Arc::get_mut(&mut app).unwrap();
    config._test_dir.as_ref().unwrap().retain(dir);
    config.repo = dir.0.clone();
    config
        .has_commits
        .store(true, std::sync::atomic::Ordering::Relaxed);
    config.common = dir.0.join(".git");
    config.dot = dir.0.join(".treadle");
    config.state_file = config.dot.join("state.json");
    config.config_file = config.dot.join("config.json");
    crate::fixture_cleanup::create_fixture_dirs(&config.dot).unwrap();
    git::ensure_excluded(&config.common, ".treadle/")
        .await
        .unwrap();
    let worktree = config.dot.join("worktrees").join(name);
    let branch = format!("treadle/{name}");
    git::create_worktree(&config.repo, &branch, &worktree, &base)
        .await
        .unwrap();
    std::fs::write(worktree.join("file.txt"), "after\nsecond\n").unwrap();
    std::fs::write(worktree.join("new.txt"), "new\n").unwrap();
    git::run_git(&worktree, &["add", "."]).await.unwrap();
    git::run_git(&worktree, &["commit", "--quiet", "-m", "Task changes"])
        .await
        .unwrap();
    app.store.lock().unwrap().tasks.push(TaskRecord {
        spec_file: Some(PathBuf::from(format!(".treadle/tasks/{name}.md"))),
        worktree: Some(worktree),
        branch: Some(branch),
        base_sha: Some(base),
        ..task()
    });
    app
}

#[cfg(unix)]
pub(super) fn restore_fixture(dir: &TestDir, script: &str) -> Shared {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(dir.0.join("claude"), script).unwrap();
    std::fs::set_permissions(dir.0.join("claude"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut app = app();
    let config = Arc::get_mut(&mut app).unwrap();
    config._test_dir.as_ref().unwrap().retain(dir);
    config.exe = dir.0.join("treadle");
    config.repo = dir.0.clone();
    config.dot = dir.0.join(".treadle");
    config.state_file = config.dot.join("state.json");
    crate::fixture_cleanup::create_fixture_dirs(&config.dot).unwrap();
    let mut task = task();
    task.agent = Some(Agent::Claude);
    task.worktree = Some(dir.0.clone());
    task.dispatched_at = Some(1);
    task.run.hibernated = true;
    task.run.session = Some(Session {
        agent: Agent::Claude,
        id: "saved-session".into(),
    });
    app.store.lock().unwrap().tasks.push(task);
    app
}

pub(super) struct TestDir(pub(super) PathBuf);

struct DirectoryReferences {
    count: usize,
    retained: Vec<TestDir>,
}
fn directory_references() -> &'static Mutex<HashMap<PathBuf, DirectoryReferences>> {
    static DIRECTORIES: std::sync::OnceLock<Mutex<HashMap<PathBuf, DirectoryReferences>>> =
        std::sync::OnceLock::new();
    DIRECTORIES.get_or_init(Default::default)
}
impl Clone for TestDir {
    fn clone(&self) -> Self {
        directory_references()
            .lock()
            .unwrap()
            .get_mut(&self.0)
            .expect("created fixture directory")
            .count += 1;
        Self(self.0.clone())
    }
}

impl TestDir {
    pub(super) fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let sequence = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "treadle-settle-{}-{stamp}-{sequence}",
            std::process::id()
        ));
        crate::fixture_cleanup::create_fixture_dir(&path).unwrap();
        Self::created(path)
    }

    fn created(path: PathBuf) -> Self {
        crate::fixture_cleanup::require_owned_root(&path).unwrap();
        directory_references().lock().unwrap().insert(
            path.clone(),
            DirectoryReferences {
                count: 1,
                retained: Vec::new(),
            },
        );
        Self(path)
    }

    fn retain(&self, other: &TestDir) {
        if self.0 == other.0 {
            return;
        }
        let retained = other.clone();
        let mut directories = directory_references().lock().unwrap();
        let owner = directories.get_mut(&self.0).expect("created fixture owner");
        if owner.retained.iter().any(|root| root.0 == other.0) {
            drop(directories);
            drop(retained);
        } else {
            owner.retained.push(retained);
        }
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let retained = {
            let mut directories = directory_references()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(owner) = directories.get_mut(&self.0) {
                if owner.count > 1 {
                    owner.count -= 1;
                    return;
                }
                directories.remove(&self.0).unwrap().retained
            } else {
                Vec::new()
            }
        };
        if let Err(error) = crate::fixture_cleanup::cleanup_fixture(&self.0) {
            assert!(
                std::thread::panicking(),
                "fixture cleanup {}: {error}",
                self.0.display()
            );
            eprintln!("fixture cleanup {}: {error}", self.0.display());
        }
        drop(retained);
    }
}

#[test]
fn empty_host_cleanup_follows_the_app_lifetime_when_its_repo_changes() {
    let external = TestDir::new();
    let mut state = app();
    Arc::get_mut(&mut state).unwrap().repo = external.0.clone();
    let host = state.pty_host().unwrap();
    let root = host.manifest.directory.parent().unwrap().to_owned();
    drop(state);
    assert!(!root.exists());
    assert!(external.0.exists());
    assert!(host.list().is_err());
}

#[test]
fn panic_cleanup_drains_a_nested_repo_host_before_removing_its_home() {
    use crate::pty::Host;
    use crate::pty_host::wire::{Id, Owner, TerminalKind};
    let owner = TestDir::new();
    let root = owner.0.clone();
    let repo = root.join("nested");
    crate::fixture_cleanup::create_fixture_dir(&repo).unwrap();
    let host_root =
        std::env::temp_dir().join(format!("thf-cleanup-{}", crate::sessions::uuid().unwrap()));
    let host = Host::fixture(&host_root).unwrap();
    host.fixture_owner(&repo);
    let term = host
        .create(
            TerminalKind::Shell,
            Owner {
                tenant: Id::new("fixture").unwrap(),
                workspace: Id::new("root").unwrap(),
            },
            Spawn {
                program: "/bin/sh",
                args: &["-c".into(), "exec sleep 30".into()],
                cwd: &repo,
                env: &[],
                cols: 80,
                rows: 24,
            },
            Arc::default(),
            |_| {},
        )
        .unwrap();
    let pid = term.pid().unwrap();
    let result = std::panic::catch_unwind(move || {
        let _owner = owner;
        panic!("exercise nested fixture panic cleanup");
    });
    assert!(result.is_err());
    assert!(!root.exists());
    assert!(
        !host_root.exists(),
        "the host must drain before its budget directory is deleted"
    );
    assert!(term.ensure_control().is_err());
    crate::test_wait::until("fixture child reaped", || {
        ((unsafe { libc::kill(pid as i32, 0) }) != 0).then_some(())
    });
}

pub(super) async fn test_terminal() -> Arc<Terminal> {
    let term = Terminal::spawn_hosted(
        Spawn {
            program: "/bin/sh",
            args: &["-c".into(), "printf ready; exec sleep 30".into()],
            cwd: Path::new("/"),
            env: &[("PATH".into(), "/usr/bin:/bin".into())],
            cols: 91,
            rows: 27,
        },
        |_| {},
    )
    .expect("spawn test PTY");
    let (_, _, mut rx) = term.subscribe();
    while !term.has_live_screen() {
        crate::test_wait::timeout(rx.recv())
            .await
            .expect("test PTY becomes ready")
            .expect("test PTY output");
    }
    term
}

// A short, separately owned directory keeps API fixture sockets within Darwin's path limit.
pub(super) fn socket_listener() -> (TestDir, tokio::net::UnixListener) {
    let path = PathBuf::from(format!("/tmp/tr-api-{}", crate::sessions::uuid().unwrap()));
    crate::fixture_cleanup::create_fixture_dir(&path).unwrap();
    let owner = TestDir::created(path);
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&owner.0, std::fs::Permissions::from_mode(0o700)).unwrap();
    let listener = tokio::net::UnixListener::bind(owner.0.join("api.sock")).unwrap();
    std::fs::set_permissions(
        owner.0.join("api.sock"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    (owner, listener)
}

#[tokio::test]
async fn transplanted_fixture_root_outlives_a_background_writer_and_is_removed_after_it() {
    let external = TestDir::new();
    let root = external.0.clone();
    let app = restore_fixture(&external, "#!/bin/sh\nexit 0\n");
    let original = app._test_dir.as_ref().unwrap().0.clone();
    let (release, go) = tokio::sync::oneshot::channel();
    let writer = tokio::spawn(async move {
        go.await.unwrap();
        app.with_task("t1", |task| {
            task.title = "late writer".into();
            Ok(())
        })
        .unwrap();
        app.flush_store().await.unwrap();
    });
    drop(external);
    assert!(
        root.exists(),
        "the background app retains its transplanted repository"
    );
    release.send(()).unwrap();
    writer.await.unwrap();
    assert!(!root.exists());
    assert!(!original.exists());
}

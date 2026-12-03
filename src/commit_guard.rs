use crate::{git, model::TaskRecord, path_ownership};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak},
    time::Duration,
};

#[derive(Serialize, Deserialize)]
struct Policy {
    worktree: PathBuf,
    tasks: Vec<Owner>,
}
#[derive(Serialize, Deserialize)]
struct Owner {
    id: String,
    owns: Vec<String>,
    shares: Vec<String>,
    settled: bool,
}

pub async fn install(repo: &Path, worktree: &Path, tasks: &[TaskRecord], exe: &Path) -> Result<()> {
    let installed = worktree.join(".treadle/ownership-hook");
    if !tasks
        .iter()
        .any(|t| t.worktree.as_deref() == Some(worktree))
        && !installed.exists()
    {
        return Ok(());
    }
    if repo.canonicalize()? == worktree.canonicalize()?
        && !tasks
            .iter()
            .any(|task| task.workspace.is_some() && task.worktree.as_deref() == Some(worktree))
    {
        return Ok(());
    }
    let enforce = tasks
        .iter()
        .any(|task| task.worktree.as_deref() == Some(worktree) && !task.owns.is_empty());
    let admin = match git::run_git(worktree, &["rev-parse", "--absolute-git-dir"]).await {
        Ok(admin) => PathBuf::from(admin),
        Err(_) if !enforce => return Ok(()),
        Err(error) => return Err(error),
    };
    let hooks = admin.join("treadle-hooks");
    let policy = hooks.join("ownership.json");
    let tasks: Vec<_> = tasks
        .iter()
        .filter(|t| t.worktree.as_deref() == Some(worktree))
        .map(|t| Owner {
            id: t.id.clone(),
            owns: t.owns.clone(),
            shares: t.shares.clone(),
            settled: t.settled,
        })
        .collect();
    std::fs::create_dir_all(&hooks)?;
    let original_file = hooks.join("original-hooks");
    let original = if original_file.exists() {
        PathBuf::from(std::fs::read_to_string(&original_file)?)
    } else {
        let original = PathBuf::from(
            git::run_git(
                worktree,
                &["rev-parse", "--path-format=absolute", "--git-path", "hooks"],
            )
            .await?,
        );
        anyhow::ensure!(
            original != hooks,
            "cannot chain the ownership hook to itself"
        );
        std::fs::write(original_file, original.to_string_lossy().as_bytes())?;
        original
    };
    // Preserve every existing hook, not just pre-commit, when replacing hooksPath.
    if let Ok(entries) = std::fs::read_dir(&original) {
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            if name == "pre-commit"
                || name == "prepare-commit-msg"
                || name.to_string_lossy().ends_with(".sample")
                || !entry.path().is_file()
            {
                continue;
            }
            write_hook(
                &hooks.join(name),
                &format!(
                    "#!/bin/sh\nif [ -x {} ]; then exec {} \"$@\"; fi\n",
                    quote(&entry.path()),
                    quote(&entry.path())
                ),
            )?;
        }
    }
    let next = original.join("pre-commit");
    let guard = if enforce {
        format!(
            "{} hook guard --policy {} || exit $?\n",
            quote(exe),
            quote(&policy)
        )
    } else {
        String::new()
    };
    write_hook(
        &hooks.join("pre-commit"),
        &format!(
            "#!/bin/sh\n{guard}if [ -x {} ]; then exec {} \"$@\"; fi\n",
            quote(&next),
            quote(&next)
        ),
    )?;
    let next = original.join("prepare-commit-msg");
    let task_ids = tasks
        .iter()
        .map(|task| quote(Path::new(&task.id)))
        .collect::<Vec<_>>()
        .join("|");
    let attribution = if task_ids.is_empty() {
        String::new()
    } else {
        format!(
            "case \"${{TREADLE_TASK:-}}\" in\n  {task_ids}) git interpret-trailers --in-place --if-exists replace --trailer \"Treadle-Task: $TREADLE_TASK\" \"$1\" ;;\nesac\n"
        )
    };
    write_hook(
        &hooks.join("prepare-commit-msg"),
        &format!(
            "#!/bin/sh\nif [ -x {} ]; then {} \"$@\" || exit $?; fi\n{attribution}",
            quote(&next),
            quote(&next),
        ),
    )?;
    let temporary = hooks.join("ownership.json.tmp");
    std::fs::write(
        &temporary,
        serde_json::to_vec(&Policy {
            worktree: worktree.to_owned(),
            tasks,
        })?,
    )?;
    std::fs::rename(temporary, &policy)?;
    enable_worktree_config(worktree).await?;
    git::run_git(
        worktree,
        &[
            "config",
            "--worktree",
            "core.hooksPath",
            &hooks.to_string_lossy(),
        ],
    )
    .await?;
    std::fs::create_dir_all(
        installed
            .parent()
            .context("commit guard marker directory")?,
    )?;
    std::fs::write(installed, b"per-worktree commit guard installed\n")?;
    Ok(())
}

async fn enable_worktree_config(worktree: &Path) -> Result<()> {
    type Locks = Mutex<HashMap<PathBuf, Weak<tokio::sync::Mutex<()>>>>;
    static LOCKS: OnceLock<Locks> = OnceLock::new();
    let common = git::common_dir(worktree).await?.canonicalize()?;
    let lock = {
        let mut locks = LOCKS.get_or_init(Default::default).lock().unwrap();
        locks.retain(|_, lock| lock.strong_count() > 0);
        let entry = locks.entry(common).or_default();
        match entry.upgrade() {
            Some(lock) => lock,
            None => {
                let lock = Arc::new(tokio::sync::Mutex::new(()));
                *entry = Arc::downgrade(&lock);
                lock
            }
        }
    };
    let _guard = lock.lock().await;
    for attempt in 0..20 {
        let output = git::git_output(
            worktree,
            &[
                "config",
                "--local",
                "--bool",
                "--get",
                "extensions.worktreeConfig",
            ],
        )
        .await?;
        if output.status.success() && output.stdout == b"true\n" {
            return Ok(());
        }
        anyhow::ensure!(
            output.status.success() || output.status.code() == Some(1),
            "git config --local --bool --get extensions.worktreeConfig failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
        let output = git::git_output(
            worktree,
            &["config", "--local", "extensions.worktreeConfig", "true"],
        )
        .await?;
        if output.status.success() {
            return Ok(());
        }
        let error = String::from_utf8_lossy(&output.stderr);
        if attempt == 19
            || !error.contains("could not lock config file")
            || !error.contains("File exists")
        {
            bail!(
                "git config --local extensions.worktreeConfig true failed: {}",
                error.trim()
            );
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    unreachable!()
}

fn quote(path: &Path) -> String {
    crate::guide::command(path)
}
fn write_hook(path: &Path, script: &str) -> Result<()> {
    let temporary = path.with_extension("tmp");
    std::fs::write(&temporary, script)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o755))?;
    }
    std::fs::rename(temporary, path)?;
    Ok(())
}

pub async fn check(policy: &Path) -> Result<()> {
    let Ok(task) = std::env::var("TREADLE_TASK") else {
        return Ok(());
    };
    let policy: Policy =
        serde_json::from_slice(&std::fs::read(policy).context("read workspace ownership policy")?)?;
    let Some(owner) = policy
        .tasks
        .iter()
        .find(|t| t.id == task && !t.owns.is_empty())
    else {
        return Ok(());
    };
    let cwd = std::env::current_dir()?;
    let root = PathBuf::from(git::run_git(&cwd, &["rev-parse", "--show-toplevel"]).await?);
    if root.canonicalize()? != policy.worktree.canonicalize()? {
        return Ok(());
    }
    // Retain GIT_INDEX_FILE: partial commits and alternate indexes use it.
    let output = tokio::process::Command::new("git")
        .current_dir(&root)
        .args([
            "diff",
            "--cached",
            "--no-renames",
            "--name-only",
            "-z",
            "--diff-filter=ACDMRTUXB",
        ])
        .output()
        .await?;
    anyhow::ensure!(
        output.status.success(),
        "cannot read staged paths: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut rejected = Vec::new();
    for path in output.stdout.split(|b| *b == 0).filter(|p| !p.is_empty()) {
        let path = String::from_utf8_lossy(path);
        if path.starts_with(".treadle/")
            || path_ownership::matches(&owner.owns, &path)
            || path_ownership::matches(&owner.shares, &path)
        {
            continue;
        }
        let owners: Vec<_> = policy
            .tasks
            .iter()
            .filter(|t| !t.settled && path_ownership::matches(&t.owns, &path))
            .map(|t| t.id.as_str())
            .collect();
        rejected.push(format!(
            "  {path:?}: {}",
            if owners.is_empty() {
                "nobody owns it".into()
            } else {
                format!("owned by {}", owners.join(", "))
            }
        ));
    }
    if !rejected.is_empty() {
        bail!(
            "{task} cannot commit paths outside its owns and shares:\n{}\nStage only your own paths with git add <paths>.",
            rejected.join("\n")
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Repo(PathBuf);

    impl Repo {
        async fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "treadle-commit-guard-{}",
                crate::sessions::uuid().unwrap()
            ));
            crate::fixture_cleanup::create_fixture_dir(&path).unwrap();
            git::run_git(&path, &["init", "--quiet", "-b", "main"])
                .await
                .unwrap();
            git::run_git(
                &path,
                &[
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.invalid",
                    "commit",
                    "--quiet",
                    "--allow-empty",
                    "-m",
                    "Base",
                ],
            )
            .await
            .unwrap();
            Self(path)
        }

        async fn workspace(&self, name: &str) -> TaskRecord {
            let worktree = self.0.join(name);
            git::create_worktree(&self.0, name, &worktree, "main")
                .await
                .unwrap();
            crate::fixture_cleanup::create_fixture_dir(worktree.join(".treadle")).unwrap();
            TaskRecord {
                id: name.into(),
                worktree: Some(worktree),
                owns: vec!["src/**".into()],
                ..Default::default()
            }
        }

        async fn install(&self, task: &TaskRecord) -> Result<()> {
            install(
                &self.0,
                task.worktree.as_deref().unwrap(),
                std::slice::from_ref(task),
                Path::new("/bin/true"),
            )
            .await
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = crate::fixture_cleanup::cleanup_fixture(&self.0);
        }
    }

    #[tokio::test]
    async fn task_trailers_survive_reinstall_and_chain_the_original_message_hook() {
        let repo = Repo::new().await;
        let mut task = repo.workspace("worker").await;
        task.owns.clear();
        let peer = TaskRecord {
            id: "peer".into(),
            ..task.clone()
        };
        let worktree = task.worktree.as_deref().unwrap();
        let hooks = repo.0.join(".git/hooks");
        write_hook(
            &hooks.join("prepare-commit-msg"),
            "#!/bin/sh\ngit interpret-trailers --in-place --trailer 'Original-Hook: kept' \"$1\"\n",
        )
        .unwrap();
        for _ in 0..2 {
            install(
                &repo.0,
                worktree,
                &[task.clone(), peer.clone()],
                Path::new("/bin/true"),
            )
            .await
            .unwrap();
        }
        for owner in [Some("worker"), Some("peer"), None] {
            let mut command = tokio::process::Command::new("git");
            command.current_dir(worktree).args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "--quiet",
                "--allow-empty",
                "-m",
                "Work",
            ]);
            command.env_remove("TREADLE_TASK");
            if let Some(owner) = owner {
                command.env("TREADLE_TASK", owner);
            }
            let output = command.output().await.unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let message = git::run_git(worktree, &["log", "-1", "--format=%B"])
                .await
                .unwrap();
            assert!(message.contains("Original-Hook: kept"));
            assert_eq!(
                message.matches("Treadle-Task:").count(),
                usize::from(owner.is_some())
            );
            if let Some(owner) = owner {
                assert!(message.contains(&format!("Treadle-Task: {owner}")));
            }
        }
        install(&repo.0, worktree, &[], Path::new("/bin/true"))
            .await
            .unwrap();
        let output = tokio::process::Command::new("git")
            .current_dir(worktree)
            .env("TREADLE_TASK", "worker")
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "--quiet",
                "--allow-empty",
                "-m",
                "After removing peers",
            ])
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let message = git::run_git(worktree, &["log", "-1", "--format=%B"])
            .await
            .unwrap();
        assert!(!message.contains("Treadle-Task:"));
        assert!(message.contains("Original-Hook: kept"));
    }

    #[tokio::test]
    async fn default_workspace_peers_also_record_commit_attribution() {
        let repo = Repo::new().await;
        let peer = TaskRecord {
            id: "peer".into(),
            workspace: Some("root".into()),
            worktree: Some(repo.0.clone()),
            ..Default::default()
        };
        install(&repo.0, &repo.0, &[peer], Path::new("/bin/true"))
            .await
            .unwrap();
        let output = tokio::process::Command::new("git")
            .current_dir(&repo.0)
            .env("TREADLE_TASK", "peer")
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "--quiet",
                "--allow-empty",
                "-m",
                "Default peer",
            ])
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            git::run_git(&repo.0, &["log", "-1", "--format=%B"])
                .await
                .unwrap()
                .contains("Treadle-Task: peer")
        );
    }

    #[tokio::test]
    async fn concurrent_installs_share_repository_config_and_keep_hooks_per_worktree() {
        let repo = Repo::new().await;
        let mut tasks = Vec::new();
        for n in 0..12 {
            tasks.push(repo.workspace(&format!("worker-{n}")).await);
        }
        let results =
            futures_util::future::join_all(tasks.iter().map(|task| repo.install(task))).await;
        for result in results {
            result.unwrap();
        }
        assert_eq!(
            git::run_git(
                &repo.0,
                &["config", "--local", "--bool", "extensions.worktreeConfig"]
            )
            .await
            .unwrap(),
            "true"
        );
        for task in tasks {
            let worktree = task.worktree.unwrap();
            let admin = git::run_git(&worktree, &["rev-parse", "--absolute-git-dir"])
                .await
                .unwrap();
            assert_eq!(
                git::run_git(&worktree, &["config", "--worktree", "core.hooksPath"])
                    .await
                    .unwrap(),
                Path::new(&admin).join("treadle-hooks").to_string_lossy()
            );
            assert!(worktree.join(".treadle/ownership-hook").exists());
        }
    }

    #[tokio::test]
    async fn enabled_config_is_not_written_even_when_another_process_holds_the_lock() {
        let repo = Repo::new().await;
        let task = repo.workspace("worker").await;
        git::run_git(
            &repo.0,
            &["config", "--local", "extensions.worktreeConfig", "true"],
        )
        .await
        .unwrap();
        let config = repo.0.join(".git/config");
        let before = std::fs::read(&config).unwrap();
        let lock = repo.0.join(".git/config.lock");
        std::fs::write(&lock, "another process").unwrap();
        repo.install(&task).await.unwrap();
        assert_eq!(std::fs::read(config).unwrap(), before);
        assert_eq!(std::fs::read_to_string(lock).unwrap(), "another process");
    }

    #[tokio::test]
    async fn config_write_retries_until_the_external_owner_releases_its_lock() {
        let repo = Repo::new().await;
        let task = repo.workspace("worker").await;
        git::run_git(
            &repo.0,
            &["config", "--local", "extensions.worktreeConfig", "false"],
        )
        .await
        .unwrap();
        let lock = repo.0.join(".git/config.lock");
        std::fs::write(&lock, "another process").unwrap();
        let (result, ()) = tokio::join!(repo.install(&task), async {
            tokio::time::sleep(Duration::from_millis(250)).await;
            assert_eq!(std::fs::read_to_string(&lock).unwrap(), "another process");
            std::fs::remove_file(lock).unwrap();
        });
        result.unwrap();
    }

    #[tokio::test]
    async fn config_write_gives_up_without_removing_an_external_lock() {
        let repo = Repo::new().await;
        let task = repo.workspace("worker").await;
        let lock = repo.0.join(".git/config.lock");
        std::fs::write(&lock, "another process").unwrap();
        assert!(
            repo.install(&task)
                .await
                .unwrap_err()
                .to_string()
                .contains("could not lock config file")
        );
        assert_eq!(std::fs::read_to_string(lock).unwrap(), "another process");
    }
}

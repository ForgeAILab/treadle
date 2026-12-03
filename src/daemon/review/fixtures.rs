use super::*;

// Review lifecycle fixtures use Default in a real repository, without worktree preparation.
pub(super) async fn git_project(app: &mut Shared) {
    let repo = app.repo.clone();
    crate::git::run_git(&repo, &["init", "--quiet", "-b", "main"])
        .await
        .unwrap();
    crate::git::run_git(
        &repo,
        &[
            "-c",
            "user.name=Treadle",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "--quiet",
            "-m",
            "Review fixture",
        ],
    )
    .await
    .unwrap();
    let head = crate::git::head_sha(&repo).await.unwrap();
    let inner = std::sync::Arc::get_mut(app).unwrap();
    inner.common = repo.join(".git");
    inner.git.store(true, std::sync::atomic::Ordering::Relaxed);
    crate::git::ensure_excluded(&app.common, ".treadle/")
        .await
        .unwrap();
    for task in &mut app.store.lock().unwrap().tasks {
        task.workspace = Some(ROOT.into());
        task.base_sha = Some(head.clone());
        task.branch = Some("main".into());
    }
}

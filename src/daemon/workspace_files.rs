use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};

const MAX_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Deserialize)]
pub(super) struct FileQuery {
    pub path: String,
}

#[derive(Debug, Serialize)]
pub(super) struct FileSnapshot {
    pub branch: String,
    pub sha: Option<String>,
    pub showing_main: bool,
    pub main_exists: bool,
    pub status: &'static str,
    pub size: u64,
    pub contents: Option<String>,
}

pub(super) async fn get_file(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Query(query): Query<FileQuery>,
) -> ApiResult<FileSnapshot> {
    let path = Path::new(&query.path);
    if query.path.is_empty()
        || !path
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
    {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "Expected a workspace-relative file path".into(),
        ));
    }
    let task = app.task(&id)?;
    let owner = if let Some(owner) = &task.workspace {
        app.task(owner)?
    } else {
        task
    };
    if !owner.settled {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "This workspace is not settled".into(),
        ));
    }
    let main = crate::file_location::resolve(
        &crate::file_location::Location {
            path: query.path.clone(),
            line: 1,
            column: 1,
        },
        &app.repo,
        std::slice::from_ref(&app.repo),
    );
    if !app.has_git() {
        return super::folder_workspaces::retained_file(&app, &owner, &query.path, main.is_some())
            .await
            .map(Json);
    }
    let mut result = FileSnapshot {
        branch: owner.branch.clone().unwrap_or(owner.id),
        sha: None,
        showing_main: true,
        main_exists: main.is_some(),
        status: "missing",
        size: 0,
        contents: None,
    };
    if let Some(facts) = &owner.report_git {
        let sha = &facts.tip_sha;
        if matches!(sha.len(), 40 | 64)
            && sha.bytes().all(|c| c.is_ascii_hexdigit())
            && git::git_output(&app.repo, &["cat-file", "-e", &format!("{sha}^{{commit}}")])
                .await
                .is_ok_and(|output| output.status.success())
        {
            result.showing_main = false;
            result.sha = Some(sha.clone());
            let object = format!("{sha}:{}", query.path);
            let kind = git::run_git(&app.repo, &["cat-file", "-t", &object])
                .await
                .unwrap_or_default();
            if kind != "blob" {
                result.status = "deleted";
                return Ok(Json(result));
            }
            result.size = git::run_git(&app.repo, &["cat-file", "-s", &object])
                .await
                .ok()
                .and_then(|size| size.parse().ok())
                .unwrap_or(MAX_BYTES + 1);
            if result.size > MAX_BYTES {
                result.status = "too_large";
                return Ok(Json(result));
            }
            match git::git_output(
                &app.repo,
                &["show", "--no-ext-diff", "--no-textconv", &object],
            )
            .await
            {
                Ok(output) if output.status.success() => {
                    result.status = "present";
                    result.contents = Some(STANDARD.encode(output.stdout));
                }
                _ => result.status = "unavailable",
            }
            return Ok(Json(result));
        }
    }
    if let Some(main) = main {
        result.size = tokio::fs::metadata(&main)
            .await
            .map(|metadata| metadata.len())
            .unwrap_or_default();
        if result.size > MAX_BYTES {
            result.status = "too_large";
        } else {
            use tokio::io::AsyncReadExt as _;
            let read = async {
                let mut bytes = Vec::new();
                tokio::fs::File::open(main)
                    .await?
                    .take(MAX_BYTES + 1)
                    .read_to_end(&mut bytes)
                    .await?;
                Ok::<_, std::io::Error>(bytes)
            }
            .await;
            match read {
                Ok(bytes) if bytes.len() as u64 <= MAX_BYTES => {
                    result.status = "present";
                    result.contents = Some(STANDARD.encode(bytes));
                }
                Ok(_) => result.status = "too_large",
                Err(_) => result.status = "missing",
            }
        }
    }
    Ok(Json(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::test_support::{TestDir, git_workspace};

    #[tokio::test]
    async fn removed_merged_workspace_files_use_the_saved_commit_and_fall_back_only_without_it() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let task = app.task("t1").unwrap();
        let wt = task.worktree.unwrap();
        std::fs::write(wt.join("image.png"), b"\x89PNG\0\xff\r\n").unwrap();
        git::run_git(&wt, &["rm", "file.txt"]).await.unwrap();
        git::run_git(&wt, &["add", "image.png"]).await.unwrap();
        git::run_git(&wt, &["commit", "-qm", "Attach image"])
            .await
            .unwrap();
        let sha = git::head_sha(&wt).await.unwrap();
        let text = std::fs::read(wt.join("new.txt")).unwrap();
        git::run_git(
            &app.repo,
            &["merge", "--no-edit", task.branch.as_deref().unwrap()],
        )
        .await
        .unwrap();
        app.with_task("t1", |task| {
            task.settled = true;
            task.report_git = Some(crate::model::ReportGit {
                tip_sha: sha.clone(),
                merged: true,
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
        git::run_git(&app.repo, &["worktree", "remove", wt.to_str().unwrap()])
            .await
            .unwrap();
        git::run_git(
            &app.repo,
            &["branch", "-d", task.branch.as_deref().unwrap()],
        )
        .await
        .unwrap();
        std::fs::write(app.repo.join("new.txt"), "main advanced\n").unwrap();
        for (path, bytes) in [
            ("new.txt", text),
            ("image.png", b"\x89PNG\0\xff\r\n".to_vec()),
        ] {
            let snapshot = get_file(
                State(app.clone()),
                UrlPath("t1".into()),
                Query(FileQuery { path: path.into() }),
            )
            .await
            .unwrap()
            .0;
            assert_eq!(snapshot.sha.as_deref(), Some(sha.as_str()));
            assert!(!snapshot.showing_main);
            assert_eq!(snapshot.status, "present");
            assert_eq!(STANDARD.decode(snapshot.contents.unwrap()).unwrap(), bytes);
        }
        std::fs::write(app.repo.join("main-only.txt"), "main").unwrap();
        std::fs::write(app.repo.join("file.txt"), "restored on main").unwrap();
        let removed = get_file(
            State(app.clone()),
            UrlPath("t1".into()),
            Query(FileQuery {
                path: "file.txt".into(),
            }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(removed.status, "deleted");
        assert!(removed.main_exists);
        let deleted = get_file(
            State(app.clone()),
            UrlPath("t1".into()),
            Query(FileQuery {
                path: "main-only.txt".into(),
            }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(deleted.status, "deleted");
        assert!(deleted.main_exists);
        let missing = get_file(
            State(app.clone()),
            UrlPath("t1".into()),
            Query(FileQuery {
                path: "missing".into(),
            }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(missing.status, "deleted");
        assert!(!missing.main_exists);
        app.with_task("t1", |task| {
            task.report_git.as_mut().unwrap().tip_sha = "f".repeat(40);
            Ok(())
        })
        .unwrap();
        let main = get_file(
            State(app.clone()),
            UrlPath("t1".into()),
            Query(FileQuery {
                path: "new.txt".into(),
            }),
        )
        .await
        .unwrap()
        .0;
        assert!(main.showing_main);
        assert_eq!(
            STANDARD.decode(main.contents.unwrap()).unwrap(),
            b"main advanced\n"
        );
        let missing = get_file(
            State(app.clone()),
            UrlPath("t1".into()),
            Query(FileQuery {
                path: "missing".into(),
            }),
        )
        .await
        .unwrap()
        .0;
        assert!(missing.showing_main);
        assert_eq!(missing.status, "missing");
        for path in ["../outside", "/etc/hosts", "a/../../b", ""] {
            assert!(
                get_file(
                    State(app.clone()),
                    UrlPath("t1".into()),
                    Query(FileQuery { path: path.into() })
                )
                .await
                .is_err()
            );
        }
    }
}

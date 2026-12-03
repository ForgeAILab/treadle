use super::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OpenFile {
    pub id: u64,
    pub workspace: String,
    pub path: PathBuf,
    pub line: u32,
    pub column: u32,
}

#[derive(Deserialize)]
pub(super) struct Open {
    path: String,
    task: Option<String>,
    #[serde(default = "one")]
    line: u32,
    #[serde(default = "one")]
    column: u32,
}
fn one() -> u32 {
    1
}

pub(super) async fn open(State(app): State<Shared>, Json(body): Json<Open>) -> ApiResult<OpenFile> {
    let task = body.task.as_deref().unwrap_or(ROOT);
    let (workspace, root) = if task == ROOT {
        (ROOT.into(), app.repo.clone())
    } else {
        let task = app.task(task)?;
        let owner = task.workspace.as_deref().unwrap_or(&task.id).to_owned();
        let root = if owner == ROOT {
            app.repo.clone()
        } else {
            app.task(&owner)?
                .worktree
                .map(PathBuf::from)
                .unwrap_or_else(|| app.repo.clone())
        };
        (owner, root)
    };
    let location = crate::file_location::Location {
        path: body.path,
        line: body.line.max(1),
        column: body.column.max(1),
    };
    let roots = [root.clone(), app.repo.clone()];
    let path = crate::file_location::resolve(&location, &root, &roots)
        .or_else(|| missing_image(&location.path, &root, &roots))
        .ok_or_else(|| {
            ApiError(
                StatusCode::BAD_REQUEST,
                "File must exist inside the workspace or project".into(),
            )
        })?;
    let mut requests = app.open_files.lock().unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let id = now.max(requests.last().map(|r| r.id + 1).unwrap_or(1));
    let request = OpenFile {
        id,
        workspace,
        path,
        line: location.line,
        column: location.column,
    };
    requests.push(request.clone());
    if requests.len() > 64 {
        requests.remove(0);
    }
    Ok(Json(request))
}

fn missing_image(path: &str, root: &Path, roots: &[PathBuf]) -> Option<PathBuf> {
    let candidate = root.join(path);
    let extension = candidate.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(
        extension.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp"
    ) || candidate.symlink_metadata().is_ok()
    {
        return None;
    }
    let mut ancestor = candidate.as_path();
    let mut missing = Vec::new();
    while ancestor.symlink_metadata().is_err() {
        missing.push(ancestor.file_name()?.to_os_string());
        ancestor = ancestor.parent()?;
    }
    let mut resolved = ancestor.canonicalize().ok()?;
    if !resolved.is_dir()
        || !roots
            .iter()
            .filter_map(|root| root.canonicalize().ok())
            .any(|root| resolved.starts_with(root))
    {
        return None;
    }
    for part in missing.into_iter().rev() {
        resolved.push(part);
    }
    Some(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn cli_open_publishes_the_file_and_line_to_app_state() {
        let app = super::super::test_support::app();
        std::fs::create_dir_all(&app.repo).unwrap();
        let path = app.repo.join("open-fixture.rs");
        std::fs::write(&path, "fn main() {}\n").unwrap();
        let Json(opened) = open(
            State(app.clone()),
            Json(Open {
                path: path.to_string_lossy().into_owned(),
                task: None,
                line: 12,
                column: 3,
            }),
        )
        .await
        .unwrap();
        assert_eq!(opened.line, 12);
        assert_eq!(opened.column, 3);
        assert_eq!(opened.workspace, ROOT);
        assert_eq!(app.state_view().open_files[0].id, opened.id);
        assert!(
            open(
                State(app.clone()),
                Json(Open {
                    path: "/etc/hosts".into(),
                    task: None,
                    line: 1,
                    column: 1
                })
            )
            .await
            .is_err()
        );
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn cli_image_open_uses_the_same_file_request_as_text() {
        let app = super::super::test_support::app();
        std::fs::create_dir_all(&app.repo).unwrap();
        let path = app.repo.join("open-fixture.PNG");
        std::fs::write(&path, b"fixture image bytes").unwrap();
        let Json(opened) = open(
            State(app.clone()),
            Json(Open {
                path: path.to_string_lossy().into_owned(),
                task: None,
                line: 1,
                column: 1,
            }),
        )
        .await
        .unwrap();
        assert_eq!(opened.path, path.canonicalize().unwrap());
        assert_eq!(app.state_view().open_files[0].path, opened.path);
        let missing = open(
            State(app.clone()),
            Json(Open {
                path: "missing/sub/image.png".into(),
                task: None,
                line: 1,
                column: 1,
            }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(
            missing.path,
            app.repo
                .canonicalize()
                .unwrap()
                .join("missing/sub/image.png")
        );
        assert!(
            missing_image(
                "/outside/missing.png",
                &app.repo,
                std::slice::from_ref(&app.repo)
            )
            .is_none()
        );
        std::fs::remove_file(path).unwrap();
    }
}

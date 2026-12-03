use super::*;
use crate::daemon::workspace_files::FileSnapshot;
use crate::model::TaskRecord;
use base64::{Engine as _, engine::general_purpose::STANDARD};

pub(in crate::daemon) async fn retained_file(
    app: &Shared,
    task: &TaskRecord,
    name: &str,
    main_exists: bool,
) -> Result<FileSnapshot, ApiError> {
    const MAX_BYTES: u64 = 32 * 1024 * 1024;
    let path = diff::retained_file(&app.repo, task, name)?;
    let mut result = FileSnapshot {
        branch: task.id.clone(),
        sha: None,
        showing_main: false,
        main_exists,
        status: "deleted",
        size: 0,
        contents: None,
    };
    if let Some(path) = path {
        use tokio::io::AsyncReadExt as _;
        result.size = tokio::fs::metadata(&path)
            .await
            .map_err(anyhow::Error::from)?
            .len();
        if result.size > MAX_BYTES {
            result.status = "too_large";
        } else {
            let mut bytes = Vec::new();
            tokio::fs::File::open(path)
                .await
                .map_err(anyhow::Error::from)?
                .take(MAX_BYTES + 1)
                .read_to_end(&mut bytes)
                .await
                .map_err(anyhow::Error::from)?;
            if bytes.len() as u64 > MAX_BYTES {
                result.status = "too_large";
            } else {
                result.status = "present";
                result.contents = Some(STANDARD.encode(bytes));
            }
        }
    }
    Ok(result)
}

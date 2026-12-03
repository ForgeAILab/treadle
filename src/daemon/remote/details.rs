use super::*;
use base64::engine::general_purpose::STANDARD;

pub(super) fn segment(s: &str) -> std::result::Result<String, Response> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(error(400, "invalid_request"));
            }
            let h = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|s| u8::from_str_radix(s, 16).ok())
                .ok_or_else(|| error(400, "invalid_request"))?;
            out.push(h);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let out = String::from_utf8(out).map_err(|_| error(400, "invalid_request"))?;
    if out.is_empty()
        || out == "."
        || out == ".."
        || out.chars().any(|c| c.is_control() || "/\\".contains(c))
    {
        return Err(error(400, "invalid_request"));
    }
    Ok(out)
}
pub(super) fn normalize(request: &mut Request) -> std::result::Result<Option<String>, Response> {
    let mut project = request
        .headers()
        .get("x-treadle-project")
        .map(|s| {
            s.to_str()
                .map(str::to_owned)
                .map_err(|_| error(400, "invalid_request"))
        })
        .transpose()?;
    if request
        .headers()
        .get_all("x-treadle-project")
        .iter()
        .count()
        > 1
    {
        return Err(error(400, "invalid_request"));
    }
    if let Some(rest) = request
        .uri()
        .path_and_query()
        .and_then(|s| s.as_str().strip_prefix("/p/"))
    {
        let (id, path) = rest
            .split_once('/')
            .ok_or_else(|| error(400, "invalid_request"))?;
        let id = segment(id)?;
        if project.as_ref().is_some_and(|p| p != &id) {
            return Err(error(400, "invalid_request"));
        }
        *request.uri_mut() = format!("/{path}")
            .parse()
            .map_err(|_| error(400, "invalid_request"))?;
        request.headers_mut().insert(
            "x-treadle-project",
            id.parse().map_err(|_| error(400, "invalid_request"))?,
        );
        project = Some(id);
    }
    Ok(project)
}
pub(super) async fn tenant(
    server: &Machine,
    project: &str,
) -> std::result::Result<(Shared, Router), Response> {
    server
        .tenants
        .lock()
        .await
        .get(project)
        .map(|t| (t.app.clone(), t.router.clone()))
        .ok_or_else(|| error(404, "not_found"))
}
pub(super) async fn handle(
    server: Machine,
    device: Device,
    request: Request,
    project: Option<String>,
) -> std::result::Result<Response, Response> {
    let path = request.uri().path().to_owned();
    let parts: Vec<_> = path.trim_start_matches('/').split('/').collect();
    let method = request.method();
    let remote = parts.starts_with(&["api", "remote", "v1"]);
    let allowed = method == Method::GET
        && (matches!(
            parts.as_slice(),
            ["api", "tasks", _]
                | [
                    "api",
                    "tasks",
                    _,
                    "report" | "diff" | "file" | "merge" | "check-slot" | "evidence" | "plan"
                ]
                | ["api", "tasks", _, "merge", "preview"]
                | ["api", "terminals"]
                | ["api", "terminals", _, "screen"]
                | ["api", "merges"]
        ) || matches!(parts.as_slice(), ["api", "remote", "v1", "tasks", _, "log"]));
    let control = matches!(
        parts.as_slice(),
        ["api", "remote", "v1", "terminals", _, "control"]
    );
    let input =
        method == Method::POST && matches!(parts.as_slice(), ["api", "terminals", _, "input"]);
    let attachment = method == Method::POST
        && matches!(
            parts.as_slice(),
            ["api", "remote", "v1", "terminals", _, "attachments"]
        );
    let stream =
        method == Method::GET && matches!(parts.as_slice(), ["api", "tasks" | "shells", _, "term"]);
    if !allowed && !control && !input && !attachment && !stream {
        return Err(error(404, "route_not_allowed"));
    }
    let project = project.ok_or_else(|| error(400, "invalid_request"))?;
    let (app, router) = tenant(&server, &project).await?;
    let index = if remote { 4 } else { 2 };
    let target = parts.get(index).map(|s| segment(s)).transpose()?;
    if control || input || attachment || stream {
        return terminal::handle(server, device, app, project, target.unwrap(), request).await;
    }
    if remote {
        return log(&app, &project, &target.unwrap(), &request);
    }
    if parts.last() == Some(&"plan") {
        if request.uri().query().is_some() {
            return Err(error(400, "invalid_request"));
        }
        let id = target.unwrap();
        let _guard = app.lifecycle(&id).lock_owned().await;
        let task = app.task(&id).map_err(|_| error(404, "not_found"))?;
        if task.settled || task.plan.state != crate::model::PlanState::Pending {
            return Err(error(409, "plan_unavailable"));
        }
        let (view, documents) = super::super::super::plans::review_snapshot(&app, &task);
        let epoch = server.remote.feed.lock().await.epoch.clone();
        let context = state::context(&epoch, &app, &view);
        let mut task = serde_json::to_value(view).map_err(|_| error(500, "internal_error"))?;
        task["remote_context"] = context;
        let bytes = serde_json::to_vec(&json!({"task":task,"documents":documents}))
            .map_err(|_| error(500, "internal_error"))?;
        if bytes.len() > 2 * 1024 * 1024 {
            return Err(error(413, "detail_too_large"));
        }
        return Ok(no_store(
            ([(header::CONTENT_TYPE, "application/json")], bytes).into_response(),
        ));
    }
    if parts.last() == Some(&"screen") {
        let q = query(&request)?;
        if q.keys().any(|k| k != "lines" && k != "scrollback")
            || q.get("lines")
                .is_some_and(|s| s.parse::<u32>().map_or(true, |n| !(1..=200).contains(&n)))
            || q.get("scrollback")
                .is_some_and(|s| s.parse::<u32>().map_or(true, |n| n > 10000))
        {
            return Err(error(400, "invalid_request"));
        }
    }
    let preview = parts.last() == Some(&"preview");
    let detail = parts.len() == 3 && parts[1] == "tasks";
    let mut result = router.oneshot(request).await.unwrap();
    let status = result.status();
    if status == StatusCode::NOT_MODIFIED {
        return Ok(result);
    }
    if !status.is_success() {
        return Err(error(
            if status == 404 { 404 } else { 400 },
            if status == 404 {
                "not_found"
            } else {
                "invalid_request"
            },
        ));
    }
    let limit = if parts.last() == Some(&"diff") {
        1024 * 1024
    } else {
        2 * 1024 * 1024
    };
    let bytes = to_bytes(std::mem::replace(result.body_mut(), Body::empty()), limit)
        .await
        .map_err(|_| error(413, "detail_too_large"))?;
    if detail || preview {
        let mut v: Value =
            serde_json::from_slice(&bytes).map_err(|_| error(500, "internal_error"))?;
        let epoch = server.remote.feed.lock().await.epoch.clone();
        let view = super::super::super::views::task_view(&app, &target.unwrap())
            .map_err(|_| error(404, "not_found"))?;
        v["remote_context"] = state::context(&epoch, &app, &view);
        let data = serde_json::to_vec(&v).unwrap();
        if data.len() > limit {
            return Err(error(413, "detail_too_large"));
        }
        result.headers_mut().remove(header::CONTENT_LENGTH);
        *result.body_mut() = Body::from(data);
    } else {
        *result.body_mut() = Body::from(bytes);
    }
    Ok(result)
}
fn log(
    app: &App,
    project: &str,
    id: &str,
    request: &Request,
) -> std::result::Result<Response, Response> {
    use std::io::{Seek, SeekFrom};
    use std::os::unix::{
        fs::MetadataExt,
        io::{AsRawFd, FromRawFd},
    };
    let q = query(request)?;
    if q.keys()
        .any(|k| !["kind", "offset", "limit", "log_id"].contains(&k.as_str()))
    {
        return Err(error(400, "invalid_request"));
    }
    let kind = q
        .get("kind")
        .map(String::as_str)
        .ok_or_else(|| error(400, "invalid_request"))?;
    if kind != "check" && kind != "merge" {
        return Err(error(400, "invalid_request"));
    }
    let mut offset = q
        .get("offset")
        .map(|s| s.parse::<u64>())
        .transpose()
        .map_err(|_| error(400, "invalid_request"))?
        .unwrap_or(0);
    let limit = q
        .get("limit")
        .map(|s| s.parse::<usize>())
        .transpose()
        .map_err(|_| error(400, "invalid_request"))?
        .unwrap_or(65536);
    if !(1..=65536).contains(&limit) {
        return Err(error(400, "invalid_request"));
    }
    let task = app.task(id).map_err(|_| error(404, "not_found"))?;
    let path = if kind == "check" {
        task.check
            .map(|c| c.log)
            .or_else(|| task.merge.and_then(|m| m.log))
    } else {
        task.merge.and_then(|m| m.log)
    }
    .ok_or_else(|| error(404, "log_unavailable"))?;
    if let Some(value) = crate::daemon::archive::log_chunk(
        app, project, id, kind, std::path::Path::new(&path), offset, limit,
        q.get("log_id").map(String::as_str),
    ).map_err(|_| error(500, "internal_error"))? {
        return Ok(response(value));
    }
    let storage =
        std::fs::canonicalize(app.dot.join("merges")).map_err(|_| error(404, "log_unavailable"))?;
    let root = std::fs::canonicalize(&app.dot).map_err(|_| error(404, "log_unavailable"))?;
    let path = std::fs::canonicalize(path).map_err(|_| error(404, "log_unavailable"))?;
    if !storage.starts_with(&root) || path.parent() != Some(storage.as_path()) {
        return Err(error(404, "log_unavailable"));
    }
    let directory = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(&storage)
        .map_err(|_| error(404, "log_unavailable"))?;
    let name = std::ffi::CString::new(path.file_name().unwrap().as_encoded_bytes())
        .map_err(|_| error(404, "log_unavailable"))?;
    let fd = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        return Err(error(404, "log_unavailable"));
    }
    let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
    let metadata = file.metadata().map_err(|_| error(404, "log_unavailable"))?;
    if !metadata.is_file() {
        return Err(error(404, "log_unavailable"));
    }
    let log_id = digest(&format!(
        "{project}:{id}:{kind}:{}:{}:{:?}",
        metadata.dev(),
        metadata.ino(),
        metadata.created().ok()
    ));
    let reason = if q.get("log_id").is_some_and(|s| s != &log_id) {
        Some("replaced")
    } else if offset > metadata.len() {
        Some("truncated")
    } else {
        None
    };
    if reason.is_some() {
        offset = 0;
    }
    file.seek(SeekFrom::Start(offset))
        .map_err(|_| error(404, "log_unavailable"))?;
    let mut data = Vec::new();
    file.take(limit as u64)
        .read_to_end(&mut data)
        .map_err(|_| error(404, "log_unavailable"))?;
    let next = offset + data.len() as u64;
    Ok(response(
        json!({"project_id":project,"task_id":id,"kind":kind,"log_id":log_id,"offset":offset,"next_offset":next,"data_base64":STANDARD.encode(data),"eof":next>=metadata.len(),"reset":reason.is_some(),"reset_reason":reason}),
    ))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{json_response, request};
    use super::*;
    #[tokio::test]
    async fn retained_logs_are_bounded_byte_reads_with_reset_and_confinement() {
        let app = super::super::super::super::test_support::app();
        let mut task = super::super::super::super::test_support::task();
        let storage = app.dot.join("merges");
        std::fs::create_dir_all(&storage).unwrap();
        let path = storage.join("t1-1.log");
        std::fs::write(&path, b"a\xffbc").unwrap();
        task.merge = Some(crate::merge::Record {
            log: Some(path.display().to_string()),
            ..Default::default()
        });
        app.store.lock().unwrap().tasks.push(task);
        let (_, first) = json_response(
            log(
                &app,
                "project",
                "t1",
                &request("GET", "/log?kind=merge&limit=2", None, None),
            )
            .unwrap(),
        )
        .await;
        assert_eq!(
            STANDARD
                .decode(first["data_base64"].as_str().unwrap())
                .unwrap(),
            b"a\xff"
        );
        assert_eq!(first["next_offset"], 2);
        assert_eq!(first["reset"], false);
        let (_, truncated) = json_response(
            log(
                &app,
                "project",
                "t1",
                &request("GET", "/log?kind=merge&offset=99", None, None),
            )
            .unwrap(),
        )
        .await;
        assert_eq!(truncated["reset_reason"], "truncated");
        assert_eq!(truncated["offset"], 0);
        let (_, replaced) = json_response(
            log(
                &app,
                "project",
                "t1",
                &request("GET", "/log?kind=merge&offset=99&log_id=other", None, None),
            )
            .unwrap(),
        )
        .await;
        assert_eq!(replaced["reset_reason"], "replaced");
        assert_eq!(
            log(
                &app,
                "project",
                "t1",
                &request("GET", "/log?kind=merge&path=/etc/passwd", None, None)
            )
            .err()
            .unwrap()
            .status(),
            400
        );
        let outside = app.repo.join("secret");
        std::fs::write(&outside, "secret").unwrap();
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(outside, &path).unwrap();
        assert_eq!(
            log(
                &app,
                "project",
                "t1",
                &request("GET", "/log?kind=merge", None, None)
            )
            .err()
            .unwrap()
            .status(),
            404
        );
        assert_eq!(
            log(
                &app,
                "project",
                "other",
                &request("GET", "/log?kind=merge", None, None)
            )
            .err()
            .unwrap()
            .status(),
            404
        );
    }
}

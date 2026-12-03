use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use gpui_kit::base::Disableable as _;
use serde::Deserialize;

pub struct OpenMain(pub PathBuf);
pub(super) struct Settled {
    pub(super) source: String,
    main: Option<PathBuf>,
    cache: Option<Cache>,
}
struct Cache {
    directory: PathBuf,
    file: PathBuf,
}
impl Drop for Cache {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}
#[derive(Deserialize)]
struct Snapshot {
    branch: String,
    sha: Option<String>,
    showing_main: bool,
    main_exists: bool,
    status: String,
    size: u64,
    contents: Option<String>,
}
struct Loaded {
    snapshot: Snapshot,
    content: Content,
    cache: Option<Cache>,
}

impl Viewer {
    pub fn is_snapshot(&self) -> bool {
        self.settled.is_some()
    }
    pub fn disk_path(&self) -> &Path {
        self.settled
            .as_ref()
            .and_then(|settled| settled.cache.as_ref())
            .map(|cache| cache.file.as_path())
            .unwrap_or(&self.path)
    }
    pub fn load_settled(
        &mut self,
        endpoint: crate::daemon::Endpoint,
        task: String,
        repo: PathBuf,
        branch: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.content = None;
        self.settled = Some(Settled {
            source: crate::short_text::clip(&branch, crate::short_text::Limit::Menu),
            main: None,
            cache: None,
        });
        let relative = self.relative.clone();
        let path = self.path.clone();
        let updates = crate::settings::background(move || {
            let url = format!(
                "/api/tasks/{}/file?path={}",
                crate::daemon::path_segment(&task),
                crate::daemon::path_segment(&relative)
            );
            let snapshot: Snapshot = crate::daemon::request_json(&endpoint, "GET", &url, None)?;
            let (content, cache) = if let Some(contents) = &snapshot.contents {
                let bytes = STANDARD
                    .decode(contents)
                    .map_err(|_| "Couldn't load this file")?;
                static NEXT: std::sync::atomic::AtomicUsize =
                    std::sync::atomic::AtomicUsize::new(0);
                let directory = std::env::temp_dir().join(format!(
                    "treadle-viewer-{}-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_nanos()
                ));
                let cache = Cache {
                    file: directory.join(path.file_name().unwrap_or_default()),
                    directory,
                };
                std::fs::create_dir(&cache.directory).map_err(|_| "Couldn't load this file")?;
                std::fs::write(&cache.file, &bytes).map_err(|_| "Couldn't load this file")?;
                (file_data::from_bytes(&path, bytes), Some(cache))
            } else {
                (
                    match snapshot.status.as_str() {
                        "deleted" => Content::Missing("Deleted in this workspace"),
                        "missing" => Content::Missing("This file isn't on main"),
                        "too_large" => Content::Unavailable("File exceeds 32 MB"),
                        _ => Content::Missing("Couldn't load this file"),
                    },
                    None,
                )
            };
            Ok(Loaded {
                snapshot,
                content,
                cache,
            })
        });
        self.watch = Some(cx.spawn_in(window, async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update_in(cx, |view, window, cx| {
                    match result {
                        Ok(loaded) => {
                            let snapshot = loaded.snapshot;
                            let source = if snapshot.showing_main {
                                "main (commit unavailable)".to_string()
                            } else {
                                format!(
                                    "{} @ {}",
                                    crate::short_text::clip(
                                        &snapshot.branch,
                                        crate::short_text::Limit::Menu
                                    ),
                                    snapshot
                                        .sha
                                        .unwrap_or_default()
                                        .chars()
                                        .take(7)
                                        .collect::<String>()
                                )
                            };
                            let main = snapshot.main_exists.then(|| repo.join(&view.relative));
                            view.size = snapshot.size;
                            view.settled = Some(Settled {
                                source,
                                main,
                                cache: loaded.cache,
                            });
                            match &loaded.content {
                                Content::Text(text) => view.editor.update(cx, |editor, cx| {
                                    editor.set_value(text.clone(), window, cx)
                                }),
                                Content::Image => {
                                    let path = view.disk_path().to_path_buf();
                                    let image =
                                        cx.new(|cx| crate::image_viewer::Viewer::new(path, cx));
                                    cx.observe(&image, |_, _, cx| cx.notify()).detach();
                                    view.image = Some(image);
                                }
                                _ => {}
                            }
                            view.content = Some(loaded.content);
                            if let Some((line, col)) = view.pending_position.take() {
                                let focused = view.focus.is_focused(window);
                                if focused {
                                    view.go_to(line, col, window, cx);
                                    view.focus_handle(cx).focus(window, cx);
                                }
                            }
                        }
                        Err(_) => view.content = Some(Content::Missing("Couldn't load this file")),
                    }
                    cx.notify();
                });
            }
        }));
    }
    pub(super) fn settled_action(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.settled.as_ref().map(|settled| {
            let main = settled.main.clone();
            Button::new("file-open-main")
                .ghost()
                .icon(Icon::from(IconName::ExternalLink).size(px(ICON)))
                .accessibility_label("Open on main")
                .tooltip(if main.is_some() {
                    "Open on main"
                } else {
                    "Not on main"
                })
                .disabled(main.is_none())
                .on_click(cx.listener(move |_, _, _, cx| {
                    if let Some(path) = &main {
                        cx.emit(OpenMain(path.clone()));
                    }
                }))
                .into_any_element()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::test::TestWindowExt as _;
    use std::{
        cell::RefCell,
        io::{Read, Write},
        net::TcpListener,
        rc::Rc,
    };

    #[gpui_kit::test]
    fn settled_file_tabs_show_the_source_missing_states_images_and_main_link(
        cx: &mut TestAppContext,
    ) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let image = std::fs::read(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("docs/fixtures/review-status/report-reviewing.png"),
        )
        .unwrap();
        for (path, status, showing_main, main_exists, bytes, missing) in [
            (
                "file.rs",
                "present",
                false,
                true,
                Some(b"task version\n".to_vec()),
                None,
            ),
            (
                "deleted.rs",
                "deleted",
                false,
                true,
                None,
                Some("Deleted in this workspace"),
            ),
            (
                "missing.rs",
                "missing",
                true,
                false,
                None,
                Some("This file isn't on main"),
            ),
            (
                "main.rs",
                "present",
                true,
                true,
                Some(b"main version\n".to_vec()),
                None,
            ),
            ("image.png", "present", false, true, Some(image), None),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let endpoint = crate::daemon::Endpoint::parse(&format!(
                "http://{}",
                listener.local_addr().unwrap()
            ))
            .unwrap();
            let response = serde_json::json!({"branch":"treadle/example","sha":if showing_main {None} else {Some("a".repeat(40))},"showing_main":showing_main,"main_exists":main_exists,"status":status,"size":bytes.as_ref().map_or(0,Vec::len),"contents":bytes.as_ref().map(|bytes| STANDARD.encode(bytes))}).to_string();
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(crate::test_wait::LIMIT))
                    .unwrap();
                let mut request = Vec::new();
                let mut chunk = [0; 1024];
                while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                    let n = stream.read(&mut chunk).unwrap();
                    assert!(n > 0);
                    request.extend_from_slice(&chunk[..n]);
                }
                assert!(
                    String::from_utf8(request)
                        .unwrap()
                        .starts_with(&format!("GET /api/tasks/t1/file?path={path} "))
                );
                write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",response.len()).unwrap();
            });
            let slot = Rc::new(RefCell::new(None));
            let saved = slot.clone();
            let events = Rc::new(RefCell::new(Vec::new()));
            let emitted = events.clone();
            let window = cx.open_window(size(px(900.), px(600.)), |window, cx| {
                let view = cx.new(|cx| {
                    let mut view = Viewer::new(
                        PathBuf::from("/removed-worktree").join(path),
                        path.into(),
                        String::new(),
                        window,
                        cx,
                    );
                    view.load_settled(
                        endpoint,
                        "t1".into(),
                        "/main-checkout".into(),
                        "treadle/example".into(),
                        window,
                        cx,
                    );
                    view
                });
                let observer = cx.new(|cx| {
                    cx.subscribe(&view, move |_: &mut (), _, event: &OpenMain, _| {
                        emitted.borrow_mut().push(event.0.clone())
                    })
                    .detach();
                });
                view.update(cx, |_, cx| {
                    cx.on_release(move |_, _| drop(observer)).detach();
                });
                saved.replace(Some(view.clone()));
                gpui_kit::base::Root::new(view, window, cx)
            });
            let view = slot.borrow_mut().take().unwrap();
            for _ in 0..300 {
                cx.run_until_parked();
                if view.read_with(cx, |view, _| view.content.is_some()) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            server.join().unwrap();
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                assert!(window.try_find("settled-file-banner").is_none());
                assert!(view.read(cx).settled.as_ref().unwrap().source.starts_with(
                    if showing_main {
                        "main (commit unavailable)"
                    } else {
                        "treadle/example @ aaaaaaa"
                    }
                ));
                assert_eq!(window.find("file-header").bounds().size.height, px(ROW));
                if let Some(message) = missing {
                    assert_eq!(window.find("file-missing").label(), Some(message));
                } else if path.ends_with("png") {
                    assert!(window.try_find("image-viewer").is_some());
                    assert!(view.read(cx).disk_path().is_file());
                } else {
                    assert_eq!(
                        view.read(cx).editor.read(cx).value(),
                        String::from_utf8(bytes.unwrap()).unwrap()
                    );
                }
                assert!(window.try_find("file-editor").is_none());
                if main_exists {
                    window.click("file-open-main", cx);
                } else {
                    assert!(window.try_find("file-open-main").is_some());
                }
            })
            .unwrap();
            cx.run_until_parked();
            assert_eq!(
                events.borrow().as_slice(),
                if main_exists {
                    vec![PathBuf::from("/main-checkout").join(path)]
                } else {
                    vec![]
                }
            );
        }
    }

    #[gpui_kit::test]
    fn missing_live_files_have_a_friendly_message(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let slot = Rc::new(RefCell::new(None));
        let saved = slot.clone();
        let window = cx.open_window(size(px(600.), px(400.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = Viewer::new(
                    "/missing-live-t167.rs".into(),
                    "missing-live-t167.rs".into(),
                    String::new(),
                    window,
                    cx,
                );
                view.watch(window, cx);
                view
            });
            saved.replace(Some(view.clone()));
            gpui_kit::base::Root::new(view, window, cx)
        });
        let view = slot.borrow_mut().take().unwrap();
        for _ in 0..200 {
            cx.run_until_parked();
            if view.read_with(cx, |view, _| view.content.is_some()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("file-missing").label(), Some("File not found"));
            assert!(window.try_find("settled-file-banner").is_none());
        })
        .unwrap();
    }
}

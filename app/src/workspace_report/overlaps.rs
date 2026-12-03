use super::*;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

#[derive(Clone, Debug)]
pub(super) struct Overlap {
    pub(super) task: String,
    pub(super) peer: String,
    name: String,
    files: BTreeSet<String>,
    pub(super) paths: BTreeSet<String>,
    pub(super) told_at: Option<u64>,
    pub(super) can_tell: bool,
    pub(super) tell_requested: bool,
    pub(super) conflict: bool,
    pub(super) state: String,
    base: Option<String>,
    pub(super) pending: bool,
    shared_branch: Option<String>,
}

#[derive(Default)]
pub(super) struct Actions {
    pub(super) pending: HashSet<String>,
    pub(super) errors: HashMap<String, String>,
}

fn contexts(task: &str, contexts: &[Value]) -> Vec<Overlap> {
    let mut peers = BTreeMap::<String, Overlap>::new();
    for context in contexts {
        let summary = context["summary"].as_str().unwrap_or_default();
        let conflict = context["conflict"]
            .as_bool()
            .unwrap_or_else(|| summary.contains("Will conflict"));
        if context["ignored"].as_bool() == Some(true) {
            continue;
        }
        let Some(peer) = context["peer"].as_str() else {
            continue;
        };
        let title = context["peer_name"]
            .as_str()
            .unwrap_or("the other workspace");
        let entry = peers.entry(peer.into()).or_insert_with(|| Overlap {
            task: task.into(),
            peer: peer.into(),
            name: title.into(),
            files: Default::default(),
            paths: Default::default(),
            told_at: None,
            can_tell: false,
            tell_requested: false,
            conflict,
            state: "Fixed at merge".into(),
            base: None,
            pending: false,
            shared_branch: None,
        });
        if let Some(location) = context["location"]
            .as_str()
            .filter(|location| !location.is_empty())
        {
            entry.files.insert(location.into());
        }
        if let Some(paths) = context["paths"].as_array() {
            entry
                .paths
                .extend(paths.iter().filter_map(Value::as_str).map(str::to_owned));
            entry
                .files
                .extend(paths.iter().filter_map(Value::as_str).map(str::to_owned));
        }
        if entry.files.is_empty() {
            let text = context["full"].as_str().unwrap_or(summary);
            let location = text
                .strip_prefix(&format!("Overlaps {title} in "))
                .unwrap_or(text)
                .split(" · ")
                .next()
                .unwrap_or(text);
            entry.files.insert(location.into());
        }
        entry.told_at = entry.told_at.max(context["told_at"].as_u64());
        entry.can_tell |= context["fingerprint"]
            .as_str()
            .is_some_and(|fingerprint| context["told_fingerprint"].as_str() != Some(fingerprint));
        entry.tell_requested |= context["told_fingerprint"].is_string();
        if !conflict {
            entry.state = if summary.contains("merges cleanly") {
                "Merges cleanly"
            } else {
                summary
            }
            .into();
        }
        entry.base = context["resolve_base"]
            .as_str()
            .map(str::to_owned)
            .or(entry.base.clone());
        entry.pending |= context["resolve_pending"].as_bool().unwrap_or(false);
        entry.shared_branch = context["shared_part"]["branch"]
            .as_str()
            .map(str::to_owned)
            .or(entry.shared_branch.clone());
        if entry.pending && entry.state == "Fixed at merge" {
            entry.state = "Resolving".into();
        }
        if let Some(state) = context["shared_part"]["state"].as_str() {
            entry.state = match state {
                "checking" => "Resolving",
                "ready" => "Shared part ready",
                "needs_hand" | "lost" => "Needs a hand",
                "done" => "Shared part done",
                "cancelled" => "Shared part cancelled",
                _ => "Fixed at merge",
            }
            .into();
        }
    }
    peers.into_values().collect()
}

pub(super) fn from_report(raw: &Value) -> Vec<Overlap> {
    raw["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|agent| {
            contexts(
                agent["task"].as_str().unwrap_or_default(),
                agent["workspace_status"]["context"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default(),
            )
        })
        .collect()
}

impl ReportView {
    pub(super) fn live_overlap(&self, peer: &str) -> Option<Overlap> {
        let mut found: Option<Overlap> = None;
        for task in self.agents.iter().chain(
            self.task
                .iter()
                .filter(|task| !self.agents.iter().any(|agent| agent.id == task.id)),
        ) {
            let context = serde_json::to_value(&task.workspace_status.context).unwrap_or_default();
            for item in contexts(
                &task.id,
                context.as_array().map(Vec::as_slice).unwrap_or_default(),
            ) {
                if item.peer != peer {
                    continue;
                }
                if let Some(existing) = &mut found {
                    existing.files.extend(item.files);
                    existing.paths.extend(item.paths);
                    existing.told_at = existing.told_at.max(item.told_at);
                } else {
                    found = Some(item);
                }
            }
        }
        if let (Some(item), Some(workspace)) = (&mut found, self.workspace_id()) {
            item.task = workspace.to_owned();
        }
        found
    }

    fn cancel_shared_part(&mut self, task: String, branch: String, cx: &mut Context<Self>) {
        self.shared_cancelling = Some(branch.clone());
        let response = daemon::mutate(
            self.endpoint.clone(),
            daemon::Mutation::CancelSharedPart {
                task: task.clone(),
                branch,
            },
        );
        cx.spawn(async move |view, cx| {
            let result = response.recv().await;
            let _ = view.update(cx, |view, cx| {
                view.shared_cancelling = None;
                if view.task.as_ref().is_some_and(|current| current.id == task)
                    || view.overlap_target.is_some()
                {
                    match result {
                        Ok(Ok(daemon::MutationResult::Task(task))) => {
                            view.accept_overlap_task(task, cx)
                        }
                        Ok(Err(error)) => view.error = Some(error),
                        Err(error) => view.error = Some(error.to_string()),
                        _ => {}
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn overlaps_for_report(&self, report: &WorkspaceReport) -> Vec<Overlap> {
        let mut all = report.overlaps.clone();
        if all.is_empty() {
            for task in &self.agents {
                let context =
                    serde_json::to_value(&task.workspace_status.context).unwrap_or_default();
                all.extend(contexts(
                    &task.id,
                    context.as_array().map(Vec::as_slice).unwrap_or_default(),
                ));
            }
            if all.is_empty()
                && let Some(task) = &self.task
            {
                let context =
                    serde_json::to_value(&task.workspace_status.context).unwrap_or_default();
                all.extend(contexts(
                    &task.id,
                    context.as_array().map(Vec::as_slice).unwrap_or_default(),
                ));
            }
        }
        let mut peers = BTreeMap::<String, Overlap>::new();
        for item in all {
            if let Some(existing) = peers.get_mut(&item.peer) {
                existing.files.extend(item.files);
                existing.told_at = existing.told_at.max(item.told_at);
            } else {
                peers.insert(item.peer.clone(), item);
            }
        }
        let mut peers: Vec<_> = peers.into_values().collect();
        peers.sort_by_key(|item| (!item.conflict, item.peer.clone()));
        peers
    }

    pub(super) fn overlap_count(&self, report: &WorkspaceReport) -> usize {
        self.overlaps_for_report(report).len().min(8)
    }

    fn resolve_overlap(&mut self, item: Overlap, cx: &mut Context<Self>) {
        let mutation = daemon::Mutation::ResolveOverlap {
            task: item.task.clone(),
            peer: item.peer.clone(),
            base: item.base.clone(),
        };
        self.mutate_overlap(item, mutation, cx);
    }

    pub(super) fn ignore_overlap(&mut self, item: Overlap, cx: &mut Context<Self>) {
        let mutation = daemon::Mutation::IgnoreOverlap {
            task: item.task.clone(),
            peer: item.peer.clone(),
        };
        self.mutate_overlap(item, mutation, cx);
    }

    pub(super) fn tell_overlap(&mut self, item: Overlap, cx: &mut Context<Self>) {
        let mutation = daemon::Mutation::TellOverlap {
            task: item.task.clone(),
            peer: item.peer.clone(),
        };
        self.mutate_overlap(item, mutation, cx);
    }

    fn mutate_overlap(
        &mut self,
        item: Overlap,
        mutation: daemon::Mutation,
        cx: &mut Context<Self>,
    ) {
        if !self.overlap_actions.pending.insert(item.peer.clone()) {
            return;
        }
        self.overlap_actions.errors.remove(&item.peer);
        let updates = daemon::mutate(self.endpoint.clone(), mutation);
        let generation = self.generation;
        cx.spawn(async move |view, cx| {
            let result = updates
                .recv()
                .await
                .unwrap_or_else(|error| Err(error.to_string()));
            let _ = view.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                view.overlap_actions.pending.remove(&item.peer);
                match result {
                    Ok(daemon::MutationResult::Task(task)) => {
                        let context = serde_json::to_value(&task.workspace_status.context)
                            .unwrap_or_default();
                        if let Some(report) = &mut view.report {
                            report.overlaps.retain(|overlap| overlap.task != item.task);
                            report.overlaps.extend(contexts(
                                &item.task,
                                context.as_array().map(Vec::as_slice).unwrap_or_default(),
                            ));
                        }
                        view.accept_overlap_task(task, cx);
                    }
                    Err(error) => {
                        view.overlap_actions.errors.insert(item.peer.clone(), error);
                    }
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn accept_overlap_task(&mut self, task: TaskInfo, cx: &mut Context<Self>) {
        for agent in &mut self.agents {
            if agent.id == task.id {
                *agent = task.clone();
            }
        }
        if self
            .task
            .as_ref()
            .is_some_and(|current| current.id == task.id)
        {
            self.select(Some(task), cx);
        }
    }

    pub(super) fn overlap_controls(&self, item: &Overlap, cx: &mut Context<Self>) -> Div {
        let pending = item.pending || self.overlap_actions.pending.contains(&item.peer);
        let action = if let Some(branch) = item.shared_branch.clone().filter(|_| item.pending) {
            let task = item.task.clone();
            Button::new(SharedString::from(format!(
                "report-cancel-shared-{}",
                item.peer
            )))
            .ghost()
            .label(if self.shared_cancelling.as_deref() == Some(&branch) {
                "Cancelling…"
            } else {
                "Cancel shared part"
            })
            .disabled(self.shared_cancelling.is_some())
            .accessibility_label(format!("Cancel shared part {branch}"))
            .on_click(cx.listener(move |view, _, _, cx| {
                view.cancel_shared_part(task.clone(), branch.clone(), cx)
            }))
        } else {
            let requested = item.clone();
            Button::new(SharedString::from(format!("report-resolve-{}", item.peer)))
                .ghost()
                .label("Resolve")
                .disabled(pending)
                .on_click(
                    cx.listener(move |view, _, _, cx| view.resolve_overlap(requested.clone(), cx)),
                )
        };
        let base = if item.base.as_deref().unwrap_or(&item.peer) == item.task {
            item.peer.clone()
        } else {
            item.task.clone()
        };
        let label = if base == item.task {
            "Land this workspace's part first".to_owned()
        } else {
            let name = if item.peer == "main" {
                "main"
            } else {
                self.overlap_names
                    .get(&item.peer)
                    .map(String::as_str)
                    .unwrap_or(&item.name)
            };
            format!("Land {name}'s part first")
        };
        let mut requested = item.clone();
        requested.base = Some(base);
        let land_first = Button::new(SharedString::from(format!(
            "report-land-first-{}",
            item.peer
        )))
        .ghost()
        .label(label)
        .disabled(pending || self.shared_cancelling.is_some())
        .on_click(cx.listener(move |view, _, _, cx| view.resolve_overlap(requested.clone(), cx)));
        div()
            .min_w_0()
            .max_w_full()
            .flex()
            .flex_wrap()
            .gap(px(SPACE_2))
            .child(land_first)
            .child(action)
    }

    pub(super) fn overlaps_block(
        &self,
        report: &WorkspaceReport,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let items = self.overlaps_for_report(report);
        if items.is_empty() {
            return None;
        }
        let mut block = div().flex().flex_col().gap(px(SPACE_2));
        if !items.is_empty() {
            block = block.child(section_heading("Overlaps"));
        }
        for item in items.into_iter().take(8) {
            let told = item
                .told_at
                .map(|at| format!("Agent told {}", relative(Some(at), now_ms())))
                .unwrap_or_else(|| "Agent not told yet".into());
            let files = item.files.iter().cloned().collect::<Vec<_>>().join(" · ");
            let files_line = format!("{files} · {told}");
            let name = if item.peer == "main" {
                "main".to_owned()
            } else {
                self.overlap_names
                    .get(&item.peer)
                    .cloned()
                    .unwrap_or_else(|| item.name.clone())
            };
            let error = self.overlap_actions.errors.get(&item.peer).cloned();
            let target = item.clone();
            block =
                block.child(
                    div()
                        .id(SharedString::from(format!("report-overlap-{}", item.peer)))
                        .flex()
                        .flex_col()
                        .gap(px(SPACE_1))
                        .py(px(SPACE_1))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(SPACE_2))
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "report-open-overlap-{}",
                                        item.peer
                                    )))
                                    .ghost()
                                    .justify_start()
                                    .px_0()
                                    .label(name)
                                    .flex_1()
                                    .min_w_0()
                                    // The ⚠ follows the name, not the row's end.
                                    .when(error.is_some(), |name| name.flex_initial())
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(ShowOverlap {
                                            workspace: target.task.clone(),
                                            peer: target.peer.clone(),
                                        })
                                    })),
                                )
                                .children(error.clone().map(|error| {
                                    crate::ui::kit::ErrorMark::new(
                                        SharedString::from(format!(
                                            "report-overlap-error-{}",
                                            item.peer
                                        )),
                                        error,
                                    )
                                }))
                                .when(error.is_some(), |row| row.child(div().flex_1()))
                                .child(muted(item.state.clone()))
                                .children(
                                    (item.conflict || item.pending)
                                        .then(|| self.overlap_controls(&item, cx)),
                                ),
                        )
                        .child(
                            muted(files_line)
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis(),
                        ),
                );
        }
        Some(
            block
                .id("report-overlaps")
                .role(Role::Group)
                .aria_label("Overlaps")
                .test_support()
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::test::TestWindowExt as _;

    #[test]
    fn conflicts_group_by_peer_and_keep_locations_tell_time_and_resolution() {
        let facts = serde_json::json!([
            {"peer":"t2","peer_name":"Report in progress","conflict":true,"location":"src/lib.rs:42","paths":["src/lib.rs"],"told_at":123,"shared_part":{"state":"ready"}},
            {"peer":"t2","conflict":true,"location":"render (src/ui.rs)","told_at":456},
            {"peer":"t3","conflict":false,"paths":["clean.rs"]},
            {"peer":"t4","conflict":true,"ignored":true}
        ]);
        let items = contexts("t1", facts.as_array().unwrap());
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].name, "Report in progress");
        assert_eq!(items[0].told_at, Some(456));
        assert_eq!(items[0].state, "Shared part ready");
        assert!(items[0].files.contains("src/lib.rs:42"));
        assert!(items[0].files.contains("render (src/ui.rs)"));
        assert!(!items[1].conflict);
        assert!(items[1].paths.contains("clean.rs"));
    }

    #[gpui_kit::test]
    fn shared_part_cancel_and_unresolved_peer_actions_share_the_compact_report(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let window = cx.open_window(size(px(900.), px(1000.)), |window, cx| {
            let report = cx.new(|cx| {
                let mut view = ReportView::new(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx);
                let mut report: WorkspaceReport = serde_json::from_str(include_str!("../../tests/data/report.json")).unwrap();
                let context = serde_json::json!([
                    {"peer":"t2","conflict":true,"paths":["src/a.rs"],"resolve_pending":true,"shared_part":{"state":"checking","branch":"shared/a"}},
                    {"peer":"t3","conflict":true,"paths":["src/b.rs"]},
                    {"peer":"t4","conflict":false,"summary":"Same file; merges cleanly","paths":["src/c.rs"]}
                ]);
                report.overlaps = contexts(&report.id, context.as_array().unwrap());
                view.report = Some(report);
                view
            });
            gpui_kit::base::Root::new(report, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("report-cancel-shared-t2").visible());
            assert_eq!(
                window.find("report-cancel-shared-t2").label(),
                Some("Cancel shared part shared/a")
            );
            assert!(window.find("report-resolve-t3").visible());
            assert!(window.find("report-open-overlap-t4").visible());
            assert!(window.try_find("report-resolve-t4").is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn land_first_preserves_both_orderings_names_and_pending_controls(cx: &mut TestAppContext) {
        use std::io::{BufRead, BufReader, Write};
        let listener = crate::daemon::socket_test_support::Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let (sent, requests) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(crate::test_wait::LIMIT))
                    .unwrap();
                let mut request = String::new();
                BufReader::new(&mut socket).read_line(&mut request).unwrap();
                let body = r#"{"error":"Ordering rejected by fixture"}"#;
                write!(socket, "HTTP/1.1 409 Conflict\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                sent.send(request).unwrap();
            }
        });
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let mut handle = None;
        let window = cx.open_window(size(px(1100.), px(1100.)), |window, cx| {
            let report = cx.new(|cx| {
                let mut view = ReportView::new(endpoint, cx);
                view.report = Some(
                    serde_json::from_str(include_str!("../../tests/data/report.json")).unwrap(),
                );
                view.task = Some(TaskInfo {
                    id: "t1".into(),
                    workspace_status: crate::workspaces::collision_test_status(),
                    ..Default::default()
                });
                view.set_overlap_names(
                    [&TaskInfo {
                        id: "t247".into(),
                        branch: Some("treadle/report-pages".into()),
                        ..Default::default()
                    }]
                    .into_iter(),
                    cx,
                );
                view
            });
            handle = Some(report.clone());
            gpui_kit::base::Root::new(report, window, cx)
        });
        let report = handle.unwrap();
        for (base, label, requested) in [
            ("t247", "Land this workspace's part first", "t1"),
            ("t1", "Land report-pages's part first", "t247"),
        ] {
            report.update(cx, |view, cx| {
                view.overlap_actions.errors.clear();
                view.task.as_mut().unwrap().workspace_status.context[0].resolve_base =
                    Some(base.into());
                cx.notify();
            });
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                assert_eq!(window.find("report-land-first-t247").label(), Some(label));
                window.click("report-land-first-t247", cx);
                window.render_frame(cx);
                assert_eq!(window.find("report-land-first-t247").disabled(), Some(true));
            })
            .unwrap();
            assert_eq!(
                requests.recv_timeout(crate::test_wait::LIMIT).unwrap(),
                format!("POST /api/tasks/t1/overlaps/t247/resolve?base={requested} HTTP/1.0\r\n")
            );
            let deadline = crate::test_wait::deadline();
            while report.read_with(cx, |view, _| {
                !view.overlap_actions.errors.contains_key("t247")
            }) && Instant::now() < deadline
            {
                cx.run_until_parked();
                std::thread::sleep(Duration::from_millis(10));
            }
            report.read_with(cx, |view, _| {
                assert!(!view.overlap_actions.pending.contains("t247"));
                assert!(
                    view.overlap_actions.errors["t247"].contains("Ordering rejected by fixture")
                );
            });
        }
        server.join().unwrap();
        for (peer, label) in [
            ("main", "Land main's part first"),
            ("t999", "Land the other workspace's part first"),
        ] {
            report.update(cx, |view, cx| {
                view.overlap_actions.errors.clear();
                view.task.as_mut().unwrap().workspace_status.context[0].peer = Some(peer.into());
                view.task.as_mut().unwrap().workspace_status.context[0].peer_name = None;
                cx.notify();
            });
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                assert_eq!(
                    window
                        .find(SharedString::from(format!("report-land-first-{peer}")))
                        .label(),
                    Some(label)
                );
            })
            .unwrap();
        }
        report.update(cx, |view, cx| {
            let context = &mut view.task.as_mut().unwrap().workspace_status.context[0];
            context.peer = Some("t247".into());
            context.resolve_pending = true;
            context.shared_part = Some(crate::workspace_status::SharedPart {
                branch: "shared/a".into(),
                commit: "abc".into(),
                base_task: "t1".into(),
                state: "checking".into(),
                summary: String::new(),
                log: String::new(),
            });
            cx.notify();
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let flip = window.find("report-land-first-t247");
            let cancel = window.find("report-cancel-shared-t247");
            assert_eq!(flip.disabled(), Some(true));
            assert_ne!(cancel.disabled(), Some(true));
            assert_eq!(flip.bounds().origin.y, cancel.bounds().origin.y);
        })
        .unwrap();
    }
}

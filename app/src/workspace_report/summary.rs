use super::*;

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Check {
    result: String,
    #[serde(default)]
    entries: Vec<CheckEntry>,
    #[serde(default)]
    log: String,
}

#[derive(Clone, Debug, Deserialize)]
struct CheckEntry {
    command: String,
    passed: bool,
}

struct WorthItem {
    text: String,
    file: Option<String>,
}

fn important_steps(report: &WorkspaceReport) -> Vec<(&AgentReport, &Step)> {
    let mut steps: Vec<_> = report
        .agents
        .iter()
        .flat_map(|agent| agent.steps.iter().map(move |step| (agent, step)))
        .collect();
    steps.sort_by_key(|(_, step)| match step.status.as_str() {
        "failed" | "held" | "blocked" => 0,
        "in_progress" => 1,
        _ => 2,
    });
    steps
}

fn worth_items(report: &WorkspaceReport, tasks: &[TaskInfo]) -> Vec<WorthItem> {
    let mut items = Vec::new();
    if let Some(check) = &report.check {
        for entry in check.entries.iter().filter(|entry| !entry.passed) {
            items.push(WorthItem {
                text: format!("Failed check · {}", entry.command),
                file: None,
            });
        }
    }
    for task in tasks {
        if task.workspace_status.key == "check_failed" {
            items.push(WorthItem {
                text: format!("Failed check · {}", task.workspace_status.detail),
                file: None,
            });
        }
        for review in task
            .review
            .as_ref()
            .or(task.review_history.last())
            .into_iter()
            .filter(|review| {
                matches!(
                    review.state,
                    daemon::ReviewState::Changes | daemon::ReviewState::Failed
                )
            })
        {
            items.push(WorthItem {
                text: format!(
                    "Review finding · {}",
                    review
                        .summary
                        .as_deref()
                        .and_then(|text| text.lines().find(|line| !line.trim().is_empty()))
                        .unwrap_or("Changes requested")
                ),
                file: None,
            });
        }
    }
    let mut files: Vec<_> = report.files.iter().collect();
    files.sort_by_key(|file| std::cmp::Reverse(file.insertions.saturating_add(file.deletions)));
    for file in files {
        items.push(WorthItem {
            text: format!("{} · +{} −{}", file.path, file.insertions, file.deletions),
            file: Some(file.path.clone()),
        });
    }
    let mut seen = std::collections::HashSet::new();
    items.retain(|item| seen.insert(item.text.clone()));
    items.truncate(8);
    items
}

impl ReportView {
    pub(super) fn checks_block(&self, report: &WorkspaceReport, cx: &mut Context<Self>) -> Div {
        let mut section = section("Checks");
        let Some(check) = &report.check else {
            return section.child(muted("Not retained for this workspace"));
        };
        section = section.child(report_prose(format!(
            "Last recorded result · {}",
            check.result
        )));
        for entry in &check.entries {
            section = section.child(
                muted(format!(
                    "{} · {}",
                    if entry.passed { "Passed" } else { "Failed" },
                    entry.command
                ))
                .text_color(rgb(if entry.passed { GREEN } else { RED }))
                .whitespace_normal(),
            );
        }
        if !check.log.is_empty() {
            let workspace = report.id.clone();
            let log = check.log.clone();
            section = section.child(
                Button::new("report-retained-check")
                    .ghost()
                    .justify_start()
                    .label("Open check log")
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(crate::workspace_tabs::ShowCheck {
                            workspace: workspace.clone(),
                            log: Some(log.clone()),
                        })
                    })),
            );
        }
        section
    }
    pub(super) fn settlement_line(&self, report: &WorkspaceReport) -> Option<Div> {
        let at = report
            .settled_at
            .or_else(|| self.task.as_ref().and_then(|task| task.settled_at));
        (report.merged || at.is_some()).then(|| {
            let merge = if report.merged {
                report
                    .merged_commit
                    .as_deref()
                    .or_else(|| report.commits.first().map(|commit| commit.sha.as_str()))
                    .map(|sha| format!("Merged {}", sha.chars().take(7).collect::<String>()))
                    .unwrap_or_else(|| "Merged".into())
            } else {
                "Not merged".into()
            };
            muted(format!(
                "{}{}",
                merge,
                at.map(|at| format!(
                    " · Settled {}",
                    crate::relative_time::absolute_time(Some(at))
                ))
                .unwrap_or_default()
            ))
        })
    }

    pub(super) fn summary_steps(
        &mut self,
        report: &WorkspaceReport,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut section = section("Steps");
        let steps = important_steps(report);
        if steps.is_empty() {
            return section.child(muted("No steps"));
        }
        for (agent, step) in steps {
            let anchor = self.report_anchor(format!("step:{}:{}", agent.task, step.id));
            let status = match step.status.as_str() {
                "done" => "✓",
                "failed" | "held" | "blocked" => "!",
                "in_progress" => "●",
                _ => "○",
            };
            let comment = self.comment_action(
                agent.task.clone(),
                Some(step.id.clone()),
                None,
                step.title.clone(),
                cx,
            );
            section = section.child(
                div()
                    .on_prepaint(move |bounds, _, _| anchor.measure(bounds))
                    .flex()
                    .items_start()
                    .gap(px(SPACE_2))
                    .py(px(SPACE_1))
                    .child(muted(format!("{status} {}", step.id)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(report_prose(step.title.clone()))
                            .children(
                                step.summary
                                    .as_ref()
                                    .and_then(|summary| {
                                        summary.lines().find(|line| !line.trim().is_empty())
                                    })
                                    .map(|summary| {
                                        muted(summary.to_owned())
                                            .whitespace_nowrap()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                    }),
                            ),
                    )
                    .child(comment),
            );
        }
        section
    }

    pub(super) fn worth_a_look(
        &self,
        report: &WorkspaceReport,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tasks: Vec<_> = self
            .agents
            .iter()
            .map(|task| self.details.get(&task.id).unwrap_or(task).clone())
            .collect();
        let items = worth_items(report, &tasks);
        let mut section = section("Worth a look")
            .id("report-worth-a-look")
            .test_support();
        if items.is_empty() {
            section = section.child(muted("No flagged findings or changed files"));
        }
        for (index, item) in items
            .into_iter()
            .take(8 - self.overlap_count(report))
            .enumerate()
        {
            if let Some(path) = item.file {
                let workspace = report.id.clone();
                section = section.child(
                    Button::new(SharedString::from(format!("report-worth-{index}")))
                        .ghost()
                        .justify_start()
                        .w_full()
                        .h_auto()
                        .px_0()
                        .label(item.text)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.pages.insert(workspace.clone(), Page::Files);
                            view.selected_file = Some(path.clone());
                            cx.notify();
                        })),
                );
            } else {
                section = section.child(report_prose(item.text));
            }
        }
        section.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn review_findings_precede_largest_files_and_the_list_is_bounded() {
        let mut report: WorkspaceReport =
            serde_json::from_str(include_str!("../../tests/data/report.json")).unwrap();
        report.files = (0..12)
            .map(|n| DiffFile {
                path: format!("src/{n}.rs"),
                insertions: n,
                deletions: 1,
                untracked: false,
                note: None,
            })
            .collect();
        let tasks = vec![TaskInfo {
            workspace_status: crate::workspace_status::WorkspaceStatus::new("check_failed"),
            ..Default::default()
        }];
        let items = worth_items(&report, &tasks);
        assert_eq!(items.len(), 8);
        assert!(items[0].text.starts_with("Failed check"));
        assert_eq!(items[1].file.as_deref(), Some("src/11.rs"));
        report.agents[0].steps[0].status = "held".into();
        assert_eq!(important_steps(&report)[0].1.status, "held");
    }
}

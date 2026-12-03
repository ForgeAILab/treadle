//! Edge-triggered notifications; the first successful snapshot establishes a baseline.

use crate::{daemon::TaskInfo, settings::Notify};
use gpui_kit::base::async_util::{Receiver, unbounded};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

fn notification_body(task: &TaskInfo) -> String {
    let status = need_status(task).unwrap_or(&task.workspace_status);
    crate::short_text::clip(
        &format!("{}: {}", status.short_name(), status.detail),
        crate::short_text::Limit::Notification,
    )
}

pub mod activity;
#[cfg(test)]
mod hold_tests;
#[cfg(test)]
mod view_tests;

#[cfg(target_os = "macos")]
mod macos;

pub const BUNDLE_ID: &str = "dev.treadle.workbench";

fn matches_bundle(identifier: Option<&str>) -> bool {
    identifier == Some(BUNDLE_ID)
}

pub fn bell() {
    #[cfg(target_os = "macos")]
    unsafe {
        #[link(name = "AppKit", kind = "framework")]
        unsafe extern "C" {
            fn NSBeep();
        }
        NSBeep();
    }
}

pub fn is_bundled() -> bool {
    #[cfg(target_os = "macos")]
    {
        let identifier = objc2_foundation::NSBundle::mainBundle()
            .bundleIdentifier()
            .map(|identifier| identifier.to_string());
        matches_bundle(identifier.as_deref())
    }
    #[cfg(not(target_os = "macos"))]
    matches_bundle(None)
}

/// Called from GPUI's launch callback, on the main thread.
pub fn initialize() -> Option<Receiver<String>> {
    #[cfg(target_os = "macos")]
    if is_bundled() {
        return Some(macos::initialize());
    }
    None
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    pub task_id: String,
    pub task_title: String,
    pub body: String,
}

pub fn qualify(project: &str, path: &str, messages: Vec<Notification>) -> Vec<Notification> {
    messages
        .into_iter()
        .map(|mut message| {
            message.task_title = format!("{project} · {}", message.task_title);
            message.task_id =
                serde_json::to_string(&(path, &message.task_id)).expect("string tuple");
            message
        })
        .collect()
}

pub fn target(value: &str) -> Option<(String, String)> {
    serde_json::from_str(value).ok()
}

pub fn overlap_target(value: &str) -> Option<(String, String)> {
    serde_json::from_str(value.strip_prefix("overlap:")?).ok()
}

fn notification_task(task: &TaskInfo) -> String {
    if notification_body(task).to_lowercase().contains("overlap")
        && let Some(peer) = task
            .workspace_status
            .context
            .iter()
            .find(|context| !context.ignored && context.peer.is_some())
            .and_then(|context| context.peer.as_ref())
    {
        return format!(
            "overlap:{}",
            serde_json::to_string(&(&task.id, peer)).unwrap()
        );
    }
    task.id.clone()
}

#[test]
fn overlap_notification_target_preserves_the_pair_through_project_qualification() {
    let encoded = format!("overlap:{}", serde_json::to_string(&("t1", "t2")).unwrap());
    let messages = qualify(
        "Project",
        "/repo",
        vec![Notification {
            task_id: encoded,
            task_title: "Overlap".into(),
            body: "Merge conflict".into(),
        }],
    );
    let (project, destination) = target(&messages[0].task_id).unwrap();
    assert_eq!(project, "/repo");
    assert_eq!(
        overlap_target(&destination),
        Some(("t1".into(), "t2".into()))
    );
    assert_eq!(overlap_target("t1"), None);
}

#[cfg(test)]
mod project_tests {
    use super::*;
    #[test]
    fn stopped_automatic_merge_notifies_once_per_attempt_with_finished_notifications_off() {
        let mut notifications = Notifications::default();
        let mut task = TaskInfo {
            id: "t1".into(),
            title: "Feature".into(),
            label: Some("report-pages".into()),
            status: "done".into(),
            ..Default::default()
        };
        assert!(
            notifications
                .observe(std::iter::once(&task), &Notify::default())
                .is_empty()
        );
        task.merge = Some(crate::daemon::MergeRecord {
            held: true,
            automatic: true,
            auto_stopped: true,
            attempt: 1,
            error: Some("Checks failed".into()),
            ..Default::default()
        });
        task.workspace_status = crate::workspace_status::WorkspaceStatus::new("held");
        task.workspace_status.detail = "Checks failed".into();
        let messages = notifications.observe(std::iter::once(&task), &Notify::default());
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].body, "Held: Checks failed");
        assert_eq!(messages[0].task_title, "report-pages");
        assert!(
            notifications
                .observe(std::iter::once(&task), &Notify::default())
                .is_empty()
        );
        let record = task.merge.as_mut().unwrap();
        record.held = false;
        record.attempt = 2;
        task.workspace_status = crate::workspace_status::WorkspaceStatus::new("working");
        let messages = notifications.observe(std::iter::once(&task), &Notify::default());
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].body, notification_body(&task));
    }
    #[test]
    fn equal_task_ids_in_different_projects_have_distinct_click_targets_and_titles() {
        let message = Notification {
            task_id: "t1".into(),
            task_title: "Build".into(),
            body: "ready for you".into(),
        };
        let a = qualify("Alpha", "/repo/a", vec![message.clone()])
            .pop()
            .unwrap();
        let b = qualify("Beta", "/repo/b", vec![message]).pop().unwrap();
        assert_eq!(a.task_title, "Alpha · Build");
        assert_eq!(b.task_title, "Beta · Build");
        assert_ne!(a.task_id, b.task_id);
        assert_eq!(target(&a.task_id), Some(("/repo/a".into(), "t1".into())));
        assert_eq!(target(&b.task_id), Some(("/repo/b".into(), "t1".into())));
    }
}

impl Notification {
    fn fallback_text(&self) -> String {
        format!("{}: {}", self.task_title, self.body)
    }
}

#[derive(Default)]
pub struct Notifications {
    initialized: bool,
    previous: HashMap<String, String>,
    completed_reviews: HashSet<String>,
    held: Vec<Held>,
    held_since: Option<Instant>,
    selection: Option<Option<(crate::daemon::Endpoint, String)>>,
}

struct Held {
    message: Notification,
    revision: Revision,
    merge: bool,
}

#[derive(PartialEq, Eq)]
struct Revision {
    edge: String,
    merge: Option<String>,
    review: Option<crate::daemon::ReviewState>,
}

pub const QUIET: Duration = Duration::from_secs(10);
pub const MAX_HOLD: Duration = Duration::from_secs(90);

impl Notifications {
    #[cfg(test)]
    pub fn observe<'a>(
        &mut self,
        tasks: impl Iterator<Item = &'a TaskInfo>,
        config: &Notify,
    ) -> Vec<Notification> {
        self.observe_with_review(tasks, config, false)
    }

    #[cfg(test)]
    pub fn observe_with_review<'a>(
        &mut self,
        tasks: impl Iterator<Item = &'a TaskInfo>,
        config: &Notify,
        review_enabled: bool,
    ) -> Vec<Notification> {
        self.observe_in_view(tasks, config, review_enabled, None)
    }

    #[cfg(test)]
    pub fn observe_in_view<'a>(
        &mut self,
        tasks: impl Iterator<Item = &'a TaskInfo>,
        config: &Notify,
        review_enabled: bool,
        in_view: Option<&str>,
    ) -> Vec<Notification> {
        self.observe_at(
            tasks,
            config,
            review_enabled,
            &activity::Activity {
                in_view: in_view.map(str::to_owned),
                ..Default::default()
            },
            Instant::now(),
        )
    }

    pub fn observe_at<'a>(
        &mut self,
        tasks: impl Iterator<Item = &'a TaskInfo>,
        config: &Notify,
        review_enabled: bool,
        activity: &activity::Activity,
        now: Instant,
    ) -> Vec<Notification> {
        let mut next = HashMap::new();
        let mut messages = Vec::new();
        let mut blocked = Vec::new();
        let mut present = HashSet::new();
        let switched = self
            .selection
            .as_ref()
            .is_some_and(|last| last != &activity.selected);
        self.selection = Some(activity.selected.clone());
        let tasks: Vec<_> = tasks.collect();
        for task in &tasks {
            present.insert(task.id.clone());
            let visible =
                activity.in_view.as_deref() == Some(task.workspace.as_deref().unwrap_or(&task.id));
            let merge_key = (!task.settled
                && (task.workspace_status.is_source(&task.id)
                    && matches!(
                        task.workspace_status.merge.key.as_str(),
                        "held" | "conflicts" | "check_failed"
                    )
                    || task.merge.as_ref().is_some_and(|record| {
                        record.automatic && record.auto_stopped && record.error.is_some()
                    })))
            .then(|| {
                format!(
                    "{}:merge:{}",
                    task.id,
                    task.attention_id
                        .as_deref()
                        .or(task.need_id.as_deref())
                        .map(str::to_owned)
                        .unwrap_or_else(|| task
                            .merge
                            .as_ref()
                            .map_or(0, |record| record.attempt)
                            .to_string())
                )
            });
            let fresh_merge = merge_key
                .as_ref()
                .is_some_and(|key| self.completed_reviews.insert(key.clone()));
            let decision = decision(task, review_enabled);
            let tier = decision.as_ref().map(Decision::tier);
            let (edge, enabled, review_key) = match decision {
                Some(Decision::Attention(status)) => (
                    task.need_id
                        .as_ref()
                        .map(|id| format!("{}:need:{id}", task.id))
                        .or_else(|| {
                            task.attention_id
                                .as_ref()
                                .map(|id| format!("{}:attention:{id}", task.id))
                        })
                        .unwrap_or_else(|| {
                            format!(
                                "{status}:{}",
                                serde_json::to_string(
                                    &need_status(task).and_then(|status| status.needs.as_ref())
                                )
                                .unwrap()
                            )
                        }),
                    if matches!(
                        status,
                        "waiting" | "awaiting_you" | "plan_pending" | "no_plan" | "review"
                    ) {
                        config.waiting
                    } else {
                        config.stuck
                    },
                    None,
                ),
                Some(Decision::Finished(key)) => {
                    let edge = key.clone().unwrap_or_else(|| "done".into());
                    (edge, config.done, key)
                }
                None => (task.status.clone(), false, None),
            };
            let fresh_review = review_key
                .as_ref()
                .is_none_or(|key| self.completed_reviews.insert(key.clone()));
            let fresh_need = if tier == Some(Tier::Blocked)
                && (task.need_id.is_some() || task.attention_id.is_some())
            {
                self.completed_reviews.insert(edge.clone())
            } else {
                true
            };
            let revision = Revision {
                edge: edge.clone(),
                merge: merge_key,
                review: task.review.as_ref().map(|review| review.state.clone()),
            };
            self.held.retain(|held| {
                held.message.task_id != task.id
                    || !visible && held.revision == revision && (held.merge || enabled)
            });
            if let Some(held) = self
                .held
                .iter_mut()
                .find(|held| held.message.task_id == task.id)
            {
                held.message.task_title = crate::workspaces::workspace_name(task);
                held.message.body = notification_body(task);
            }
            let fresh_edge =
                enabled && fresh_review && fresh_need && self.previous.get(&task.id) != Some(&edge);
            if self.initialized && !visible && (fresh_edge || fresh_merge) {
                let notification = Notification {
                    task_id: notification_task(task),
                    task_title: crate::workspaces::workspace_name(task),
                    body: notification_body(task),
                };
                match tier {
                    Some(Tier::Blocked) if fresh_edge => blocked.push(notification),
                    _ => messages.push(Held {
                        message: notification,
                        revision,
                        merge: fresh_merge,
                    }),
                }
            }
            next.insert(task.id.clone(), edge);
        }
        self.completed_reviews
            .retain(|key| present.iter().any(|id| key.starts_with(&format!("{id}:"))));

        self.previous = next;
        self.initialized = true;
        self.held
            .retain(|held| present.contains(&held.message.task_id));
        if self.held.is_empty() && messages.is_empty() {
            self.held_since = None;
        }
        let typing = config.hold
            && activity.foreground
            && activity
                .last_typed
                .is_some_and(|last| now.saturating_duration_since(last) < QUIET);
        let capped = self
            .held_since
            .is_some_and(|first| now.saturating_duration_since(first) >= MAX_HOLD);
        if typing && !switched && !capped {
            for message in messages {
                self.held
                    .retain(|held| held.message.task_id != message.message.task_id);
                self.held.push(message);
                self.held_since.get_or_insert(now);
            }
        } else {
            if !self.held.is_empty() {
                blocked.extend(collapse(
                    self.held.drain(..).map(|held| held.message).collect(),
                ));
            }
            blocked.extend(messages.into_iter().map(|held| held.message));
            self.held_since = None;
        }
        blocked
    }

    pub fn deadline(&self, activity: &activity::Activity) -> Option<Instant> {
        let cap = self.held_since? + MAX_HOLD;
        Some(
            activity
                .last_typed
                .map_or(cap, |last| cap.min(last + QUIET)),
        )
    }
}

fn collapse(messages: Vec<Notification>) -> Vec<Notification> {
    if messages.len() < 3 {
        return messages;
    }
    vec![Notification {
        task_id: messages[0].task_id.clone(),
        task_title: format!("{} updates", messages.len()),
        body: crate::short_text::clip(
            &messages
                .iter()
                .map(|message| {
                    format!(
                        "{} {}",
                        message.task_title,
                        message.body.lines().next().unwrap_or_default()
                    )
                })
                .collect::<Vec<_>>()
                .join(" · "),
            crate::short_text::Limit::Notification,
        ),
    }]
}

#[derive(Debug, PartialEq, Eq)]
enum Decision {
    Attention(&'static str),
    Finished(Option<String>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tier {
    Blocked,
    Update,
}

impl Decision {
    fn tier(&self) -> Tier {
        match self {
            Self::Attention(_) => Tier::Blocked,
            Self::Finished(_) => Tier::Update,
        }
    }
}

fn decision(task: &TaskInfo, review_enabled: bool) -> Option<Decision> {
    use crate::workspace_status::Need;
    if !task.settled
        && let Some(status) = need_status(task)
    {
        let kind = match &status.needs {
            Some(Need::Reply { .. }) => Some("waiting"),
            Some(Need::ApprovePlan) => Some("plan_pending"),
            Some(Need::NoPlan) => Some("no_plan"),
            Some(Need::Stuck) => Some("stuck"),
            Some(Need::SetupFailed) => Some("setup_failed"),
            Some(Need::Blocked { .. }) => Some("blocked"),
            Some(Need::Review) => Some("review"),
            None => None,
        };
        if let Some(kind) = kind {
            return Some(Decision::Attention(kind));
        }
    }
    let review_enabled = task.review_enabled.unwrap_or(review_enabled);
    if task.review_of.is_some() {
        return None;
    }
    if !review_enabled {
        return (task.status == "done").then(|| Decision::Finished(None));
    }
    let review = task.review.as_ref()?;
    if review.at_steps
        != task
            .steps
            .iter()
            .filter(|step| step.kind != "merge")
            .count()
        || review.state == crate::daemon::ReviewState::Running
    {
        return None;
    }
    Some(Decision::Finished(Some(format!(
        "{}:{}:{}",
        task.id, review.reviewer, review.requested_at
    ))))
}

fn need_status(task: &TaskInfo) -> Option<&crate::workspace_status::WorkspaceStatus> {
    let status = &task.workspace_status;
    if status.is_source(&task.id) {
        Some(status)
    } else {
        status
            .agents
            .iter()
            .find(|entry| entry.task == task.id)
            .map(|entry| &entry.status)
    }
}

fn script(text: &str) -> String {
    let escaped: String = text
        .chars()
        .flat_map(|ch| match ch {
            '\\' => vec!['\\', '\\'],
            '"' => vec!['\\', '"'],
            ch if ch.is_control() => vec![' '],
            ch => vec![ch],
        })
        .collect();
    format!("display notification \"{escaped}\" with title \"treadle\"")
}

pub fn deliver(messages: Vec<Notification>) -> Receiver<String> {
    let (sender, reports) = unbounded();
    if messages.is_empty() {
        return reports;
    }
    #[cfg(target_os = "macos")]
    if is_bundled() {
        macos::deliver(messages, sender);
        return reports;
    }
    std::thread::spawn(move || {
        for message in messages {
            let report = delivery_chain(
                &message.fallback_text(),
                available("terminal-notifier"),
                run,
                |line| eprintln!("[notifications] {line}"),
            );
            let _ = sender.try_send(report);
        }
    });
    reports
}

fn available(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

fn run(program: &str, args: &[String]) -> Result<(), String> {
    let output = std::process::Command::new(program)
        .args(args)
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    Err(format!(
        "{}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
            .trim()
            .replace(['\n', '\r'], " ")
    ))
}

fn delivery_chain(
    message: &str,
    notifier_available: bool,
    mut run: impl FnMut(&str, &[String]) -> Result<(), String>,
    mut log: impl FnMut(String),
) -> String {
    match run("osascript", &["-e".into(), script(message)]) {
        Ok(()) => {
            log("osascript: exit 0; submitted, but macOS display/permission is unconfirmed".into());
            return "Submitted via osascript. If no alert appears, check macOS notification permissions for its sender.".into();
        }
        Err(error) => log(format!("osascript: failed: {error}")),
    }
    if !notifier_available {
        log("terminal-notifier: unavailable on PATH; no fallback can deliver".into());
        return "Notification failed; terminal-notifier is not on PATH. See stderr for details."
            .into();
    }
    match run(
        "terminal-notifier",
        &[
            "-title".into(),
            "Treadle".into(),
            "-message".into(),
            message.into(),
        ],
    ) {
        Ok(()) => {
            log(
                "terminal-notifier: exit 0; submitted, macOS display/permission is unconfirmed"
                    .into(),
            );
            "Submitted via terminal-notifier. Visible alerts still require macOS notification permission.".into()
        }
        Err(error) => {
            log(format!("terminal-notifier: failed: {error}"));
            "Both notification methods failed. See stderr for details.".into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlap_need_emission_keeps_routing_and_the_workspace_title() {
        let mut notifications = Notifications::default();
        let mut task = TaskInfo {
            id: "owner".into(),
            label: Some("status-source".into()),
            ..Default::default()
        };
        let config = Notify::default();
        assert!(
            notifications
                .observe([&task].into_iter(), &config)
                .is_empty()
        );
        task.workspace_status = crate::workspace_status::WorkspaceStatus::new("waiting");
        task.workspace_status.detail = "Overlap needs a decision.".into();
        task.workspace_status.context = crate::workspaces::collision_test_status().context;
        task.need_id = Some("overlap-question".into());
        let messages = notifications.observe([&task].into_iter(), &config);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].task_title, "status-source");
        assert_eq!(
            overlap_target(&messages[0].task_id),
            Some(("owner".into(), "t247".into()))
        );
    }

    #[test]
    fn guest_agent_need_notifies_once_with_its_name() {
        use crate::workspace_status::{Need, WorkspaceStatus};
        let mut notifications = Notifications::default();
        let mut leader = TaskInfo {
            id: "leader".into(),
            label: Some("status-source".into()),
            ..Default::default()
        };
        let mut child = TaskInfo {
            id: "child".into(),
            workspace: Some("leader".into()),
            label: Some("merge flow".into()),
            ..Default::default()
        };
        let config = Notify::default();
        assert!(
            notifications
                .observe([&leader, &child].into_iter(), &config)
                .is_empty()
        );
        child.workspace_status = WorkspaceStatus::new("waiting");
        child.workspace_status.needs = Some(Need::Reply {
            prompt: "Which branch?".into(),
        });
        child.need_id = Some("question".into());
        leader.workspace_status = child.workspace_status.clone();
        leader.workspace_status.source_task = Some("child".into());
        let messages = notifications.observe([&leader, &child].into_iter(), &config);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].task_id, "child");
        assert_eq!(messages[0].task_title, "merge flow");
        assert!(
            notifications
                .observe([&leader, &child].into_iter(), &config)
                .is_empty()
        );
        child.label = Some("界".repeat(300));
        let title = crate::workspaces::workspace_name(&child);
        assert_eq!(title.chars().count(), crate::short_text::Limit::Row.chars());
    }

    #[test]
    fn daemon_needs_notify_once_per_identity_even_across_missing_polls() {
        use crate::workspace_status::{Need, WorkspaceStatus};
        for key in [
            "plan_pending",
            "no_plan",
            "setup_failed",
            "blocked",
            "conflicts",
        ] {
            let mut notifications = Notifications::default();
            let mut task = TaskInfo {
                id: "t1".into(),
                ..Default::default()
            };
            let config = Notify::default();
            notifications.observe(std::iter::once(&task), &config);
            task.workspace_status = WorkspaceStatus::new(key);
            if key == "blocked" {
                task.workspace_status.needs = Some(Need::Blocked {
                    reason: "Dependency stopped".into(),
                });
            }
            if key == "conflicts" {
                task.merge = Some(crate::daemon::MergeRecord::default());
            }
            task.need_id = Some("first".into());
            task.attention_id = Some("need:first".into());
            assert_eq!(
                notifications.observe(std::iter::once(&task), &config).len(),
                1,
                "{key}"
            );
            task.workspace_status.detail.push_str(" elapsed");
            task.unseen = false;
            assert!(
                notifications
                    .observe(std::iter::once(&task), &config)
                    .is_empty()
            );
            let status = task.workspace_status.clone();
            task.workspace_status = WorkspaceStatus::new("working");
            notifications.observe(std::iter::once(&task), &config);
            task.workspace_status = status;
            assert!(
                notifications
                    .observe(std::iter::once(&task), &config)
                    .is_empty(),
                "{key}"
            );
            task.need_id = Some("second".into());
            task.attention_id = Some("need:second".into());
            assert_eq!(
                notifications.observe(std::iter::once(&task), &config).len(),
                1,
                "{key}"
            );
        }
    }

    #[test]
    fn inherited_member_need_notifies_only_its_source() {
        use crate::workspace_status::WorkspaceStatus;
        let mut notifications = Notifications::default();
        let mut owner = TaskInfo {
            id: "owner".into(),
            ..Default::default()
        };
        let mut member = TaskInfo {
            id: "member".into(),
            workspace: Some("owner".into()),
            ..Default::default()
        };
        let config = Notify::default();
        notifications.observe([&owner, &member].into_iter(), &config);
        member.workspace_status = WorkspaceStatus::new("plan_pending");
        member.need_id = Some("plan".into());
        owner.workspace_status = member.workspace_status.clone();
        owner.workspace_status.source_task = Some("member".into());
        let messages = notifications.observe([&owner, &member].into_iter(), &config);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].task_id, "member");
        owner.workspace_status = WorkspaceStatus::new("conflicts");
        owner.workspace_status.source_task = Some(owner.id.clone());
        owner.need_id = Some("conflict".into());
        member.workspace_status = owner.workspace_status.clone();
        member.need_id = None;
        let messages = notifications.observe([&owner, &member].into_iter(), &config);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].task_id, "owner");
    }

    #[test]
    fn unanswered_questions_notify_once_with_the_daemon_question_and_options() {
        let mut notifications = Notifications::default();
        let config = Notify {
            waiting: true,
            ..Default::default()
        };
        let mut task = TaskInfo {
            id: "t1".into(),
            title: "Verification".into(),
            status: "idle".into(),
            ..Default::default()
        };
        assert!(
            notifications
                .observe([&task].into_iter(), &config)
                .is_empty()
        );
        task.status = "waiting".into();
        task.workspace_status = crate::workspace_status::WorkspaceStatus::new("waiting");
        task.workspace_status.detail =
            "Which verification should I run?\n- Run focused tests\n- Run full checks".into();
        task.workspace_status.needs = Some(crate::workspace_status::Need::Reply {
            prompt: task.workspace_status.detail.clone(),
        });
        let messages = notifications.observe([&task].into_iter(), &config);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].body, notification_body(&task));
        assert!(
            notifications
                .observe([&task].into_iter(), &config)
                .is_empty()
        );
        task.workspace_status.detail = "Which branch?\n- Current\n- New".into();
        task.workspace_status.needs = Some(crate::workspace_status::Need::Reply {
            prompt: task.workspace_status.detail.clone(),
        });
        assert_eq!(
            notifications.observe([&task].into_iter(), &config).len(),
            1,
            "a new question without an observed idle poll still notifies"
        );
        assert!(
            notifications
                .observe([&task].into_iter(), &config)
                .is_empty()
        );
        task.status = "working".into();
        task.workspace_status = crate::workspace_status::WorkspaceStatus::new("working");
        notifications.observe([&task].into_iter(), &config);
        task.status = "waiting".into();
        task.workspace_status = crate::workspace_status::WorkspaceStatus::new("waiting");
        assert_eq!(notifications.observe([&task].into_iter(), &config).len(), 1);
    }
    #[test]
    fn canonical_needs_trigger_notifications_and_raw_activity_does_not() {
        let mut notifications = Notifications::default();
        let mut task = TaskInfo {
            id: "t1".into(),
            title: "Build".into(),
            status: "working".into(),
            workspace_status: crate::workspace_status::WorkspaceStatus::new("checking"),
            ..Default::default()
        };
        task.workspace_status.name = "Checking · cargo test (1 of 2) · 0m".into();
        let config = Notify {
            done: true,
            ..Notify::default()
        };
        assert!(
            notifications
                .observe([&task].into_iter(), &config)
                .is_empty()
        );
        task.activity_status = Some("waiting".into());
        assert!(
            notifications
                .observe([&task].into_iter(), &config)
                .is_empty()
        );
        task.workspace_status = crate::workspace_status::WorkspaceStatus::new("plan_pending");
        let messages = notifications.observe([&task].into_iter(), &config);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].body, notification_body(&task));
        task.activity_status = Some("working".into());
        assert!(
            notifications
                .observe([&task].into_iter(), &config)
                .is_empty()
        );
        task.workspace_status = crate::workspace_status::WorkspaceStatus::new("main_failing");
        task.workspace_status.needs = Some(crate::workspace_status::Need::Blocked {
            reason: "Main is failing checks on abc: cargo test".into(),
        });
        task.need_id = Some("main".into());
        let messages = notifications.observe([&task].into_iter(), &config);
        assert_eq!(
            messages.len(),
            1,
            "a stop at a failing main raises a daemon need, which notifies"
        );
        assert!(
            messages[0].body.starts_with("Main is failing checks"),
            "{}",
            messages[0].body
        );
    }
    #[test]
    fn awaiting_human_review_uses_the_canonical_need_and_waiting_notification_switch() {
        let mut notifications = Notifications::default();
        let mut task = TaskInfo {
            id: "t1".into(),
            title: "Build".into(),
            status: "done".into(),
            phase: "working".into(),
            ..Default::default()
        };
        let mut config = Notify::default();
        assert!(
            notifications
                .observe([&task].into_iter(), &config)
                .is_empty()
        );
        task.phase = "awaiting_you".into();
        task.workspace_status = crate::workspace_status::WorkspaceStatus::new("awaiting_you");
        let messages = notifications.observe([&task].into_iter(), &config);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].body, notification_body(&task));
        assert!(
            notifications
                .observe([&task].into_iter(), &config)
                .is_empty()
        );
        task.phase = "working".into();
        task.workspace_status = crate::workspace_status::WorkspaceStatus::new("working");
        notifications.observe([&task].into_iter(), &config);
        config.waiting = false;
        task.phase = "awaiting_you".into();
        task.workspace_status = crate::workspace_status::WorkspaceStatus::new("awaiting_you");
        assert!(
            notifications
                .observe([&task].into_iter(), &config)
                .is_empty()
        );
    }
    #[test]
    fn suppresses_startup_and_debounces_each_entry_including_disabled_entries() {
        let mut notifications = Notifications::default();
        let mut task = TaskInfo {
            id: "t1".into(),
            title: "Build".into(),
            status: "waiting".into(),
            ..Default::default()
        };
        let config = Notify::default();
        assert!(
            notifications
                .observe([&task].into_iter(), &config)
                .is_empty()
        );
        task.status = "working".into();
        assert!(
            notifications
                .observe([&task].into_iter(), &config)
                .is_empty()
        );
        task.status = "stuck".into();
        task.workspace_status = crate::workspace_status::WorkspaceStatus::new("stuck");
        assert_eq!(notifications.observe([&task].into_iter(), &config).len(), 1);
        assert!(
            notifications
                .observe([&task].into_iter(), &config)
                .is_empty()
        );
        task.status = "waiting".into();
        task.workspace_status = crate::workspace_status::WorkspaceStatus::new("waiting");
        assert_eq!(notifications.observe([&task].into_iter(), &config).len(), 1);
        task.status = "done".into();
        task.workspace_status = crate::workspace_status::WorkspaceStatus::new("done");
        assert!(
            notifications
                .observe([&task].into_iter(), &config)
                .is_empty()
        );
        assert!(
            notifications
                .observe(
                    [&task].into_iter(),
                    &Notify {
                        done: true,
                        ..config
                    }
                )
                .is_empty()
        );
    }

    #[test]
    fn edges_carry_task_id_title_and_body() {
        let mut notifications = Notifications::default();
        let mut task = TaskInfo {
            id: "task-42".into(),
            title: "Build 日本語".into(),
            status: "working".into(),
            ..Default::default()
        };
        let config = Notify {
            done: true,
            ..Notify::default()
        };
        assert!(
            notifications
                .observe([&task].into_iter(), &config)
                .is_empty()
        );
        for status in ["waiting", "stuck", "done"] {
            task.status = status.into();
            task.workspace_status = crate::workspace_status::WorkspaceStatus::new(status);
            let body = notification_body(&task);
            let messages = notifications.observe([&task].into_iter(), &config);
            assert_eq!(
                messages,
                vec![Notification {
                    task_id: task.id.clone(),
                    task_title: task.title.clone(),
                    body: body.clone(),
                }]
            );
            assert_eq!(
                messages[0].fallback_text(),
                format!("{}: {body}", task.title)
            );
        }
    }

    #[test]
    fn only_the_treadle_bundle_enables_native_notifications_and_launch_defaults() {
        assert!(matches_bundle(Some("dev.treadle.workbench")));
        assert!(!matches_bundle(None));
        assert!(!matches_bundle(Some("")));
        assert!(!matches_bundle(Some("com.apple.ScriptEditor2")));
        assert!(!matches_bundle(Some("dev.treadle.workbench.other")));
    }

    #[test]
    fn applescript_is_a_single_quoted_string_and_never_a_shell_command() {
        assert_eq!(
            script("a\"\\\n$()`;日本語"),
            "display notification \"a\\\"\\\\ $()`;日本語\" with title \"treadle\""
        );
    }

    #[test]
    fn delivery_falls_back_and_logs_each_attempt_once() {
        let mut calls = Vec::new();
        let mut logs = Vec::new();
        let report = delivery_chain(
            "日本語 $()`",
            true,
            |program, args| {
                calls.push((program.to_owned(), args.to_vec()));
                if program == "osascript" {
                    Err("exit 1".into())
                } else {
                    Ok(())
                }
            },
            |line| logs.push(line),
        );
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1].0, "terminal-notifier");
        assert_eq!(calls[1].1.last().unwrap(), "日本語 $()`");
        assert_eq!(logs.len(), 2);
        assert!(logs[0].contains("failed"));
        assert!(report.contains("terminal-notifier"));
    }

    #[test]
    fn successful_submission_is_not_reported_as_visible_delivery() {
        let mut logs = Vec::new();
        let report = delivery_chain(
            "Test",
            true,
            |program, _| {
                assert_eq!(program, "osascript");
                Ok(())
            },
            |line| logs.push(line),
        );
        assert_eq!(logs.len(), 1);
        assert!(logs[0].contains("unconfirmed"));
        assert!(report.contains("If no alert appears"));
        let mut logs = Vec::new();
        let report = delivery_chain(
            "Test",
            false,
            |_, _| Err("not found".into()),
            |line| logs.push(line),
        );
        assert_eq!(logs.len(), 2);
        assert!(report.contains("not on PATH"));
    }
}

#[cfg(test)]
mod review_tests {
    use super::*;
    use crate::daemon::{Review, ReviewState};
    fn task() -> TaskInfo {
        TaskInfo {
            id: "t1".into(),
            title: "Build".into(),
            status: "done".into(),
            workspace_status: crate::workspace_status::WorkspaceStatus::new("ready"),
            ..Default::default()
        }
    }
    fn review(state: ReviewState) -> Review {
        Review {
            visual: None,
            reviewer: "t2".into(),
            state,
            summary: Some("Critical issue\nMore details".into()),
            at_steps: 0,
            requested_at: 10,
            finished_at: Some(20),
            pin: Default::default(),
        }
    }
    #[test]
    fn completion_decision_covers_gate_states_and_reviewer_guests() {
        let mut task = task();
        assert_eq!(decision(&task, false), Some(Decision::Finished(None)));
        assert_eq!(decision(&task, true), None);
        for (state, finished) in [
            (ReviewState::Running, false),
            (ReviewState::Passed, true),
            (ReviewState::Changes, true),
            (ReviewState::Failed, true),
        ] {
            task.review = Some(review(state));
            if finished {
                assert_eq!(
                    decision(&task, true),
                    Some(Decision::Finished(Some("t1:t2:10".into())))
                );
            } else {
                assert!(decision(&task, true).is_none());
            }
            assert_eq!(decision(&task, false), Some(Decision::Finished(None)));
        }
        task.review_of = Some("other".into());
        assert!(decision(&task, true).is_none());
        assert!(decision(&task, false).is_none());
        task.activity_status = Some("waiting".into());
        task.workspace_status = crate::workspace_status::WorkspaceStatus::new("waiting");
        assert_eq!(decision(&task, true), Some(Decision::Attention("waiting")));
    }

    #[test]
    fn merge_repairs_preserve_the_current_work_review_notification() {
        let mut task = task();
        task.steps.push(crate::daemon::Step {
            status: "done".into(),
            ..Default::default()
        });
        let mut passed = review(ReviewState::Passed);
        passed.at_steps = 1;
        task.review = Some(passed);
        assert!(matches!(
            decision(&task, true),
            Some(Decision::Finished(Some(_)))
        ));
        task.steps.push(crate::daemon::Step {
            kind: "merge".into(),
            status: "done".into(),
            ..Default::default()
        });
        assert!(matches!(
            decision(&task, true),
            Some(Decision::Finished(Some(_)))
        ));
        task.steps.last_mut().unwrap().kind = "work".into();
        assert!(decision(&task, true).is_none());
    }

    #[test]
    fn task_policy_overrides_the_project_notification_gate() {
        let mut task = task();
        task.review_enabled = Some(false);
        assert!(matches!(
            decision(&task, true),
            Some(Decision::Finished(None))
        ));
        task.review_enabled = Some(true);
        assert_eq!(decision(&task, false), None);
    }
    #[test]
    fn review_notifications_fire_once_and_never_retroactively_or_for_old_steps() {
        let config = Notify {
            done: true,
            ..Default::default()
        };
        let mut notifications = Notifications::default();
        let mut task = task();
        task.status = "working".into();
        assert!(
            notifications
                .observe_with_review([&task].into_iter(), &config, true)
                .is_empty()
        );
        task.status = "done".into();
        assert!(
            notifications
                .observe_with_review([&task].into_iter(), &config, true)
                .is_empty()
        );
        task.review = Some(review(ReviewState::Running));
        assert!(
            notifications
                .observe_with_review([&task].into_iter(), &config, true)
                .is_empty()
        );
        task.review.as_mut().unwrap().state = ReviewState::Passed;
        assert_eq!(
            notifications.observe_with_review([&task].into_iter(), &config, true)[0].body,
            notification_body(&task)
        );
        assert!(
            notifications
                .observe_with_review([&task].into_iter(), &config, true)
                .is_empty()
        );
        task.activity_status = Some("waiting".into());
        task.workspace_status = crate::workspace_status::WorkspaceStatus::new("waiting");
        assert_eq!(
            notifications
                .observe_with_review([&task].into_iter(), &config, true)
                .len(),
            1
        );
        task.activity_status = None;
        task.workspace_status = crate::workspace_status::WorkspaceStatus::new("ready");
        assert!(
            notifications
                .observe_with_review([&task].into_iter(), &config, true)
                .is_empty()
        );
        task.review.as_mut().unwrap().requested_at = 30;
        task.review.as_mut().unwrap().state = ReviewState::Changes;
        assert_eq!(
            notifications
                .observe_with_review([&task].into_iter(), &config, true)
                .len(),
            1
        );
        task.steps.push(Default::default());
        assert!(
            notifications
                .observe_with_review([&task].into_iter(), &config, true)
                .is_empty()
        );
        let mut startup = Notifications::default();
        task.steps.clear();
        assert!(
            startup
                .observe_with_review([&task].into_iter(), &config, true)
                .is_empty()
        );
        assert!(
            startup
                .observe_with_review([&task].into_iter(), &config, true)
                .is_empty()
        );
        let mut disabled = Notifications::default();
        task.review = None;
        disabled.observe_with_review([&task].into_iter(), &config, true);
        task.review = Some(review(ReviewState::Failed));
        disabled.observe_with_review([&task].into_iter(), &Notify::default(), true);
        assert!(
            disabled
                .observe_with_review([&task].into_iter(), &config, true)
                .is_empty()
        );
    }
}

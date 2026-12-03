use super::{ApiError, ApiResult, App, ROOT, Shared, WORKING_WINDOW_MS, not_found};
use crate::model::{
    Agent, AgentState, ModuleView, Progress, StateView, TaskRecord, TaskStatus, TaskView, Totals,
    now_ms,
};
use crate::pty::Terminal;
use crate::specs;
use crate::specs::Spec;
use crate::{agents, monitor};
use axum::Json;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[cfg(test)]
fn task_phase(
    task: &TaskRecord,
    status: TaskStatus,
    enabled: bool,
    review: Option<&crate::review::Review>,
) -> &'static str {
    review_phase(task, status, enabled, crate::review::Human::Off, review)
}

fn review_phase(
    task: &TaskRecord,
    status: TaskStatus,
    review_enabled: bool,
    human: crate::review::Human,
    review: Option<&crate::review::Review>,
) -> &'static str {
    if task.settled {
        return "settled";
    }
    if super::stages::wait::waiting(task) {
        return "workspace_wait";
    }
    if task.plan.state == crate::model::PlanState::Pending {
        return "plan_pending";
    }
    if task.review_fix.active(review) {
        return "fixing";
    }
    let progress = task.progress();
    if !task.manual && task.review_of.is_none() && progress.total == 0 && status == TaskStatus::Idle
    {
        return "no_plan";
    }
    if progress.total == 0 || progress.done != progress.total {
        return status.as_str();
    }
    if task.review_of.is_some()
        || task.merge_of.is_some()
        || task.work_steps() <= task.plan.planning_steps
    {
        return "done";
    }
    use crate::review::ReviewState;
    let current = review.filter(|review| crate::review::current(task, review));
    if let Some(review) = current.filter(|review| review.reviewer == "you") {
        return if review.state == ReviewState::Passed {
            "done"
        } else {
            "changes"
        };
    }
    if human == crate::review::Human::InsteadOfAgent {
        return "awaiting_you";
    }
    if !review_enabled {
        return if human == crate::review::Human::AfterAgent {
            "awaiting_you"
        } else {
            "done"
        };
    }
    match current {
        Some(review) => match review.state {
            ReviewState::Running => "reviewing",
            ReviewState::Passed if human == crate::review::Human::AfterAgent => "awaiting_you",
            ReviewState::Passed => "done",
            ReviewState::Changes | ReviewState::Failed => "changes",
        },
        None if task.review_blocked.is_some() => "review_blocked",
        None => "reviewing",
    }
}

#[cfg(test)]
fn spec_views(specs: &[Spec], tasks: &[TaskRecord]) -> Vec<ModuleView> {
    spec_rows(
        specs,
        &tasks
            .iter()
            .map(|task| (task.id.as_str(), task.module.as_str(), task.progress()))
            .collect::<Vec<_>>(),
    )
}

fn spec_rows(specs: &[Spec], tasks: &[(&str, &str, Progress)]) -> Vec<ModuleView> {
    let mut nodes = Vec::new();
    let mut seen = HashSet::new();
    for spec in specs.iter().filter(|spec| spec.kind != "task-spec") {
        if seen.insert(spec.id.clone()) {
            nodes.push(ModuleView {
                id: spec.id.clone(),
                kind: Some(spec.kind.clone()),
                title: spec.title.clone(),
                parent: spec.parent.clone(),
                path: Some(spec.path.clone()),
                status: spec.status.clone(),
                progress: Progress::default(),
                task_ids: vec![],
            });
        }
    }
    let known = seen;
    let unknown: Vec<_> = tasks
        .iter()
        .filter(|task| !known.contains(task.1))
        .collect();
    if !unknown.is_empty() {
        let mut id = "__unassigned__".to_string();
        while known.contains(&id) {
            id.push('_');
        }
        nodes.push(ModuleView {
            id,
            kind: None,
            title: "Unassigned".into(),
            parent: None,
            path: None,
            status: None,
            progress: Progress::default(),
            task_ids: unknown.iter().map(|task| task.0.to_string()).collect(),
        });
    }
    for node in &mut nodes {
        if node.kind.is_some() {
            node.task_ids = tasks
                .iter()
                .filter(|task| task.1 == node.id)
                .map(|task| task.0.to_string())
                .collect();
        }
    }
    let parents: HashMap<_, _> = nodes
        .iter()
        .map(|node| (node.id.as_str(), node.parent.as_deref()))
        .collect();
    let mut rolled: HashMap<&str, Progress> = HashMap::new();
    for node in &nodes {
        let mut own = Progress::default();
        for task in tasks
            .iter()
            .filter(|task| node.task_ids.iter().any(|id| id == task.0))
        {
            own += task.2;
        }
        let mut seen = HashSet::new();
        let mut next = Some(node.id.as_str());
        while let Some(id) = next {
            if !seen.insert(id) {
                break;
            }
            *rolled.entry(id).or_default() += own;
            next = parents.get(id).copied().flatten();
        }
    }
    let progress: Vec<_> = nodes
        .iter()
        .map(|node| rolled.get(node.id.as_str()).copied().unwrap_or_default())
        .collect();
    for (node, progress) in nodes.iter_mut().zip(progress) {
        node.progress = progress;
    }
    nodes
}

impl App {
    /// Snapshot canonical statuses without building board, disk or process views.
    pub(super) fn lease_work(&self) -> Vec<(String, crate::workspace_status::WorkspaceStatus)> {
        let root = self.root.lock().unwrap().clone();
        let root = TaskRecord {
            id: ROOT.into(),
            manual: true,
            review_enabled: Some(false),
            agent: root.agent,
            run: root.run,
            dispatched_at: root.dispatched_at,
            branch: root.branch,
            worktree: Some(self.repo.clone()),
            ..Default::default()
        };
        let tasks = self.store.lock().unwrap().tasks.clone();
        let shells: HashSet<_> = std::iter::once(&root)
            .chain(tasks.iter())
            .filter(|task| task.agent == Some(Agent::Shell))
            .map(|task| task.id.as_str())
            .collect();
        std::iter::once(&root)
            .chain(tasks.iter())
            .map(|task| {
                let mut status = super::workspace_status::workspace_status(self, task);
                status
                    .agents
                    .retain(|agent| !shells.contains(agent.task.as_str()));
                if shells.contains(status.source_task.as_deref().unwrap_or(&task.id))
                    && !matches!(status.key.as_str(), "checking" | "merging" | "reviewing")
                {
                    status = Default::default();
                }
                (task.id.clone(), status)
            })
            .collect()
    }

    pub(super) fn phase(&self, task: &TaskRecord) -> &'static str {
        let term = self.term(&task.id);
        let review = self.review_view(task);
        review_phase(
            task,
            self.status(task, term.as_ref()),
            self.review_enabled(task),
            self.human_review(task),
            review.as_ref(),
        )
    }
    pub(super) fn run_agent(&self, id: &str) -> Option<Agent> {
        if id == ROOT {
            self.root.lock().unwrap().agent
        } else {
            self.task(id).ok().and_then(|task| task.agent)
        }
    }

    pub(super) fn adapter(&self, agent: Option<Agent>) -> Option<crate::adapters::Adapter> {
        agent.and_then(|agent| self.config.lock().unwrap().registry().ok()?.get(agent).ok())
    }

    pub(super) fn blocking_lines(
        &self,
        agent: Option<Agent>,
        lines: &[String],
    ) -> Option<crate::agent_screen::BlockedKind> {
        crate::agent_screen::blocking_adapter(self.adapter(agent).as_ref(), lines)
    }

    pub(super) fn busy_indicator(&self, agent: Option<Agent>, lines: &[String]) -> bool {
        monitor::busy_with(self.adapter(agent).as_ref(), lines)
    }

    pub(super) fn blocking_prompt(
        &self,
        id: &str,
        term: &Terminal,
    ) -> Option<crate::agent_screen::BlockedKind> {
        if let Some(record) = self.program_status_record(id, term) {
            return (record.state == crate::pty::program_status::State::Blocked
                && record.kind == Some(crate::pty::program_status::Kind::Permission)
                && self.codex_question(id).is_none())
            .then_some(crate::agent_screen::BlockedKind::Approval);
        }
        self.blocking_lines(self.run_agent(id), &term.observed_screen().lines)
    }

    pub(super) fn program_status_record(
        &self,
        id: &str,
        term: &Terminal,
    ) -> Option<crate::pty::program_status::Record> {
        use crate::pty::program_status::State;
        term.program_status_for(&self.run(id).ok()?)
            .into_iter()
            .max_by_key(|record| {
                let priority = match record.state {
                    State::Blocked => 5,
                    State::Error => 4,
                    State::Working => 3,
                    State::Done => 2,
                    State::Idle => 1,
                    State::Clear => 0,
                };
                (priority, record.received_at)
            })
    }

    pub(super) fn status(&self, task: &TaskRecord, term: Option<&Arc<Terminal>>) -> TaskStatus {
        let progress = task.progress();
        if task.settled {
            return if progress.done == progress.total {
                TaskStatus::Done
            } else {
                TaskStatus::Exited
            };
        }
        if task.starting_reason.is_some() {
            return TaskStatus::Starting;
        }
        if let Some(setup) = &task.setup {
            return if setup.running {
                TaskStatus::SettingUp
            } else {
                TaskStatus::SetupFailed
            };
        }
        if task.run.hibernated && task.run.session.is_some() {
            return TaskStatus::Hibernated;
        }
        let complete = progress.total > 0 && progress.done == progress.total;
        if task.dispatched_at.is_none() {
            return if complete {
                TaskStatus::Done
            } else {
                TaskStatus::Draft
            };
        }
        let live = self.live_status(&task.id, task.agent, term);
        if complete {
            // A finished task's agent can still ask the human something or hang;
            // those must not hide behind "done".
            return match live {
                TaskStatus::Waiting | TaskStatus::Stuck => live,
                _ => TaskStatus::Done,
            };
        }
        live
    }

    /// Current-run program reports take precedence over hooks and screen heuristics.
    pub(super) fn live_status(
        &self,
        id: &str,
        agent: Option<Agent>,
        term: Option<&Arc<Terminal>>,
    ) -> TaskStatus {
        self.live_status_at(id, agent, term, now_ms())
    }

    pub(super) fn live_status_at(
        &self,
        id: &str,
        agent: Option<Agent>,
        term: Option<&Arc<Terminal>>,
        now: u64,
    ) -> TaskStatus {
        if super::agent_errors::row(self, id).is_some() {
            return TaskStatus::Waiting;
        }
        if super::restore::resume_failure(self, id).is_some() {
            return TaskStatus::Waiting;
        }
        if self.starting.lock().unwrap().contains(id)
            && term.is_none_or(|term| term.exit_code().is_some())
        {
            return TaskStatus::Starting;
        }
        let Some(term) = term else {
            return TaskStatus::Exited;
        };
        if term.paused() {
            return TaskStatus::Hibernated;
        }
        if term.exit_code().is_some() {
            return TaskStatus::Exited;
        }
        let screen = term.observed_screen();
        if agent == Some(Agent::Codex)
            && crate::agent_message::MessageAdapter::new(Agent::Codex).is_some_and(|adapter| {
                adapter.queued_question_count(&screen).is_some()
                    || adapter.question_panel_draft(&screen).is_some()
            })
        {
            self.clear_idle_prompt(id);
            return TaskStatus::Waiting;
        }
        let at_prompt = agent
            .and_then(crate::agent_message::MessageAdapter::new)
            .is_some_and(|adapter| {
                adapter
                    .composer(&screen)
                    .is_some_and(|composer| composer.empty)
            });
        let lines = screen.lines;
        if let Some(record) = self.program_status_record(id, term) {
            self.clear_idle_prompt(id);
            use crate::pty::program_status::State;
            if agent == Some(Agent::Codex) {
                super::monitor::observe_session_progress(self, id, now);
                if self.codex_question(id).is_some() {
                    return TaskStatus::Waiting;
                }
            }
            let status = match record.state {
                State::Blocked => TaskStatus::Waiting,
                State::Idle => TaskStatus::Idle,
                State::Done => TaskStatus::Idle,
                State::Error => TaskStatus::Stuck,
                State::Working => {
                    let last = term
                        .last_output_at()
                        .unwrap_or(record.received_at)
                        .max(record.received_at);
                    if now.saturating_sub(last) >= WORKING_WINDOW_MS
                        && !self.busy_indicator(agent, &lines)
                    {
                        TaskStatus::Idle
                    } else {
                        TaskStatus::Working
                    }
                }
                State::Clear => unreachable!("clear removes records"),
            };
            return self.progress_status_at(id, status, now);
        }
        // Keep a pending turn's hook while a trust/approval dialog needs the human.
        let adapter = self.adapter(agent);
        if crate::agent_screen::asks_human(adapter.as_ref(), &lines) {
            self.clear_idle_prompt(id);
            return TaskStatus::Waiting;
        }
        let recovery = self.config.lock().unwrap().recovery.clone();
        let compacting = self.compacting.lock().unwrap().contains(id);
        let reported = self
            .agent_states
            .lock()
            .unwrap()
            .get_mut(id)
            .map(|reported| {
                if compacting || (reported.is_hook && (!recovery.rereview_on_idle || !at_prompt)) {
                    reported.idle_since = None;
                    return reported.state;
                }
                reported.reconcile_with(
                    adapter.as_ref(),
                    &lines,
                    term.last_output_at(),
                    now,
                    if reported.is_hook {
                        recovery.stale_working_after_s.saturating_mul(1_000)
                    } else {
                        WORKING_WINDOW_MS
                    },
                )
            });
        let busy = monitor::busy_with(adapter.as_ref(), &lines);
        let status = match reported {
            Some(AgentState::Waiting) => TaskStatus::Waiting,
            _ if busy => TaskStatus::Working,
            Some(AgentState::Working) => TaskStatus::Working,
            Some(AgentState::Idle) => TaskStatus::Idle,
            None => term.heuristic_status(now, WORKING_WINDOW_MS),
        };
        if agent == Some(Agent::Codex)
            && let Some(session) = self.run(id).ok().and_then(|run| run.session)
        {
            super::monitor::observe_session_progress(self, id, now);
            let questions = self.codex_questions.lock().unwrap();
            if let Some(question) = questions.cached_question(&session.id)
                && !busy
                && (status == TaskStatus::Idle
                    || (status == TaskStatus::Working
                        && question.lines().next().is_some_and(|title| {
                            let title: String =
                                title.chars().filter(|c| !c.is_whitespace()).collect();
                            let screen: String = lines
                                .iter()
                                .flat_map(|line| line.chars())
                                .filter(|c| !c.is_whitespace())
                                .collect();
                            !title.is_empty() && screen.contains(&title)
                        })))
            {
                return TaskStatus::Waiting;
            }
        }
        if agent == Some(Agent::Claude)
            && status == TaskStatus::Idle
            && !busy
            && self.claude_question(id, now).is_some()
        {
            return TaskStatus::Waiting;
        }
        self.progress_status_at(id, status, now)
    }

    /// The question that ends a Claude session's last turn, from the last
    /// assistant text of its transcript.
    fn claude_question(&self, id: &str, now: u64) -> Option<String> {
        let session = self.run(id).ok()?.session?;
        if session.agent != Agent::Claude {
            return None;
        }
        super::monitor::observe_session_progress(self, id, now);
        self.codex_questions
            .lock()
            .unwrap()
            .claude_question(&session.id, |path| {
                super::glance::claude_last_text(path)
                    .and_then(|(text, _)| crate::question_text::question(&text))
            })
    }

    fn clear_idle_prompt(&self, id: &str) {
        if let Some(hook) = self.agent_states.lock().unwrap().get_mut(id) {
            hook.idle_since = None;
        }
    }

    fn progress_status_at(&self, id: &str, status: TaskStatus, now: u64) -> TaskStatus {
        let last = self
            .activity
            .lock()
            .unwrap()
            .get(id)
            .and_then(|a| a.last_progress_at);
        if monitor::stuck(
            status,
            self.compacting.lock().unwrap().contains(id),
            last,
            now,
            self.config.lock().unwrap().stuck_after_min,
        ) {
            return TaskStatus::Stuck;
        }
        status
    }

    /// The question an agent's own record asks: Codex's queued, panel or
    /// closing question, or the question a finished Claude turn ends with.
    pub(super) fn codex_question(&self, id: &str) -> Option<String> {
        if let Some(count) = self.queued_codex_count(id) {
            return Some(self.queued_codex_question(id).map(|(question, _)| question.prompt)
                .unwrap_or_else(|| format!("Codex has {count} queued question(s). Shift+Left opens it to read and answer right away.")));
        }
        if self.run_agent(id) == Some(Agent::Codex)
            && let Some(term) = self.term(id)
            && let Some((question, _, _)) = crate::agent_message::MessageAdapter::new(Agent::Codex)?
                .question_panel_draft(&term.observed_screen())
        {
            return Some(question.prompt);
        }
        let session = self.run(id).ok()?.session?;
        match session.agent {
            Agent::Codex => self
                .codex_questions
                .lock()
                .unwrap()
                .cached_question(&session.id),
            Agent::Claude => {
                // A hook's Waiting is a permission or other prompt, not the
                // question the turn ended with.
                let ended = self
                    .agent_states
                    .lock()
                    .unwrap()
                    .get(id)
                    .is_none_or(|hook| hook.state == AgentState::Idle);
                ended.then(|| self.claude_question(id, now_ms())).flatten()
            }
            _ => None,
        }
    }

    /// Derives live peer metadata; callers must release the task-store guard first.
    pub(super) fn view(&self, task: &TaskRecord) -> TaskView {
        self.projected_view(task, true)
    }

    fn snapshot_tail(&self, id: &str, snapshot: &crate::snapshot::Snapshot) -> Vec<String> {
        use sha2::{Digest, Sha256};
        let mut digest = Sha256::new();
        digest.update(snapshot.cols.to_le_bytes());
        digest.update(snapshot.rows.to_le_bytes());
        digest.update(&snapshot.screen);
        if let Some(model) = &snapshot.model {
            digest.update(model);
        }
        let key: [u8; 32] = digest.finalize().into();
        if let Some((cached_key, lines)) = self.snapshot_tails.lock().unwrap().get(id)
            && *cached_key == key
        {
            return lines.clone();
        }
        let lines = snapshot.lines(3);
        self.snapshot_tails
            .lock()
            .unwrap()
            .insert(id.to_owned(), (key, lines.clone()));
        lines
    }

    fn cached_snapshot_tail(&self, id: &str, settled: bool) -> (bool, Option<Vec<String>>) {
        let snapshots = self.snapshots.lock().unwrap();
        if let Some(snapshot) = snapshots.get(id) {
            let lines = self.snapshot_tail(id, snapshot);
            return (true, Some(lines));
        }
        drop(snapshots);
        if settled
            && let Some(snapshot) = super::archive::snapshot(&self.dot, id).ok().flatten()
        {
            let lines = self.snapshot_tail(id, &snapshot);
            return (true, Some(lines));
        }
        (false, None)
    }

    pub(super) fn projected_view(&self, task: &TaskRecord, detail: bool) -> TaskView {
        let term = self.term(&task.id);
        let needs_snapshot_lines = detail && task.run.hibernated && !task.run.paused;
        let (saved_screen, snapshot_lines) = if needs_snapshot_lines {
            self.cached_snapshot_tail(&task.id, task.settled)
        } else {
            let mut saved = self.snapshots.lock().unwrap().contains_key(&task.id);
            if !saved && detail && task.settled {
                saved = super::archive::snapshot(&self.dot, &task.id)
                    .ok()
                    .flatten()
                    .is_some();
            }
            (saved, None)
        };
        let status = self.status(task, term.as_ref());
        let review = self.review_view(task);
        let phase = self.phase(task);
        let same_round = |saved: &crate::review::Review, current: &crate::review::Review| {
            saved.reviewer == current.reviewer && saved.requested_at == current.requested_at
        };
        let mut review_history = task.review_history.clone();
        let mut seen_rounds = HashSet::new();
        review_history
            .retain(|round| seen_rounds.insert((round.reviewer.clone(), round.requested_at)));
        if detail {
            // Reports concatenate history and current review; show each round once.
            review_history.retain(|saved| {
                review
                    .as_ref()
                    .is_none_or(|current| !same_round(saved, current))
            });
        }
        let (input_state, input_task_ids) = super::spec_inputs::view(self, task);
        let mut view = TaskView {
            spec_id: (!task.spec_inputs.id.is_empty()).then(|| task.spec_inputs.id.clone()),
            input_state,
            input_task_ids,
            can_review: self.has_git() && task.human_review_error().is_none(),
            unseen: false,
            attention_id: None,
            last_seen_at: None,
            attention_since: None,
            need_id: None,
            need_since: None,
            module_scope: None,
            label: task.label.clone(),
            workspace_status: super::workspace_status::workspace_status(self, task),
            review_history: review_history
                .into_iter()
                .map(crate::review::Review::for_view)
                .collect(),
            stage: task.stage.clone().map(|mut stage| {
                if stage.queued {
                    stage.reason = super::stages::dependency_reason(self, &stage).or(stage.reason);
                }
                stage
            }),
            plan: super::plans::plan_view(task),
            review_fix: task.review_fix.clone(),
            detail,
            review_blocked: task
                .review_fix
                .reason(task.review.as_ref())
                .or_else(|| task.review_blocked.clone()),
            spec_file: task.spec_file.clone(),
            spec: task.spec.clone(),
            acceptance: if detail {
                task.acceptance
                    .iter()
                    .map(|ac| crate::model::AcceptanceView {
                        id: ac.id.clone(),
                        text: ac.text.clone(),
                        ruling: review
                            .as_ref()
                            .and_then(|review| {
                                review.criteria.iter().find(|ruling| ruling.id == ac.id)
                            })
                            .cloned(),
                    })
                    .collect()
            } else {
                Vec::new()
            },
            merge: task.merge.clone().map(|mut record| {
                if record.queued && !record.held {
                    let mut blockers = super::merges::readiness(self, task, true);
                    blockers.extend(record.blockers);
                    blockers.sort();
                    blockers.dedup();
                    record.blockers = blockers;
                    record.reason =
                        super::merges::reason(self, task, &record.blockers).or(record.reason);
                }
                record
            }),
            review_enabled: self.review_enabled(task),
            controlling: if detail {
                self.cua.controlling(&task.id)
            } else {
                None
            },
            cleanup: task.cleanup.clone(),
            setup_error: task.setup.as_ref().and_then(|setup| setup.error.clone()),
            paused: task.run.paused,
            saved_screen,
            review: if detail {
                review.map(crate::review::Review::for_view)
            } else {
                None
            },
            review_of: task.review_of.clone(),
            process: if detail {
                self.process(term.as_ref())
            } else {
                None
            },
            shared_daemon: task.agent == Some(Agent::Codex),
            activity_status: if !detail {
                TaskStatus::Exited
            } else if task.starting_reason.is_some() {
                TaskStatus::Starting
            } else if task.setup.is_some() {
                status
            } else {
                self.live_status(&task.id, task.agent, term.as_ref())
            },
            session: task.run.session.clone(),
            last_progress_at: task.run.last_progress_at,
            id: task.id.clone(),
            title: task.title.clone(),
            chat_title: term
                .as_ref()
                .and_then(|term| term.chat_title_for(&self.run(&task.id).ok()?)),
            module: task.module.clone(),

            prompt: if detail {
                task.prompt.clone()
            } else {
                String::new()
            },
            manual: task.manual,
            agent: task.agent,
            profile: task.profile.clone(),
            approval: task.approval,
            compacting: self.compacting.lock().unwrap().contains(&task.id),
            steps: if detail {
                task.steps.clone()
            } else {
                Vec::new()
            },
            settled: task.settled,
            settled_at: task.settled_at,
            workspace: task.workspace.clone(),
            owns: task.owns.clone(),
            starting_reason: task.starting_reason.clone(),
            warnings: task.warnings.clone(),
            shares: task.shares.clone(),
            status,
            phase: phase.into(),
            progress: task.progress(),
            worktree: task.worktree.clone(),
            branch: task.branch.clone(),
            created_at: task.created_at,
            dispatched_at: task.dispatched_at,
            lead: task.lead.clone(),
            last_output_at: term.as_ref().and_then(|t| t.last_output_at()),
            exit_code: if !detail {
                task.exit_code
            } else if self.starting.lock().unwrap().contains(&task.id) {
                None
            } else {
                term.as_ref().and_then(|t| t.exit_code()).or(task.exit_code)
            },
            diff: self
                .diffs
                .lock()
                .unwrap()
                .get(&task.id)
                .copied()
                .or_else(|| {
                    task.report_git.as_ref().map(|facts| {
                        if task.owns.is_empty() {
                            return facts.diff;
                        }
                        let files: Vec<_> = facts
                            .files
                            .iter()
                            .filter(|file| crate::path_ownership::allowed(task, &file.path))
                            .cloned()
                            .collect();
                        crate::git::stat_of(&files)
                    })
                }),
            worktree_bytes: super::worktree_size::bytes(self, task),
            has_terminal: task.setup.is_none()
                && (term.is_some()
                    || saved_screen
                    || self.starting.lock().unwrap().contains(&task.id)),
            last_lines: if !detail {
                Vec::new()
            } else if let Some(reason) = &task.starting_reason {
                vec![reason.clone()]
            } else if task.setup.is_some() {
                task.worktree
                    .as_ref()
                    .map(|path| crate::worktree_setup::log_tail(path))
                    .unwrap_or_default()
            } else if task.run.hibernated && !task.run.paused {
                snapshot_lines.unwrap_or_default()
            } else {
                term.map(|t| t.observed_tail(3)).unwrap_or_default()
            },
            shells: if detail {
                self.shell_views(&task.id)
            } else {
                Vec::new()
            },
        };
        self.attach_need(&mut view);
        view
    }

    pub(super) fn root_view(&self, progress: Progress) -> TaskView {
        let record = {
            let root = self.root.lock().unwrap();
            TaskRecord {
                id: ROOT.into(),
                manual: true,
                review_enabled: Some(false),
                agent: root.agent,
                run: root.run.clone(),
                dispatched_at: root.dispatched_at,
                branch: root.branch.clone(),
                worktree: Some(self.repo.clone()),
                ..Default::default()
            }
        };
        let workspace_status = super::workspace_status::workspace_status(self, &record);
        let root = self.root.lock().unwrap().clone();
        let term = self.term(ROOT);
        let (saved_screen, snapshot_lines) = if root.run.hibernated && !root.run.paused {
            self.cached_snapshot_tail(ROOT, false)
        } else {
            (self.snapshots.lock().unwrap().contains_key(ROOT), None)
        };
        let status = if root.run.hibernated && root.run.session.is_some() {
            TaskStatus::Hibernated
        } else {
            match root.dispatched_at {
                None => TaskStatus::Draft,
                Some(_) => self.live_status(ROOT, root.agent, term.as_ref()),
            }
        };
        let mut view = TaskView {
            spec_id: None,
            input_state: Default::default(),
            input_task_ids: Vec::new(),
            can_review: false,
            unseen: false,
            attention_id: None,
            last_seen_at: None,
            attention_since: None,
            need_id: None,
            need_since: None,
            label: None,
            workspace_status,
            review_history: Vec::new(),
            stage: None,
            plan: Default::default(),
            review_fix: Default::default(),
            detail: true,
            review_blocked: None,
            spec_file: None,
            spec: None,
            acceptance: Vec::new(),
            merge: None,
            review_enabled: false,
            controlling: self.cua.controlling(ROOT),
            cleanup: None,
            setup_error: None,
            paused: root.run.paused,
            saved_screen,
            review: None,
            review_of: None,
            process: self.process(term.as_ref()),
            shared_daemon: root.agent == Some(Agent::Codex),
            activity_status: self.live_status(ROOT, root.agent, term.as_ref()),
            session: root.run.session.clone(),
            last_progress_at: root.run.last_progress_at,
            id: ROOT.into(),
            title: "Default".into(),
            chat_title: term
                .as_ref()
                .and_then(|term| term.chat_title_for(&root.run)),
            module: String::new(),
            module_scope: None,

            prompt: String::new(),
            manual: false,
            agent: root.agent,
            profile: root.profile.clone(),
            approval: root.approval,
            compacting: self.compacting.lock().unwrap().contains(ROOT),
            steps: Vec::new(),
            settled: false,
            settled_at: None,
            workspace: None,
            owns: Vec::new(),
            starting_reason: None,
            warnings: Vec::new(),
            shares: Vec::new(),
            status,
            phase: status.as_str().into(),
            progress,
            worktree: Some(self.repo.clone()),
            branch: if self.has_git() {
                root.branch.clone()
            } else {
                None
            },
            created_at: 0,
            dispatched_at: root.dispatched_at,
            lead: None,
            last_output_at: term.as_ref().and_then(|t| t.last_output_at()),
            exit_code: if self.starting.lock().unwrap().contains(ROOT) {
                None
            } else {
                term.as_ref().and_then(|t| t.exit_code())
            },
            diff: self.diffs.lock().unwrap().get(ROOT).copied(),
            worktree_bytes: None,
            has_terminal: term.is_some()
                || saved_screen
                || self.starting.lock().unwrap().contains(ROOT),
            last_lines: if root.run.hibernated && !root.run.paused {
                snapshot_lines.unwrap_or_default()
            } else {
                term.map(|t| t.observed_tail(3)).unwrap_or_default()
            },
            shells: self.shell_views(ROOT),
        };
        self.attach_need(&mut view);
        view
    }

    fn attach_need(&self, view: &mut TaskView) {
        if view.settled {
            return;
        }
        if let Some(need) = super::machine::remote::state::need("", self, "", view, &None) {
            view.need_id = need["need_id"].as_str().map(str::to_owned);
            view.need_since = need["since"].as_u64();
        }
        super::attention::attach(self, view);
    }

    pub(super) fn project_summary(&self) -> (String, usize, &'static str) {
        crate::pty::Host::observing(|| {
            let name = {
                let specs = self.specs.lock().unwrap();
                specs
                    .iter()
                    .find(|s| s.kind == "goal-and-requirements")
                    .map(|s| s.title.clone())
                    .unwrap_or_else(|| {
                        self.repo
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default()
                    })
            };
            let is_working = |compacting: bool, status: TaskStatus, activity: TaskStatus| {
                compacting
                    || matches!(
                        status,
                        TaskStatus::Working
                            | TaskStatus::Waiting
                            | TaskStatus::Starting
                            | TaskStatus::Stuck
                    )
                    || matches!(
                        activity,
                        TaskStatus::Working
                            | TaskStatus::Waiting
                            | TaskStatus::Starting
                            | TaskStatus::Stuck
                    )
            };
            let is_waiting = |status: TaskStatus, activity: TaskStatus| {
                matches!(status, TaskStatus::Waiting | TaskStatus::Stuck)
                    || matches!(activity, TaskStatus::Waiting | TaskStatus::Stuck)
            };
            let mut busy = 0usize;
            let mut needs_you = false;
            let root = self.root.lock().unwrap().clone();
            if root.agent != Some(Agent::Shell) && !root.run.paused && !root.run.hibernated {
                let term = self.term(ROOT);
                let activity = self.live_status(ROOT, root.agent, term.as_ref());
                let status = match root.dispatched_at {
                    None => TaskStatus::Draft,
                    Some(_) => activity,
                };
                let compacting = self.compacting.lock().unwrap().contains(ROOT);
                if is_working(compacting, status, activity) {
                    busy += 1;
                    needs_you |= is_waiting(status, activity);
                }
            }
            let active: Vec<TaskRecord> = self
                .store
                .lock()
                .unwrap()
                .tasks
                .iter()
                .filter(|task| {
                    !task.settled
                        && task.agent != Some(Agent::Shell)
                        && !task.run.paused
                        && !task.run.hibernated
                })
                .cloned()
                .collect();
            for task in &active {
                let term = self.term(&task.id);
                let status = self.status(task, term.as_ref());
                let activity = if task.starting_reason.is_some() {
                    TaskStatus::Starting
                } else if task.setup.is_some() {
                    status
                } else {
                    self.live_status(&task.id, task.agent, term.as_ref())
                };
                let compacting = self.compacting.lock().unwrap().contains(&task.id);
                if is_working(compacting, status, activity) {
                    busy += 1;
                    needs_you |= is_waiting(status, activity);
                }
            }
            self.busy_agents
                .store(busy, std::sync::atomic::Ordering::Relaxed);
            let state = if needs_you {
                "needs_you"
            } else if busy == 0 {
                "open"
            } else {
                "working"
            };
            (name, busy, state)
        })
    }

    pub(super) fn state_view(&self) -> StateView {
        crate::pty::Host::observing(|| self.state_view_observed())
    }

    fn state_view_observed(&self) -> StateView {
        let records = self.store.lock().unwrap().tasks.clone();
        let mut tasks: Vec<_> = records
            .iter()
            .map(|t| self.projected_view(t, !t.settled))
            .collect();
        let ids: HashSet<_> = tasks.iter().map(|task| task.id.clone()).collect();
        if let Ok(archived) = super::archive::summaries(self) {
            tasks.extend(archived.into_iter().filter(|task| !ids.contains(&task.id)));
        }
        for task in tasks.iter_mut().filter(|task| task.settled) {
            task.compact_settled();
        }
        let mut state = self.state_view_records(&records, tasks);
        state.archive_bad_rows = super::archive::bad_rows(&self.dot);
        state
    }

    pub(super) fn live_state_view(&self, records: &[TaskRecord]) -> StateView {
        crate::pty::Host::observing(|| {
            let tasks = records
                .iter()
                .map(|task| self.projected_view(task, true))
                .collect();
            self.state_view_records(records, tasks)
        })
    }

    fn state_view_records(&self, records: &[TaskRecord], mut tasks: Vec<TaskView>) -> StateView {
        let specs = self.specs.lock().unwrap().clone();
        tasks.sort_by_key(|task| {
            task.id
                .strip_prefix('t')
                .and_then(|id| id.parse::<u64>().ok())
                .unwrap_or(u64::MAX)
        });
        let modules = spec_rows(
            &specs,
            &tasks
                .iter()
                .map(|task| (task.id.as_str(), task.module.as_str(), task.progress))
                .collect::<Vec<_>>(),
        );

        let mut progress = Progress::default();
        for t in &tasks {
            progress += t.progress;
        }
        let name = specs
            .iter()
            .find(|s| s.kind == "goal-and-requirements")
            .map(|s| s.title.clone())
            .unwrap_or_else(|| {
                self.repo
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            });
        let config = self.config.lock().unwrap().clone();
        let root = self.root_view(progress);
        let mut totals = Totals::default();
        for task in std::iter::once(&root)
            .chain(&tasks)
            .filter(|task| !task.settled)
        {
            totals.agents_running +=
                usize::from(self.term(&task.id).is_some_and(|t| t.pid().is_some()));
            totals.waiting += usize::from(task.activity_status == TaskStatus::Waiting);
            totals.stuck += usize::from(task.activity_status == TaskStatus::Stuck);
            totals.hibernated += usize::from(task.status == TaskStatus::Hibernated);
        }
        // Peers read this count instead of rebuilding these views.
        let busy = std::iter::once(&root)
            .chain(&tasks)
            .filter(|task| !task.settled && task.agent != Some(Agent::Shell))
            .filter(|task| super::restore::busy_view(self, task))
            .count();
        self.busy_agents
            .store(busy, std::sync::atomic::Ordering::Relaxed);
        let disk_free_bytes = super::worktree_size::observe(self, &config, &records, &tasks);
        StateView {
            archive_bad_rows: 0,
            checks: crate::check_slots::Pool::project(&self.dot)
                .latest()
                .unwrap_or_default(),
            agents: config
                .registry()
                .map(|registry| registry.choices(&agents::agent_path(&self.exe)))
                .unwrap_or_default(),
            memory: self
                .memory
                .lock()
                .unwrap()
                .notes
                .values()
                .cloned()
                .collect(),
            run_command: config.workspaces.run.clone(),
            open_files: self.open_files.lock().unwrap().clone(),
            config_errors: config.layers.errors.clone(),
            permission_required_at: self.cua.permission_required_at(),
            cua_captures: self.cua.capture_requests(),
            cua_points: self.cua.action_points(),
            capture_backend: self.cua.capture_backend().map(str::to_owned),
            build_id: Some(crate::build_id::BUILD_ID.into()),
            server_busy_agents: self.machine_busy_agents(),
            git: self.has_git(),
            has_commits: self.has_commits.load(std::sync::atomic::Ordering::Relaxed),
            totals,
            disk_free_bytes,
            repo: self.repo.clone(),
            name,
            progress,
            modules,
            tasks,
            root,
        }
    }
}

#[derive(Default)]
pub(super) struct BoardCache {
    revision: Option<u64>,
    settled_revision: Option<u64>,
    archive: Option<Arc<Vec<TaskView>>>,
    active: Vec<TaskRecord>,
    live_settled: Vec<TaskView>,
    settled: Vec<TaskView>,
    rows: Vec<(String, bytes::Bytes)>,
    layout_key: Vec<u8>,
    modules: Vec<u8>,
    progress: Progress,
    disk_free_bytes: Option<u64>,
    content_key: Option<[u8; 32]>,
    body: bytes::Bytes,
    etag: String,
    #[cfg(test)]
    settled_builds: usize,
    #[cfg(test)]
    settled_clones: usize,
    #[cfg(test)]
    settled_serializations: usize,
}

impl App {
    pub(super) fn active_records(&self) -> Vec<TaskRecord> {
        let mut cache = self.board_cache.lock().unwrap();
        self.refresh_board_records(&mut cache);
        cache.active.clone()
    }

    fn refresh_board_records(&self, cache: &mut BoardCache) {
        let store = self.store.lock().unwrap();
        let revision = self
            .board_revision
            .load(std::sync::atomic::Ordering::Acquire);
        if cache.revision == Some(revision) {
            return;
        }
        cache.active = store
            .tasks
            .iter()
            .filter(|task| !task.settled)
            .cloned()
            .collect();
        let settled_revision = self
            .settled_revision
            .load(std::sync::atomic::Ordering::Acquire);
        let changed = cache.settled_revision != Some(settled_revision);
        let settled: Vec<_> = if changed {
            store
                .tasks
                .iter()
                .filter(|task| task.settled)
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        drop(store);
        if changed {
            #[cfg(test)]
            {
                cache.settled_clones += settled.len();
            }
            cache.live_settled = settled
                .iter()
                .map(|task| {
                    let mut view = self.projected_view(task, false);
                    view.compact_settled();
                    view
                })
                .collect();
            cache.settled_revision = Some(settled_revision);
            cache.archive = None;
        }
        cache.revision = Some(revision);
    }

    fn conditional_state(
        &self,
        headers: &axum::http::HeaderMap,
    ) -> Result<axum::response::Response, ApiError> {
        use axum::http::{StatusCode, header};
        use axum::response::IntoResponse;
        use sha2::{Digest, Sha256};
        let mut cache = self.board_cache.lock().unwrap();
        self.refresh_board_records(&mut cache);
        let archived = super::archive::summary_rows(self).map_err(ApiError::from)?;
        let changed = cache
            .archive
            .as_ref()
            .is_none_or(|old| !Arc::ptr_eq(old, &archived));
        if changed {
            let ids: HashSet<_> = cache
                .active
                .iter()
                .map(|task| task.id.as_str())
                .chain(cache.live_settled.iter().map(|task| task.id.as_str()))
                .collect();
            let mut rows = cache.live_settled.clone();
            rows.extend(
                archived
                    .iter()
                    .filter(|task| !ids.contains(task.id.as_str()))
                    .cloned(),
            );
            for row in &mut rows {
                row.compact_settled();
            }
            cache.rows = rows
                .iter()
                .map(|task| {
                    let state = crate::model::state_task_value(task)?;
                    Ok((
                        task.id.clone(),
                        bytes::Bytes::from(serde_json::to_vec(&state)?),
                    ))
                })
                .collect::<Result<_, serde_json::Error>>()
                .map_err(anyhow::Error::from)?;
            cache.settled = rows;
            cache.archive = Some(archived);
            cache.layout_key.clear();
            cache.content_key = None;
            #[cfg(test)]
            {
                cache.settled_builds += 1;
                cache.settled_serializations += cache.rows.len();
            }
        }
        let mut state = self.live_state_view(&cache.active);
        state.archive_bad_rows = super::archive::bad_rows(&self.dot);
        let layout_key = serde_json::to_vec(&state.modules).map_err(anyhow::Error::from)?;
        if cache.layout_key != layout_key || changed {
            let specs = self.specs.lock().unwrap();
            let meta: Vec<_> = cache
                .settled
                .iter()
                .chain(&state.tasks)
                .map(|task| (task.id.as_str(), task.module.as_str(), task.progress))
                .collect();
            cache.modules =
                serde_json::to_vec(&spec_rows(&specs, &meta)).map_err(anyhow::Error::from)?;
            let mut progress = Progress::default();
            for task in cache.settled.iter().chain(&state.tasks) {
                progress += task.progress;
            }
            cache.progress = progress;
            cache.layout_key = layout_key;
        }
        state.progress = cache.progress;
        state.root.progress = cache.progress;
        let disk_free_bytes = state.disk_free_bytes;
        state.disk_free_bytes = None;
        let mut value = serde_json::to_value(StateResponse {
            state,
            board_write_error: self.board_write_error(),
            update: super::machine::update::observation(self),
        })
        .map_err(anyhow::Error::from)?;
        let object = value.as_object_mut().unwrap();
        object.remove("modules");
        object.remove("disk_free_bytes");
        let mut tasks = object.remove("tasks").unwrap().as_array().unwrap().clone();
        for task in tasks.iter_mut().chain(object.get_mut("root")) {
            task.as_object_mut().unwrap().remove("process");
            if let Some(shells) = task["shells"].as_array_mut() {
                for shell in shells {
                    shell.as_object_mut().unwrap().remove("process");
                    let term = shell["id"].as_str().and_then(|id| self.shell_term(id));
                    let status = term.as_ref().map_or("exited", |term| {
                        if term.closed_when_idle() {
                            "closed_when_idle"
                        } else if term.transport_error().is_some() {
                            "lost_control"
                        } else if term.exit_code().is_some() {
                            "exited"
                        } else {
                            "running"
                        }
                    });
                    shell["terminal_status"] = status.into();
                }
            }
        }
        let dynamic = serde_json::to_vec(&value).map_err(anyhow::Error::from)?;
        let active = serde_json::to_vec(&tasks).map_err(anyhow::Error::from)?;
        let mut digest = Sha256::new();
        digest.update(&dynamic);
        digest.update(&active);
        digest.update(&cache.modules);
        let key: [u8; 32] = digest.finalize().into();
        if cache.content_key != Some(key) {
            let mut body = dynamic;
            body.pop();
            cache.disk_free_bytes = disk_free_bytes;
            body.extend_from_slice(b",\"disk_free_bytes\":");
            body.extend_from_slice(
                &serde_json::to_vec(&cache.disk_free_bytes).map_err(anyhow::Error::from)?,
            );
            body.extend_from_slice(b",\"modules\":");
            body.extend_from_slice(&cache.modules);
            body.extend_from_slice(b",\"tasks\":[");
            let mut rows: Vec<_> = cache
                .rows
                .iter()
                .map(|(id, row)| (id.as_str(), row.clone()))
                .collect();
            let live_rows: Vec<_> = tasks
                .iter()
                .map(|task| {
                    (
                        task["id"].as_str().unwrap(),
                        bytes::Bytes::from(serde_json::to_vec(task).unwrap()),
                    )
                })
                .collect();
            rows.extend(live_rows.iter().map(|(id, row)| (*id, row.clone())));
            rows.sort_by_key(|(id, _)| {
                id.strip_prefix('t')
                    .and_then(|id| id.parse::<u64>().ok())
                    .unwrap_or(u64::MAX)
            });
            for (index, (_, row)) in rows.iter().enumerate() {
                if index > 0 {
                    body.push(b',');
                }
                body.extend_from_slice(row);
            }
            body.extend_from_slice(b"]}");
            cache.etag = format!("\"{:x}\"", Sha256::digest(&body));
            cache.body = body.into();
            cache.content_key = Some(key);
        }
        let matched = headers.get_all(header::IF_NONE_MATCH).iter().any(|value| {
            value.to_str().is_ok_and(|value| {
                value.split(',').any(|tag| {
                    let tag = tag.trim().strip_prefix("W/").unwrap_or(tag.trim());
                    tag == cache.etag || tag == "*"
                })
            })
        });
        let mut response = if matched {
            StatusCode::NOT_MODIFIED.into_response()
        } else {
            (
                [(header::CONTENT_TYPE, "application/json")],
                cache.body.clone(),
            )
                .into_response()
        };
        response
            .headers_mut()
            .insert(header::ETAG, cache.etag.parse().unwrap());
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, "private, no-cache".parse().unwrap());
        Ok(response)
    }
}

pub(super) async fn get_state_conditional(
    State(app): State<Shared>,
    headers: axum::http::HeaderMap,
) -> Result<axum::response::Response, ApiError> {
    tokio::task::spawn_blocking(move || {
        app.reload_config();
        app.conditional_state(&headers)
    })
    .await
    .map_err(|error| ApiError::from(anyhow::anyhow!("state view failed: {error}")))?
}

#[derive(serde::Serialize)]
pub(super) struct StateResponse {
    #[serde(flatten)]
    state: StateView,
    board_write_error: Option<String>,
    update: super::machine::update::Observation,
}

impl std::ops::Deref for StateResponse {
    type Target = StateView;
    fn deref(&self) -> &Self::Target {
        &self.state
    }
}

pub(super) async fn get_state(State(app): State<Shared>) -> ApiResult<StateResponse> {
    tokio::task::spawn_blocking(move || {
        app.reload_config();
        let state = app.state_view();
        Json(StateResponse {
            state,
            board_write_error: app.board_write_error(),
            update: super::machine::update::observation(&app),
        })
    })
    .await
    .map_err(|error| anyhow::anyhow!("state view failed: {error}").into())
}

pub(super) async fn get_task(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<TaskView> {
    let (view_app, view_id) = (app.clone(), id.clone());
    let mut view = tokio::task::spawn_blocking(move || task_view(&view_app, &view_id))
        .await
        .map_err(|error| ApiError::from(anyhow::anyhow!("task detail failed: {error}")))??;
    if id != ROOT {
        view.module_scope =
            crate::review::module_scope::for_task(&app.repo, &app.task(&id)?).await?;
    }
    Ok(Json(view))
}

pub(super) async fn get_spec(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<specs::Document> {
    let spec = app
        .specs
        .lock()
        .unwrap()
        .iter()
        .find(|spec| spec.id == id && spec.kind != "task-spec")
        .cloned()
        .ok_or_else(|| not_found("spec"))?;
    let repo = app.repo.clone();
    let document = tokio::task::spawn_blocking(move || specs::read(&repo, &spec))
        .await
        .map_err(|error| ApiError(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .map_err(|error| ApiError(StatusCode::BAD_REQUEST, format!("{error:#}")))?;
    if document.kind == "task-spec" {
        return Err(not_found("spec"));
    }
    Ok(Json(document))
}

pub(super) async fn get_task_spec(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<specs::TaskDocument> {
    let task = app.task(&id)?;
    let path = task.spec_file.ok_or_else(|| not_found("task spec"))?;
    let path = task
        .spec_archive
        .iter()
        .find(|entry| entry.from == path)
        .map(|entry| entry.to.clone())
        .unwrap_or(path);
    tokio::task::spawn_blocking(move || {
        specs::read_task_document(&app.repo, &path)
            .map(Json)
            .map_err(task_spec_error)
    })
    .await
    .map_err(|error| ApiError::from(anyhow::anyhow!("task spec read failed: {error}")))?
}

pub(super) fn task_spec_error(error: anyhow::Error) -> ApiError {
    if error.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    }) {
        not_found("task spec")
    } else {
        ApiError(StatusCode::BAD_REQUEST, format!("{error:#}"))
    }
}

pub(super) fn task_view(app: &App, id: &str) -> std::result::Result<TaskView, ApiError> {
    if id == ROOT {
        Ok(app.root_view(app.overall()))
    } else {
        Ok(app.view(&app.task(id)?))
    }
}

#[cfg(test)]
mod tests {
    use super::task_phase;
    #[test]
    fn state_reports_this_build_and_old_states_have_no_build() {
        let state = super::super::test_support::app().state_view();
        assert_eq!(state.build_id.as_deref(), Some(crate::build_id::BUILD_ID));
        let mut json = serde_json::to_value(state).unwrap();
        json.as_object_mut().unwrap().remove("build_id");
        let old: crate::model::StateView = serde_json::from_value(json).unwrap();
        assert!(old.build_id.is_none());
    }
    use super::super::ROOT;
    use super::super::shells::ShellSession;
    use super::{get_spec, spec_views};
    use crate::model::{Agent, AgentState, Step, StepStatus, TaskRecord, TaskStatus, now_ms};
    use crate::monitor;
    use crate::process_metrics;
    use crate::specs::Spec;
    use axum::extract::{Path as UrlPath, State};
    use axum::http::StatusCode;
    use std::sync::Arc;

    use super::super::test_support::{app, task, test_terminal};

    #[test]
    fn human_review_eligibility_uses_the_verdict_gate_even_with_review_off() {
        let app = app();
        let mut task = task();
        task.add_step("Build".into(), None);
        assert!(!app.view(&task).can_review);
        task.steps[0].status = StepStatus::Done;
        assert!(app.view(&task).can_review);
        task.review_of = Some("worker".into());
        assert!(!app.view(&task).can_review);
        task.review_of = None;
        task.merge_of = Some("worker".into());
        assert!(!app.view(&task).can_review);
        task.merge_of = None;
        task.settled = true;
        assert!(!app.view(&task).can_review);
        assert!(!app.state_view().root.can_review);
    }

    #[tokio::test]
    async fn osc_status_overrides_screens_hooks_and_obeys_run_identity() {
        let app = app();
        let mut task = task();
        task.agent = Some(Agent::Claude);
        task.dispatched_at = Some(1);
        task.run.started_at = Some(1);
        task.run.session = Some(crate::model::Session {
            agent: Agent::Claude,
            id: "first".into(),
        });
        app.store.lock().unwrap().tasks.push(task.clone());
        let term = test_terminal().await;
        term.bind_program_run(&task.run);
        app.agent_states.lock().unwrap().insert(
            task.id.clone(),
            monitor::HookState::new(AgentState::Waiting, now_ms()),
        );
        for (state, expected) in [
            ("idle", TaskStatus::Idle),
            ("working", TaskStatus::Working),
            ("blocked:kind=question", TaskStatus::Waiting),
            ("blocked:kind=auth", TaskStatus::Waiting),
            ("blocked:kind=permission", TaskStatus::Waiting),
            ("done", TaskStatus::Idle),
            ("error", TaskStatus::Stuck),
        ] {
            term.fixture_output(
                format!("\x1b[2J\x1b[HWorking (esc to interrupt)\x1b]7501;state={state}\x07")
                    .as_bytes(),
            );
            assert_eq!(
                app.live_status(&task.id, task.agent, Some(&term)),
                expected,
                "{state}"
            );
            assert_eq!(
                app.blocking_prompt(&task.id, &term),
                if state.contains("permission") {
                    Some(crate::agent_screen::BlockedKind::Approval)
                } else {
                    None
                }
            );
        }
        term.fixture_output(
            b"\x1b]7501;state=idle\x07\x1b]7501;state=blocked:kind=question:id=worker\x07",
        );
        assert_eq!(
            app.live_status(&task.id, task.agent, Some(&term)),
            TaskStatus::Waiting,
            "blocked child wins over idle root"
        );
        term.fixture_output(b"\x1b]7501;state=clear:id=worker\x07");
        assert_eq!(
            app.live_status(&task.id, task.agent, Some(&term)),
            TaskStatus::Idle
        );
        app.store.lock().unwrap().tasks[0]
            .run
            .session
            .as_mut()
            .unwrap()
            .id = "second".into();
        term.bind_known_session(&app.run(&task.id).unwrap()).unwrap();
        assert!(
            app.program_status_record(&task.id, &term).is_none(),
            "session change drops old records"
        );
        term.fixture_output(b"\x1b]7501;state=blocked:kind=auth\x07");
        assert_eq!(
            app.live_status(&task.id, task.agent, Some(&term)),
            TaskStatus::Waiting
        );
        app.store.lock().unwrap().tasks[0].run.started_at = Some(now_ms() + 1);
        assert!(
            app.program_status_record(&task.id, &term).is_none(),
            "old PTY cannot speak for a new run"
        );
        term.kill_and_wait().await;
        assert_eq!(
            app.live_status(&task.id, task.agent, Some(&term)),
            TaskStatus::Exited
        );
    }

    #[tokio::test]
    async fn agent_chat_titles_reach_state_only_as_a_short_label_of_the_current_run() {
        let app = app();
        let mut task = task();
        task.agent = Some(Agent::Claude);
        task.dispatched_at = Some(1);
        task.run.started_at = Some(1);
        app.store.lock().unwrap().tasks.push(task.clone());
        let term = test_terminal().await;
        app.terms
            .lock()
            .unwrap()
            .insert(task.id.clone(), term.clone());
        let state = serde_json::to_value(app.state_view()).unwrap();
        assert!(state["tasks"][0].get("chat_title").is_none(), "untitled");
        term.fixture_output("\x1b]0;\u{2733} Fix lease expiry\x07".as_bytes());
        let state = serde_json::to_value(app.state_view()).unwrap();
        assert_eq!(state["tasks"][0]["chat_title"], "Fix lease expiry");
        assert_eq!(
            state["tasks"][0]["title"], "Workspace",
            "the task title stays"
        );
        assert!(state["root"].get("chat_title").is_none());
        app.store.lock().unwrap().tasks[0].run.started_at = Some(now_ms() + 1);
        let state = serde_json::to_value(app.state_view()).unwrap();
        assert!(
            state["tasks"][0].get("chat_title").is_none(),
            "a new run resets the title"
        );
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn osc_done_keeps_task_completion_in_steps() {
        let app = app();
        let mut task = task();
        task.agent = Some(Agent::Codex);
        task.review_enabled = Some(false);
        task.dispatched_at = Some(1);
        task.run.started_at = Some(1);
        task.run.session = Some(crate::model::Session {
            agent: Agent::Codex,
            id: "osc-done".into(),
        });
        task.add_step("Verify".into(), None);
        app.store.lock().unwrap().tasks.push(task.clone());
        let term = test_terminal().await;
        term.bind_program_run(&task.run);
        app.terms
            .lock()
            .unwrap()
            .insert(task.id.clone(), term.clone());
        for step_status in [
            StepStatus::Pending,
            StepStatus::InProgress,
            StepStatus::Done,
        ] {
            task.steps[0].status = step_status;
            app.store.lock().unwrap().tasks[0] = task.clone();
            for (state, live) in [
                ("done", TaskStatus::Idle),
                ("blocked:kind=question", TaskStatus::Waiting),
                ("error", TaskStatus::Stuck),
            ] {
                term.fixture_output(format!("\x1b]7501;state={state}:app=codex\x07").as_bytes());
                assert_eq!(
                    app.live_status(&task.id, task.agent, Some(&term)),
                    live,
                    "{step_status:?}, {state}"
                );
                let expected = if step_status == StepStatus::Done && live == TaskStatus::Idle {
                    TaskStatus::Done
                } else {
                    live
                };
                let view = app.view(&task);
                assert_eq!(view.status, expected, "{step_status:?}, {state}");
                assert_eq!(
                    view.workspace_status.key,
                    expected.as_str(),
                    "{step_status:?}, {state}"
                );
                assert_ne!(view.workspace_status.key, "draft");
            }
        }
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn osc_working_keeps_quiet_and_stuck_detection() {
        let app = app();
        let mut task = task();
        task.agent = Some(Agent::Claude);
        app.store.lock().unwrap().tasks.push(task.clone());
        let term = test_terminal().await;
        term.fixture_output(b"quiet\x1b]7501;state=working\x07");
        let at = term.last_output_at().unwrap();
        assert_eq!(
            app.live_status_at(
                &task.id,
                task.agent,
                Some(&term),
                at + super::WORKING_WINDOW_MS
            ),
            TaskStatus::Idle
        );
        term.fixture_output(b"\x1b[2J\x1b[HWorking (esc to interrupt)\x1b]7501;state=working\x07");
        app.activity
            .lock()
            .unwrap()
            .entry(task.id.clone())
            .or_default()
            .progress(at);
        app.config.lock().unwrap().stuck_after_min = 1;
        assert_eq!(
            app.live_status_at(&task.id, task.agent, Some(&term), at + 60_000),
            TaskStatus::Stuck
        );
        term.fixture_output(b"\x1b]7501;state=done\x07");
        assert_eq!(
            app.live_status_at(&task.id, task.agent, Some(&term), at + 60_000),
            TaskStatus::Idle,
            "a finished turn is idle even after the stuck timeout"
        );
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn dialog_region_fixtures_keep_status_and_detail_in_agreement() {
        for fixture in crate::agent_screen::tests::fixtures() {
            let app = app();
            let mut task = task();
            task.agent = Some(fixture.agent);
            app.store.lock().unwrap().tasks.push(task);
            let text = fixture.lines().join("\r\n");
            let term = crate::pty::Terminal::spawn_hosted(
                crate::pty::Spawn {
                    program: "/bin/sh",
                    args: &[
                        "-c".into(),
                        "printf '%s' \"$1\"; exec sleep 30".into(),
                        "fixture".into(),
                        text.clone(),
                    ],
                    cwd: std::path::Path::new("/"),
                    env: &[("PATH".into(), "/usr/bin:/bin".into())],
                    cols: 160,
                    rows: 100,
                },
                |_| {},
            )
            .unwrap();
            crate::test_wait::timeout(async {
                while term.lines(100).join("\n").trim_end() != text.replace("\r\n", "\n").trim_end()
                {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            let at = term.last_output_at().unwrap();
            let status = app.live_status_at("t1", Some(fixture.agent), Some(&term), at + 5_000);
            let detail = app.blocking_prompt("t1", &term);
            term.kill_and_wait().await;
            assert_eq!(
                status,
                if fixture.blocked.is_some() {
                    TaskStatus::Waiting
                } else if fixture.busy {
                    TaskStatus::Working
                } else {
                    TaskStatus::Idle
                },
                "{}",
                fixture.file
            );
            assert_eq!(detail, fixture.blocked, "{}", fixture.file);
        }
    }

    #[tokio::test]
    async fn codex_question_survives_redraws_and_busy_until_a_log_reply_or_turn() {
        use crate::daemon::WORKING_WINDOW_MS;
        use crate::model::Session;
        use crate::pty::Terminal;
        use crate::workspace_status::Need;
        use std::io::Write;
        let app = app();
        let home = app.repo.join("home");
        let logs = home.join(".codex/sessions/2026/10/31");
        std::fs::create_dir_all(&logs).unwrap();
        let path = logs.join("rollout-fixture-session.jsonl");
        let fixture = include_str!("../../tests/data/codex_0166_questions/typed.jsonl");
        let lines: Vec<_> = fixture.lines().collect();
        std::fs::write(&path, lines[..5].join("\n") + "\n").unwrap();
        *app.codex_questions.lock().unwrap() =
            crate::codex_questions::Cache::with_home(home.clone());
        let mut task = task();
        task.agent = Some(Agent::Codex);
        task.review_enabled = Some(false);
        task.dispatched_at = Some(1);
        task.run.session = Some(Session {
            agent: Agent::Codex,
            id: "session".into(),
        });
        task.add_step("Verify".into(), None);
        task.steps[0].status = StepStatus::InProgress;
        app.store.lock().unwrap().tasks.push(task.clone());
        let term = Terminal::spawn_hosted(
            crate::pty::Spawn {
                program: "/bin/sh",
                args: &[
                    "-c".into(),
                    "stty -echo; printf ready; while IFS= read -r line; do printf '\\033[2J\\033[H%b' \"$line\"; done".into(),
                ],
                cwd: std::path::Path::new("/"),
                env: &[("PATH".into(), "/usr/bin:/bin".into())],
                cols: 91,
                rows: 27,
            },
            |_| {},
        )
        .unwrap();
        async fn screen(term: &Terminal, text: &str) {
            term.write(format!("{}\n", text.replace('\n', "\\r\\n")).as_bytes())
                .unwrap();
            crate::test_wait::timeout(async {
                while term.lines(27).join("\n") != text {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
        }
        screen(&term, "ready").await;
        app.terms
            .lock()
            .unwrap()
            .insert(task.id.clone(), term.clone());
        let hook = |state| {
            app.agent_states
                .lock()
                .unwrap()
                .insert(task.id.clone(), monitor::HookState::new(state, now_ms()));
        };
        hook(AgentState::Idle);
        assert_eq!(
            app.view(&task).status,
            TaskStatus::Idle,
            "mid-turn question is not waiting"
        );
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        writeln!(file, "{}", lines[5]).unwrap();
        let view = app.view(&task);
        let prompt = "Which verification should I run?\n- Run focused tests\n- Run full checks";
        assert_eq!(view.status, TaskStatus::Waiting);
        assert_eq!(view.workspace_status.key, "waiting");
        assert_eq!(view.workspace_status.detail, prompt);
        for state in ["done", "working", "error", "blocked:kind=permission"] {
            term.fixture_output(
                format!("\x1b]7501;state={state}:msg=T1NDIHByb21wdA==\x07").as_bytes(),
            );
            let current = app.view(&task);
            assert_eq!(
                current.status,
                TaskStatus::Waiting,
                "Codex log question wins over {state}"
            );
            assert_eq!(current.workspace_status.detail, prompt);
        }
        term.fixture_output(b"\x1b]7501;state=clear\x07");
        let axum::Json(report) =
            super::super::workspaces::get_report(State(app.clone()), UrlPath(task.id.clone()))
                .await
                .unwrap();
        assert_eq!(report.agents[0].workspace_status.detail, prompt);
        assert_eq!(report.agents[0].status, TaskStatus::Waiting);
        let snapshot = super::super::terminals::screen_for(&app, &task.id, 40, 0).unwrap();
        assert_eq!(
            serde_json::to_value(snapshot).unwrap()["needs"]["prompt"],
            prompt
        );
        assert_eq!(
            view.workspace_status.needs,
            Some(Need::Reply {
                prompt: prompt.into()
            })
        );
        assert_eq!(
            view.workspace_status.agents[0].needs,
            view.workspace_status.needs
        );
        {
            let mut root = app.root.lock().unwrap();
            root.agent = task.agent;
            root.run.session = task.run.session.clone();
            root.dispatched_at = Some(1);
        }
        app.terms
            .lock()
            .unwrap()
            .insert(super::ROOT.into(), term.clone());
        app.agent_states.lock().unwrap().insert(
            super::ROOT.into(),
            monitor::HookState::new(AgentState::Idle, now_ms()),
        );
        assert_eq!(
            app.root_view(Default::default()).workspace_status.detail,
            prompt
        );
        *app.codex_questions.lock().unwrap() = crate::codex_questions::Cache::with_home(home);
        assert_eq!(
            app.view(&task).workspace_status.detail,
            prompt,
            "restart derives the need again"
        );
        app.agent_states.lock().unwrap().remove(&task.id);
        for tick in ["1s", "2s"] {
            screen(&term, &format!("Which verification should I run?\n{tick}")).await;
            assert_eq!(
                term.heuristic_status(now_ms(), WORKING_WINDOW_MS),
                TaskStatus::Working
            );
            let view = app.view(&task);
            assert_eq!(
                view.status,
                TaskStatus::Waiting,
                "question survives a redraw"
            );
            assert_eq!(view.workspace_status.detail, prompt);
            assert_eq!(
                view.workspace_status.needs,
                Some(Need::Reply {
                    prompt: prompt.into()
                })
            );
        }
        screen(&term, "Which verification\nshould I run?").await;
        assert_eq!(
            app.view(&task).status,
            TaskStatus::Waiting,
            "wrapped title still matches"
        );
        screen(
            &term,
            "Which verification should I run?\nWorking (esc to interrupt)",
        )
        .await;
        let busy = app.view(&task);
        assert_eq!(busy.status, TaskStatus::Working);
        assert!(
            busy.workspace_status.needs.is_none(),
            "busy hides the question"
        );
        screen(&term, "ready").await;
        hook(AgentState::Idle);
        assert_eq!(
            app.view(&task).workspace_status.needs,
            Some(Need::Reply {
                prompt: prompt.into()
            }),
            "idle restores the same question without new log bytes"
        );
        // The selected-option path is also a role:user message; it need not start a new turn.
        writeln!(file, "{}", lines[7]).unwrap();
        assert_eq!(app.view(&task).status, TaskStatus::Idle);
        assert!(app.view(&task).workspace_status.needs.is_none());
        screen(&term, "Which verification should I run?").await;
        assert_eq!(
            app.view(&task).status,
            TaskStatus::Idle,
            "old screen text cannot revive an answered question"
        );
        writeln!(file, "{}", lines[..6].join("\n")).unwrap();
        assert_eq!(app.view(&task).status, TaskStatus::Waiting);
        writeln!(file, "{}", lines[6]).unwrap();
        assert_eq!(app.view(&task).status, TaskStatus::Idle);
        assert!(app.view(&task).workspace_status.needs.is_none());
        term.kill_and_wait().await;
    }

    #[test]
    fn phase_covers_progress_policy_verdict_and_stale_rounds() {
        use crate::review::{Review, ReviewState};
        let mut task = task();
        task.steps.push(Step::new("1".into(), "Build".into()));
        for done in [false, true] {
            task.steps[0].status = if done {
                StepStatus::Done
            } else {
                StepStatus::Pending
            };
            for enabled in [false, true] {
                for state in [
                    None,
                    Some(ReviewState::Running),
                    Some(ReviewState::Passed),
                    Some(ReviewState::Changes),
                    Some(ReviewState::Failed),
                ] {
                    for stale in [false, true] {
                        let review = state.map(|state| Review {
                            criteria: Vec::new(),
                            visual: None,
                            reviewer: "t2".into(),
                            state,
                            summary: None,
                            at_steps: if stale { 0 } else { 1 },
                            requested_at: 1,
                            finished_at: None,
                            pin: Default::default(),
                        });
                        for status in [
                            TaskStatus::Draft,
                            TaskStatus::SettingUp,
                            TaskStatus::SetupFailed,
                            TaskStatus::Starting,
                            TaskStatus::Working,
                            TaskStatus::Waiting,
                            TaskStatus::Idle,
                            TaskStatus::Exited,
                            TaskStatus::Hibernated,
                            TaskStatus::Stuck,
                        ] {
                            let expected = if !done {
                                status.as_str()
                            } else if !enabled {
                                "done"
                            } else if stale {
                                "reviewing"
                            } else {
                                match state {
                                    Some(ReviewState::Passed) => "done",
                                    Some(ReviewState::Changes | ReviewState::Failed) => "changes",
                                    _ => "reviewing",
                                }
                            };
                            assert_eq!(
                                super::task_phase(&task, status, enabled, review.as_ref()),
                                expected,
                                "done={done}, enabled={enabled}, state={state:?}, stale={stale}, status={status:?}"
                            );
                        }
                    }
                }
            }
        }
        task.review_of = Some("t0".into());
        assert_eq!(
            super::task_phase(&task, TaskStatus::Done, true, None),
            "done"
        );
        task.settled = true;
        assert_eq!(
            super::task_phase(&task, TaskStatus::Done, true, None),
            "settled"
        );
        task.settled = false;
        task.steps.clear();
        assert_eq!(
            super::task_phase(&task, TaskStatus::Idle, true, None),
            "idle"
        );
    }

    #[test]
    fn human_modes_and_summary_projections_share_the_daemon_phase() {
        use crate::review::{Human, Review, ReviewState};
        let app = app();
        let mut task = task();
        task.add_step("Build".into(), None);
        task.steps[0].status = StepStatus::Done;
        task.review_enabled = Some(true);
        for (human, pending, passed) in [
            (Human::Off, "reviewing", "done"),
            (Human::AfterAgent, "reviewing", "awaiting_you"),
            (Human::InsteadOfAgent, "awaiting_you", "awaiting_you"),
        ] {
            app.config.lock().unwrap().review.human = human;
            task.review = None;
            assert_eq!(app.view(&task).phase, pending);
            task.review = Some(Review {
                reviewer: "r1".into(),
                state: ReviewState::Passed,
                at_steps: 1,
                requested_at: 1,
                finished_at: Some(2),
                pin: Default::default(),
                summary: Some("Pass".into()),
                criteria: Vec::new(),
                visual: None,
            });
            assert_eq!(app.view(&task).phase, passed);
            assert_eq!(app.projected_view(&task, false).phase, passed);
            task.review.as_mut().unwrap().reviewer = "you".into();
            assert_eq!(app.view(&task).phase, "done");
            task.review.as_mut().unwrap().state = ReviewState::Changes;
            assert_eq!(app.view(&task).phase, "changes");
            assert_eq!(app.projected_view(&task, false).phase, "changes");
        }
    }

    #[test]
    fn task_views_publish_review_phase_without_changing_process_status() {
        let app = app();
        app.config.lock().unwrap().review.enabled = true;
        let mut task = task();
        let mut step = Step::new("1".into(), "Build".into());
        step.status = StepStatus::Done;
        task.steps.push(step);
        let view = app.view(&task);
        assert_eq!(view.status, TaskStatus::Done);
        assert_eq!(serde_json::to_value(view).unwrap()["phase"], "reviewing");
        assert_eq!(app.root_view(Default::default()).phase, "draft");
        task.review_blocked = Some("worktree has uncommitted changes".into());
        let view = app.view(&task);
        assert_eq!(view.phase, "review_blocked");
        assert_eq!(view.review_blocked, task.review_blocked);
    }

    #[test]
    fn idle_automatic_task_without_steps_needs_a_plan() {
        let mut task = task();
        assert_eq!(task_phase(&task, TaskStatus::Idle, false, None), "no_plan");
        assert_eq!(
            task_phase(&task, TaskStatus::Working, false, None),
            "working"
        );
        task.manual = true;
        assert_eq!(task_phase(&task, TaskStatus::Idle, false, None), "idle");
    }

    #[test]
    fn task_views_keep_plan_approval_and_review_fix_progress_together() {
        let app = app();
        let mut task = task();
        task.plan.required = true;
        task.plan.state = crate::model::PlanState::Pending;
        task.review_fix.rounds = 1;
        task.review_fix.limit = 2;
        let view = app.view(&task);
        assert_eq!(view.phase, "plan_pending");
        assert!(view.plan.required);
        assert_eq!(view.review_fix.rounds, 1);

        task.plan.state = crate::model::PlanState::Approved;
        task.review_fix.sent_for = Some("r1".into());
        task.review = Some(crate::review::Review {
            criteria: Vec::new(),
            visual: None,
            reviewer: "r1".into(),
            state: crate::review::ReviewState::Changes,
            summary: Some("Fix the race".into()),
            at_steps: 0,
            requested_at: 1,
            finished_at: Some(2),
            pin: Default::default(),
        });
        let view = app.view(&task);
        assert_eq!(view.phase, "fixing");
        let value = serde_json::to_value(view).unwrap();
        assert_eq!(value["plan"]["state"], "approved");
        assert_eq!(value["review_fix"]["rounds"], 1);
        let mut legacy = serde_json::to_value(task).unwrap();
        legacy.as_object_mut().unwrap().remove("plan");
        legacy.as_object_mut().unwrap().remove("review_fix");
        let legacy: TaskRecord = serde_json::from_value(legacy).unwrap();
        assert!(!legacy.plan.required);
        assert_eq!(legacy.review_fix.rounds, 0);
    }

    #[tokio::test]
    async fn busy_screen_overrides_idle_hooks_but_keeps_waiting() {
        use crate::pty::{Spawn, Terminal};
        use std::path::Path;
        use std::time::Duration;
        for (screen, busy, dialog) in [
            ("Working (6m 20s • esc to interrupt)", true, false),
            ("Ready for input", false, false),
            (
                "Working (6m 20s • esc to interrupt)\nDo you trust this folder?",
                true,
                true,
            ),
        ] {
            let app = app();
            let term = Terminal::spawn_hosted(
                Spawn {
                    program: "/bin/sh",
                    args: &[
                        "-c".into(),
                        "printf '%s\\n' \"$1\"; exec sleep 30".into(),
                        "fixture".into(),
                        screen.into(),
                    ],
                    cwd: Path::new("/"),
                    env: &[("PATH".into(), "/usr/bin:/bin".into())],
                    cols: 91,
                    rows: 27,
                },
                |_| {},
            )
            .unwrap();
            let last_line = screen.lines().last().unwrap();
            crate::test_wait::timeout(async {
                while !term.tail(16).iter().any(|line| line.contains(last_line)) {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            let at = term.last_output_at().unwrap();
            for agent in [Agent::Claude, Agent::Codex, Agent::Smith] {
                for hook in [None, Some(AgentState::Idle), Some(AgentState::Waiting)] {
                    app.agent_states.lock().unwrap().clear();
                    if let Some(hook) = hook {
                        app.agent_states
                            .lock()
                            .unwrap()
                            .insert("t1".into(), monitor::HookState::new(hook, at));
                    }
                    assert_eq!(
                        app.live_status_at("t1", Some(agent), Some(&term), at + 5_000),
                        if dialog || hook == Some(AgentState::Waiting) {
                            TaskStatus::Waiting
                        } else if busy {
                            TaskStatus::Working
                        } else {
                            TaskStatus::Idle
                        },
                        "{agent:?} {hook:?}: {screen}"
                    );
                }
            }
            term.kill_and_wait().await;
        }
    }

    fn graph_spec(id: &str, kind: &str, parent: Option<&str>) -> Spec {
        Spec {
            id: id.into(),
            kind: kind.into(),
            title: id.into(),
            parent: parent.map(str::to_owned),
            status: Some("draft".into()),
            depends_on: vec![],
            paths: vec![],
            path: format!("{id}.md"),
        }
    }

    #[test]
    fn spec_graph_keeps_architecture_and_rolls_steps_through_every_ancestor() {
        let specs = vec![
            graph_spec("goal", "goal-and-requirements", None),
            graph_spec("arch", "architecture-design", Some("goal")),
            graph_spec("module", "module-design", Some("arch")),
            graph_spec("sub", "submodule-design", Some("module")),
            graph_spec("working-doc", "task-spec", Some("module")),
        ];
        let tasks: Vec<_> = [
            ("t1", "module", 2, 1),
            ("t2", "sub", 1, 1),
            ("t3", "arch", 1, 1),
            ("t4", "goal", 1, 0),
            ("t5", "unknown", 1, 0),
            ("t6", "working-doc", 1, 0),
        ]
        .into_iter()
        .map(|(id, module, total, done)| TaskRecord {
            id: id.into(),
            module: module.into(),
            steps: (0..total)
                .map(|index| {
                    let mut step = Step::new(index.to_string(), "Check".into());
                    if index < done {
                        step.status = StepStatus::Done;
                    }
                    step
                })
                .collect(),
            ..Default::default()
        })
        .collect();
        let nodes = spec_views(&specs, &tasks);
        assert_eq!(nodes.len(), 5);
        for (id, parent, done, total) in [
            ("goal", None, 3, 5),
            ("arch", Some("goal"), 3, 4),
            ("module", Some("arch"), 2, 3),
            ("sub", Some("module"), 1, 1),
        ] {
            let node = nodes.iter().find(|node| node.id == id).unwrap();
            assert_eq!(node.parent.as_deref(), parent);
            assert_eq!((node.progress.done, node.progress.total), (done, total));
            assert!(node.kind.is_some() && node.path.is_some() && node.status.is_some());
        }
        let unassigned = nodes.iter().find(|node| node.kind.is_none()).unwrap();
        assert_eq!(unassigned.title, "Unassigned");
        assert_eq!(unassigned.task_ids, ["t5", "t6"]);
        assert_eq!(unassigned.progress.total, 2);
        assert_eq!(nodes[1].task_ids, ["t3"]);
        assert!(!nodes.iter().any(|node| node.id == "working-doc"));
    }

    #[test]
    fn unassigned_ids_do_not_shadow_real_specs_and_parent_cycles_are_bounded() {
        let specs = vec![
            graph_spec("__unassigned__", "module-design", Some("a")),
            graph_spec("a", "architecture-design", Some("__unassigned__")),
        ];
        let mut task = task();
        task.module = "__unassigned__".into();
        task.steps = vec![Step::new("1".into(), "Check".into())];
        let mut unknown = task.clone();
        unknown.id = "t2".into();
        unknown.module = "missing".into();
        let nodes = spec_views(&specs, &[task, unknown]);
        assert_eq!(nodes[0].progress.total, 1);
        assert_eq!(nodes[1].progress.total, 1);
        assert_eq!(nodes[2].id, "__unassigned___");
        assert_eq!(nodes[2].task_ids, ["t2"]);
    }

    #[tokio::test]
    async fn spec_body_endpoint_uses_main_checkout_and_refuses_escaped_paths() {
        let mut app = app();
        let root = std::env::temp_dir().join(format!(
            "treadle-spec-endpoint-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        Arc::get_mut(&mut app).unwrap().repo = root.clone();
        std::fs::write(root.join("arch.md"), "---\nid: arch\ntype: architecture-design\ntitle: Current architecture\nstatus: active\nparent: goal\n---\n\n# Boundaries\nMain checkout text.\n").unwrap();
        app.specs
            .lock()
            .unwrap()
            .push(graph_spec("arch", "architecture-design", Some("goal")));
        let body = get_spec(State(app.clone()), UrlPath("arch".into()))
            .await
            .ok()
            .unwrap()
            .0;
        assert_eq!(body.title, "Current architecture");
        assert_eq!(body.kind, "architecture-design");
        assert_eq!(body.status.as_deref(), Some("active"));
        assert_eq!(body.body, "# Boundaries\nMain checkout text.\n");
        assert_eq!(
            get_spec(State(app.clone()), UrlPath("missing".into()))
                .await
                .err()
                .unwrap()
                .0,
            StatusCode::NOT_FOUND
        );
        app.specs.lock().unwrap()[0].path = "../outside.md".into();
        let error = get_spec(State(app.clone()), UrlPath("arch".into()))
            .await
            .err()
            .unwrap();
        assert_eq!(error.0, StatusCode::BAD_REQUEST);
        assert!(error.1.contains("outside the repo"));
        app.specs.lock().unwrap()[0].kind = "task-spec".into();
        assert_eq!(
            get_spec(State(app.clone()), UrlPath("arch".into()))
                .await
                .err()
                .unwrap()
                .0,
            StatusCode::NOT_FOUND
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn free_task_labels_share_one_readable_unassigned_group() {
        let mut first = task();
        let mut second = task();
        second.id = "t2".into();
        second.module = "missing".into();
        first.module = "manual".into();
        let nodes = spec_views(&[], &[first, second]);
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].title, "Unassigned");
        assert!(nodes[0].path.is_none());
        assert_eq!(nodes[0].task_ids, ["t1", "t2"]);
    }

    #[test]
    fn settled_status_depends_only_on_unfinished_steps() {
        let app = app();
        let mut task = task();
        assert_eq!(app.status(&task, None), TaskStatus::Draft);

        task.settled = true;
        assert_eq!(app.status(&task, None), TaskStatus::Done);
        task.add_step("First step".into(), None);
        assert_eq!(app.status(&task, None), TaskStatus::Exited);
        task.steps[0].status = StepStatus::InProgress;
        assert_eq!(app.status(&task, None), TaskStatus::Exited);
        task.steps[0].status = StepStatus::Done;
        assert_eq!(app.status(&task, None), TaskStatus::Done);
        task.add_step("Second step".into(), None);
        assert_eq!(app.status(&task, None), TaskStatus::Exited);

        task.settled = false;
        assert_eq!(app.status(&task, None), TaskStatus::Draft);
        task.dispatched_at = Some(1);
        assert_eq!(app.status(&task, None), TaskStatus::Exited);
        task.steps[1].status = StepStatus::Done;
        assert_eq!(app.status(&task, None), TaskStatus::Done);
    }

    #[tokio::test]
    async fn metrics_views_include_root_and_shells_and_clear_exited_processes() {
        let app = app();
        let agent = test_terminal().await;
        let root = test_terminal().await;
        let shell = test_terminal().await;
        let mut task = task();
        task.agent = Some(Agent::Codex);
        task.dispatched_at = Some(1);
        app.store.lock().unwrap().tasks.push(task);
        app.terms
            .lock()
            .unwrap()
            .extend([("t1".into(), agent.clone()), (ROOT.into(), root.clone())]);
        app.root.lock().unwrap().dispatched_at = Some(1);
        {
            let mut shells = app.shells.lock().unwrap();
            let (view, number) = shells.allocate("t1", app.repo.clone());
            shells.live.insert(
                view.id.clone(),
                ShellSession {
                    shell: view,
                    number,
                    term: shell.clone(),
                },
            );
        }
        *app.processes.lock().unwrap() = process_metrics::Table::parse(&format!(
            "{} 1 1024 1\n4000000001 {} 2048 2\n{} 1 4096 3\n{} 1 8192 4",
            agent.pid().unwrap(),
            agent.pid().unwrap(),
            root.pid().unwrap(),
            shell.pid().unwrap()
        ));
        let state = app.state_view();
        assert_eq!(state.tasks[0].process.unwrap().rss_mb, 3.);
        assert!(state.tasks[0].shared_daemon);
        assert_eq!(state.root.process.unwrap().rss_mb, 4.);
        assert_eq!(state.tasks[0].shells[0].process.unwrap().rss_mb, 8.);
        assert!(
            serde_json::to_value(&state.totals)
                .unwrap()
                .get("rss_mb")
                .is_none()
        );
        assert_eq!(state.totals.agents_running, 2);
        agent.kill_and_wait().await;
        root.kill_and_wait().await;
        shell.kill_and_wait().await;
        let state = app.state_view();
        assert!(state.tasks[0].process.is_none());
        assert!(state.root.process.is_none());
        assert_eq!(state.totals.agents_running, 0);
    }

    #[tokio::test]
    async fn live_views_distinguish_stuck_compacting_and_waiting() {
        let app = app();
        let mut task = task();
        task.dispatched_at = Some(1);
        let term = test_terminal().await;
        app.terms.lock().unwrap().insert("t1".into(), term.clone());
        app.agent_states.lock().unwrap().insert(
            "t1".into(),
            monitor::HookState::new(AgentState::Working, now_ms()),
        );
        assert_eq!(app.view(&task).status, TaskStatus::Working);
        app.config.lock().unwrap().stuck_after_min = 1;
        app.activity
            .lock()
            .unwrap()
            .entry("t1".into())
            .or_default()
            .progress(now_ms().saturating_sub(60_001));
        assert_eq!(app.view(&task).status, TaskStatus::Stuck);
        app.compacting.lock().unwrap().insert("t1".into());
        assert_eq!(app.view(&task).status, TaskStatus::Working);
        app.agent_states.lock().unwrap().insert(
            "t1".into(),
            monitor::HookState::new(AgentState::Waiting, now_ms()),
        );
        assert_eq!(app.view(&task).status, TaskStatus::Waiting);
        term.kill_and_wait().await;
    }
}

#[cfg(test)]
mod merge_review_phase_tests {
    use super::*;

    #[tokio::test]
    async fn state_etag_changes_for_write_failure_and_recovery() {
        use axum::http::{HeaderMap, header};
        let app = app();
        let first = app.conditional_state(&HeaderMap::new()).unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(header::IF_NONE_MATCH, first.headers()[header::ETAG].clone());

        app.board_write_error.lock().unwrap().insert(
            app.state_file.clone(),
            "Failed to save state.json: injected write failure".into(),
        );
        let failed = app.conditional_state(&headers).unwrap();
        assert_eq!(failed.status(), StatusCode::OK);
        headers.insert(
            header::IF_NONE_MATCH,
            failed.headers()[header::ETAG].clone(),
        );
        let body = axum::body::to_bytes(failed.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            value["board_write_error"],
            "Failed to save state.json: injected write failure"
        );
        assert_eq!(
            app.conditional_state(&headers).unwrap().status(),
            StatusCode::NOT_MODIFIED
        );

        app.board_write_error.lock().unwrap().clear();
        let recovered = app.conditional_state(&headers).unwrap();
        assert_eq!(recovered.status(), StatusCode::OK);
        let body = axum::body::to_bytes(recovered.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(value["board_write_error"].is_null());
    }

    #[test]
    fn live_mutations_reuse_settled_rows_but_settled_edits_invalidate_them() {
        let app = app();
        let mut settled = task();
        settled.settled = true;
        let mut live = task();
        live.id = "t2".into();
        app.store.lock().unwrap().tasks.extend([settled, live]);
        let first = app
            .conditional_state(&axum::http::HeaderMap::new())
            .unwrap();
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            axum::http::header::IF_NONE_MATCH,
            first.headers()[axum::http::header::ETAG].clone(),
        );
        let builds = app.board_cache.lock().unwrap().settled_builds;
        app.with_run("t2", |run| run.peak_rss_mb = 42.).unwrap();
        assert_eq!(
            app.conditional_state(&headers).unwrap().status(),
            StatusCode::NOT_MODIFIED
        );
        assert_eq!(app.board_cache.lock().unwrap().settled_builds, builds);
        app.with_task("t2", |task| {
            task.title = "Live edit".into();
            Ok(())
        })
        .unwrap();
        assert_eq!(
            app.conditional_state(&headers).unwrap().status(),
            StatusCode::OK
        );
        assert_eq!(app.board_cache.lock().unwrap().settled_builds, builds);
        app.with_task("t1", |task| {
            task.title = "Settled edit".into();
            Ok(())
        })
        .unwrap();
        app.conditional_state(&headers).unwrap();
        assert_eq!(app.board_cache.lock().unwrap().settled_builds, builds + 1);
    }

    #[tokio::test]
    async fn state_carries_shell_status_and_changes_when_the_shell_exits() {
        use super::super::shells::ShellSession;
        use super::super::test_support::test_terminal;
        let app = app();
        let term = test_terminal().await;
        {
            let mut shells = app.shells.lock().unwrap();
            let (shell, number) = shells.allocate(ROOT, app.repo.clone());
            shells.live.insert(
                shell.id.clone(),
                ShellSession {
                    shell,
                    number,
                    term: term.clone(),
                },
            );
        }
        let response = app
            .conditional_state(&axum::http::HeaderMap::new())
            .unwrap();
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            axum::http::header::IF_NONE_MATCH,
            response.headers()[axum::http::header::ETAG].clone(),
        );
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let state: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(state["root"]["shells"][0]["terminal_status"], "running");
        term.kill_and_wait().await;
        assert_eq!(
            app.conditional_state(&headers).unwrap().status(),
            StatusCode::OK
        );
    }

    #[tokio::test]
    async fn state_etag_is_stable_at_idle_and_changes_with_derived_status() {
        use axum::{
            Router,
            body::{Body, to_bytes},
            http::{Request, header},
            routing::get,
        };
        use tower::ServiceExt;
        let app = app();
        app.store.lock().unwrap().tasks.push(task());
        let router = Router::new()
            .route("/api/state", get(get_state_conditional))
            .with_state(app.clone());
        let first = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/state")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let tag = first
            .headers()
            .get(header::ETAG)
            .expect("state ETag")
            .clone();
        for _ in 0..10 {
            let response = router
                .clone()
                .oneshot(
                    Request::builder()
                        .uri("/api/state")
                        .header(header::IF_NONE_MATCH, &tag)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
            assert!(
                to_bytes(response.into_body(), usize::MAX)
                    .await
                    .unwrap()
                    .is_empty()
            );
        }
        app.starting.lock().unwrap().insert("t1".into());
        let response = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/state")
                    .header(header::IF_NONE_MATCH, &tag)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_ne!(response.headers()[header::ETAG], tag);
        app.with_task("t1", |task| {
            task.title = "Changed".into();
            Ok(())
        })
        .unwrap();
        let response = router
            .oneshot(
                Request::builder()
                    .uri("/api/state")
                    .header(header::IF_NONE_MATCH, &tag)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body).unwrap()["tasks"][0]["title"],
            "Changed"
        );
    }

    #[tokio::test]
    async fn settled_state_is_compact_and_full_details_are_available_on_demand() {
        use super::super::test_support::{app, task};
        use crate::model::{Step, StepStatus};
        let app = app();
        {
            let mut store = app.store.lock().unwrap();
            for index in 0..200 {
                let mut record = task();
                record.id = format!("t{index}");
                record.settled = true;
                record.settled_at = Some(10);
                record.prompt = "p".repeat(4000);
                record.branch = Some(format!("treadle/t{index}"));
                record.steps = (0..6)
                    .map(|index| {
                        let mut step = Step::new(index.to_string(), "Saved work".into());
                        step.status = StepStatus::Done;
                        step.summary = Some("s".repeat(240));
                        step
                    })
                    .collect();
                record.review = Some(crate::review::Review {
                    criteria: Vec::new(),
                    visual: Some(
                        serde_json::from_value(serde_json::json!({
                            "directory":"/tmp/review", "captures":[{
                                "id":"capture", "task":record.id, "at":1,
                                "kind":"terminal", "terminal":record.id,
                                "rows":24, "cols":80,
                                "vt":"v".repeat(25_000), "plain":"p".repeat(25_000)
                            }]
                        }))
                        .unwrap(),
                    ),
                    reviewer: "reviewer".into(),
                    state: crate::review::ReviewState::Passed,
                    summary: Some("r".repeat(600)),
                    at_steps: 6,
                    requested_at: 1,
                    finished_at: Some(2),
                    pin: Default::default(),
                });
                record.review_history = vec![record.review.clone().unwrap(); 2];
                record.review_history[1].requested_at = 3;
                store.tasks.push(record);
            }
        }
        let mut full = app.state_view();
        let started = std::time::Instant::now();
        full.tasks = app
            .store
            .lock()
            .unwrap()
            .tasks
            .iter()
            .map(|task| app.view(task))
            .collect();
        let full_bytes = serde_json::to_vec(&full).unwrap();
        let full_time = started.elapsed();
        let started = std::time::Instant::now();
        let state = app.state_view();
        let compact = serde_json::to_vec(&state).unwrap();
        let compact_time = started.elapsed();
        eprintln!(
            "116 settled tasks: full={} bytes/{:.2} ms; summary={} bytes/{:.2} ms",
            full_bytes.len(),
            full_time.as_secs_f64() * 1000.,
            compact.len(),
            compact_time.as_secs_f64() * 1000.
        );
        assert!(compact.len() < full_bytes.len() / 3);
        assert!(compact.len() < 1_000_000, "{} bytes", compact.len());
        assert!(!String::from_utf8_lossy(&compact).contains("\"captures\""));
        let response = app
            .conditional_state(&axum::http::HeaderMap::new())
            .unwrap();
        let tag = response.headers()[axum::http::header::ETAG].clone();
        let builds = app.board_cache.lock().unwrap().settled_builds;
        let counts = {
            let cache = app.board_cache.lock().unwrap();
            (cache.settled_clones, cache.settled_serializations)
        };
        assert_eq!(counts, (200, 200));
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(axum::http::header::IF_NONE_MATCH, tag);
        for _ in 0..10 {
            assert_eq!(
                app.conditional_state(&headers).unwrap().status(),
                StatusCode::NOT_MODIFIED
            );
        }
        assert_eq!(app.board_cache.lock().unwrap().settled_builds, builds);
        {
            let cache = app.board_cache.lock().unwrap();
            assert_eq!((cache.settled_clones, cache.settled_serializations), counts);
        }
        let json: serde_json::Value = serde_json::from_slice(&compact).unwrap();
        let summary = &json["tasks"][0];
        assert_eq!(summary["detail"], false);
        for field in ["prompt", "steps", "review", "last_lines"] {
            assert!(summary.get(field).is_none(), "{field}");
        }
        assert_eq!(summary["progress"]["done"], 6);
        assert_eq!(summary["branch"], "treadle/t0");
        assert!(summary.get("review_history").is_none());
        let decoded: StateView = serde_json::from_slice(&compact).unwrap();
        assert!(!decoded.tasks[0].detail);
        let detail = get_task(State(app.clone()), UrlPath("t0".into()))
            .await
            .unwrap()
            .0;
        assert!(detail.detail);
        assert_eq!(detail.prompt.len(), 4000);
        assert_eq!(detail.steps.len(), 6);
        assert!(
            detail.review_history[0]
                .visual
                .as_ref()
                .unwrap()
                .captures
                .len()
                == 1
        );
        assert_eq!(detail.review.unwrap().summary.unwrap().len(), 600);
    }
    use crate::daemon::test_support::{app, task};
    use crate::model::{StepKind, StepStatus};
    use crate::review::{Review, ReviewState};

    #[test]
    fn merge_steps_preserve_review_phases_and_effective_task_policy() {
        let app = app();
        app.config.lock().unwrap().review.enabled = true;
        let mut task = task();
        task.add_step("Work".into(), None);
        task.steps[0].status = StepStatus::Done;
        let step = task.add_step("Resolve merge".into(), None);
        task.step_mut(&step.id).unwrap().kind = StepKind::Merge;
        task.step_mut(&step.id).unwrap().status = StepStatus::Done;
        task.last_step_kind = Some(StepKind::Merge);
        for (state, phase) in [
            (ReviewState::Running, "reviewing"),
            (ReviewState::Passed, "done"),
            (ReviewState::Changes, "changes"),
            (ReviewState::Failed, "changes"),
        ] {
            task.review = Some(Review {
                reviewer: "r".into(),
                state,
                summary: None,
                at_steps: 1,
                requested_at: 1,
                finished_at: None,
                pin: Default::default(),
                criteria: Vec::new(),
                visual: None,
            });
            let view = app.view(&task);
            assert_eq!(view.status, TaskStatus::Done);
            assert_eq!(view.phase, phase);
            assert!(view.review_enabled);
            assert!(!crate::review::eligible(
                &task,
                TaskStatus::Idle,
                false,
                false
            ));
        }
        task.review = None;
        task.review_enabled = Some(false);
        assert_eq!(app.view(&task).phase, "done");
        assert!(!app.view(&task).review_enabled);
        task.review_enabled = None;
        task.profile = Some("codex".into());
        app.config
            .lock()
            .unwrap()
            .profiles
            .get_mut("codex")
            .unwrap()
            .review = Some(crate::review::ProfileReview::Enabled(false));
        assert_eq!(app.view(&task).phase, "done");
        task.review_enabled = Some(true);
        assert_eq!(app.view(&task).phase, "reviewing");
        let mut repair_only = task.clone();
        repair_only.steps.remove(0);
        assert_eq!(app.view(&repair_only).phase, "done");
    }
}

#[cfg(test)]
mod acceptance_tests {
    #[test]
    fn detail_projects_stored_acceptance_with_only_the_latest_review_rulings() {
        let app = super::super::test_support::app();
        let mut task = super::super::test_support::task();
        task.acceptance = vec![crate::specs::Acceptance {
            id: "AC1".into(),
            text: "Works".into(),
        }];
        assert!(app.view(&task).acceptance[0].ruling.is_none());
        task.review = Some(serde_json::from_value(serde_json::json!({
            "reviewer":"r1", "state":"changes", "summary":"Fix it", "at_steps":0,"requested_at":1,"finished_at":2,
            "criteria":[{"id":"AC1","pass":false,"note":"Restart failed"}]
        })).unwrap());
        let view = app.view(&task);
        assert_eq!(view.acceptance[0].text, "Works");
        assert!(!view.acceptance[0].ruling.as_ref().unwrap().pass);
        task.review.as_mut().unwrap().criteria[0].pass = true;
        assert!(app.view(&task).acceptance[0].ruling.as_ref().unwrap().pass);
        task.review = None;
        assert!(app.view(&task).acceptance[0].ruling.is_none());
    }
}

#[cfg(all(test, unix))]
pub(super) mod claude_question_tests {
    use super::super::test_support::{app, task, test_terminal};
    use super::super::{App, Shared};
    use crate::model::{Agent, AgentState, Session, StepStatus, TaskRecord, TaskStatus, now_ms};
    use crate::monitor::HookState;
    use crate::workspace_status::Need;
    use std::io::Write;
    use std::path::{Path, PathBuf};

    pub(in crate::daemon) const ASKED: &str =
        "Before I write code, please confirm or reject the four choices I flagged";

    fn said(text: &str) -> String {
        serde_json::json!({"type":"assistant","timestamp":"2026-11-06T23:24:01.123Z","message":{"role":"assistant","content":[{"type":"text","text":text}]}}).to_string()
    }

    fn prompted(text: &str) -> String {
        serde_json::json!({"type":"user","message":{"role":"user","content":text}}).to_string()
    }

    fn append(path: &Path, lines: &[String]) {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        for line in lines {
            writeln!(file, "{line}").unwrap();
        }
    }

    fn hook(app: &App, id: &str, state: AgentState) {
        app.agent_states
            .lock()
            .unwrap()
            .insert(id.into(), HookState::from_hook(state, now_ms()));
    }

    /// Adds `task` as a running Claude worker whose transcript, in a home of
    /// its own, holds only the user's prompt so far.
    async fn worker(app: &Shared, mut task: TaskRecord) -> (TaskRecord, PathBuf) {
        let home = app.repo.join("home");
        let logs = home.join(".claude/projects/-fixture-project");
        std::fs::create_dir_all(&logs).unwrap();
        let path = logs.join("session.jsonl");
        append(&path, &[prompted("Draft the spec for t705.")]);
        *app.codex_questions.lock().unwrap() = crate::codex_questions::Cache::with_home(home);
        task.agent = Some(Agent::Claude);
        task.review_enabled = Some(false);
        task.dispatched_at = Some(1);
        task.run.running = true;
        task.run.session = Some(Session {
            agent: Agent::Claude,
            id: "session".into(),
        });
        task.add_step("Draft".into(), None);
        task.steps[0].status = StepStatus::InProgress;
        app.store.lock().unwrap().tasks.push(task.clone());
        let term = test_terminal().await;
        app.terms.lock().unwrap().insert(task.id.clone(), term);
        (task, path)
    }

    /// Adds `task` as a Claude worker whose turn ended with [`ASKED`].
    pub(in crate::daemon) async fn asking_worker(app: &Shared, task: TaskRecord) -> TaskRecord {
        let (task, path) = worker(app, task).await;
        append(
            &path,
            &[
                serde_json::json!({"type":"assistant","message":{"content":[{"type":"tool_use","name":"Write","input":{}}]}}).to_string(),
                said(&format!(
                    "Spec drafted with four open choices: cache scope, retry limit, flag name and endpoint.\n\n{ASKED}"
                )),
            ],
        );
        hook(app, &task.id, AgentState::Idle);
        task
    }

    #[tokio::test]
    async fn a_claude_turn_ending_in_a_request_needs_you_until_a_reply() {
        let app = app();
        let task = asking_worker(&app, task()).await;
        let view = app.view(&task);
        assert_eq!(view.status, TaskStatus::Waiting);
        let status = &view.workspace_status;
        assert_eq!(status.key, "waiting");
        assert!(status.needs_you());
        assert_eq!(status.detail, ASKED);
        let reply = Some(Need::Reply {
            prompt: ASKED.into(),
        });
        assert_eq!(status.needs, reply);
        assert_eq!(status.agents[0].needs, reply);

        // The reply starts a new turn.
        let path = app
            .repo
            .join("home/.claude/projects/-fixture-project/session.jsonl");
        append(&path, &[prompted("Confirmed, all four.")]);
        hook(&app, &task.id, AgentState::Working);
        let view = app.view(&task);
        assert_eq!(view.status, TaskStatus::Working);
        assert_eq!(view.workspace_status.needs, None);

        append(
            &path,
            &[said("Applied the four confirmed choices. All tests pass.")],
        );
        hook(&app, &task.id, AgentState::Idle);
        let view = app.view(&task);
        assert_eq!(view.status, TaskStatus::Idle);
        assert_eq!(view.workspace_status.needs, None);
        app.term(&task.id).unwrap().kill_and_wait().await;
    }

    #[tokio::test]
    async fn a_claude_summary_stays_idle_and_a_hook_prompt_keeps_its_own_detail() {
        let app = app();
        let (task, path) = worker(&app, task()).await;
        append(
            &path,
            &[said(
                "Why did the hook fire twice? A duplicate registration, now removed.\n\nAll checks pass.",
            )],
        );
        hook(&app, &task.id, AgentState::Idle);
        let view = app.view(&task);
        assert_eq!(view.status, TaskStatus::Idle);
        assert_ne!(view.workspace_status.key, "waiting");
        assert_eq!(view.workspace_status.needs, None);

        // A permission prompt is Waiting from its hook; the transcript's
        // closing words are not its question.
        append(&path, &[said("Should I run the migration?")]);
        hook(&app, &task.id, AgentState::Waiting);
        let view = app.view(&task);
        assert_eq!(view.status, TaskStatus::Waiting);
        assert_eq!(
            view.workspace_status.detail,
            "The agent is waiting for your response."
        );
        hook(&app, &task.id, AgentState::Idle);
        assert_eq!(
            app.view(&task).workspace_status.detail,
            "Should I run the migration?"
        );
        app.term(&task.id).unwrap().kill_and_wait().await;
    }

    #[test]
    fn hibernated_snapshot_tail_is_cached_and_refreshed_on_change() {
        let app = app();
        let mut task = task();
        task.run.hibernated = true;
        task.run.paused = false;
        let first = crate::snapshot::Snapshot::new(80, 24, b"line one\r\nline two\r\nline three");
        app.snapshots.lock().unwrap().insert(task.id.clone(), first);
        let view1 = app.projected_view(&task, true);
        assert_eq!(view1.last_lines, vec!["line one", "line two", "line three"]);
        assert!(app.snapshot_tails.lock().unwrap().contains_key(&task.id));
        let view2 = app.projected_view(&task, true);
        assert_eq!(view2.last_lines, vec!["line one", "line two", "line three"]);
        // Replacing the snapshot invalidates the cached tail by content digest.
        let second = crate::snapshot::Snapshot::new(80, 24, b"updated line");
        app.snapshots
            .lock()
            .unwrap()
            .insert(task.id.clone(), second);
        let view3 = app.projected_view(&task, true);
        assert_eq!(view3.last_lines, vec!["updated line"]);
    }

    #[test]
    fn project_summary_tracks_open_working_and_needs_you_without_state_view() {
        let app = app();
        let (name, busy, state) = app.project_summary();
        assert!(!name.is_empty());
        assert_eq!((busy, state), (0, "open"));

        let mut working = task();
        working.id = "t1".into();
        working.starting_reason = Some("Starting".into());
        let mut hibernated = task();
        hibernated.id = "t2".into();
        hibernated.run.hibernated = true;
        app.store.lock().unwrap().tasks = vec![working, hibernated];
        assert_eq!(app.project_summary().1, 1);
        assert_eq!(app.project_summary().2, "working");

        app.store.lock().unwrap().tasks[0].starting_reason = None;
        app.compacting.lock().unwrap().insert("t1".into());
        assert_eq!(app.project_summary().1, 1);
        assert_eq!(app.project_summary().2, "working");
    }
}

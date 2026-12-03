use super::*;
use serde_json::{Value, json};

pub(super) struct QuestionCatalog {
    pub kind: String,
    pub prompt: String,
    pub options: Vec<crate::adapters::RemoteOption>,
    pub queued: Option<(crate::agent_message::CodexQuestion, Value)>,
}

impl App {
    pub(super) fn queued_codex_count(&self, id: &str) -> Option<usize> {
        if self.run_agent(id) != Some(Agent::Codex) {
            return None;
        }
        let term = self.term(id)?;
        if !term.has_live_screen() || term.exit_code().is_some() || term.paused() {
            return None;
        }
        crate::agent_message::MessageAdapter::new(Agent::Codex)?
            .queued_question_count(&term.observed_screen())
    }

    pub(super) fn queued_codex_question(
        &self,
        id: &str,
    ) -> Option<(crate::agent_message::CodexQuestion, Value)> {
        if self.run_agent(id) != Some(Agent::Codex) {
            return None;
        }
        let term = self.term(id)?;
        if !term.has_live_screen() || term.exit_code().is_some() || term.paused() {
            return None;
        }
        let screen = term.observed_screen();
        let adapter = crate::agent_message::MessageAdapter::new(Agent::Codex)?;
        let count = adapter.queued_question_count(&screen)?;
        if !adapter.composer(&screen)?.empty {
            return None;
        }
        let session = self.run(id).ok()?.session?;
        if session.agent != Agent::Codex {
            return None;
        }
        super::monitor::observe_session_progress(self, id, now_ms());
        self.codex_questions
            .lock()
            .unwrap()
            .queued_question(&session.id, count)
            .map(|(question, at)| (question.clone(), at))
    }

    pub(super) fn question_catalog(&self, id: &str) -> Option<QuestionCatalog> {
        let queued = self.queued_codex_question(id);
        let catalog = if let Some((question, _)) = &queued {
            question.catalog()
        } else {
            let term = self.term(id)?;
            self.adapter(self.run_agent(id))?
                .remote_prompt(&term.observed_screen().lines)?
        };
        Some(QuestionCatalog {
            kind: catalog.kind,
            prompt: catalog.prompt,
            options: catalog.options,
            queued,
        })
    }
}

const CHANGED_QUESTION: &str = "The question changed; refresh before answering";
const QUESTION_PANEL_NOT_OPEN: &str = "Codex question panel did not open; the answer was not typed";
const QUESTION_PANEL_NOT_RECOGNISED: &str =
    "Codex question panel is not recognised; the answer was not typed";
const QUESTION_PROMPT_MISMATCH: &str =
    "Codex question panel prompt does not match the queued question; the answer was not submitted";
const QUESTION_PANEL_HAS_DRAFT: &str =
    "Codex question panel already contains a draft; it was left untouched";

#[derive(Debug)]
pub(super) struct QuestionAnswerUnverified;
impl std::fmt::Display for QuestionAnswerUnverified {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("question answer input could not be verified; peek before resending")
    }
}
impl std::error::Error for QuestionAnswerUnverified {}

struct QuestionPanelGuard(std::sync::Arc<Terminal>);
impl Drop for QuestionPanelGuard {
    fn drop(&mut self) {
        let _ = self
            .0
            .typed_input(crate::agent_message::CODEX_CLOSE_QUESTION);
    }
}

/// The caller holds the task lifecycle lock, shared with tell's entire paste.
pub(super) async fn submit_queued_question(
    app: &App,
    id: &str,
    expected: &crate::agent_message::CodexQuestion,
    expected_identity: &Value,
    answer: &str,
) -> anyhow::Result<bool> {
    use crate::agent_message::{CODEX_OPEN_QUESTION, MessageAdapter, canonical};
    use anyhow::{Context, ensure};
    use std::time::{Duration, Instant};
    let term = app.term(id).context("agent terminal is unavailable")?;
    ensure!(term.exit_code().is_none(), "agent terminal has exited");
    let adapter = MessageAdapter::new(Agent::Codex).unwrap();
    let initial = term.read_screen(usize::MAX, 0);
    let count = adapter
        .queued_question_count(&initial)
        .context("Codex queued-question footer is not recognised; refresh before answering")?;
    ensure!(
        adapter
            .composer(&initial)
            .is_some_and(|composer| composer.empty),
        "composer already contains a draft; it was left untouched"
    );
    let (current, identity) = app.queued_codex_question(id).context(
        "queued Codex question is unavailable in the session log; refresh before answering",
    )?;
    ensure!(
        current == *expected && identity == *expected_identity,
        CHANGED_QUESTION
    );
    super::machine::remote::actions::ongoing(app, id)?;
    term.typed_input(CODEX_OPEN_QUESTION)?;
    let panel_guard = QuestionPanelGuard(term.clone());
    let deadline = Instant::now() + Duration::from_secs(2);
    let selected = loop {
        let screen = term.read_screen(usize::MAX, 0);
        if let Some((question, selected)) = adapter.question_panel(&screen) {
            ensure!(
                canonical(&question.prompt) == canonical(&expected.prompt),
                QUESTION_PROMPT_MISMATCH
            );
            break selected;
        }
        ensure!(
            adapter.question_panel_draft(&screen).is_none(),
            QUESTION_PANEL_HAS_DRAFT
        );
        ensure!(
            term.exit_code().is_none(),
            "agent exited before the Codex question panel opened; the answer was not typed"
        );
        ensure!(
            Instant::now() < deadline,
            if adapter.queued_question_count(&screen).is_some() {
                QUESTION_PANEL_NOT_OPEN
            } else {
                QUESTION_PANEL_NOT_RECOGNISED
            }
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    };
    let option = expected.options.iter().position(|option| option == answer);
    let target = option.unwrap_or(expected.options.len());
    let keys = if target >= selected {
        "\x1b[B".repeat(target - selected)
    } else {
        "\x1b[A".repeat(selected - target)
    };
    if !keys.is_empty() {
        term.typed_input(keys.as_bytes())?;
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let screen = term.read_screen(usize::MAX, 0);
        if let Some((question, selected, draft)) = adapter.question_panel_draft(&screen) {
            ensure!(
                canonical(&question.prompt) == canonical(&expected.prompt),
                QUESTION_PROMPT_MISMATCH
            );
            ensure!(draft.is_empty(), QUESTION_PANEL_HAS_DRAFT);
            if selected == target {
                break;
            }
        }
        ensure!(
            term.exit_code().is_none(),
            "agent exited before the Codex question option was selected; the answer was not submitted"
        );
        ensure!(
            Instant::now() < deadline,
            "Codex question option selection could not be verified; the answer was not submitted"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    if option.is_none() {
        ensure!(
            initial.bracketed_paste,
            "agent has not enabled bracketed paste; the question answer was not typed"
        );
        term.typed_input(format!("\x1b[200~{answer}\x1b[201~").as_bytes())
            .context(QuestionAnswerUnverified)?;
        let deadline = Instant::now() + Duration::from_secs(2);
        let draft_result: anyhow::Result<()> = async {
            loop {
                let screen = term.read_screen(usize::MAX, 0);
                let panel = adapter.question_panel_answer_draft(&screen, expected);
                if let Some((question, selected, draft)) = &panel {
                    ensure!(
                        canonical(&question.prompt) == canonical(&expected.prompt),
                        QUESTION_PROMPT_MISMATCH
                    );
                    if *selected == target && canonical(draft) == canonical(answer) {
                        return Ok(());
                    }
                }
                ensure!(
                    term.exit_code().is_none(),
                    "agent exited before the question answer draft could be verified; it was not submitted"
                );
                ensure!(
                    Instant::now() < deadline,
                    if panel.is_none() {
                        "Codex question panel is not recognised after typing; the answer was not submitted"
                    } else {
                        "question answer draft does not match the typed answer; it was not submitted"
                    }
                );
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        }
        .await;
        draft_result.context(QuestionAnswerUnverified)?;
    }
    super::machine::remote::actions::ongoing(app, id).map_err(|error| {
        if option.is_none() {
            error.context(QuestionAnswerUnverified)
        } else {
            error
        }
    })?;
    term.typed_input(b"\r").context(QuestionAnswerUnverified)?;
    drop(panel_guard);
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let screen = term.read_screen(usize::MAX, 0);
        if term.exit_code().is_none()
            && adapter.composer(&screen).is_some_and(|composer| {
                composer.empty
                    && match adapter.queued_question_count(&screen) {
                        Some(remaining) => remaining < count,
                        None => !screen.lines[..composer.start]
                            .iter()
                            .any(|line| line.trim() == "• Queued follow-up inputs"),
                    }
            })
        {
            machine::remote::state::invalidate_need(app, id);
            return Ok(true);
        }
        if Instant::now() >= deadline || term.exit_code().is_some() {
            return Ok(false);
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[derive(Deserialize)]
pub(super) struct QuerySince {
    since: u64,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Event {
    at: u64,
    task: String,
    kind: &'static str,
    title: String,
    detail: String,
    target: Value,
}

fn event(task: &str, at: u64, kind: &'static str, title: String, detail: String) -> Event {
    Event {
        at,
        task: task.into(),
        kind,
        title,
        detail,
        target: json!({"kind":kind,"task":task}),
    }
}

fn check_events(task: &str, check: &crate::merge::CheckReport) -> Vec<Event> {
    check
        .entries
        .iter()
        .map(|entry| {
            let mut row = event(
                task,
                entry.at,
                "check",
                if entry.stopped {
                    "Check stopped"
                } else if entry.passed {
                    "Check passed"
                } else {
                    "Check failed"
                }
                .into(),
                entry.command.clone(),
            );
            if !check.log.is_empty() {
                row.target["log"] = json!(check.log);
            }
            row
        })
        .collect()
}

fn records(task: &TaskRecord) -> Vec<Event> {
    let mut events = Vec::new();
    for step in &task.steps {
        if step.status == StepStatus::Done
            && let Some(at) = step.completed_at
        {
            let mut row = event(
                &task.id,
                at,
                "step",
                step.title.clone(),
                step.summary.clone().unwrap_or_default(),
            );
            row.target["step"] = json!(step.id);
            events.push(row);
        }
    }
    for review in task.review_history.iter().chain(task.review.iter()) {
        if let Some(at) = review.finished_at {
            let state = match review.state {
                crate::review::ReviewState::Running => continue,
                crate::review::ReviewState::Passed => "Review passed",
                crate::review::ReviewState::Changes => "Review requested changes",
                crate::review::ReviewState::Failed => "Review failed",
            };
            let mut row = event(
                &task.id,
                at,
                "review",
                state.into(),
                review
                    .summary
                    .as_deref()
                    .unwrap_or_default()
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .into(),
            );
            row.target["requested_at"] = json!(review.requested_at);
            events.push(row);
        }
    }
    if let Some(check) = &task.check {
        events.extend(check_events(&task.id, check));
    }
    if let Some(merge) = &task.merge {
        for (index, message) in merge.messages.iter().enumerate() {
            if let Some(Some(at)) = task.merge_message_times.get(index) {
                events.push(event(
                    &task.id,
                    *at,
                    "merge",
                    message.lines().next().unwrap_or_default().into(),
                    String::new(),
                ));
            }
        }
        if let Some(at) = task.merge_updated_at.or(merge.at) {
            events.push(event(
                &task.id,
                at,
                "merge",
                format!("Merge {}", merge.state),
                merge
                    .error
                    .as_ref()
                    .or(merge.reason.as_ref())
                    .cloned()
                    .unwrap_or_default(),
            ));
        }
    }
    events
}

pub(super) async fn get(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Query(query): Query<QuerySince>,
) -> ApiResult<Value> {
    if crate::pty::Host::in_blocking_pool() {
        return get_blocking(State(app), UrlPath(id), Query(query)).await;
    }

    let executor = tokio::runtime::Handle::current();
    crate::pty::Host::blocking(move || {
        executor.block_on(get_blocking(State(app), UrlPath(id), Query(query)))
    })
    .await
}

async fn get_blocking(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Query(query): Query<QuerySince>,
) -> ApiResult<Value> {
    let owner = if id == ROOT {
        id.clone()
    } else {
        app.task(&id)?.workspace.unwrap_or(id.clone())
    };
    let host = if owner == ROOT {
        TaskRecord {
            id: ROOT.into(),
            worktree: Some(app.repo.clone()),
            ..Default::default()
        }
    } else {
        app.task(&owner)?
    };
    let mut members = vec![host.clone()];
    members.extend(app.guests(&owner).iter().filter_map(|id| app.task(id).ok()));
    let mut events: Vec<Event> = members.iter().flat_map(records).collect();
    let mut logs: HashSet<String> = members
        .iter()
        .filter_map(|task| task.check.as_ref())
        .map(|check| check.log.clone())
        .collect();
    // Older rounds left `state.json` for archive.db; read them before the recent ones.
    let mut checks = Vec::new();
    for task in &members {
        checks.extend(super::archive::checks(&app.dot, &task.id)?);
    }
    checks.extend(app.store.lock().unwrap().checks.iter().cloned());
    for check in checks {
        let path = Path::new(&check.log);
        // A round that ran no command has no log file, so a later round can reuse its name.
        if check.entries.is_empty()
            || path.parent() != Some(app.dot.join("merges").as_path())
            || !logs.insert(check.log.clone())
        {
            continue;
        }
        if let Some(task) = members.iter().find(|task| {
            path.file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_prefix(&format!("{}-", task.id)))
                .and_then(|suffix| suffix.strip_suffix(".log"))
                .is_some_and(|number| {
                    !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
                })
        }) {
            events.extend(check_events(&task.id, &check));
        }
    }
    let mut needs = Vec::new();
    let mut tells = Vec::new();
    for task in &members {
        let view = views::task_view(&app, &task.id)?;
        if let Some(need) = current_need(&app, &view) {
            if let Some(at) = need["since"].as_u64() {
                events.push(event(
                    &task.id,
                    at,
                    "need",
                    "Needs you".into(),
                    need["prompt"].as_str().unwrap_or_default().into(),
                ));
            }
            needs.push(need);
        }
        if let Some(tell) = super::tell::last_human_instruction(&app, &task.id) {
            events.push(event(
                &task.id,
                tell["at"].as_u64().unwrap(),
                "tell",
                "You said".into(),
                tell["text"].as_str().unwrap().into(),
            ));
            tells.push(tell);
        }
    }
    let facts = if let (Some(path), Some(base)) = (&host.worktree, &host.base_sha)
        && git::is_checkout(path)
    {
        Some(git::report_facts(&app.repo, path, base).await?)
    } else {
        host.report_git.clone()
    };
    if let Some(facts) = facts {
        for commit in facts.commits.iter().rev() {
            let mut row = event(
                &owner,
                commit.at,
                "commit",
                commit.subject.clone(),
                commit.sha.chars().take(8).collect(),
            );
            row.target["sha"] = json!(commit.sha);
            events.push(row);
        }
        if let Some(at) = facts.commits.iter().map(|commit| commit.at).max() {
            events.push(event(
                &owner,
                at,
                "diff",
                "Branch changes".into(),
                format!(
                    "{} {} · +{} −{}",
                    facts.diff.files,
                    if facts.diff.files == 1 {
                        "file"
                    } else {
                        "files"
                    },
                    facts.diff.insertions,
                    facts.diff.deletions
                ),
            ));
        }
    }
    events.retain(|event| event.at > query.since);
    events.sort_by(|a, b| (a.at, &a.task, a.kind).cmp(&(b.at, &b.task, b.kind)));
    Ok(Json(
        json!({"task":owner,"since":query.since,"events":events,"needs":needs,"tells":tells}),
    ))
}

fn current_need(app: &App, view: &TaskView) -> Option<Value> {
    machine::remote::state::need(
        "report",
        app,
        "",
        view,
        &machine::remote::state::run_id("report", app, &view.id),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Answer {
    need_id: String,
    option_id: String,
}

pub(super) async fn answer(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Json(request): Json<Answer>,
) -> ApiResult<Value> {
    if crate::pty::Host::in_blocking_pool() {
        return answer_blocking(State(app), UrlPath(id), Json(request)).await;
    }

    let executor = tokio::runtime::Handle::current();
    crate::pty::Host::blocking(move || {
        executor.block_on(answer_blocking(State(app), UrlPath(id), Json(request)))
    })
    .await
}

async fn answer_blocking(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Json(request): Json<Answer>,
) -> ApiResult<Value> {
    let _lock = app.lifecycle(&id).lock_owned().await;
    let view = views::task_view(&app, &id)?;
    if view.settled {
        return Err(conflict("The workspace is settled"));
    }
    let need = current_need(&app, &view)
        .ok_or_else(|| conflict("The question changed; refresh before answering"))?;
    if need["need_id"] != request.need_id {
        return Err(conflict("The question changed; refresh before answering"));
    }
    let option = need["options"]
        .as_array()
        .and_then(|options| {
            options.iter().position(|option| {
                option["option_id"] == request.option_id && option["action"] == "answer_need"
            })
        })
        .ok_or_else(|| conflict("This option is no longer available"))?;
    let term = app.term(&id).ok_or_else(|| not_found("terminal"))?;
    let catalog = app
        .question_catalog(&id)
        .ok_or_else(|| conflict("The question changed; refresh before answering"))?;
    if catalog.prompt != need["prompt"].as_str().unwrap_or_default() {
        return Err(conflict("The question changed; refresh before answering"));
    }
    let selected = catalog
        .options
        .get(option)
        .ok_or_else(|| conflict("This option is no longer available"))?;
    if let Some((question, identity)) = &catalog.queued {
        machine::remote::terminal::mac_input(&app, &id);
        submit_queued_question(&app, &id, question, identity, &selected.label)
            .await
            .map_err(|error| conflict(error.to_string()))?;
        return Ok(Json(json!({"accepted":true})));
    }
    machine::remote::terminal::mac_input(&app, &id);
    term.typed_input(selected.keys.as_bytes())
        .map_err(anyhow::Error::from)?;
    machine::remote::state::invalidate_need(&app, &id);
    Ok(Json(json!({"accepted":true})))
}

#[cfg(test)]
pub(in crate::daemon) mod tests {
    use super::*;

    pub(in crate::daemon) async fn queued_agent(
        mode: &str,
    ) -> (Shared, std::sync::Arc<Terminal>, std::path::PathBuf) {
        let app = test_support::app();
        let home = app.repo.join("home");
        let logs = home.join(".codex/sessions/2026/11/02");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(
            logs.join("rollout-queued-session.jsonl"),
            if mode.starts_with("text") {
                include_str!("../../tests/data/codex_0166_free_text_question/question.jsonl")
            } else {
                include_str!("../../tests/data/codex_0166_queued_question/question.jsonl")
            },
        )
        .unwrap();
        *app.codex_questions.lock().unwrap() = crate::codex_questions::Cache::with_home(home);
        let mut task = test_support::task();
        task.agent = Some(Agent::Codex);
        task.dispatched_at = Some(now_ms());
        task.add_step("Keep working".into(), None);
        task.run.session = Some(Session {
            agent: Agent::Codex,
            id: "session".into(),
        });
        app.store.lock().unwrap().tasks.push(task);
        let journal = app.dot.join("input.jsonl");
        let term = Terminal::spawn_hosted(
            crate::pty::Spawn {
                program: "/usr/bin/python3",
                args: &[
                    format!(
                        "{}/tests/data/codex_question_agent.py",
                        env!("CARGO_MANIFEST_DIR")
                    ),
                    mode.into(),
                    journal.display().to_string(),
                ],
                cwd: Path::new("/"),
                env: &[("PATH".into(), "/usr/bin:/bin".into())],
                cols: 110,
                rows: 42,
            },
            |_| {},
        )
        .unwrap();
        app.terms.lock().unwrap().insert("t1".into(), term.clone());
        crate::test_wait::timeout(async {
            while !term.lines(42).join("\n").contains("⇧← to answer") {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        (app, term, journal)
    }

    #[tokio::test]
    async fn queued_question_needs_you_during_a_check_wait_without_any_input() {
        let (app, term, journal) = queued_agent("normal").await;
        let pool = crate::check_slots::Pool::fixture(app.dot.join("check-slots"));
        let _holder = pool.acquire("holder".into(), 1, false).await.unwrap();
        let slot_key = format!("{}#t1", app.repo.display());
        let waiter = tokio::spawn(async move { pool.acquire(slot_key, 1, false).await });
        crate::test_wait::timeout(async {
            while crate::check_slots::Pool::project(&app.dot)
                .status()
                .unwrap()
                .waiting
                != 1
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            app.live_status("t1", Some(Agent::Codex), Some(&term)),
            TaskStatus::Waiting
        );
        let view = views::task_view(&app, "t1").unwrap();
        assert_eq!(view.workspace_status.key, "waiting");
        assert!(view.workspace_status.needs_you());
        assert!(
            view.workspace_status
                .detail
                .contains("Waiting for a check slot")
        );
        assert!(
            view.workspace_status
                .detail
                .contains("Which fixture color should we use?")
        );
        assert_eq!(view.workspace_status.merge.key, "none");
        let need = current_need(&app, &view).unwrap();
        assert_eq!(need["kind"], "reply");
        assert_eq!(need["text_reply"], true);
        assert_eq!(need["options"][1]["label"], "Blue");
        assert!(
            !journal.exists(),
            "reading the question must send no terminal input"
        );
        waiter.abort();
        term.kill_and_wait().await;
    }

    pub(in crate::daemon) fn inputs(journal: &Path) -> Vec<Value> {
        std::fs::read_to_string(journal)
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[tokio::test]
    async fn queued_question_option_opens_selects_submits_and_returns_to_main() {
        let (app, term, journal) = queued_agent("normal").await;
        let need = current_need(&app, &views::task_view(&app, "t1").unwrap()).unwrap();
        let response = answer(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(Answer {
                need_id: need["need_id"].as_str().unwrap().into(),
                option_id: need["options"][1]["option_id"].as_str().unwrap().into(),
            }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(response["accepted"], true);
        let inputs = inputs(&journal);
        assert_eq!(
            inputs
                .iter()
                .filter(|row| row["event"] == "answer")
                .map(|row| &row["value"])
                .collect::<Vec<_>>(),
            [&json!("Blue")]
        );
        assert!(!inputs.iter().any(|row| row["event"] == "paste"));
        let keys: Vec<_> = inputs
            .iter()
            .filter(|row| row["event"] == "key")
            .map(|row| row["value"].as_str().unwrap())
            .collect();
        assert_eq!(keys, ["\x1b[1;2D", "\x1b[B", "\r", "\x1b[1;2C"]);
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn queued_question_tell_routes_both_option_labels_and_freeform_to_the_panel() {
        for text in ["Green", "Violet fixture reply"] {
            let (app, term, journal) = queued_agent("normal").await;
            let report = super::super::tell::tell(
                State(app.clone()),
                UrlPath("t1".into()),
                Json(super::super::tell::Request {
                    sender: None,
                    text: text.into(),
                    now: true,
                    timeout: 5,
                }),
            )
            .await
            .0;
            assert_eq!(serde_json::to_value(report).unwrap()["state"], "delivered");
            let inputs = inputs(&journal);
            assert_eq!(
                inputs.iter().filter(|row| row["event"] == "answer").count(),
                1
            );
            assert!(
                inputs
                    .iter()
                    .any(|row| row["event"] == "answer" && row["value"] == text)
            );
            assert_eq!(
                inputs.iter().filter(|row| row["event"] == "paste").count(),
                usize::from(text != "Green")
            );
            assert!(
                !inputs.iter().any(|row| row["value"] == "\x1b"),
                "tell --now must not interrupt the running turn"
            );
            term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn queued_free_text_question_tell_submits_and_confirms_delivery() {
        let wrapped = "Run treadle check after fetching chrono-tz. This answer wraps across multiple terminal rows to verify the complete draft before submitting it.";
        for (now, text) in [
            (false, wrapped),
            (true, wrapped),
            (false, "First line\n\nSecond paragraph"),
            (true, "Type your answer"),
        ] {
            let (app, term, journal) = queued_agent("text").await;
            let report = super::super::tell::tell(
                State(app.clone()),
                UrlPath("t1".into()),
                Json(super::super::tell::Request {
                    sender: None,
                    text: text.into(),
                    now,
                    timeout: 5,
                }),
            )
            .await
            .0;
            let report = serde_json::to_value(report).unwrap();
            assert_eq!(
                report["state"],
                "delivered",
                "{text:?}: {report}; {:?}",
                term.lines(42)
            );
            assert!(app.queued_codex_count("t1").is_none());
            let inputs = inputs(&journal);
            let answers: Vec<_> = inputs
                .iter()
                .filter(|row| row["event"] == "answer")
                .collect();
            assert_eq!(answers.len(), 1);
            assert_eq!(answers[0]["value"], text);
            assert_eq!(
                inputs.iter().filter(|row| row["event"] == "paste").count(),
                1
            );
            let keys: Vec<_> = inputs
                .iter()
                .filter(|row| row["event"] == "key")
                .map(|row| row["value"].as_str().unwrap())
                .collect();
            assert_eq!(keys, ["\x1b[1;2D", "\r", "\x1b[1;2C"]);
            term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn queued_free_text_answer_needs_queue_removal_for_a_delivered_receipt() {
        for mode in ["text-unconfirmed", "text-unrecognised-receipt"] {
            let (app, term, journal) = queued_agent(mode).await;
            let report = super::super::tell::tell(
                State(app.clone()),
                UrlPath("t1".into()),
                Json(super::super::tell::Request {
                    sender: None,
                    text: "Run treadle check".into(),
                    now: false,
                    timeout: 5,
                }),
            )
            .await
            .0;
            assert_eq!(serde_json::to_value(report).unwrap()["state"], "unverified");
            assert_eq!(
                inputs(&journal)
                    .iter()
                    .filter(|row| row["event"] == "answer")
                    .count(),
                1
            );
            term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn stale_opened_question_is_refused_and_closed_without_submitting() {
        let (app, term, journal) = queued_agent("stale").await;
        let need = current_need(&app, &views::task_view(&app, "t1").unwrap()).unwrap();
        let error = answer(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(Answer {
                need_id: need["need_id"].as_str().unwrap().into(),
                option_id: need["options"][0]["option_id"].as_str().unwrap().into(),
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(error.1, QUESTION_PROMPT_MISMATCH);
        crate::test_wait::timeout(async {
            while !inputs(&journal)
                .iter()
                .any(|row| row["value"] == "\x1b[1;2C")
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let inputs = inputs(&journal);
        assert_eq!(inputs.len(), 2);
        assert!(inputs.iter().all(|row| row["event"] == "key"));
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn a_main_composer_draft_prevents_question_capture_and_answering() {
        let (app, term, journal) = queued_agent("draft").await;
        assert_eq!(
            app.live_status("t1", Some(Agent::Codex), Some(&term)),
            TaskStatus::Waiting
        );
        assert!(app.queued_codex_question("t1").is_none());
        let report = super::super::tell::tell(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(super::super::tell::Request {
                sender: None,
                text: "Blue".into(),
                now: false,
                timeout: 1,
            }),
        )
        .await
        .0;
        let report = serde_json::to_value(report).unwrap();
        assert_eq!(report["state"], "failed");
        assert!(report["reason"].as_str().unwrap().contains("draft"));
        assert!(!journal.exists());
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn queued_option_waits_for_tells_lifecycle_lock_before_opening() {
        let (app, term, journal) = queued_agent("normal").await;
        let need = current_need(&app, &views::task_view(&app, "t1").unwrap()).unwrap();
        let lock = app.lifecycle("t1").lock_owned().await;
        let answer_app = app.clone();
        let answer_task = tokio::spawn(async move {
            answer(
                State(answer_app),
                UrlPath("t1".into()),
                Json(Answer {
                    need_id: need["need_id"].as_str().unwrap().into(),
                    option_id: need["options"][0]["option_id"].as_str().unwrap().into(),
                }),
            )
            .await
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            !journal.exists(),
            "no panel keys while another tell owns the paste lock"
        );
        assert!(!answer_task.is_finished());
        drop(lock);
        assert_eq!(answer_task.await.unwrap().unwrap().0["accepted"], true);
        assert!(inputs(&journal).iter().any(|row| row["event"] == "answer"));
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn a_question_panel_that_does_not_open_is_closed_without_submit() {
        let (app, term, journal) = queued_agent("timeout").await;
        let (question, identity) = app.queued_codex_question("t1").unwrap();
        let error = submit_queued_question(&app, "t1", &question, &identity, "Blue")
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), QUESTION_PANEL_NOT_OPEN);
        crate::test_wait::timeout(async {
            while inputs(&journal).len() < 2 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let keys: Vec<_> = inputs(&journal)
            .into_iter()
            .map(|row| row["value"].clone())
            .collect();
        assert_eq!(keys, [json!("\x1b[1;2D"), json!("\x1b[1;2C")]);
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn question_panel_failures_identify_the_stage_without_typing_an_answer() {
        for (mode, expected) in [
            ("unrecognised", QUESTION_PANEL_NOT_RECOGNISED),
            ("text-unrecognised", QUESTION_PANEL_NOT_RECOGNISED),
            ("text-stale", QUESTION_PROMPT_MISMATCH),
            ("text-draft", QUESTION_PANEL_HAS_DRAFT),
            (
                "selection-timeout",
                "Codex question option selection could not be verified; the answer was not submitted",
            ),
        ] {
            let (app, term, journal) = queued_agent(mode).await;
            let (question, identity) = app.queued_codex_question("t1").unwrap();
            let error = submit_queued_question(&app, "t1", &question, &identity, "Blue")
                .await
                .unwrap_err();
            assert_eq!(error.to_string(), expected, "{mode}");
            crate::test_wait::timeout(async {
                while !inputs(&journal)
                    .iter()
                    .any(|row| row["value"] == "\x1b[1;2C")
                {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            let inputs = inputs(&journal);
            assert!(inputs.iter().all(|row| row["event"] == "key"));
            assert!(!inputs.iter().any(|row| row["value"] == "\r"));
            term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn question_draft_failures_remain_unverified_and_do_not_submit() {
        for (mode, expected) in [
            (
                "text-draft-mismatch",
                "question answer draft does not match the typed answer",
            ),
            (
                "text-unrecognised-draft",
                "Codex question panel is not recognised after typing",
            ),
        ] {
            let (app, term, journal) = queued_agent(mode).await;
            let report = super::super::tell::tell(
                State(app.clone()),
                UrlPath("t1".into()),
                Json(super::super::tell::Request {
                    sender: None,
                    text: "Run treadle check".into(),
                    now: false,
                    timeout: 5,
                }),
            )
            .await
            .0;
            let report = serde_json::to_value(report).unwrap();
            assert_eq!(report["state"], "unverified");
            assert!(
                report["reason"].as_str().unwrap().contains(expected),
                "{report}"
            );
            assert!(
                !report["reason"]
                    .as_str()
                    .unwrap()
                    .contains(CHANGED_QUESTION)
            );
            let inputs = inputs(&journal);
            assert_eq!(
                inputs.iter().filter(|row| row["event"] == "paste").count(),
                1
            );
            assert!(
                !inputs
                    .iter()
                    .any(|row| row["event"] == "answer" || row["value"] == "\r")
            );
            term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn missing_question_log_and_exited_agent_have_specific_errors() {
        let (app, term, journal) = queued_agent("normal").await;
        let (question, identity) = app.queued_codex_question("t1").unwrap();
        *app.codex_questions.lock().unwrap() =
            crate::codex_questions::Cache::with_home(app.repo.join("missing-home"));
        let error = submit_queued_question(&app, "t1", &question, &identity, "Blue")
            .await
            .unwrap_err();
        assert!(error.to_string().contains("unavailable in the session log"));
        assert!(!journal.exists());
        term.kill_and_wait().await;

        let (app, term, journal) = queued_agent("exited").await;
        let (question, identity) = app.queued_codex_question("t1").unwrap();
        let error = submit_queued_question(&app, "t1", &question, &identity, "Blue")
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("agent exited before the Codex question panel opened")
        );
        assert!(
            inputs(&journal)
                .iter()
                .all(|row| row["event"] == "key" && row["value"] == "\x1b[1;2D")
        );
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn identical_queued_question_replacement_invalidates_the_need_before_input() {
        use std::io::Write;
        let (app, term, journal) = queued_agent("normal").await;
        let first = current_need(&app, &views::task_view(&app, "t1").unwrap()).unwrap();
        let (original, identity) = app.queued_codex_question("t1").unwrap();
        let log = app
            .repo
            .join("home/.codex/sessions/2026/11/02/rollout-queued-session.jsonl");
        let replacement =
            include_str!("../../tests/data/codex_0166_queued_question/question.jsonl")
                .replace("call_10a5ff4fb6244e0b9b72a8f01072a209", "replacement");
        std::fs::OpenOptions::new()
            .append(true)
            .open(log)
            .unwrap()
            .write_all(replacement.as_bytes())
            .unwrap();
        let second = current_need(&app, &views::task_view(&app, "t1").unwrap()).unwrap();
        assert_eq!(first["prompt"], second["prompt"]);
        assert_ne!(first["need_id"], second["need_id"]);
        let error = answer(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(Answer {
                need_id: first["need_id"].as_str().unwrap().into(),
                option_id: first["options"][0]["option_id"].as_str().unwrap().into(),
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(error.1, CHANGED_QUESTION);
        assert_eq!(
            submit_queued_question(&app, "t1", &original, &identity, "Blue")
                .await
                .unwrap_err()
                .to_string(),
            CHANGED_QUESTION
        );
        assert!(!journal.exists());
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn endpoint_filters_orders_and_keeps_review_first_lines() {
        let app = test_support::app();
        let mut task = test_support::task();
        task.manual = true;
        task.settled = true;
        task.review = Some(crate::review::Review {
            reviewer: "you".into(),
            state: crate::review::ReviewState::Passed,
            summary: Some("Focused tests passed\nMore detail".into()),
            requested_at: 10,
            finished_at: Some(30),
            pin: Default::default(),
            at_steps: 0,
            criteria: Vec::new(),
            visual: None,
        });
        task.merge = Some(crate::merge::Record {
            at: Some(40),
            state: crate::merge::State::Merged,
            ..Default::default()
        });
        app.store.lock().unwrap().tasks.push(task);
        let response = get(
            State(app.clone()),
            UrlPath("t1".into()),
            Query(QuerySince { since: 20 }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(response["events"][0]["at"], 30);
        assert_eq!(response["events"][0]["detail"], "Focused tests passed");
        assert_eq!(response["events"][1]["kind"], "merge");
        let empty = get(
            State(app.clone()),
            UrlPath("t1".into()),
            Query(QuerySince { since: 40 }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(empty["events"], json!([]));
        assert!(
            get(
                State(app),
                UrlPath("missing".into()),
                Query(QuerySince { since: 0 })
            )
            .await
            .is_err()
        );
    }

    #[tokio::test]
    async fn branch_commits_and_diff_come_from_git_and_guests_resolve_to_the_owner() {
        let dir = test_support::TestDir::new();
        let app = test_support::git_workspace(&dir).await;
        let task = app.task("t1").unwrap();
        let worktree = task.worktree.unwrap();
        let base = git::head_sha(&worktree).await.unwrap();
        app.with_task("t1", |task| {
            task.base_sha = Some(base);
            Ok(())
        })
        .unwrap();
        for (file, text, subject) in [
            ("away.txt", "one\ntwo\n", "Record branch work"),
            ("more.txt", "three\n", "Add more branch work"),
        ] {
            std::fs::write(worktree.join(file), text).unwrap();
            git::run_git(&worktree, &["add", file]).await.unwrap();
            let output = tokio::process::Command::new("git")
                .current_dir(&worktree)
                .args(["commit", "-m", subject])
                .env("GIT_COMMITTER_DATE", "2026-11-01T00:00:00Z")
                .env("GIT_AUTHOR_DATE", "2026-11-01T00:00:00Z")
                .output()
                .await
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let mut guest = test_support::task();
        guest.id = "t2".into();
        guest.workspace = Some("t1".into());
        app.store.lock().unwrap().tasks.push(guest);
        let response = get(
            State(app.clone()),
            UrlPath("t2".into()),
            Query(QuerySince { since: 0 }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(response["task"], "t1");
        let events = response["events"].as_array().unwrap();
        let commit = events
            .iter()
            .find(|event| event["kind"] == "commit")
            .unwrap();
        assert_eq!(commit["title"], "Record branch work");
        assert_eq!(
            events
                .iter()
                .filter(|event| event["kind"] == "commit")
                .map(|event| event["title"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["Record branch work", "Add more branch work"]
        );
        assert_eq!(commit["target"]["sha"].as_str().unwrap().len(), 40);
        let diff = events.iter().find(|event| event["kind"] == "diff").unwrap();
        assert_eq!(diff["detail"], "2 files · +3 −0");
        assert!(
            events
                .windows(2)
                .all(|pair| pair[0]["at"].as_u64() <= pair[1]["at"].as_u64())
        );
        let since = commit["at"].as_u64().unwrap();
        let empty = get(
            State(app),
            UrlPath("t1".into()),
            Query(QuerySince { since }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(empty["events"], json!([]));
    }

    #[tokio::test]
    async fn last_tell_keeps_verified_human_text_and_ignores_other_agents_and_failures() {
        let app = test_support::app();
        let mut task = test_support::task();
        task.manual = true;
        app.store.lock().unwrap().tasks.push(task);
        for (sender, text, state) in [
            (None, "First instruction", "delivered"),
            (Some(ROOT), "Run the focused checks", "steered"),
            (Some("t9"), "A peer's message", "delivered"),
            (None, "Unsent draft", "failed"),
        ] {
            let report = serde_json::from_value(json!({"state":state})).unwrap();
            super::super::tell::remember(
                &app,
                "t1",
                &super::super::tell::Request {
                    sender: sender.map(str::to_string),
                    text: text.into(),
                    now: false,
                    timeout: 1,
                },
                &report,
            );
        }
        let response = get(
            State(app),
            UrlPath("t1".into()),
            Query(QuerySince { since: 0 }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(response["tells"].as_array().unwrap().len(), 1);
        assert_eq!(response["tells"][0]["text"], "Run the focused checks");
        assert!(response["tells"][0]["at"].as_u64().is_some());
    }

    #[tokio::test]
    async fn completion_and_merge_timestamps_are_stable_and_reopen_clears_completion() {
        let app = test_support::app();
        let mut task = test_support::task();
        task.manual = true;
        task.add_step("Finish the endpoint".into(), None);
        app.store.lock().unwrap().tasks.push(task);
        app.with_task("t1", |task| {
            super::super::tasks::apply_step(
                &mut task.steps[0],
                Some(StepStatus::Done),
                None,
                None,
                None,
            );
            task.merge = Some(crate::merge::Record {
                state: crate::merge::State::Running,
                messages: vec!["checking: Run tests".into()],
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
        let first = app.task("t1").unwrap();
        assert!(first.steps[0].completed_at.is_some());
        assert_eq!(first.merge_message_times.len(), 1);
        app.with_task("t1", |task| {
            super::super::tasks::apply_step(
                &mut task.steps[0],
                Some(StepStatus::Done),
                Some("Verified".into()),
                None,
                None,
            );
            Ok(())
        })
        .unwrap();
        let repeated = app.task("t1").unwrap();
        assert_eq!(repeated.steps[0].completed_at, first.steps[0].completed_at);
        assert_eq!(repeated.merge_message_times, first.merge_message_times);
        assert_eq!(repeated.merge_updated_at, first.merge_updated_at);
        let rows = records(&repeated);
        assert!(
            rows.iter()
                .any(|row| row.kind == "step" && row.target["step"] == "1")
        );
        assert!(
            rows.iter()
                .any(|row| row.kind == "merge" && row.title == "checking: Run tests")
        );
        app.with_task("t1", |task| {
            super::super::tasks::apply_step(
                &mut task.steps[0],
                Some(StepStatus::InProgress),
                None,
                None,
                None,
            );
            Ok(())
        })
        .unwrap();
        assert!(app.task("t1").unwrap().steps[0].completed_at.is_none());
        let old: Step = serde_json::from_value(json!({"id":"1","title":"Old step","status":"done","summary":null,"verification":null,"note":null})).unwrap();
        assert!(old.completed_at.is_none());
    }

    #[tokio::test]
    async fn stale_question_options_are_rejected_without_a_terminal() {
        let app = test_support::app();
        app.store.lock().unwrap().tasks.push(test_support::task());
        let result = answer(
            State(app),
            UrlPath("t1".into()),
            Json(Answer {
                need_id: "old".into(),
                option_id: "old".into(),
            }),
        )
        .await;
        assert_eq!(result.unwrap_err().0, StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn current_question_option_sends_only_the_catalog_key() {
        let app = test_support::app();
        let mut config = app.config.lock().unwrap().clone();
        config.agents.insert("fixture".into(), json!({"command":"fixture","screens":{"approval":["Which checks"]},"remote_prompts":[{"pattern":"(?s)^Which checks\\?.*$","kind":"permission","options":[{"label":"Focused checks","semantic":"approve_once","keys":"f"},{"label":"Full suite","semantic":"approve_once","keys":"s"}]}]}));
        config.write_atomic(&app.config_file).unwrap();
        app.reload_config();
        let mut task = test_support::task();
        task.agent = Some("fixture".parse().unwrap());
        task.dispatched_at = Some(now_ms());
        app.store.lock().unwrap().tasks.push(task);
        let term = Terminal::spawn_hosted(crate::pty::Spawn {
            program: "/bin/sh", args: &["-c".into(), "stty raw -echo; printf 'Which checks?\\r\\n1. Focused checks\\r\\n2. Full suite'; answer=$(dd bs=1 count=1 2>/dev/null); printf '\\033[2J\\033[Haccepted:%s' \"$answer\"; exec sleep 30".into()], cwd: Path::new("/"), env: &[("PATH".into(),"/usr/bin:/bin".into())], cols: 90, rows: 26,
        }, |_| {}).unwrap();
        app.terms.lock().unwrap().insert("t1".into(), term.clone());
        crate::test_wait::timeout(async {
            while !term.lines(30).join("\n").contains("Full suite") {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let view = views::task_view(&app, "t1").unwrap();
        let need = current_need(&app, &view).unwrap();
        assert_eq!(need["options"][0]["label"], "Focused checks");
        let stale = answer(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(Answer {
                need_id: "stale".into(),
                option_id: need["options"][0]["option_id"].as_str().unwrap().into(),
            }),
        )
        .await;
        assert_eq!(stale.unwrap_err().0, StatusCode::CONFLICT);
        assert!(term.lines(30).join("\n").contains("Full suite"));
        let accepted = answer(
            State(app),
            UrlPath("t1".into()),
            Json(Answer {
                need_id: need["need_id"].as_str().unwrap().into(),
                option_id: need["options"][0]["option_id"].as_str().unwrap().into(),
            }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(accepted["accepted"], true);
        crate::test_wait::timeout(async {
            while !term.lines(30).join("\n").contains("accepted:f") {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn retained_checks_include_fail_then_pass_once_and_exclude_peer_logs() {
        let app = test_support::app();
        let report = |task: &str, number: u8, at: u64, passed: bool| crate::merge::CheckReport {
            tree: "tree".into(),
            reusable: true,
            result: if passed { "passed" } else { "failed" }.into(),
            entries: vec![crate::merge::CheckResult {
                stopped: false,
                command: "cargo test login".into(),
                passed,
                at,
                tail: String::new(),
            }],
            log: app
                .dot
                .join("merges")
                .join(format!("{task}-{number}.log"))
                .display()
                .to_string(),
        };
        let failed = report("t1", 1, 10, false);
        let passed = report("t1", 2, 20, true);
        let mut task = test_support::task();
        task.manual = true;
        task.check = Some(passed.clone());
        {
            let mut store = app.store.lock().unwrap();
            store.tasks.push(task);
            store.checks = vec![failed, passed, report("t10", 3, 15, false)];
        }
        let response = get(
            State(app),
            UrlPath("t1".into()),
            Query(QuerySince { since: 0 }),
        )
        .await
        .unwrap()
        .0;
        let rows = response["events"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["title"], "Check failed");
        assert_eq!(rows[1]["title"], "Check passed");
        assert!(
            rows[0]["target"]["log"]
                .as_str()
                .unwrap()
                .ends_with("t1-1.log")
        );
    }
}

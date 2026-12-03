//! Answers the folder-trust prompt of an agent in one of the project's own task
//! worktrees. The Default workspace is the repository itself; its prompt stays
//! the user's call.

use super::{App, ROOT, Shared};
use crate::adapters::Adapter;
use crate::agent_screen::{self, BlockedKind, Menu};
use crate::interaction;
use crate::model::Agent;
use crate::pty::Terminal;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

/// Runs whose trust prompt was answered or is being answered. A run is its
/// terminal; a wake or relaunch starts a new one.
static ATTEMPTED: Mutex<Vec<Weak<Terminal>>> = Mutex::new(Vec::new());

const HIGHLIGHT_WITHIN: Duration = Duration::from_secs(2);
#[cfg(not(test))]
const CLEAR_WITHIN: Duration = Duration::from_secs(10);
#[cfg(test)]
const CLEAR_WITHIN: Duration = Duration::from_secs(2);

/// Called by the monitor tick for each terminal: starts the one answer of this
/// run when the agent shows a trust dialog in its task worktree.
pub(super) fn schedule(app: &Shared, id: &str) {
    if app.run(id).is_ok_and(|run| run.reattached) {
        return;
    }
    let Some(term) = app.term(id).filter(|term| term.exit_code().is_none()) else {
        return;
    };
    if attempted(&term) {
        return;
    }
    let Some(agent) = in_task_worktree(app, id) else {
        return;
    };
    let Some(adapter) = app.adapter(Some(agent)) else {
        return;
    };
    if app.blocking_prompt(id, &term) != Some(BlockedKind::Trust) {
        return;
    }
    let lines = term.observed_screen().lines;
    let Some((menu, choice)) = agent_screen::trust_choice(&adapter, &lines) else {
        return;
    };
    if !claim(&term) {
        return;
    }
    let app = app.clone();
    let id = id.to_owned();
    tokio::spawn(async move {
        answer(&app, &id, &term, &adapter, agent, &menu, choice).await;
    });
}

/// The agent of a live task whose worktree is a folder Treadle made for it in
/// this project, never the repository itself, unless `agents.trust_worktrees`
/// is false.
fn in_task_worktree(app: &App, id: &str) -> Option<Agent> {
    let (enabled, folder) = {
        let config = app.config.lock().unwrap();
        (config.trust_worktrees(), config.worktree_dir.clone())
    };
    if id == ROOT || !enabled {
        return None;
    }
    let (agent, worktree) = {
        let store = app.store.lock().unwrap();
        let task = store.tasks.iter().find(|task| {
            task.id == id && !task.settled && !task.run.paused && !task.run.hibernated
        })?;
        (
            task.agent.filter(|agent| *agent != Agent::Shell)?,
            task.worktree.clone()?,
        )
    };
    let configured =
        crate::worktrees::root(&app.repo, folder.as_deref(), dirs::home_dir().as_deref()).ok();
    let roots = [configured, Some(app.dot.join("worktrees"))];
    (worktree != app.repo
        && roots
            .iter()
            .flatten()
            .any(|root| worktree.parent() == Some(root.as_path())))
    .then_some(agent)
}

fn attempted(term: &Arc<Terminal>) -> bool {
    ATTEMPTED
        .lock()
        .unwrap()
        .iter()
        .any(|run| std::ptr::eq(run.as_ptr(), Arc::as_ptr(term)))
}

fn claim(term: &Arc<Terminal>) -> bool {
    let mut runs = ATTEMPTED.lock().unwrap();
    runs.retain(|run| run.strong_count() > 0);
    if runs
        .iter()
        .any(|run| std::ptr::eq(run.as_ptr(), Arc::as_ptr(term)))
    {
        return false;
    }
    runs.push(Arc::downgrade(term));
    true
}

/// Gives the run back when nothing reached the dialog.
fn release(term: &Arc<Terminal>) {
    ATTEMPTED
        .lock()
        .unwrap()
        .retain(|run| !std::ptr::eq(run.as_ptr(), Arc::as_ptr(term)));
}

async fn answer(
    app: &Shared,
    id: &str,
    term: &Arc<Terminal>,
    adapter: &Adapter,
    agent: Agent,
    menu: &Menu,
    choice: usize,
) {
    if crate::pty::Host::in_blocking_pool() {
        return answer_blocking(&app, &id, &term, &adapter, agent, &menu, choice).await;
    }
    let app = app.clone();
    let id = id.to_string();
    let term = term.clone();
    let adapter = adapter.clone();
    let menu = Menu {
        options: menu.options.clone(),
        selected: menu.selected,
    };
    let executor = tokio::runtime::Handle::current();
    crate::pty::Host::blocking(move || {
        executor.block_on(answer_blocking(
            &app, &id, &term, &adapter, agent, &menu, choice,
        ))
    })
    .await
}

async fn answer_blocking(
    app: &Shared,
    id: &str,
    term: &Arc<Terminal>,
    adapter: &Adapter,
    agent: Agent,
    menu: &Menu,
    choice: usize,
) {
    let target = &menu.options[choice];
    let arrows = menu.arrows(choice);
    let moved = !arrows.is_empty();
    if moved {
        if let Err(error) =
            press(app, id, term, adapter, &menu.options[menu.selected], arrows).await
        {
            release(term);
            eprintln!("treadle: {id}: trust prompt left for you: {error}");
            return;
        }
        if !within(HIGHLIGHT_WITHIN, || highlights(adapter, term, target)).await {
            eprintln!("treadle: {id}: trust prompt left for you: \"{target}\" was not highlighted");
            return;
        }
    }
    if let Err(error) = press(app, id, term, adapter, target, b"\r".to_vec()).await {
        if !moved {
            release(term);
        }
        eprintln!("treadle: {id}: trust prompt left for you: {error}");
        return;
    }
    if !within(CLEAR_WITHIN, || {
        app.blocking_prompt(id, term) != Some(BlockedKind::Trust)
    })
    .await
    {
        eprintln!("treadle: {id}: trust prompt left for you: it did not clear");
        return;
    }
    let line = format!(
        "{id}: Trusted the worktree for {} (project opened in Treadle)",
        agent_screen::agent_name(Some(agent))
    );
    let path = app.dot.join("daemon.log");
    if let Ok(Err(error)) =
        tokio::task::spawn_blocking(move || super::log_file::append(&path, &line)).await
    {
        eprintln!("treadle: {id}: couldn't log the trusted worktree: {error}");
    }
}

/// Sends keys the way `treadle send --key` does, only while `highlighted` is
/// still the highlighted option of this run's trust dialog.
async fn press(
    app: &Shared,
    id: &str,
    term: &Arc<Terminal>,
    adapter: &Adapter,
    highlighted: &str,
    keys: Vec<u8>,
) -> Result<(), String> {
    let guard = {
        let (app, id, term) = (app.clone(), id.to_owned(), term.clone());
        let (adapter, highlighted) = (adapter.clone(), highlighted.to_owned());
        move || {
            let same_run = app
                .term(&id)
                .is_some_and(|current| Arc::ptr_eq(&current, &term));
            if same_run && highlights(&adapter, &term, &highlighted) {
                Ok(())
            } else {
                Err("the trust prompt changed".to_string())
            }
        }
    };
    super::input::agent_input(
        app,
        id,
        interaction::Input {
            keys,
            typed: true,
            guard: Some(Arc::new(guard)),
            ..Default::default()
        },
        false,
    )
    .await
    .map_err(|error| error.1)
}

fn highlights(adapter: &Adapter, term: &Terminal, option: &str) -> bool {
    agent_screen::trust_choice(adapter, &term.read_screen(usize::MAX, 0).lines)
        .is_some_and(|(menu, _)| menu.options[menu.selected] == option)
}

async fn within(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let started = Instant::now();
    loop {
        if done() {
            return true;
        }
        if started.elapsed() >= limit {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_screen::tests::screen;
    use crate::daemon::test_support::{app, task};
    use crate::model::TaskRecord;
    use crate::pty::Spawn;
    use std::path::{Path, PathBuf};

    const MARKERS: [char; 5] = ['›', '❯', '>', '●', '→'];
    const TRUST_DETAIL: &str = "The agent is waiting for you to trust this workspace.";

    /// An agent PTY that records the keys it receives while the test paints
    /// its screen: arrows move the highlight and Enter chooses.
    struct Scripted {
        term: Arc<Terminal>,
        keys: PathBuf,
        read: usize,
        frames: Vec<Vec<String>>,
        at: usize,
        moves: bool,
        clears: bool,
        arrows: usize,
        chosen: Vec<String>,
        other: Vec<u8>,
    }

    impl Scripted {
        async fn start(cwd: &Path, lines: Vec<String>) -> Self {
            let keys = cwd.join(format!("keys-{}", std::process::id()));
            let term = Terminal::spawn_hosted(
                Spawn {
                    program: "/bin/sh",
                    args: &[
                        "-c".into(),
                        "stty raw -echo; exec cat > \"$1\"".into(),
                        "agent".into(),
                        keys.display().to_string(),
                    ],
                    cwd,
                    env: &[("PATH".into(), "/usr/bin:/bin".into())],
                    cols: 100,
                    rows: 35,
                },
                |_| {},
            )
            .unwrap();
            crate::test_wait::timeout(async {
                while !keys.exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            let (frames, at) = highlight_frames(&lines);
            let agent = Self {
                term,
                keys,
                read: 0,
                frames,
                at,
                moves: true,
                clears: true,
                arrows: 0,
                chosen: Vec::new(),
                other: Vec::new(),
            };
            agent.paint();
            agent
        }

        fn paint_lines(&self, lines: &[String]) {
            self.term
                .fixture_output(format!("\x1b[2J\x1b[H{}", lines.join("\r\n")).as_bytes());
        }

        fn paint(&self) {
            self.paint_lines(&self.frames[self.at]);
        }

        fn react(&mut self) {
            let bytes = std::fs::read(&self.keys).unwrap();
            let mut rest = &bytes[self.read..];
            while let Some(&first) = rest.first() {
                if let Some(down) = [&b"\x1b[B"[..], b"\x1b[A"]
                    .iter()
                    .position(|key| rest.starts_with(key))
                {
                    self.arrows += 1;
                    if self.moves {
                        self.at = if down == 0 {
                            (self.at + 1).min(self.frames.len() - 1)
                        } else {
                            self.at.saturating_sub(1)
                        };
                        self.paint();
                    }
                    rest = &rest[3..];
                } else if first == 0x1b && rest.len() < 3 {
                    break;
                } else {
                    if first == b'\r' {
                        let frame = &self.frames[self.at];
                        let line = frame.iter().find(|line| highlighted(line).is_some());
                        self.chosen.push(line.unwrap().trim().to_owned());
                        if self.clears {
                            self.paint_lines(&["READY".into()]);
                        }
                    } else {
                        self.other.push(first);
                    }
                    rest = &rest[1..];
                }
            }
            self.read = bytes.len() - rest.len();
        }

        fn received_nothing(&self) -> bool {
            self.arrows == 0 && self.chosen.is_empty() && self.other.is_empty()
        }
    }

    fn highlighted(line: &str) -> Option<usize> {
        let marker = line.chars().position(|c| c != ' ')?;
        MARKERS
            .contains(&line.chars().nth(marker)?)
            .then_some(marker)
    }

    /// The screen with the highlight on each option in turn, and the option
    /// highlighted at first.
    fn highlight_frames(lines: &[String]) -> (Vec<Vec<String>>, usize) {
        let at = lines.iter().position(|line| highlighted(line).is_some());
        let Some(at) = at else {
            return (vec![lines.to_vec()], 0);
        };
        let marker = highlighted(&lines[at]).unwrap();
        let chars: Vec<_> = lines[at].chars().collect();
        let column = marker
            + 1
            + chars[marker + 1..]
                .iter()
                .take_while(|c| **c == ' ')
                .count();
        let option = |line: &String| {
            let indent = line.chars().take_while(|c| *c == ' ').count();
            indent == column && line.chars().count() > column
        };
        let edge =
            |line: &String| line.trim().is_empty() || !line.starts_with(' ') && !option(line);
        let first = lines[..at]
            .iter()
            .rposition(edge)
            .map_or(0, |edge| edge + 1);
        let last = lines[at + 1..]
            .iter()
            .position(edge)
            .map_or(lines.len(), |edge| at + 1 + edge);
        let options: Vec<_> = (first..last)
            .filter(|index| *index == at || option(&lines[*index]))
            .collect();
        let frames = options
            .iter()
            .map(|target| {
                let mut frame = lines.to_vec();
                let mut from: Vec<_> = frame[at].chars().collect();
                let mark = from[marker];
                from[marker] = ' ';
                frame[at] = from.into_iter().collect();
                let mut to: Vec<_> = frame[*target].chars().collect();
                to[marker] = mark;
                frame[*target] = to.into_iter().collect();
                frame
            })
            .collect();
        (
            frames,
            options.iter().position(|index| *index == at).unwrap(),
        )
    }

    fn worker(app: &Shared, agent: Agent, worktree: PathBuf) {
        std::fs::create_dir_all(&worktree).unwrap();
        app.store.lock().unwrap().tasks.push(TaskRecord {
            agent: Some(agent),
            worktree: Some(worktree),
            dispatched_at: Some(1),
            ..task()
        });
    }

    async fn launch(app: &Shared, id: &str, cwd: &Path, lines: Vec<String>) -> Scripted {
        let agent = Scripted::start(cwd, lines).await;
        app.terms
            .lock()
            .unwrap()
            .insert(id.into(), agent.term.clone());
        agent
    }

    /// Ticks like the monitor until `done` or `limit`.
    async fn tick(
        app: &Shared,
        id: &str,
        agent: &mut Scripted,
        limit: Duration,
        done: impl Fn(&Scripted) -> bool,
    ) -> bool {
        let started = Instant::now();
        loop {
            schedule(app, id);
            agent.react();
            if done(agent) {
                return true;
            }
            if started.elapsed() >= limit {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    fn log(app: &App) -> String {
        std::fs::read_to_string(app.dot.join("daemon.log")).unwrap_or_default()
    }

    #[tokio::test]
    async fn task_worktree_trust_prompts_are_answered_once_per_run() {
        for (file, agent, option, name) in [
            (
                "claude-trust.txt",
                Agent::Claude,
                "❯ Yes, I trust this folder",
                "Claude Code",
            ),
            (
                "codex-trust.txt",
                Agent::Codex,
                "› 1. Trust and continue",
                "Codex",
            ),
            (
                "codex-trust-local.txt",
                Agent::Codex,
                "› 1. Trust and continue",
                "Codex",
            ),
            ("pi-trust.txt", "pi".parse().unwrap(), "→ Trust", "pi"),
        ] {
            let app = app();
            let worktree = app.repo.join(".treadle/worktrees/t1");
            worker(&app, agent, worktree.clone());
            let lines = screen(file);
            let mut scripted = launch(&app, "t1", &worktree, lines.clone()).await;
            let line = format!("t1: Trusted the worktree for {name} (project opened in Treadle)");
            assert!(
                tick(&app, "t1", &mut scripted, Duration::from_secs(10), |_| log(
                    &app
                )
                .contains(&line))
                .await,
                "{file}: {:?}",
                scripted.chosen
            );
            assert_eq!(scripted.chosen, [option], "{file}");
            assert!(scripted.other.is_empty(), "{file}");
            let arrows = scripted.arrows;

            // The prompt comes back in the same run: it stays for the user.
            let (_, at) = highlight_frames(&lines);
            scripted.at = at;
            scripted.paint();
            tick(
                &app,
                "t1",
                &mut scripted,
                Duration::from_millis(1500),
                |_| false,
            )
            .await;
            assert_eq!(scripted.chosen.len(), 1, "{file}");
            assert_eq!(scripted.arrows, arrows, "{file}");
            assert_eq!(
                app.blocking_prompt("t1", &scripted.term),
                Some(BlockedKind::Trust)
            );
            assert_eq!(log(&app).matches(&line).count(), 1, "{file}");
            scripted.term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn the_default_workspace_keeps_its_trust_prompt_for_the_user() {
        let app = app();
        {
            let mut root = app.root.lock().unwrap();
            root.agent = Some(Agent::Claude);
            root.dispatched_at = Some(1);
        }
        let repo = app.repo.clone();
        let mut scripted = launch(&app, ROOT, &repo, screen("claude-trust.txt")).await;
        tick(
            &app,
            ROOT,
            &mut scripted,
            Duration::from_millis(1500),
            |_| false,
        )
        .await;
        assert!(scripted.received_nothing());
        assert_eq!(
            app.root_view(Default::default()).workspace_status.detail,
            TRUST_DETAIL
        );
        scripted.term.kill_and_wait().await;

        // Tasks outside a Treadle task worktree are left alone too.
        for worktree in [app.repo.clone(), app.repo.join("elsewhere/t1")] {
            let app = super::super::test_support::app();
            worker(&app, Agent::Claude, worktree.clone());
            let mut scripted = launch(&app, "t1", &worktree, screen("claude-trust.txt")).await;
            tick(
                &app,
                "t1",
                &mut scripted,
                Duration::from_millis(1000),
                |_| false,
            )
            .await;
            assert!(scripted.received_nothing(), "{}", worktree.display());
            scripted.term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn trust_worktrees_false_answers_nothing() {
        let app = app();
        app.config.lock().unwrap().agents.trust_worktrees = Some(false);
        let worktree = app.repo.join(".treadle/worktrees/t1");
        worker(&app, Agent::Codex, worktree.clone());
        let mut scripted = launch(&app, "t1", &worktree, screen("codex-trust-local.txt")).await;
        tick(
            &app,
            "t1",
            &mut scripted,
            Duration::from_millis(1500),
            |_| false,
        )
        .await;
        assert!(scripted.received_nothing());
        assert_eq!(
            app.blocking_prompt("t1", &scripted.term),
            Some(BlockedKind::Trust)
        );
        scripted.term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn unclear_or_stuck_trust_prompts_are_left_for_the_user() {
        let unclear = "Do you trust the files in this folder?\n❯ 1. Open restricted\n  2. Quit\nEnter to confirm · Esc to cancel";
        for (agent, lines) in [
            ("grok".parse().unwrap(), screen("grok-trust.txt")),
            (Agent::Claude, unclear.lines().map(str::to_owned).collect()),
        ] {
            let app = app();
            let worktree = app.repo.join(".treadle/worktrees/t1");
            worker(&app, agent, worktree.clone());
            let mut scripted = launch(&app, "t1", &worktree, lines).await;
            tick(
                &app,
                "t1",
                &mut scripted,
                Duration::from_millis(1500),
                |_| false,
            )
            .await;
            assert!(scripted.received_nothing(), "{agent:?}");
            assert_eq!(
                app.blocking_prompt("t1", &scripted.term),
                Some(BlockedKind::Trust)
            );
            scripted.term.kill_and_wait().await;
        }

        // A highlight that never moves gets no Enter; a prompt that never
        // clears is not recorded. Neither is answered again.
        for (moves, clears) in [(false, true), (true, false)] {
            let app = app();
            let worktree = app.repo.join(".treadle/worktrees/t1");
            worker(&app, Agent::Claude, worktree.clone());
            let mut scripted = launch(&app, "t1", &worktree, screen("claude-trust.txt")).await;
            scripted.moves = moves;
            scripted.clears = clears;
            tick(
                &app,
                "t1",
                &mut scripted,
                HIGHLIGHT_WITHIN + CLEAR_WITHIN + Duration::from_secs(1),
                |_| false,
            )
            .await;
            assert_eq!(scripted.arrows, 1, "moves {moves}");
            assert_eq!(scripted.chosen.len(), usize::from(moves), "moves {moves}");
            assert!(!log(&app).contains("Trusted the worktree"));
            assert_eq!(
                app.blocking_prompt("t1", &scripted.term),
                Some(BlockedKind::Trust)
            );
            scripted.term.kill_and_wait().await;
        }
    }
}

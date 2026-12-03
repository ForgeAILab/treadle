//! Review policy and verdict application, independent of process launch and HTTP.

use crate::model::{StepStatus, TaskRecord, TaskStatus};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[path = "daemon/review/module_scope.rs"]
pub(crate) mod module_scope;
#[path = "daemon/review/range.rs"]
pub mod range;

const EVIDENCE_OVERTURNED: &str = "Review pass overturned by the evidence gate.\n\n";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Human {
    #[default]
    Off,
    AfterAgent,
    InsteadOfAgent,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ProfileReview {
    Enabled(bool),
    Settings {
        enabled: Option<bool>,
        human: Option<Human>,
    },
}

impl ProfileReview {
    pub fn enabled(&self) -> Option<bool> {
        match self {
            Self::Enabled(enabled) => Some(*enabled),
            Self::Settings { enabled, .. } => *enabled,
        }
    }

    pub fn human(&self) -> Option<Human> {
        match self {
            Self::Enabled(_) => None,
            Self::Settings { human, .. } => *human,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VisualCheck {
    #[serde(default)]
    pub terminal_allowed: bool,
    #[serde(default)]
    pub captures: Vec<crate::evidence::Evidence>,
    pub directory: PathBuf,
    #[serde(default)]
    pub screenshots: Vec<PathBuf>,
    #[serde(default)]
    pub skipped: bool,
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct EvidenceSource {
    pub head: Option<String>,
    pub reused: Option<VisualCheck>,
}

impl EvidenceSource {
    pub fn read(directory: &Path) -> anyhow::Result<Self> {
        match std::fs::read(directory.join("evidence-source.json")) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn write(&self, directory: &Path) -> anyhow::Result<()> {
        std::fs::write(
            directory.join("evidence-source.json"),
            serde_json::to_vec(self)?,
        )?;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReviewState {
    Running,
    Passed,
    Changes,
    Failed,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Pass,
    Changes,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Criterion {
    pub id: String,
    pub pass: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

pub fn parse_criteria(
    passes: Vec<String>,
    failures: Vec<String>,
) -> anyhow::Result<Vec<Criterion>> {
    let mut criteria: Vec<_> = passes
        .into_iter()
        .map(|id| Criterion {
            id,
            pass: true,
            note: None,
        })
        .collect();
    for failure in failures {
        let (id, note) = failure
            .split_once(':')
            .ok_or_else(|| anyhow::anyhow!("--fail must be 'AC<digits>: reason'"))?;
        anyhow::ensure!(!note.trim().is_empty(), "--fail {id} needs a reason");
        criteria.push(Criterion {
            id: id.into(),
            pass: false,
            note: Some(note.trim().into()),
        });
    }
    Ok(criteria)
}

pub fn validate_criteria(
    acceptance: &[crate::specs::Acceptance],
    verdict: Verdict,
    criteria: &[Criterion],
) -> anyhow::Result<()> {
    let mut seen = std::collections::BTreeSet::new();
    for criterion in criteria {
        anyhow::ensure!(
            crate::specs::acceptance_id(&criterion.id),
            "malformed acceptance id {}",
            criterion.id
        );
        anyhow::ensure!(
            acceptance.iter().any(|ac| ac.id == criterion.id),
            "unknown acceptance id {}",
            criterion.id
        );
        anyhow::ensure!(
            seen.insert(&criterion.id),
            "duplicate ruling for {}",
            criterion.id
        );
        anyhow::ensure!(
            criterion.pass
                || criterion
                    .note
                    .as_ref()
                    .is_some_and(|note| !note.trim().is_empty()),
            "failed {} needs a reason",
            criterion.id
        );
    }
    for ac in acceptance {
        anyhow::ensure!(
            seen.contains(&ac.id),
            "missing ruling for {} (use --pass or --fail)",
            ac.id
        );
    }
    anyhow::ensure!(
        verdict != Verdict::Pass || criteria.iter().all(|criterion| criterion.pass),
        "review pass cannot contain failed acceptance criteria"
    );
    Ok(())
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FixProgress {
    pub rounds: u8,
    pub limit: u8,
    pub sent_for: Option<String>,
    pub exhausted: bool,
}

impl FixProgress {
    pub fn active(&self, review: Option<&Review>) -> bool {
        review.is_some_and(|review| {
            review.state == ReviewState::Changes
                && review.reviewer != "you"
                && self.sent_for.as_deref() == Some(&review.reviewer)
        })
    }

    pub fn reason(&self, review: Option<&Review>) -> Option<String> {
        (self.exhausted
            && review.is_some_and(|review| {
                review.state == ReviewState::Changes
                    && self.sent_for.as_deref() != Some(&review.reviewer)
            }))
        .then(|| {
            format!(
                "Review asked for changes {} times",
                self.rounds.saturating_add(1)
            )
        })
    }
}

pub fn fix_message(review: &Review, round: u8, limit: u8) -> String {
    if review.reviewer == "you" {
        return format!(
            "You requested changes:\n\n{}\n\nAdd a work step, address the notes, and mark it done to request another review.",
            review.summary.as_deref().unwrap_or_default()
        );
    }
    let failed = review
        .criteria
        .iter()
        .filter(|criterion| !criterion.pass)
        .map(|criterion| {
            format!(
                "Failed: {}: {}\n",
                criterion.id,
                criterion.note.as_deref().unwrap_or_default()
            )
        })
        .collect::<String>();
    let failed = if failed.is_empty() {
        failed
    } else {
        format!("{failed}\n")
    };
    format!(
        "Review {} asked for changes (round {round} of {limit}):\n\n{failed}{}\n\nFix what belongs to your task. Add a step with `treadle step add \"Address review round {round}\"`, do it, and mark it done; that starts the next review. If a finding isn't yours to fix (another agent's paths, or a check you can't run), say so in that step's summary.",
        review.reviewer,
        review.summary.as_deref().unwrap_or_default()
    )
}

/// Review-prep checks for a round that started while they ran.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrepChecks {
    /// Still running; a pass waits for them.
    Running,
    /// The reviewer passed: "passed, waiting for checks". The pass applies
    /// when the checks pass on the pinned tree.
    Held,
    /// Passed on the pinned tree; the running reviewer has not been told yet.
    Passed,
    /// Failed; the round ended without a verdict.
    Failed,
}

/// The exact change a round covers. Rounds saved before pins have no head and
/// follow the step count alone.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pin {
    /// A peer's pinned pass reached the base branch; later branch work cannot reopen it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub landed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<range::Range>,
    /// Branch head the round reviews (full sha; API views carry the short form).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// `git patch-id --stable` of the task's diff from its base at `head`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_id: Option<String>,
    /// Branch head last compared with `head`, when the branch has moved past it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved_to: Option<String>,
    /// A pass whose branch gained commits that change the task's diff.
    #[serde(default)]
    pub stale: bool,
    /// Review-prep checks of the pinned tree, for a round that started before
    /// they finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<PrepChecks>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Review {
    #[serde(default)]
    pub criteria: Vec<Criterion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual: Option<VisualCheck>,
    pub reviewer: String,
    pub state: ReviewState,
    pub summary: Option<String>,
    pub at_steps: usize,
    pub requested_at: u64,
    pub finished_at: Option<u64>,
    #[serde(flatten)]
    pub pin: Pin,
}

impl Review {
    /// A pass pinned to a head the branch has since left with new task changes.
    pub fn stale(&self) -> bool {
        self.state == ReviewState::Passed && self.pin.head.is_some() && self.pin.stale
    }

    /// A pass recorded while the review-prep checks run: "passed, waiting for
    /// checks". The round stays running until they pass on the pinned tree.
    pub fn held(&self) -> bool {
        self.state == ReviewState::Running && self.pin.checks == Some(PrepChecks::Held)
    }

    /// The API copy: pinned commits as short shas.
    pub fn for_view(mut self) -> Self {
        self.pin.stale = self.stale();
        for sha in [&mut self.pin.head, &mut self.pin.moved_to]
            .into_iter()
            .flatten()
        {
            if let Some((end, _)) = sha.char_indices().nth(7) {
                sha.truncate(end);
            }
        }
        self
    }

    /// `passed at 3f2a91c`, with `, stale (branch is at fdd1441)` for a stale pass.
    pub fn pin_words(&self) -> Option<String> {
        let short = |sha: &str| sha.get(..7).unwrap_or(sha).to_owned();
        let head = self.pin.head.as_deref()?;
        let state = match self.state {
            ReviewState::Running if self.held() => "passed, waiting for checks",
            ReviewState::Running => "running",
            ReviewState::Passed => "passed",
            ReviewState::Changes => "changes requested",
            ReviewState::Failed => "failed",
        };
        let mut words = format!("{state} at {}", short(head));
        if self.stale() {
            words.push_str(", stale");
            if let Some(branch) = self.pin.moved_to.as_deref() {
                words.push_str(&format!(" (branch is at {})", short(branch)));
            }
        }
        Some(words)
    }

    pub fn evidence_rejected(&self) -> bool {
        self.state == ReviewState::Failed
            && self
                .summary
                .as_deref()
                .is_some_and(|summary| summary.starts_with(EVIDENCE_OVERTURNED))
    }

    pub fn delivery_id(&self) -> String {
        if self.reviewer == "you" {
            format!("you:{}", self.requested_at)
        } else {
            self.reviewer.clone()
        }
    }

    pub fn view(&self, stopped_at: Option<u64>) -> Self {
        let mut view = self.clone();
        // A held pass already has its verdict; its reviewer was released.
        if self.state == ReviewState::Running
            && !self.held()
            && let Some(at) = stopped_at
        {
            view.state = ReviewState::Failed;
            view.summary = Some("Reviewer stopped without a verdict".into());
            view.finished_at = Some(at);
        }
        view
    }
}

/// Whether this round still speaks for the task's latest work: the same work
/// steps and, for a pinned pass, the same change.
pub fn current(task: &TaskRecord, review: &Review) -> bool {
    review.at_steps == task.work_steps() && !review.stale()
}

/// A pass that covers the task's latest work.
pub fn pass_current(task: &TaskRecord, review: &Review) -> bool {
    review.state == ReviewState::Passed && current(task, review)
}

pub fn eligible(task: &TaskRecord, activity: TaskStatus, compacting: bool, running: bool) -> bool {
    task.merge_of.is_none()
        && task.review_of.is_none()
        && !task.settled
        && task.dispatched_at.is_some()
        && task.work_steps() > task.plan.planning_steps
        && task.steps.iter().all(|s| s.status == StepStatus::Done)
        && matches!(
            activity,
            TaskStatus::Idle | TaskStatus::Exited | TaskStatus::Hibernated
        )
        && !compacting
        && !running
        && task
            .review
            .as_ref()
            .is_none_or(|review| !current(task, review) || evidence_retry_due(task))
}

pub fn evidence_retry_due(task: &TaskRecord) -> bool {
    task.review.as_ref().is_some_and(|review| {
        review.at_steps == task.work_steps()
            && review.evidence_rejected()
            && !task.review_history.iter().any(|previous| {
                previous.at_steps == review.at_steps && previous.evidence_rejected()
            })
    })
}

/// Only release the run that produced this verdict; a later wake is a follow-up.
pub fn release_ready(
    task: &TaskRecord,
    verdict: &Review,
    activity: TaskStatus,
    compacting: bool,
    quiet_since: Option<u64>,
    now: u64,
    immediate: bool,
) -> bool {
    let Some(finished) = verdict.finished_at else {
        return false;
    };
    task.review_of.is_some()
        && verdict.reviewer == task.id
        && (matches!(verdict.state, ReviewState::Passed | ReviewState::Changes)
            || verdict.held()
            || verdict.evidence_rejected())
        && !task.settled
        && task.run.running
        && !task.run.hibernated
        && task.run.wakes == 0
        && task.run.session.is_some()
        && task.run.started_at.is_some_and(|at| at <= finished)
        && !compacting
        && (immediate
            || (activity == TaskStatus::Idle
                && now.saturating_sub(quiet_since.unwrap_or(finished).max(finished)) >= 1_500))
}

pub fn current_round<'a>(task: &'a TaskRecord, reviewer: &str) -> anyhow::Result<&'a Review> {
    let round = task.review.as_ref().ok_or_else(|| {
        anyhow::anyhow!("review round ended; no current reviewer for {}", task.id)
    })?;
    anyhow::ensure!(
        round.reviewer == reviewer,
        "review round ended; current reviewer is {}",
        round.reviewer
    );
    anyhow::ensure!(
        !task.settled && round.state == ReviewState::Running && !round.held(),
        "this round already has a verdict; ask the manager to start a new round (POST /api/tasks/{}/review); current reviewer is {}",
        task.id,
        round.reviewer
    );
    Ok(round)
}

pub fn apply_verdict(
    tasks: &mut [TaskRecord],
    reviewer: &str,
    verdict: Verdict,
    summary: &str,
    criteria: &[Criterion],
    now: u64,
) -> bool {
    if summary.trim().is_empty() {
        return false;
    }
    let Some(target) = tasks
        .iter()
        .find(|t| t.id == reviewer)
        .and_then(|t| t.review_of.clone())
    else {
        return false;
    };
    let Some(target) = tasks.iter_mut().find(|t| t.id == target) else {
        return false;
    };
    if current_round(target, reviewer).is_err()
        || validate_criteria(&target.acceptance, verdict, criteria).is_err()
    {
        return false;
    }
    let Some(review) = target.review.as_mut() else {
        return false;
    };
    if review.reviewer != reviewer || review.state != ReviewState::Running {
        return false;
    }
    // A pass before the review-prep checks finish waits for them; requested
    // changes go to the worker at once.
    (review.state, review.pin.checks) = match (verdict, review.pin.checks) {
        (Verdict::Pass, Some(PrepChecks::Running)) => {
            (ReviewState::Running, Some(PrepChecks::Held))
        }
        (Verdict::Pass, _) => (ReviewState::Passed, None),
        (Verdict::Changes, _) => (ReviewState::Changes, None),
    };
    review.summary = Some(summary.trim().into());
    review.criteria = criteria.to_vec();
    review.finished_at = Some(now);
    true
}

#[cfg(test)]
pub fn prompt(task: &TaskRecord, exe: &Path, visual_directory: Option<&Path>) -> String {
    prompt_with_peers(task, exe, visual_directory, &[])
}

#[cfg(test)]
pub fn prompt_with_peers(
    task: &TaskRecord,
    exe: &Path,
    visual_directory: Option<&Path>,
    peers: &[TaskRecord],
) -> String {
    prompt_with_module_scope(
        task,
        exe,
        visual_directory,
        peers,
        None,
        &[],
        &module_scope::Base::Recorded(task.base_sha.clone()),
        None,
    )
}

pub fn append_instructions(prompt: &mut String, config: &crate::config::Config) {
    let mut instructions: Vec<_> = [&config.layers.global, &config.layers.project]
        .into_iter()
        .filter_map(|layer| layer.get("review")?.get("instructions")?.as_str())
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .collect();
    if instructions.is_empty()
        && let Some(text) = config.review.instructions.as_deref().map(str::trim)
        && !text.is_empty()
    {
        instructions.push(text);
    }
    if instructions.is_empty() {
        return;
    }
    prompt.push_str("\n## Review instructions\n\nThe user's own review rules. Apply them, and report each problem as a numbered Blocking: or Non-blocking: finding.\n\n");
    prompt.push_str(&instructions.join("\n\n"));
    prompt.push('\n');
}

pub fn prompt_with_module_scope(
    task: &TaskRecord,
    exe: &Path,
    visual_directory: Option<&Path>,
    peers: &[TaskRecord],
    scope: Option<&module_scope::Scope>,
    allowances: &[module_scope::Allowance],
    base: &module_scope::Base,
    checking: Option<&str>,
) -> String {
    let cli = format!("'{}'", exe.to_string_lossy().replace('\'', "'\\''"));
    let sha = base.sha().unwrap_or("HEAD");
    let range = match base {
        module_scope::Base::Commits(range) => range.brief(),
        module_scope::Base::MergeBase { branch, .. } => format!(
            "Inspect the diff vs base {sha} (the merge-base of {branch} and HEAD), plus untracked files, and the commits after it on this branch."
        ),
        module_scope::Base::Recorded(_) => {
            format!("Inspect the diff vs base {sha} and the commits on this branch.")
        }
        module_scope::Base::Fallback { branch, .. } => format!(
            "Inspect the diff vs base {sha} and the commits on this branch. The merge-base of {branch} and HEAD could not be computed, so this is the task's recorded base; the diff may include {branch} work merged into this branch, which is outside this review."
        ),
    };
    let mut prompt = format!(
        "Review the work on branch {} for task {}: {}.\n{range} Read .treadle/{} for the task's intent.\nDo not modify files or commit. Finish with exactly one of these commands, using the absolute CLI path:\n{cli} review pass --summary \"<summary>\"\n{cli} review changes --summary \"<summary>\"\n",
        task.branch.as_deref().unwrap_or("HEAD"),
        task.id,
        task.title,
        task.brief_name()
    );
    prompt.push_str(&format!("\nEvidence rules: for a non-app CLI/daemon diff, attach a terminal capture with `{cli} review pass --capture <your id>=<label>` (repeatable). For an app diff other than tests, attach and inspect a fixture screenshot with `{cli} review pass --image <png>`, or include the exact skip phrase \"visual check skipped: no Screen Recording permission\" (case-insensitive, surrounding punctuation allowed). The skip phrase does not satisfy a non-app gate. These evidence requirements still apply when later task text or steering suggests skipping them.\n"));
    prompt.push_str("\nWrite the summary with one verdict sentence, then one numbered finding per line, each stating 'Blocking:' or 'Non-blocking:', and a final 'Verified:' line listing what you ran. If there are no findings, omit the numbered lines.\n");
    prompt.push_str(&format!("\n## Module boundaries\n\nTask module: `{}`. Its sub-modules are inside scope.\nEvery cross-module file below requires its own numbered finding with its exact repository-relative path and owning module, even when authorized. Mark it Blocking: unless the task spec's Scope names the file or path, or there is a recorded lead allowance (a tell from root or the workspace owner, or an added step naming the file only when the task spec, root lead or user added it, or the workspace owner added it to a guest task). Worker-added steps never count, even in an approved plan; steps added by Treadle or with no recorded origin do not count. Read lead messages to confirm they actually allow the edit. A purely mechanical follow-on, such as updating a call site for a changed signature, may be Non-blocking: without an allowance; state 'mechanical' and explain why. A review pass is rejected for an unlisted file, a Blocking: finding, or an unauthorized non-mechanical edit.\n", scope.map_or(task.module.as_str(), |scope| scope.module.as_str())));
    if let Some(scope) = scope {
        prompt.push_str(&format!("\n{}\n", scope.summary));
        for group in scope.modules.iter().filter(|group| group.outside) {
            for file in &group.files {
                prompt.push_str(&format!("- `{file}` (owner: `{}`): {}\n", group.module, module_scope::permission(task, file, allowances).unwrap_or_else(|| "no Scope or lead allowance recorded; Blocking: unless purely mechanical".into())));
            }
        }
    }
    if !task.acceptance.is_empty() {
        prompt.push_str("\nRule on every acceptance criterion exactly once: append --pass AC1 for each passing criterion or --fail \"AC2: reason\" for each failure. A pass verdict cannot include --fail. Changes may include all passing criteria for issues outside this checklist.\n");
        prompt.push_str(&crate::specs::acceptance_md(&task.acceptance));
        prompt.push_str("\n## Review scope\n");
    }
    prompt.push_str(&format!("\nEvidence: CLI, daemon and TUI behaviour uses `{cli} capture <terminal> --label <what was verified>` or verdict `--capture <terminal>=<label>` (repeatable). GUI evidence uses a fixture launched with `cua launch`, then `capture --image <png>` or verdict `--image <png>`. Never use cua on the user's live windows. Terminal captures satisfy the visual gate for non-app code; app UI changes require fixture screenshots.\n"));
    if !task.owns.is_empty() && !matches!(base, module_scope::Base::Commits(_)) {
        prompt.push_str(&format!("\nReview only this task's owns ({}) and shares ({}). Use `{cli} diff {}` for its scoped diff. Other agents' changes are outside this review.\n", task.owns.join(", "), task.shares.join(", "), task.id));
    }
    for peer in peers.iter().filter(|p| {
        p.id != task.id && !p.settled && p.worktree.is_some() && p.worktree == task.worktree
    }) {
        prompt.push_str(&format!(
            "Workspace peer {} ({}): owns [{}], shares [{}]. Do not review this peer's work.\n",
            peer.id,
            peer.title,
            peer.owns.join(", "),
            peer.shares.join(", ")
        ));
    }
    if let Some(tree) = checking {
        prompt.push_str(&format!("\nReview-prep checks for tree {tree} are running. Treadle sends you their result when they finish. Until then, review the code: do not build, run the suites, launch fixtures or capture terminal evidence. A pass submitted before the result is held as \"passed, waiting for checks\" and applies only when the checks pass on this tree. If they fail, this review ends without a verdict and the worker fixes them first.\n"));
    } else if let Some(check) = &task.check {
        prompt.push('\n');
        prompt.push_str(&recorded_checks(check));
        prompt.push_str("Do not rebuild or re-run the suites unless investigating a failure. Focus on the code and the screens.\n");
    }
    if let Some(directory) = visual_directory {
        let directory = crate::guide::command(directory);
        let wait = if checking.is_some() {
            "Wait for Treadle's check result first. "
        } else {
            ""
        };
        prompt.push_str(&format!(r#"
Visual check required: this diff changes app/ code other than tests. Read app/DESIGN.md and the task's acceptance criteria.
Every diff touching app/ code other than tests, including fixtures and assets, requires at least one fixture launch and screenshot capture, even when no UI code or screen changed. In that case, launch and capture the workspace screen. Do not mark the visual check not applicable; only missing Screen Recording permission may skip the capture. A screen_recording_state of not_working (Screen Recording is allowed but captures fail) counts as missing permission and uses the same skip phrase.
1. {wait}Reuse the executables the recorded checks built and launch without `--build`. Do not rebuild existing executables or re-run suites. Only when the release app for this tree is missing, add `--build "cd app && cargo build --release --offline"` to the launch below; it requires Zig 0.17.x on PATH or selected with `ZIG`. Launches and their builds take a priority check slot, so they do not wait behind worker checks. If the CLI is missing, build only it with `cargo build`.
2. Create a temporary fixture directory: `fixture_dir=$(mktemp -d /tmp/treadle-review.XXXXXX)`. Ask the daemon to launch this worktree's app: `app_pid=$({cli} cua launch "$PWD/app/target/release/treadle-app" --env "TREADLE_BIN=$PWD/target/debug/treadle" -- --fixture "$fixture_dir" --screen workspace)`. Use this absolute installed CLI for cua; it discovers the private socket through TREADLE_SOCKET or the project marker. Do not substitute a TCP URL. Fixture launch isolates HOME and creates a disposable project. Use --select workspace or report; --screen report opens a settled report, --screen specs opens the Specs tree, and --screen settings --page <profiles|review|monitor|workspaces|safety|notifications|connection|permissions|skills|delivery> opens a Settings page. Relaunch for each changed screen.
3. Wait for the window and data to settle, then run `shot=$({cli} cua screenshot --pid "$app_pid")` and `cp "$shot" {directory}/<screen>.png`. For Settings, run `{cli} cua apps`, find that pid's window titled Settings, and capture it with `cua screenshot --window <id>`. Capture the screens affected by this task, including the workspace with a live terminal. The daemon writes each original PNG under this task's .treadle/cua/; copy it into the review directory so the verdict retains it. Never capture the full screen.
4. Open and look at every PNG using your image-viewing tool. Rule explicitly on layout, alignment, clipping and text against the acceptance criteria and app/DESIGN.md. Include those rulings and screenshot paths in the verdict summary. Request changes for visual defects.
If cua reports missing Screen Recording permission or Screen Recording is allowed but not working, continue the code review and include "visual check skipped: no Screen Recording permission" in the verdict (case-insensitive, surrounding punctuation allowed). Ask the user to use Treadle Settings > Permissions > Allow… or Open System Settings, then Reopen Treadle. Accessibility is also needed for AX and input; record missing Accessibility as an interaction-check limitation. Do not request grants or open System Settings from agent code. A build or fixture failure is a review finding, not a permission skip.
The instruction not to modify files allows build output, fixture data and review screenshots only; do not edit product source.
Close what you launch: after all captures and interactions for each fixture, run `{cli} cua close "$app_pid"` before relaunching or submitting a verdict, including after capture failures. Use `{cli} cua close --all` to close all apps launched by this reviewer. The daemon also closes task-owned launches on step done, verdict, more than 10 minutes idle, and hibernation.
"#));
        let words = std::iter::once(task.prompt.as_str())
            .chain(
                task.acceptance
                    .iter()
                    .map(|criterion| criterion.text.as_str()),
            )
            .collect::<Vec<_>>()
            .join("\n")
            .to_ascii_lowercase();
        if words.split(|c: char| !c.is_alphanumeric()).any(|word| {
            matches!(
                word,
                "click"
                    | "key"
                    | "keyboard"
                    | "interaction"
                    | "press"
                    | "tap"
                    | "toggle"
                    | "type"
                    | "drag"
                    | "scroll"
                    | "button"
            )
        }) {
            prompt.push_str(&format!("\nInteraction check required by this task: use `{cli} cua ax --pid \"$app_pid\"` to find the named control, then `{cli} cua click <x> <y> --window <id>` (window-relative points) and the relevant `cua key <combo>`. Capture the resulting state. Input raises the target and restores the previously frontmost app; verify the named interaction and focus restoration in the verdict.\n"));
        }
    }
    prompt
}

/// The recorded check: its tree, result, log and one line per command.
fn recorded_checks(check: &crate::merge::CheckReport) -> String {
    let mut text = format!(
        "Recorded checks for tree {}: {}. Log: {}.\n",
        check.tree, check.result, check.log
    );
    for entry in &check.entries {
        text.push_str(&format!(
            "{}: {} (at {})\n",
            if entry.passed { "pass" } else { "fail" },
            entry.command,
            entry.at
        ));
    }
    text
}

/// What Treadle tells a reviewer that started before its review-prep checks
/// finished, once they pass.
pub fn checks_passed_message(check: &crate::merge::CheckReport) -> String {
    format!(
        "Review-prep checks passed.\n{}Visual checks may now reuse the executables these checks built. Do not rebuild or re-run the suites unless investigating a failure.",
        recorded_checks(check)
    )
}

/// Freeze evidence into the verdict. Only an explicitly checked test-only diff
/// may reuse an earlier round's captures.
pub fn finish_visual(review: &mut Review, directory: &Path) {
    let passed = review.state == ReviewState::Passed || review.held();
    let Some(visual) = &mut review.visual else {
        return;
    };
    let summary = review.summary.get_or_insert_default();
    visual.skipped = !visual.terminal_allowed
        && summary
            .to_ascii_lowercase()
            .contains("visual check skipped: no screen recording permission");
    let source = EvidenceSource::read(&visual.directory);
    let mut files = screenshot_files(&visual.directory);
    if let Ok(source) = &source
        && let Some(reused) = &source.reused
    {
        files.extend(reused.screenshots.clone());
        for capture in &reused.captures {
            if !visual
                .captures
                .iter()
                .any(|current| current.id == capture.id)
            {
                visual.captures.push(capture.clone());
            }
        }
    }
    files.extend(
        visual
            .captures
            .iter()
            .filter_map(|capture| match &capture.content {
                crate::evidence::Content::Image { path } => Some(path.clone()),
                _ => None,
            }),
    );
    files.sort();
    files.dedup();
    visual.screenshots.clear();
    let retained = (|| -> anyhow::Result<()> {
        std::fs::create_dir_all(directory)?;
        let source = source?;
        for file in files {
            let destination = directory.join(file.file_name().unwrap_or_default());
            if !same_file(&file, &destination) {
                std::fs::copy(&file, &destination)?;
            }
            visual.screenshots.push(destination);
        }
        EvidenceSource {
            head: source.head,
            reused: None,
        }
        .write(directory)?;
        Ok(())
    })();
    if let Err(error) = retained {
        review.state = ReviewState::Changes;
        summary.push_str(&format!("\n\nCould not retain visual evidence: {error}"));
    }
    visual.directory = directory.to_owned();
    for capture in &mut visual.captures {
        if let crate::evidence::Content::Image { path } = &mut capture.content {
            if let Some(name) = path.file_name() {
                *path = directory.join(name);
            }
        }
    }
    if visual.skipped {
        if !summary.contains("System Settings") {
            summary.push_str(&format!("\n\n{}", crate::snap::PERMISSION_HELP));
        }
    } else if visual.screenshots.is_empty()
        && !(visual.terminal_allowed
            && visual.captures.iter().any(|capture| {
                matches!(capture.content, crate::evidence::Content::Terminal { .. })
            }))
    {
        review.state = ReviewState::Changes;
        summary.push_str(if visual.terminal_allowed {
            "\n\nVisual check missing: attach a terminal capture: `treadle review pass --capture <your id>=<label>`. No terminal capture was saved for this round."
        } else {
            "\n\nVisual check missing: attach and inspect a fixture screenshot with `treadle review pass --image <png>`, or include the exact skip phrase \"visual check skipped: no Screen Recording permission\". No screenshots were saved for this round."
        });
    }
    if !visual.screenshots.is_empty() {
        summary.push_str("\n\nScreenshots:");
        for path in &visual.screenshots {
            summary.push_str(&format!("\n- {}", path.display()));
        }
    }
    if passed && review.state == ReviewState::Changes {
        // Missing review evidence is the reviewer's work, not a worker finding.
        review.state = ReviewState::Failed;
        review.pin.checks = None;
        summary.insert_str(0, EVIDENCE_OVERTURNED);
    }
}

fn same_file(source: &Path, destination: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (std::fs::metadata(source), std::fs::metadata(destination)) {
            (Ok(source), Ok(destination)) => {
                source.dev() == destination.dev() && source.ino() == destination.ino()
            }
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        std::fs::canonicalize(source).ok().is_some_and(|source| {
            std::fs::canonicalize(destination).is_ok_and(|destination| source == destination)
        })
    }
}

fn screenshot_files(directory: &Path) -> Vec<PathBuf> {
    let Ok(root) = std::fs::canonicalize(directory) else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut files: Vec<_> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            if !entry.file_type().ok()?.is_file() || path.extension()? != "png" {
                return None;
            }
            let path = std::fs::canonicalize(path).ok()?;
            if path.parent() != Some(root.as_path()) {
                return None;
            }
            use std::io::Read;
            let mut header = [0; 24];
            std::fs::File::open(&path)
                .ok()?
                .read_exact(&mut header)
                .ok()?;
            (header.starts_with(b"\x89PNG\r\n\x1a\n")
                && header[12..16] == *b"IHDR"
                && u32::from_be_bytes(header[16..20].try_into().ok()?) > 0
                && u32::from_be_bytes(header[20..24].try_into().ok()?) > 0)
                .then_some(path)
        })
        .collect();
    files.sort();
    files
}

#[cfg(test)]
mod tests {
    #[test]
    fn verdict_accepts_current_names_and_rejects_fail() {
        for name in ["pass", "changes"] {
            assert!(serde_json::from_value::<super::Verdict>(serde_json::json!(name)).is_ok());
        }
        assert!(serde_json::from_value::<super::Verdict>(serde_json::json!("fail")).is_err());
    }

    use super::*;

    #[test]
    fn instructions_follow_every_builtin_section_in_global_then_project_order() {
        let config = crate::config::Config::from_layers(
            serde_json::json!({"review":{"instructions":" \nCheck text clarity.\n  Keep examples.\n"}}),
            serde_json::json!({"review":{"instructions":"\nFlag over-engineered code. "}}),
        )
        .unwrap();
        let task = TaskRecord::default();
        let baseline = prompt(
            &task,
            Path::new("/bin/treadle"),
            Some(Path::new("/tmp/visual")),
        );
        let mut brief = baseline.clone();
        append_instructions(&mut brief, &config);
        assert_eq!(
            brief,
            format!(
                "{baseline}\n## Review instructions\n\nThe user's own review rules. Apply them, and report each problem as a numbered Blocking: or Non-blocking: finding.\n\nCheck text clarity.\n  Keep examples.\n\nFlag over-engineered code.\n"
            )
        );
        assert!(brief.contains("Evidence rules:"));
        assert!(brief.contains("## Module boundaries"));
        assert!(brief.contains("Visual check required:"));
    }

    #[test]
    fn absent_and_blank_instructions_leave_briefs_byte_for_byte_unchanged() {
        let baseline = prompt(&TaskRecord::default(), Path::new("/bin/treadle"), None);
        for (global, project) in [
            (serde_json::json!({}), serde_json::json!({})),
            (
                serde_json::json!({"review":{"instructions":" \n\t"}}),
                serde_json::json!({}),
            ),
            (
                serde_json::json!({}),
                serde_json::json!({"review":{"instructions":""}}),
            ),
        ] {
            let config = crate::config::Config::from_layers(global, project).unwrap();
            let mut brief = baseline.clone();
            append_instructions(&mut brief, &config);
            assert_eq!(brief.as_bytes(), baseline.as_bytes());
        }
    }

    #[test]
    fn fix_round_briefs_keep_findings_and_append_both_instruction_layers() {
        let config = crate::config::Config::from_layers(
            serde_json::json!({"review":{"instructions":"Global rules"}}),
            serde_json::json!({"review":{"instructions":"Project rules"}}),
        )
        .unwrap();
        let mut review = running();
        review.state = ReviewState::Changes;
        review.summary = Some("1. Blocking: Fix the missing assertion.".into());
        let baseline = fix_message(&review, 2, 3);
        let mut brief = baseline.clone();
        append_instructions(&mut brief, &config);
        assert!(brief.starts_with(&baseline));
        assert!(brief.contains("round 2 of 3"));
        assert!(brief.contains("1. Blocking: Fix the missing assertion."));
        assert!(brief.ends_with("Global rules\n\nProject rules\n"));
    }

    #[cfg(unix)]
    #[test]
    fn retaining_round_evidence_through_a_directory_alias_preserves_png_bytes() {
        let root = std::env::temp_dir().join(format!(
            "treadle-review-alias-{}",
            crate::sessions::uuid().unwrap()
        ));
        let directory = root.join("round-2");
        let alias = root.join("alias");
        std::fs::create_dir_all(&directory).unwrap();
        std::os::unix::fs::symlink(&directory, &alias).unwrap();
        let png = include_bytes!("../app/assets/icon/treadle-256.png");
        let screenshot = directory.join("fixture.png");
        std::fs::write(&screenshot, png).unwrap();
        let mut round = running();
        round.state = ReviewState::Passed;
        round.summary = Some("Verified the fixture".into());
        round.visual = Some(VisualCheck {
            terminal_allowed: false,
            directory: directory.clone(),
            captures: Vec::new(),
            screenshots: Vec::new(),
            skipped: false,
        });
        finish_visual(&mut round, &alias);
        assert_eq!(round.state, ReviewState::Passed, "{:?}", round.summary);
        assert_eq!(
            round.visual.as_ref().unwrap().screenshots,
            vec![alias.join("fixture.png")]
        );
        assert_eq!(std::fs::read(&screenshot).unwrap(), png);
        // A hard-link alias also identifies the same file, despite different paths.
        let linked = root.join("linked.png");
        std::fs::hard_link(&screenshot, &linked).unwrap();
        assert!(same_file(&screenshot, &linked));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn permission_skip_accepts_case_and_surrounding_punctuation_but_requires_the_phrase() {
        let root = std::env::temp_dir().join(format!(
            "treadle-permission-skip-{}",
            crate::sessions::uuid().unwrap()
        ));
        for (index, (summary, skipped)) in [
            (
                "Visual check skipped: no Screen Recording permission.",
                true,
            ),
            (
                "[VISUAL CHECK SKIPPED: NO SCREEN RECORDING PERMISSION!]",
                true,
            ),
            (
                "Code passes. (visual check skipped: no Screen Recording permission).",
                true,
            ),
            ("Visual check skipped.", false),
            ("Screen Recording is allowed but not working", false),
            ("Code passes without screenshots.", false),
        ]
        .into_iter()
        .enumerate()
        {
            let directory = root.join(index.to_string());
            let mut review = running();
            review.state = ReviewState::Passed;
            review.summary = Some(summary.into());
            review.visual = Some(VisualCheck {
                terminal_allowed: false,
                captures: vec![],
                directory: directory.clone(),
                screenshots: vec![],
                skipped: false,
            });
            finish_visual(&mut review, &directory);
            assert_eq!(
                review.visual.as_ref().unwrap().skipped,
                skipped,
                "{summary}"
            );
            assert_eq!(
                review.state,
                if skipped {
                    ReviewState::Passed
                } else {
                    ReviewState::Failed
                },
                "{summary}"
            );
            if !skipped {
                assert!(
                    review
                        .summary
                        .as_ref()
                        .unwrap()
                        .contains("Visual check missing")
                );
            }
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn terminal_evidence_passes_only_the_non_app_gate() {
        let directory = std::env::temp_dir().join(format!(
            "treadle-evidence-gate-{}",
            crate::sessions::uuid().unwrap()
        ));
        for terminal_allowed in [true, false] {
            let mut review = running();
            review.state = ReviewState::Passed;
            review.summary = Some("Behaviour verified".into());
            review.visual = Some(VisualCheck {
                directory: directory.clone(),
                screenshots: Vec::new(),
                skipped: false,
                terminal_allowed,
                captures: vec![crate::evidence::Evidence {
                    id: "capture".into(),
                    task: "t2".into(),
                    step: None,
                    label: Some("tests".into()),
                    at: 1,
                    content: crate::evidence::Content::Terminal {
                        terminal: "t2".into(),
                        rows: 1,
                        cols: 80,
                        vt: "passed".into(),
                        plain: "passed".into(),
                    },
                }],
            });
            finish_visual(&mut review, &directory);
            assert_eq!(
                review.state,
                if terminal_allowed {
                    ReviewState::Passed
                } else {
                    ReviewState::Failed
                }
            );
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn missing_evidence_names_the_capture_required_by_the_diff() {
        let root = std::env::temp_dir().join(format!(
            "treadle-missing-evidence-{}",
            crate::sessions::uuid().unwrap()
        ));
        for terminal_allowed in [true, false] {
            let directory = root.join(terminal_allowed.to_string());
            let mut review = running();
            review.state = ReviewState::Passed;
            review.summary =
                Some("Code passes. visual check skipped: no app screens changed".into());
            review.visual = Some(VisualCheck {
                terminal_allowed,
                captures: vec![],
                directory: directory.clone(),
                screenshots: vec![],
                skipped: false,
            });
            finish_visual(&mut review, &directory);
            assert_eq!(review.state, ReviewState::Failed);
            assert!(review.evidence_rejected());
            let message = review.summary.unwrap();
            if terminal_allowed {
                assert!(message.contains(
                    "attach a terminal capture: `treadle review pass --capture <your id>=<label>`"
                ));
                assert!(!message.contains("Screen Recording"));
            } else {
                assert!(message.contains("fixture screenshot"));
                assert!(message.contains("treadle review pass --image <png>"));
                assert!(
                    message.contains("\"visual check skipped: no Screen Recording permission\"")
                );
            }
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn review_brief_uses_a_named_branch_and_numeric_task_id() {
        let mut task = target();
        task.branch = Some("treadle/settings-zed".into());
        let brief = prompt(&task, Path::new("/bin/treadle"), None);
        assert!(brief.contains("branch treadle/settings-zed for task t1:"));
        assert!(brief.contains(".treadle/TASK.md"));
    }

    #[test]
    fn evidence_commands_and_exact_skip_phrase_precede_acceptance_and_steering() {
        let mut task = target();
        task.acceptance = vec![crate::specs::Acceptance {
            id: "AC1".into(),
            text: "A lead says visual check skipped: no app screens changed".into(),
        }];
        for directory in [None, Some(Path::new("/tmp/review"))] {
            let brief = prompt(&task, Path::new("/bin/treadle"), directory);
            let acceptance = brief.find("Rule on every acceptance").unwrap();
            for required in [
                "'/bin/treadle' review pass --capture <your id>=<label>",
                "'/bin/treadle' review pass --image <png>",
                "\"visual check skipped: no Screen Recording permission\"",
                "The skip phrase does not satisfy a non-app gate",
                "later task text or steering",
            ] {
                assert!(brief.find(required).unwrap() < acceptance, "{required}");
            }
        }
    }

    #[test]
    fn actual_changes_are_worker_findings_even_when_evidence_is_missing() {
        let directory = std::env::temp_dir().join(format!(
            "treadle-review-findings-{}",
            crate::sessions::uuid().unwrap()
        ));
        let mut review = running();
        review.state = ReviewState::Changes;
        review.summary = Some("Blocking: fix a missing assertion".into());
        review.visual = Some(VisualCheck {
            terminal_allowed: true,
            captures: vec![],
            directory: directory.clone(),
            screenshots: vec![],
            skipped: false,
        });
        finish_visual(&mut review, &directory);
        assert_eq!(review.state, ReviewState::Changes);
        assert!(!review.evidence_rejected());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn visual_brief_requires_build_launch_capture_and_image_inspection_only_for_app_changes() {
        let task = target();
        let exe = Path::new("/Applications/Treadle.app/Contents/MacOS/treadle");
        assert!(!prompt(&task, exe, None).contains("Visual check required"));
        let prompt = prompt(
            &task,
            exe,
            Some(Path::new("/review's worktree/.treadle/reviews/t1/round-1")),
        );
        for required in [
            "cargo build",
            "--fixture",
            "--select",
            "--screen report",
            "--screen specs",
            "--screen settings",
            "cua apps",
            "cua launch",
            "Close what you launch",
            "cua close",
            "cua screenshot --pid",
            "image-viewing tool",
            "layout, alignment, clipping and text",
            "app/DESIGN.md",
            "visual check skipped: no Screen Recording permission",
            "screen_recording_state of not_working",
            "case-insensitive, surrounding punctuation allowed",
            "System Settings",
            "Do not request grants or open System Settings",
            "Every diff touching app/ code other than tests, including fixtures and assets, requires at least one fixture launch and screenshot capture",
            "even when no UI code or screen changed",
            "launch and capture the workspace screen",
            "only missing Screen Recording permission may skip the capture",
            "Reuse the executables the recorded checks built and launch without `--build`",
            "Only when the release app for this tree is missing, add `--build \"cd app && cargo build --release --offline\"`",
            "Launches and their builds take a priority check slot",
        ] {
            assert!(prompt.contains(required), "missing {required}");
        }
        assert!(
            prompt.contains(
                "cua launch \"$PWD/app/target/release/treadle-app\" --env \"TREADLE_BIN="
            )
        );
        assert!(
            prompt.contains("'/review'\\''s worktree/.treadle/reviews/t1/round-1'/<screen>.png")
        );
    }

    #[test]
    fn a_review_during_prep_checks_waits_for_their_result_before_building() {
        let mut task = target();
        task.check = Some(crate::merge::CheckReport {
            tree: "old-tree".into(),
            reusable: true,
            result: "passed".into(),
            entries: Vec::new(),
            log: "old.log".into(),
        });
        let prompt = prompt_with_module_scope(
            &task,
            Path::new("/bin/treadle"),
            Some(Path::new("/reviews/t1/round-1")),
            &[],
            None,
            &[],
            &module_scope::Base::Recorded(None),
            Some("new-tree"),
        );
        assert!(prompt.contains("Review-prep checks for tree new-tree are running. Treadle sends you their result when they finish."));
        assert!(prompt.contains(
            "do not build, run the suites, launch fixtures or capture terminal evidence"
        ));
        assert!(prompt.contains("held as \"passed, waiting for checks\""));
        assert!(prompt.contains("1. Wait for Treadle's check result first. Reuse the executables the recorded checks built"));
        assert!(
            !prompt.contains("old-tree"),
            "an earlier round's checks are not this tree's"
        );
        let after = prompt_with_module_scope(
            &task,
            Path::new("/bin/treadle"),
            Some(Path::new("/reviews/t1/round-1")),
            &[],
            None,
            &[],
            &module_scope::Base::Recorded(None),
            None,
        );
        assert!(after.contains("Recorded checks for tree old-tree: passed"));
        assert!(!after.contains("Wait for Treadle's check result"));
    }

    #[test]
    fn interaction_acceptance_requires_driving_the_named_control() {
        let mut task = target();
        task.acceptance = vec![crate::specs::Acceptance {
            id: "AC1".into(),
            text: "Click Settings and press cmd+,".into(),
        }];
        let prompt = prompt(
            &task,
            Path::new("/Applications/Treadle.app/Contents/MacOS/treadle"),
            Some(Path::new("/tmp/review")),
        );
        assert!(prompt.contains("cua click <x> <y>"));
        assert!(prompt.contains("focus restoration"));
        assert!(!prompt.contains("treadle snap"));
    }
    #[test]
    fn visual_verdict_retains_pngs_survives_source_removal_and_handles_skip_or_missing_evidence() {
        let root = std::env::temp_dir().join(format!(
            "treadle-visual-{}-{}",
            std::process::id(),
            crate::model::now_ms()
        ));
        let source = root.join("worktree/.treadle/reviews/t1/round-1");
        let destination = root.join("main/.treadle/reviews/t1/round-1");
        std::fs::create_dir_all(&source).unwrap();
        let png = include_bytes!("../app/assets/icon/treadle-256.png");
        std::fs::write(source.join("workspace.png"), png).unwrap();
        std::fs::write(source.join("broken.png"), b"not a PNG").unwrap();
        std::fs::write(source.join("notes.txt"), png).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(source.join("workspace.png"), source.join("link.png")).unwrap();
        let mut review = running();
        review.state = ReviewState::Passed;
        review.summary = Some("Layout, alignment, clipping and text pass.".into());
        review.visual = Some(VisualCheck {
            terminal_allowed: false,
            captures: Vec::new(),
            directory: source.clone(),
            screenshots: Vec::new(),
            skipped: false,
        });
        finish_visual(&mut review, &destination);
        assert_eq!(review.state, ReviewState::Passed);
        assert_eq!(
            review.visual.as_ref().unwrap().screenshots,
            vec![destination.join("workspace.png")]
        );
        assert!(
            review
                .summary
                .as_ref()
                .unwrap()
                .contains(&destination.join("workspace.png").display().to_string())
        );
        std::fs::remove_dir_all(root.join("worktree")).unwrap();
        assert_eq!(
            std::fs::read(destination.join("workspace.png")).unwrap(),
            png
        );
        let restored: Review =
            serde_json::from_slice(&serde_json::to_vec(&review).unwrap()).unwrap();
        assert_eq!(
            restored.visual.unwrap().screenshots,
            vec![destination.join("workspace.png")]
        );
        review.visual.as_mut().unwrap().directory = root.join("empty-round");
        review.summary =
            Some("Code passes. visual check skipped: no Screen Recording permission".into());
        finish_visual(&mut review, &root.join("skipped-round"));
        assert_eq!(review.state, ReviewState::Passed);
        assert!(review.visual.as_ref().unwrap().skipped);
        assert!(review.summary.as_ref().unwrap().contains("System Settings"));
        review.summary = Some("Code passes. The diff changes no UI code, so I did not capture screenshots. visual check not applicable: no UI changes".into());
        finish_visual(&mut review, &root.join("missing-round"));
        assert_eq!(review.state, ReviewState::Failed);
        assert!(
            review
                .summary
                .as_ref()
                .unwrap()
                .contains("Visual check missing")
        );
        std::fs::remove_dir_all(root).unwrap();
    }
    fn target() -> TaskRecord {
        let mut task = TaskRecord {
            id: "t1".into(),
            title: "A task".into(),
            dispatched_at: Some(1),
            ..Default::default()
        };
        task.add_step("Work".into(), None);
        task.steps[0].status = StepStatus::Done;
        task
    }
    fn running() -> Review {
        Review {
            criteria: Vec::new(),
            visual: None,
            reviewer: "t2".into(),
            state: ReviewState::Running,
            summary: None,
            at_steps: 1,
            requested_at: 10,
            finished_at: None,
            pin: Default::default(),
        }
    }
    #[test]
    fn trigger_is_once_per_completion_and_excludes_busy_reviewers_and_settled_tasks() {
        let mut task = target();
        assert!(eligible(&task, TaskStatus::Idle, false, false));
        for status in [
            TaskStatus::Working,
            TaskStatus::Starting,
            TaskStatus::Stuck,
            TaskStatus::Waiting,
        ] {
            assert!(!eligible(&task, status, false, false));
        }
        assert!(!eligible(&task, TaskStatus::Idle, true, false));
        assert!(!eligible(&task, TaskStatus::Idle, false, true));
        task.review = Some(running());
        assert!(!eligible(&task, TaskStatus::Exited, false, false));
        task.review.as_mut().unwrap().state = ReviewState::Failed;
        assert!(!eligible(&task, TaskStatus::Exited, false, false));
        task.add_step("More work".into(), None);
        assert!(!eligible(&task, TaskStatus::Idle, false, false));
        task.steps[1].status = StepStatus::Done;
        assert!(eligible(&task, TaskStatus::Idle, false, false));
        task.review_of = Some("other".into());
        assert!(!eligible(&task, TaskStatus::Idle, false, false));
        task.review_of = None;
        task.settled = true;
        assert!(!eligible(&task, TaskStatus::Idle, false, false));
    }
    #[test]
    fn merge_steps_and_a_paused_worker_do_not_hold_back_a_review_that_never_ran() {
        let mut task = target();
        let step = task.add_step("Resolve merge with main".into(), None);
        let step = task.step_mut(&step.id).unwrap();
        step.kind = crate::model::StepKind::Merge;
        step.status = StepStatus::Done;
        task.last_step_kind = Some(crate::model::StepKind::Merge);
        assert!(eligible(&task, TaskStatus::Idle, false, false));
        // hibernate = "pause" stops an idle worker after hibernate_after_min.
        assert!(eligible(&task, TaskStatus::Hibernated, false, false));
        task.review = Some(Review {
            state: ReviewState::Passed,
            finished_at: Some(11),
            ..running()
        });
        assert!(!eligible(&task, TaskStatus::Idle, false, false));
    }
    #[test]
    fn a_pass_while_prep_checks_run_is_held_and_changes_are_not() {
        let reviewer = TaskRecord {
            id: "t2".into(),
            review_of: Some("t1".into()),
            run: crate::model::RunRecord {
                running: true,
                started_at: Some(5),
                session: Some(crate::model::Session {
                    agent: crate::model::Agent::Claude,
                    id: "session".into(),
                }),
                ..Default::default()
            },
            ..Default::default()
        };
        for (verdict, state, checks) in [
            (Verdict::Pass, ReviewState::Running, Some(PrepChecks::Held)),
            (Verdict::Changes, ReviewState::Changes, None),
        ] {
            let mut parent = target();
            let mut round = running();
            round.pin.checks = Some(PrepChecks::Running);
            parent.review = Some(round);
            let mut tasks = vec![parent, reviewer.clone()];
            assert!(apply_verdict(&mut tasks, "t2", verdict, "Done.", &[], 20));
            let round = tasks[0].review.clone().unwrap();
            assert_eq!((round.state, round.pin.checks), (state, checks));
            assert_eq!(round.summary.as_deref(), Some("Done."));
            assert_eq!(round.finished_at, Some(20));
            assert!(release_ready(
                &tasks[1],
                &round,
                TaskStatus::Idle,
                false,
                None,
                20,
                true
            ));
            if verdict == Verdict::Pass {
                assert!(round.held());
                // The first verdict stands; the released reviewer is not "stopped".
                assert!(current_round(&tasks[0], "t2").is_err());
                assert!(!apply_verdict(
                    &mut tasks,
                    "t2",
                    Verdict::Changes,
                    "Again.",
                    &[],
                    30
                ));
                assert_eq!(round.view(Some(40)).state, ReviewState::Running);
                assert!(current(&tasks[0], &round));
                assert!(!pass_current(&tasks[0], &round));
            }
        }
    }
    #[test]
    fn verdict_is_applied_only_once_by_the_current_reviewer_even_after_exit() {
        let mut parent = target();
        parent.review = Some(running());
        let reviewer = TaskRecord {
            id: "t2".into(),
            review_of: Some("t1".into()),
            ..Default::default()
        };
        let stale = TaskRecord {
            id: "old".into(),
            review_of: Some("t1".into()),
            ..Default::default()
        };
        let mut tasks = vec![parent, reviewer, stale];
        assert!(!apply_verdict(
            &mut tasks,
            "old",
            Verdict::Pass,
            "stale",
            &[],
            20
        ));
        assert!(!apply_verdict(
            &mut tasks,
            "t2",
            Verdict::Pass,
            "  ",
            &[],
            20
        ));
        assert!(apply_verdict(
            &mut tasks,
            "t2",
            Verdict::Pass,
            " Ready. ",
            &[],
            20
        ));
        let review = tasks[0].review.as_ref().unwrap();
        assert_eq!(review.state, ReviewState::Passed);
        assert_eq!(review.summary.as_deref(), Some("Ready."));
        assert_eq!(review.finished_at, Some(20));
        assert!(!apply_verdict(
            &mut tasks,
            "t2",
            Verdict::Changes,
            "late",
            &[],
            21
        ));
        assert_eq!(review_state(&tasks[0]), ReviewState::Passed);
        tasks[0].review = Some(running());
        assert!(apply_verdict(
            &mut tasks,
            "t2",
            Verdict::Changes,
            "Critical issue first",
            &[],
            30
        ));
        assert_eq!(review_state(&tasks[0]), ReviewState::Changes);
    }
    fn review_state(task: &TaskRecord) -> ReviewState {
        task.review.as_ref().unwrap().state
    }
    #[test]
    fn checklist_requires_exactly_one_known_ruling_and_pass_requires_all_passes() {
        let acceptance = vec![
            crate::specs::Acceptance {
                id: "AC1".into(),
                text: "Works".into(),
            },
            crate::specs::Acceptance {
                id: "AC2".into(),
                text: "Persists".into(),
            },
        ];
        let valid =
            parse_criteria(vec!["AC1".into()], vec!["AC2: lost after restart".into()]).unwrap();
        assert!(validate_criteria(&acceptance, Verdict::Changes, &valid).is_ok());
        assert!(validate_criteria(&acceptance, Verdict::Pass, &valid).is_err());
        for invalid in [
            vec![],
            valid[..1].to_vec(),
            vec![valid[0].clone(), valid[0].clone()],
            vec![Criterion {
                id: "AC3".into(),
                pass: true,
                note: None,
            }],
            vec![Criterion {
                id: "ACx".into(),
                pass: true,
                note: None,
            }],
        ] {
            assert!(validate_criteria(&acceptance, Verdict::Changes, &invalid).is_err());
        }
        let passes = parse_criteria(vec!["AC1".into(), "AC2".into()], vec![]).unwrap();
        assert!(validate_criteria(&acceptance, Verdict::Pass, &passes).is_ok());
        assert!(validate_criteria(&acceptance, Verdict::Changes, &passes).is_ok());
        assert!(parse_criteria(vec![], vec!["AC1".into()]).is_err());
        assert!(parse_criteria(vec![], vec!["AC1: ".into()]).is_err());
        let mut parent = target();
        parent.acceptance = acceptance;
        parent.review = Some(running());
        let brief = prompt(&parent, Path::new("/bin/treadle"), None);
        assert_eq!(
            crate::specs::parse_acceptance(&brief).unwrap(),
            parent.acceptance
        );
        assert!(brief.contains("one numbered finding per line"));
        assert!(brief.contains("Verified:"));
        assert!(brief.contains("--capture <terminal>=<label>"));
        assert!(brief.contains("--image <png>"));
        let mut tasks = vec![
            parent,
            TaskRecord {
                id: "t2".into(),
                review_of: Some("t1".into()),
                ..Default::default()
            },
        ];
        assert!(!apply_verdict(
            &mut tasks,
            "t2",
            Verdict::Pass,
            "Invalid",
            &[],
            20
        ));
        assert!(!apply_verdict(
            &mut tasks,
            "t2",
            Verdict::Pass,
            "Invalid",
            &valid,
            20
        ));
        assert_eq!(review_state(&tasks[0]), ReviewState::Running);
        assert!(apply_verdict(
            &mut tasks,
            "t2",
            Verdict::Changes,
            "Fix restart",
            &valid,
            20
        ));
        assert_eq!(tasks[0].review.as_ref().unwrap().criteria, valid);
    }

    #[test]
    fn old_verdict_events_and_reviews_default_to_empty_criteria() {
        let event: crate::model::AgentEvent =
            serde_json::from_str(r#"{"type":"review","verdict":"pass","summary":"Reviewed"}"#)
                .unwrap();
        assert!(
            matches!(event, crate::model::AgentEvent::Review { criteria, .. } if criteria.is_empty())
        );
        let review: Review = serde_json::from_str(r#"{"reviewer":"t2","state":"passed","summary":"Reviewed","at_steps":1,"requested_at":1,"finished_at":2}"#).unwrap();
        assert!(review.criteria.is_empty());
    }
    #[test]
    fn reviews_saved_without_a_pin_keep_the_step_rule_and_pins_round_trip() {
        let mut task = target();
        let old: Review = serde_json::from_str(r#"{"reviewer":"t2","state":"passed","summary":"Reviewed","at_steps":1,"requested_at":1,"finished_at":2}"#).unwrap();
        assert_eq!(old.pin, Pin::default());
        assert!(pass_current(&task, &old));
        task.add_step("More".into(), None);
        assert!(!pass_current(&task, &old));
        task.steps.pop();

        let mut pinned = old.clone();
        pinned.pin = Pin {
            head: Some("3f2a91c0".into()),
            diff_id: Some("d1".into()),
            moved_to: Some("fdd14419".into()),
            stale: true,
            checks: None,
            ..Default::default()
        };
        let value = serde_json::to_value(&pinned).unwrap();
        assert_eq!(value["head"], "3f2a91c0");
        assert_eq!(value["diff_id"], "d1");
        assert_eq!(value["stale"], true);
        let restored: Review = serde_json::from_value(value).unwrap();
        assert_eq!(restored.pin, pinned.pin);
        assert!(restored.stale());
        assert!(!pass_current(&task, &restored));
        assert!(!current(&task, &restored));
        // Only a pass can be stale.
        pinned.state = ReviewState::Changes;
        assert!(!pinned.stale());
        pinned.state = ReviewState::Passed;
        pinned.pin.head = None;
        assert!(pass_current(&task, &pinned));
    }
    #[test]
    fn release_follows_a_verdict_but_never_stops_a_follow_up_run() {
        let mut task = target();
        task.id = "t2".into();
        task.review_of = Some("t1".into());
        task.run.running = true;
        task.run.started_at = Some(5);
        task.run.session = Some(crate::model::Session {
            agent: crate::model::Agent::Claude,
            id: "session".into(),
        });
        let mut verdict = running();
        verdict.state = ReviewState::Passed;
        verdict.finished_at = Some(10);
        let ready = |task: &TaskRecord, verdict: &Review, status, quiet, now, immediate| {
            release_ready(task, verdict, status, false, quiet, now, immediate)
        };
        assert!(ready(
            &task,
            &verdict,
            TaskStatus::Working,
            Some(10),
            10,
            true
        ));
        assert!(!ready(
            &task,
            &verdict,
            TaskStatus::Idle,
            Some(20),
            1_519,
            false
        ));
        assert!(ready(
            &task,
            &verdict,
            TaskStatus::Idle,
            Some(20),
            1_520,
            false
        ));
        assert!(!ready(
            &task,
            &verdict,
            TaskStatus::Working,
            Some(20),
            90_000,
            false
        ));
        assert!(!release_ready(
            &task,
            &verdict,
            TaskStatus::Idle,
            true,
            None,
            90_000,
            true
        ));
        task.run.started_at = Some(11);
        assert!(!ready(
            &task,
            &verdict,
            TaskStatus::Idle,
            None,
            90_000,
            true
        ));
        task.run.started_at = Some(5);
        task.run.wakes = 1;
        assert!(!ready(
            &task,
            &verdict,
            TaskStatus::Idle,
            None,
            90_000,
            true
        ));
        task.run.wakes = 0;
        task.run.hibernated = true;
        assert!(!ready(
            &task,
            &verdict,
            TaskStatus::Idle,
            None,
            90_000,
            true
        ));
        task.run.hibernated = false;
        task.run.session = None;
        assert!(!ready(
            &task,
            &verdict,
            TaskStatus::Idle,
            None,
            90_000,
            true
        ));
        verdict.state = ReviewState::Running;
        assert!(!ready(
            &task,
            &verdict,
            TaskStatus::Idle,
            None,
            90_000,
            true
        ));
    }
    #[test]
    fn stopped_without_verdict_is_derived_failed_and_prompt_is_read_only_and_deterministic() {
        let review = running();
        let failed = review.view(Some(99));
        assert_eq!(review.state, ReviewState::Running);
        assert_eq!(failed.state, ReviewState::Failed);
        assert_eq!(
            failed.summary.as_deref(),
            Some("Reviewer stopped without a verdict")
        );
        assert_eq!(failed.finished_at, Some(99));
        let mut task = target();
        task.workspace = Some("owner".into());
        let text = prompt(&task, Path::new("/absolute path/treadle"), None);
        assert_eq!(
            text,
            prompt(&task, Path::new("/absolute path/treadle"), None)
        );
        assert!(text.contains("TASK-t1.md"));
        assert!(text.contains("Do not modify files or commit"));
        assert!(text.contains("'/absolute path/treadle' review pass --summary"));
        assert!(text.contains("review changes --summary"));
    }
}

use crate::model::TaskRecord;
use crate::specs::{self, Spec};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Scope {
    pub module: String,
    pub summary: String,
    pub tooltip: String,
    pub modules: Vec<Module>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Module {
    pub module: String,
    pub outside: bool,
    pub files: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Allowance {
    pub from: String,
    pub message: String,
    pub at: u64,
}

fn allowance_path(repo: &Path, task: &str) -> std::path::PathBuf {
    repo.join(".treadle/reviews")
        .join(format!("module-allowances-{task}.jsonl"))
}

pub fn record_allowance(repo: &Path, task: &TaskRecord, from: &str, message: &str) -> Result<()> {
    if from != "root" && task.workspace.as_deref() != Some(from) {
        return Ok(());
    }
    use std::io::Write;
    let path = allowance_path(repo, &task.id);
    std::fs::create_dir_all(path.parent().context("allowance directory")?)?;
    let mut bytes = serde_json::to_vec(&Allowance {
        from: from.into(),
        message: message.into(),
        at: crate::model::now_ms(),
    })?;
    bytes.push(b'\n');
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(&bytes)?;
    Ok(())
}

pub fn allowances(repo: &Path, task: &TaskRecord) -> Result<Vec<Allowance>> {
    let text = match std::fs::read_to_string(allowance_path(repo, &task.id)) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).context("read recorded lead allowance"))
        .collect()
}

fn path_tokens(text: &str) -> impl Iterator<Item = &str> {
    text.split(|ch: char| {
        ch.is_whitespace() || matches!(ch, '`' | '\'' | '"' | '(' | ')' | ',' | ';' | ':')
    })
    .map(|token| {
        token
            .trim_end_matches('.')
            .strip_prefix("./")
            .unwrap_or(token.trim_end_matches('.'))
    })
}

fn names_path(text: &str, file: &str) -> bool {
    path_tokens(text).any(|token| {
        token == file
            || (token.contains('/')
                && (crate::path_ownership::matches(&[token.into()], file)
                    || file
                        .strip_prefix(token.trim_end_matches('/'))
                        .is_some_and(|rest| rest.starts_with('/'))))
    })
}

pub fn permission(task: &TaskRecord, file: &str, allowances: &[Allowance]) -> Option<String> {
    if names_path(section(&task.prompt, "## Scope"), file) {
        return Some("named in the task spec's Scope".into());
    }
    if let Some((step, origin)) = task.steps.iter().find_map(|step| {
        use crate::model::StepOrigin;
        let origin = match step.origin.as_ref()? {
            StepOrigin::Spec => "the task spec",
            StepOrigin::Root => "root",
            StepOrigin::WorkspaceOwner(sender)
                if sender != &task.id && task.workspace.as_deref() == Some(sender) =>
            {
                sender
            }
            _ => return None,
        };
        names_path(&step.title, file).then_some((step, origin))
    }) {
        return Some(format!(
            "named by step {}, added by {origin}: {}",
            step.id, step.title
        ));
    }
    allowances
        .iter()
        .find(|allowance| {
            (allowance.from == "root" || task.workspace.as_deref() == Some(&allowance.from))
                && names_path(&allowance.message, file)
        })
        .map(|allowance| {
            format!(
                "lead message from {}: {}",
                allowance.from, allowance.message
            )
        })
}

pub fn validate_findings(
    scope: Option<&Scope>,
    task: &TaskRecord,
    allowances: &[Allowance],
    verdict: super::Verdict,
    summary: &str,
) -> Result<()> {
    if verdict != super::Verdict::Pass {
        return Ok(());
    }
    let Some(scope) = scope else { return Ok(()) };
    for group in scope.modules.iter().filter(|group| group.outside) {
        for file in &group.files {
            let findings: Vec<_> = summary
                .lines()
                .filter_map(|line| {
                    let (number, finding) = line.trim().split_once(". ")?;
                    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
                        return None;
                    }
                    let (blocking, body) = if let Some(body) = finding.strip_prefix("Blocking:") {
                        (true, body)
                    } else {
                        (false, finding.strip_prefix("Non-blocking:")?)
                    };
                    path_tokens(body)
                        .any(|token| token == file)
                        .then_some((blocking, body))
                })
                .collect();
            ensure!(
                !findings.is_empty(),
                "missing cross-module ruling for {file} ({}); add a numbered Blocking: or Non-blocking: finding",
                group.module
            );
            ensure!(
                findings.len() == 1,
                "duplicate cross-module rulings for {file}"
            );
            let (blocking, body) = findings[0];
            ensure!(
                !blocking,
                "review pass cannot contain a Blocking: finding for {file}"
            );
            ensure!(
                permission(task, file, allowances).is_some()
                    || body
                        .to_ascii_lowercase()
                        .split(|ch: char| !ch.is_ascii_alphabetic())
                        .any(|word| word == "mechanical"),
                "cross-module edit {file} ({}) requires Scope or lead allowance; only a purely mechanical follow-on may be Non-blocking: without one (state 'mechanical' and the reason)",
                group.module
            );
        }
    }
    Ok(())
}

fn is_module(spec: &Spec) -> bool {
    matches!(spec.kind.as_str(), "module-design" | "submodule-design")
}

pub fn task_module<'a>(specs: &'a [Spec], parent: &str) -> Option<&'a Spec> {
    let mut cursor = parent;
    let mut seen = BTreeSet::new();
    while seen.insert(cursor) {
        let spec = specs.iter().find(|spec| spec.id == cursor)?;
        if is_module(spec) {
            return Some(spec);
        }
        cursor = spec.parent.as_deref()?;
    }
    None
}

fn within(specs: &[Spec], module: &str, ancestor: &str) -> bool {
    let mut cursor = Some(module);
    let mut seen = BTreeSet::new();
    while let Some(id) = cursor.filter(|id| seen.insert(*id)) {
        if id == ancestor {
            return true;
        }
        cursor = specs
            .iter()
            .find(|spec| spec.id == id)
            .and_then(|spec| spec.parent.as_deref());
    }
    false
}

pub fn section<'a>(text: &'a str, heading: &str) -> &'a str {
    let mut offset = 0;
    let mut start = None;
    for line in text.split_inclusive('\n') {
        if line.trim_end() == heading {
            start = Some(offset + line.len());
        } else if line.starts_with("## ")
            && let Some(start) = start
        {
            return &text[start..offset];
        }
        offset += line.len();
    }
    start.map_or("", |start| &text[start..])
}

struct Owner<'a> {
    spec: &'a Spec,
    directory: Option<&'a Path>,
    paths: Vec<String>,
}

pub fn from_files(
    repo: &Path,
    specs: &[Spec],
    task: &TaskRecord,
    files: impl IntoIterator<Item = String>,
) -> Option<Scope> {
    let module = task_module(specs, &task.module)?;
    let owners: Vec<_> = specs
        .iter()
        .filter(|spec| is_module(spec))
        .map(|spec| {
            let path = Path::new(&spec.path);
            let directory = path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty() && !parent.starts_with("docs"));
            let mut paths = spec.paths.clone();
            // Older code-directory specs declare individual files beside their directory boundary.
            if directory.is_some()
                && let Ok(document) = specs::read(repo, spec)
            {
                for line in section(&document.body, "## Owned files")
                    .lines()
                    .filter(|line| line.starts_with("- ") || line.starts_with("  "))
                {
                    paths.extend(
                        line.split('`')
                            .skip(1)
                            .step_by(2)
                            .filter(|path| {
                                path.contains('/') && !path.contains(char::is_whitespace)
                            })
                            .map(str::to_owned),
                    );
                }
            }
            Owner {
                spec,
                directory,
                paths,
            }
        })
        .collect();
    let mut groups: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for file in files {
        let owner = owners
            .iter()
            .filter_map(|owner| {
                let document = (file == owner.spec.path).then_some((usize::MAX, 2));
                let directory = owner
                    .directory
                    .filter(|dir| Path::new(&file).starts_with(dir))
                    .map(|dir| {
                        (
                            dir.as_os_str().len(),
                            usize::from(
                                Path::new(&owner.spec.path)
                                    .file_name()
                                    .is_some_and(|name| name == "SPEC.md"),
                            ),
                        )
                    });
                let explicit = owner
                    .paths
                    .iter()
                    .filter(|pattern| crate::path_ownership::matches(&[(*pattern).clone()], &file))
                    .map(|pattern| {
                        let prefix = pattern.find(['*', '?', '[', '{']).unwrap_or(pattern.len());
                        (prefix, 2)
                    })
                    .max();
                document
                    .into_iter()
                    .chain(directory)
                    .chain(explicit)
                    .max()
                    .map(|score| (score, owner.spec.id.as_str()))
            })
            .max_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(a.1)))
            .map_or("unowned", |(_, id)| id);
        groups.entry(owner.into()).or_default().insert(file);
    }
    let mut modules: Vec<_> = groups
        .into_iter()
        .map(|(owner, files)| Module {
            outside: !within(specs, &owner, &module.id),
            module: owner,
            files: files.into_iter().collect(),
        })
        .collect();
    modules.sort_by(|a, b| {
        a.outside
            .cmp(&b.outside)
            .then_with(|| a.module.cmp(&b.module))
    });
    let summary = format!(
        "Modules: {}",
        modules
            .iter()
            .map(|group| format!(
                "{} ({} file{}{})",
                group.module,
                group.files.len(),
                if group.files.len() == 1 { "" } else { "s" },
                if group.outside { ", outside" } else { "" }
            ))
            .collect::<Vec<_>>()
            .join(" · ")
    );
    let tooltip = modules
        .iter()
        .map(|group| {
            format!(
                "{}{}:\n{}",
                group.module,
                if group.outside { " (outside)" } else { "" },
                group.files.join("\n")
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    Some(Scope {
        module: module.id.clone(),
        summary,
        tooltip,
        modules,
    })
}

/// Where a review's diff starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Base {
    Commits(super::range::Range),
    /// `merge-base(<branch>, HEAD)`: base-branch work merged into the task
    /// branch stays out of the range.
    MergeBase {
        sha: String,
        branch: String,
    },
    /// The task's recorded `base_sha`. The default checkout is the base branch
    /// itself, and a landed task's branch is in it, so their merge-base would be
    /// HEAD and hide the task's commits.
    Recorded(Option<String>),
    /// The recorded `base_sha`, because the merge-base could not be computed.
    Fallback {
        sha: Option<String>,
        branch: String,
    },
}

impl Base {
    pub fn sha(&self) -> Option<&str> {
        match self {
            Self::Commits(range) => Some(&range.base),
            Self::MergeBase { sha, .. } => Some(sha),
            Self::Recorded(sha) | Self::Fallback { sha, .. } => sha.as_deref(),
        }
    }
}

/// The review range's base: the merge-base of the task's base branch and HEAD
/// in `worktree` (the host's worktree for a guest), the base checks export as
/// `TREADLE_CHECK_BASE`. `recorded` is the task's `base_sha`, kept for the
/// default checkout, for settled tasks and as the fallback.
pub async fn review_base(
    repo: &Path,
    worktree: &Path,
    task: &TaskRecord,
    recorded: Option<&str>,
) -> Base {
    let recorded = recorded.map(str::to_owned);
    if worktree == repo || task.settled || task.workspace.is_some() {
        return Base::Recorded(recorded);
    }
    let Some(branch) = task
        .base_branch
        .clone()
        .or_else(|| crate::git::local_branch(repo))
    else {
        return Base::Fallback {
            sha: recorded,
            branch: "the base branch".into(),
        };
    };
    let output = crate::git::git_output(worktree, &["merge-base", &branch, "HEAD"]).await;
    match output {
        Ok(output) if output.status.success() => Base::MergeBase {
            sha: String::from_utf8_lossy(&output.stdout).trim().to_owned(),
            branch,
        },
        _ => Base::Fallback {
            sha: recorded,
            branch,
        },
    }
}

/// The task's module scope over its review range.
pub async fn for_task(repo: &Path, task: &TaskRecord) -> Result<Option<Scope>> {
    if let Some(range) = task
        .review
        .as_ref()
        .and_then(|round| round.pin.range.as_ref())
    {
        let (repo, task, range) = (repo.to_owned(), task.clone(), range.clone());
        return Ok(tokio::task::spawn_blocking(move || for_range(&repo, &task, &range)).await?);
    }
    let base = match task
        .worktree
        .as_deref()
        .filter(|worktree| crate::git::is_checkout(worktree))
    {
        Some(worktree) => Some(review_base(repo, worktree, task, task.base_sha.as_deref()).await),
        None => None,
    };
    for_base(
        repo,
        task,
        base.as_ref()
            .map_or(task.base_sha.as_deref(), |base| base.sha()),
    )
    .await
}

pub fn for_range(repo: &Path, task: &TaskRecord, range: &super::range::Range) -> Option<Scope> {
    from_files(repo, &specs::scan(repo), task, range.files.clone())
}

/// The task's module scope over the diff from `base`.
pub async fn for_base(repo: &Path, task: &TaskRecord, base: Option<&str>) -> Result<Option<Scope>> {
    let scan_repo = repo.to_owned();
    let specs = tokio::task::spawn_blocking(move || specs::scan(&scan_repo)).await?;
    if task_module(&specs, &task.module).is_none() {
        return Ok(None);
    }
    let mut files = Vec::new();
    if let (Some(worktree), Some(base)) = (&task.worktree, base) {
        if crate::git::is_checkout(worktree) {
            for args in [
                vec![
                    "diff",
                    "--name-only",
                    "--no-renames",
                    "-z",
                    base,
                    "--",
                    ".",
                    ":(exclude).treadle",
                ],
                vec![
                    "ls-files",
                    "--others",
                    "--exclude-standard",
                    "-z",
                    "--",
                    ".",
                    ":(exclude).treadle",
                ],
            ] {
                let output = crate::git::git_output(worktree, &args)
                    .await
                    .context("read module diff")?;
                ensure!(
                    output.status.success(),
                    "cannot compute module scope: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
                files.extend(
                    output
                        .stdout
                        .split(|&byte| byte == 0)
                        .filter(|path| !path.is_empty())
                        .map(|path| String::from_utf8_lossy(path).into_owned())
                        .filter(|path| crate::path_ownership::allowed(task, path)),
                );
            }
        } else if let Some(facts) = &task.report_git {
            files.extend(facts.files.iter().map(|file| file.path.clone()));
        }
    }
    let (repo, task) = (repo.to_owned(), task.clone());
    Ok(tokio::task::spawn_blocking(move || from_files(&repo, &specs, &task, files)).await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(std::path::PathBuf);

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = crate::fixture_cleanup::cleanup_fixture(&self.0);
        }
    }

    fn fixture() -> Fixture {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let directory = Fixture(std::env::temp_dir().join(format!(
            "treadle-module-scope-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        )));
        for (path, id, parent, extra) in [
            ("src/SPEC.md", "core", "architecture", ""),
            ("src/review/SPEC.md", "review", "core", ""),
            ("src/review/child/SPEC.md", "child", "review", ""),
            ("src/board/SPEC.md", "board", "core", ""),
            (
                "docs/modules/cli.md",
                "cli",
                "core",
                "paths:\n  - 'bin/**'\n  - src/cli.rs\n",
            ),
            ("docs/feature.md", "feature", "review", ""),
        ] {
            let file = directory.0.join(path);
            crate::fixture_cleanup::create_fixture_dirs(file.parent().unwrap()).unwrap();
            let kind = if id == "feature" {
                "feature-design"
            } else {
                "module-design"
            };
            std::fs::write(
                file,
                format!("---\nid: {id}\ntype: {kind}\nparent: {parent}\n{extra}---\n"),
            )
            .unwrap();
        }
        directory
    }

    #[test]
    fn module_scope_handles_descendants_paths_and_parent_fallback() {
        let directory = fixture();
        let specs = specs::scan(&directory.0);
        let task = TaskRecord {
            module: "feature".into(),
            ..Default::default()
        };
        let scope = from_files(
            &directory.0,
            &specs,
            &task,
            [
                "src/review/a.rs",
                "src/review/child/b.rs",
                "src/board/c.rs",
                "bin/treadle",
                "src/cli.rs",
                "src/unknown.rs",
            ]
            .map(str::to_owned),
        )
        .unwrap();
        assert_eq!(scope.module, "review");
        for (path, module, outside) in [
            ("src/review/a.rs", "review", false),
            ("src/review/child/b.rs", "child", false),
            ("src/board/c.rs", "board", true),
            ("bin/treadle", "cli", true),
            ("src/cli.rs", "cli", true),
            ("src/unknown.rs", "core", true),
        ] {
            let group = scope
                .modules
                .iter()
                .find(|group| group.files.iter().any(|file| file == path))
                .unwrap();
            assert_eq!((&*group.module, group.outside), (module, outside));
        }
        assert!(scope.summary.contains("cli (2 files, outside)"));
        assert!(!scope.summary.contains("src/"));
        assert!(scope.tooltip.contains("src/board/c.rs"));
    }

    #[test]
    fn repository_ownership_uses_existing_explicit_code_paths() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let task = TaskRecord {
            module: "core-review".into(),
            ..Default::default()
        };
        let scope = from_files(
            root,
            &specs::scan(root),
            &task,
            [
                "src/review.rs",
                "src/daemon/review/mod.rs",
                "src/daemon/views.rs",
                "src/workspace_status.rs",
            ]
            .map(str::to_owned),
        )
        .unwrap();
        assert_eq!(
            scope.summary,
            "Modules: core-review (2 files) · core-board (2 files, outside)"
        );
    }

    #[tokio::test]
    async fn diff_includes_both_rename_paths_and_untracked_files() {
        let directory = fixture();
        let root = &directory.0;
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .args(args)
                .current_dir(root)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        };
        git(&["init", "-q"]);
        git(&["config", "user.name", "Test"]);
        git(&["config", "user.email", "test@example.com"]);
        std::fs::write(root.join("src/review/old.rs"), "old\n").unwrap();
        git(&["add", "src", "docs"]);
        git(&["commit", "-qm", "base"]);
        let base = git(&["rev-parse", "HEAD"]);
        git(&["mv", "src/review/old.rs", "src/board/new.rs"]);
        std::fs::write(root.join("src/review/untracked.rs"), "new\n").unwrap();
        let task = TaskRecord {
            module: "review".into(),
            base_sha: Some(base),
            worktree: Some(root.clone()),
            ..Default::default()
        };
        let scope = for_task(root, &task).await.unwrap().unwrap();
        assert!(
            scope
                .modules
                .iter()
                .any(|group| group.outside && group.files == ["src/board/new.rs"])
        );
        assert!(scope.modules.iter().any(|group| !group.outside
            && group.files == ["src/review/old.rs", "src/review/untracked.rs"]));
    }

    #[tokio::test]
    async fn a_folder_git_no_longer_tracks_uses_the_saved_report_files() {
        let directory = fixture();
        let root = &directory.0;
        let left = root.join(".treadle/worktrees/gone");
        std::fs::create_dir_all(&left).unwrap();
        std::fs::write(
            left.join(".git"),
            format!("gitdir: {}\n", root.join(".git/worktrees/gone").display()),
        )
        .unwrap();
        assert!(!crate::git::is_checkout(&left));
        let task = TaskRecord {
            module: "review".into(),
            base_sha: Some("0".repeat(40)),
            worktree: Some(left),
            settled: true,
            report_git: Some(crate::model::ReportGit {
                files: vec![crate::model::DiffFile {
                    path: "src/board/new.rs".into(),
                    insertions: 1,
                    deletions: 0,
                    untracked: false,
                    note: None,
                }],
                ..Default::default()
            }),
            ..Default::default()
        };
        let scope = for_task(root, &task).await.unwrap().unwrap();
        assert!(
            scope
                .modules
                .iter()
                .any(|group| group.outside && group.files == ["src/board/new.rs"])
        );
    }

    #[test]
    fn module_scope_requires_exact_findings_and_checks_authorization() {
        let directory = fixture();
        let mut task = TaskRecord {
            id: "t1".into(),
            module: "review".into(),
            ..Default::default()
        };
        let scope = from_files(
            &directory.0,
            &specs::scan(&directory.0),
            &task,
            ["src/board/c.rs".into()],
        )
        .unwrap();
        let validate = |task: &TaskRecord, summary: &str| {
            validate_findings(
                Some(&scope),
                task,
                &[],
                super::super::Verdict::Pass,
                summary,
            )
        };
        for summary in [
            "Passed.",
            "Verified: src/board/c.rs",
            "1. Non-blocking: src/board/ update.",
            "1. Non-blocking: src/board/c.rs.bak update.",
            "1. Non-blocking: src/board/c.rs reviewed.",
            "1. Blocking: src/board/c.rs has no allowance.",
        ] {
            assert!(validate(&task, summary).is_err(), "accepted {summary}");
        }
        assert!(validate(&task, "1. Non-blocking: `src/board/c.rs` (board), mechanical call-site update for the changed signature.").is_ok());
        task.prompt = "## Intent\nMention src/board/c.rs here.\n## Scope\n- `src/review/`\n".into();
        assert!(
            validate(
                &task,
                "1. Non-blocking: src/board/c.rs (board), authorized."
            )
            .is_err()
        );
        task.prompt = "## Scope\n- `src/board/`\n## Other\nIgnore.\n".into();
        assert!(
            validate(
                &task,
                "1. Non-blocking: src/board/c.rs (board), Scope allows it."
            )
            .is_ok()
        );
        assert!(validate(&task, "1. Non-blocking: src/board/c.rs allowed.\n2. Non-blocking: src/board/c.rs repeated.").is_err());
        task.prompt.clear();
        task.steps.push(step_with_origin(serde_json::json!("spec")));
        assert!(
            validate(
                &task,
                "1. Non-blocking: src/board/c.rs (board), allowed by step 1."
            )
            .is_ok()
        );
    }

    fn step_with_origin(origin: serde_json::Value) -> crate::model::Step {
        serde_json::from_value(serde_json::json!({
            "id": "1",
            "title": "Scope allowance: src/board/c.rs",
            "status": "pending",
            "origin": origin
        }))
        .unwrap()
    }

    #[test]
    fn module_scope_step_allowances_require_a_trusted_origin() {
        for (origin, allowed) in [
            (serde_json::json!("spec"), true),
            (serde_json::json!("root"), true),
            (serde_json::json!({"workspace_owner": "lead"}), true),
            (serde_json::json!({"worker": "lead"}), false),
            (serde_json::json!({"workspace_owner": "peer"}), false),
            (serde_json::json!({"worker": "t1"}), false),
            (serde_json::json!({"worker": "peer"}), false),
            (serde_json::json!("treadle"), false),
            (serde_json::Value::Null, false),
        ] {
            let task = TaskRecord {
                id: "t1".into(),
                workspace: Some("lead".into()),
                steps: vec![step_with_origin(origin.clone())],
                ..Default::default()
            };
            assert_eq!(
                permission(&task, "src/board/c.rs", &[]).is_some(),
                allowed,
                "origin {origin}"
            );
            if allowed {
                let added_by = match origin.as_str() {
                    Some("spec") => "the task spec",
                    Some("root") => "root",
                    _ => "lead",
                };
                let detail = format!("named by step 1, added by {added_by}");
                assert!(
                    permission(&task, "src/board/c.rs", &[])
                        .unwrap()
                        .contains(&detail)
                );
            }
            assert_eq!(
                serde_json::to_value(&task.steps[0]).unwrap()["origin"],
                origin
            );
        }
        let owner = TaskRecord {
            id: "lead".into(),
            workspace: Some("lead".into()),
            steps: vec![step_with_origin(
                serde_json::json!({"workspace_owner": "lead"}),
            )],
            ..Default::default()
        };
        assert!(permission(&owner, "src/board/c.rs", &[]).is_none());
    }

    #[test]
    fn module_scope_legacy_steps_load_without_granting_permission() {
        let step = serde_json::from_value(serde_json::json!({
            "id": "6",
            "title": "Scope allowance: src/board/c.rs",
            "status": "done",
            "summary": "Done",
            "verification": null,
            "note": null
        }))
        .unwrap();
        let task = TaskRecord {
            steps: vec![step],
            ..Default::default()
        };
        assert!(permission(&task, "src/board/c.rs", &[]).is_none());
        assert!(
            serde_json::to_value(&task.steps[0])
                .unwrap()
                .get("origin")
                .is_none()
        );
    }

    #[test]
    fn module_scope_t843_worker_step_cannot_clear_a_finding_but_root_tell_can() {
        let directory = fixture();
        let task = TaskRecord {
            id: "t843".into(),
            module: "review".into(),
            steps: vec![step_with_origin(serde_json::json!({"worker": "t843"}))],
            ..Default::default()
        };
        let scope = from_files(
            &directory.0,
            &specs::scan(&directory.0),
            &task,
            ["src/board/c.rs".into()],
        )
        .unwrap();
        let summary = "1. Non-blocking: src/board/c.rs (board), allowed by step 1.";
        let validate = |notes: &[Allowance]| {
            validate_findings(
                Some(&scope),
                &task,
                notes,
                super::super::Verdict::Pass,
                summary,
            )
        };
        assert!(validate(&[]).is_err());
        record_allowance(
            &directory.0,
            &task,
            "root",
            "Allow src/board/c.rs: required plumbing",
        )
        .unwrap();
        let notes = allowances(&directory.0, &task).unwrap();
        assert!(validate(&notes).is_ok());
        assert!(
            permission(&task, "src/board/c.rs", &notes)
                .unwrap()
                .contains("lead message from root")
        );
    }

    #[test]
    fn module_scope_retains_root_and_lead_allowances_but_ignores_peers() {
        let directory = fixture();
        let task = TaskRecord {
            id: "t1".into(),
            module: "review".into(),
            workspace: Some("lead".into()),
            ..Default::default()
        };
        record_allowance(&directory.0, &task, "peer", "Allow src/board/c.rs").unwrap();
        assert!(allowances(&directory.0, &task).unwrap().is_empty());
        for from in ["root", "lead"] {
            record_allowance(
                &directory.0,
                &task,
                from,
                "Allow src/board/c.rs: required plumbing",
            )
            .unwrap();
        }
        let notes = allowances(&directory.0, &task).unwrap();
        assert_eq!(notes.len(), 2);
        let scope = from_files(
            &directory.0,
            &specs::scan(&directory.0),
            &task,
            ["src/board/c.rs".into()],
        )
        .unwrap();
        let summary = "1. Non-blocking: src/board/c.rs (board), allowed by the lead.";
        assert!(
            validate_findings(
                Some(&scope),
                &task,
                &notes,
                super::super::Verdict::Pass,
                summary
            )
            .is_ok()
        );
        let prompt = super::super::prompt_with_module_scope(
            &task,
            Path::new("/bin/treadle"),
            None,
            &[],
            Some(&scope),
            &notes,
            &Base::Recorded(None),
            None,
        );
        for expected in [
            "Task module: `review`",
            "`src/board/c.rs` (owner: `board`)",
            "lead message from root",
            "purely mechanical",
            "Mark it Blocking:",
            "every cross-module",
            "added step",
            "only when the task spec, root lead or user added it",
            "worker-added steps never count",
            "no recorded origin",
        ] {
            assert!(
                prompt
                    .to_ascii_lowercase()
                    .contains(&expected.to_ascii_lowercase()),
                "missing {expected}"
            );
        }
    }
}

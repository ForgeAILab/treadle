use crate::git;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// A frozen list of task commits, including their paths for verdict validation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Range {
    pub base: String,
    pub head: String,
    pub commits: Vec<String>,
    pub files: Vec<String>,
    pub passed: Option<String>,
    pub patch: PathBuf,
}

impl Range {
    pub async fn capture(
        worktree: &Path,
        task: &str,
        base: String,
        head: String,
        commits: Vec<String>,
        passed: Option<String>,
    ) -> Result<Self> {
        let base = git::run_git(
            worktree,
            &["rev-parse", "--verify", &format!("{base}^{{commit}}")],
        )
        .await?;
        let mut files = BTreeSet::new();
        let mut patch = String::new();
        for commit in &commits {
            let parent = format!("{commit}^1");
            let paths = git::git_output(
                worktree,
                &[
                    "diff",
                    "--name-only",
                    "--no-renames",
                    "-z",
                    &parent,
                    commit,
                    "--",
                    ".",
                    ":(exclude).treadle",
                ],
            )
            .await?;
            anyhow::ensure!(paths.status.success(), "cannot read review commit paths");
            for path in paths
                .stdout
                .split(|byte| *byte == 0)
                .filter(|path| !path.is_empty())
            {
                files.insert(String::from_utf8(path.to_vec())?);
            }
            patch.push_str(
                &git::run_git(
                    worktree,
                    &[
                        "diff",
                        "--no-ext-diff",
                        "--no-textconv",
                        "--binary",
                        "--no-renames",
                        &parent,
                        commit,
                        "--",
                        ".",
                        ":(exclude).treadle",
                    ],
                )
                .await?,
            );
            patch.push('\n');
        }
        let directory = worktree.join(".treadle/reviews").join(task);
        std::fs::create_dir_all(&directory)?;
        let path = directory.join(format!("range-{base}-{head}.patch"));
        std::fs::write(&path, patch)?;
        Ok(Self {
            base,
            head,
            commits,
            files: files.into_iter().collect(),
            passed,
            patch: path,
        })
    }

    pub fn brief(&self) -> String {
        let earlier = self.passed.as_ref().map_or(String::new(), |sha| {
            format!("The earlier range already passed at {sha}. This is a follow-up review. ")
        });
        format!(
            "{earlier}Review only this task's commits in {}..{}: {}. Read the frozen diff at {}. For each listed commit, inspect `git diff <commit>^1 <commit>`. Other commits and uncommitted peer work are outside this review. Module-boundary checks and every acceptance ruling apply to this selected range; retain the earlier pass for unchanged work.",
            self.base,
            self.head,
            self.commits.join(", "),
            crate::guide::command(&self.patch),
        )
    }
}

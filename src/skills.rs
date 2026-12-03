//! Thin, owned skill files that always read guidance from the installed binary.

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

const MARKER: &str = "<!-- Managed by Treadle: agent skill -->";
const TOPICS: [(&str, &str); 3] = [
    (
        "setup",
        "Use when asked to set up this project, establish specs, or document an existing repository for Treadle.",
    ),
    (
        "plan",
        "Use when asked to plan the work into tasks, choose worker profiles, or prepare a Treadle task plan.",
    ),
    (
        "drive",
        "Use when asked to dispatch and follow Treadle tasks, answer workers, or inspect progress and reviews.",
    ),
];

#[derive(Clone, Copy)]
pub enum Action {
    Status,
    Install,
    Uninstall,
}

#[derive(Clone, Debug, Serialize)]
pub struct AgentSkills {
    pub agent: String,
    pub state: String,
    pub owned_skills: usize,
    pub directory: Option<PathBuf>,
    pub reason: Option<String>,
}

pub struct Outcome {
    pub states: Vec<AgentSkills>,
    pub errors: Vec<String>,
}

impl Outcome {
    pub fn check(&self) -> Result<()> {
        ensure!(self.errors.is_empty(), "{}", self.errors.join("; "));
        Ok(())
    }
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Selection {
    pub claude: bool,
    pub codex: bool,
}

pub struct Locations {
    home: PathBuf,
    codex: PathBuf,
}

impl Locations {
    pub fn discover(dir: Option<PathBuf>) -> Result<Self> {
        let isolated = dir.is_some();
        let home = dir
            .or_else(dirs::home_dir)
            .context("could not determine the home directory; pass --dir <path>")?;
        let home = std::path::absolute(home)?;
        // An isolated root must never fall through to the real CODEX_HOME.
        let codex = if isolated {
            None
        } else {
            std::env::var_os("CODEX_HOME")
        }
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"));
        Ok(Self {
            home,
            codex: std::path::absolute(codex)?,
        })
    }
}

fn codex_support(root: &Path) -> Result<()> {
    let installer = root.join("skills/.system/skill-installer");
    let instructions = fs::read_to_string(installer.join("SKILL.md"))
        .context("Codex bundled skill-installer documentation is unavailable")?;
    let script = fs::read_to_string(installer.join("scripts/install-skill-from-github.py"))
        .context("Codex bundled skill-installer script is unavailable")?;
    let creator = fs::read_to_string(root.join("skills/.system/skill-creator/SKILL.md"))
        .context("Codex bundled skill format documentation is unavailable")?;
    ensure!(
        instructions.contains("$CODEX_HOME/skills/<skill-name>")
            && instructions.contains("~/.codex/skills")
            && script.contains("os.environ.get(\"CODEX_HOME\", os.path.expanduser(\"~/.codex\"))")
            && script.contains("os.path.join(_codex_home(), \"skills\")")
            && creator.contains("YAML frontmatter")
            && creator.contains("`name` and `description`"),
        "installed Codex documentation does not confirm the skills directory and frontmatter format"
    );
    Ok(())
}

fn content(exe: &Path, topic: &str, description: &str) -> String {
    format!(
        "---\nname: treadle-{topic}\ndescription: {description}\n---\n\n{MARKER}\n\nTreadle is a workbench that tracks specs, tasks and agent work in git worktrees.\n\nRun the following command and follow the guide it prints:\n\n```sh\n{} help agent {topic}\n```\n",
        crate::guide::command(exe)
    )
}

fn owned(text: &str) -> bool {
    text.lines().any(|line| line == MARKER)
}

fn resolve_root(path: &Path) -> Result<PathBuf> {
    match fs::symlink_metadata(path) {
        Ok(_) => {
            let resolved = path
                .canonicalize()
                .with_context(|| format!("resolving skills root {}", path.display()))?;
            ensure!(
                resolved.is_dir(),
                "skills root is not a directory: {}",
                path.display()
            );
            Ok(resolved)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let parent = path.parent().context("skills root has no parent")?;
            Ok(resolve_root(parent)?.join(path.file_name().context("skills root has no name")?))
        }
        Err(error) => Err(error).with_context(|| format!("reading skills root {}", path.display())),
    }
}

// The agent's root may be linked; Treadle-owned folders and files may not.
fn check_path(root: &Path, path: &Path) -> Result<()> {
    let mut current = root.to_path_buf();
    for component in path.strip_prefix(root)?.components() {
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(metadata) => ensure!(
                !metadata.file_type().is_symlink(),
                "refusing linked skill path {}",
                current.display()
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).with_context(|| current.display().to_string()),
        }
    }
    Ok(())
}

fn read(root: &Path, path: &Path) -> Result<Option<String>> {
    check_path(root, path)?;
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("reading {}", path.display())),
    }
}

fn check_writable(folder: &Path) -> Result<()> {
    let mut ancestor = folder;
    loop {
        match fs::metadata(ancestor) {
            Ok(metadata) => {
                ensure!(
                    metadata.is_dir(),
                    "skill folder is not a directory: {}",
                    ancestor.display()
                );
                #[cfg(unix)]
                {
                    use std::os::unix::ffi::OsStrExt;
                    let path = std::ffi::CString::new(ancestor.as_os_str().as_bytes())?;
                    ensure!(
                        unsafe { libc::access(path.as_ptr(), libc::W_OK | libc::X_OK) } == 0,
                        "skill folder is not writable: {}",
                        ancestor.display()
                    );
                }
                #[cfg(not(unix))]
                ensure!(
                    !metadata.permissions().readonly(),
                    "skill folder is not writable: {}",
                    ancestor.display()
                );
                return Ok(());
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                ancestor = ancestor
                    .parent()
                    .context("skill folder has no existing parent")?;
            }
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("reading skill folder {}", ancestor.display()));
            }
        }
    }
}

fn status(agent: &str, candidate: &Path) -> AgentSkills {
    let directory = match resolve_root(candidate) {
        Ok(directory) => directory,
        Err(error) => return blocked(agent, candidate.to_path_buf(), error),
    };
    let mut installed = 0;
    let mut reason = None;
    for (topic, _) in TOPICS {
        let path = directory.join(format!("treadle-{topic}/SKILL.md"));
        match read(&directory, &path) {
            Ok(Some(text)) if owned(&text) => installed += 1,
            Ok(Some(_)) => reason = Some(format!("Unmarked file at {}", path.display())),
            Err(error) => {
                reason = Some(error.to_string());
                continue;
            }
            Ok(None) => {}
        }
        if let Err(error) = check_writable(path.parent().unwrap()) {
            reason.get_or_insert_with(|| error.to_string());
        }
    }
    let is_blocked = reason.is_some();
    if reason.is_none() && installed > 0 && installed < TOPICS.len() {
        reason = Some(format!("{installed} of {} skills installed", TOPICS.len()));
    }
    AgentSkills {
        agent: agent.into(),
        state: if is_blocked {
            "blocked"
        } else if installed == TOPICS.len() {
            "installed"
        } else {
            "not_installed"
        }
        .into(),
        directory: Some(directory),
        owned_skills: installed,
        reason,
    }
}

fn blocked(agent: &str, directory: PathBuf, error: anyhow::Error) -> AgentSkills {
    AgentSkills {
        agent: agent.into(),
        state: "blocked".into(),
        owned_skills: 0,
        directory: Some(directory),
        reason: Some(format!("{error:#}")),
    }
}

fn apply(action: Action, directory: &Path, exe: &Path) -> Result<()> {
    if matches!(action, Action::Install) {
        // Check every collision before creating or updating any skill.
        for (topic, _) in TOPICS {
            let path = directory.join(format!("treadle-{topic}/SKILL.md"));
            if let Some(text) = read(directory, &path)? {
                ensure!(
                    owned(&text),
                    "refusing to overwrite unmarked file {}",
                    path.display()
                );
            }
            check_writable(path.parent().unwrap())?;
        }
    }
    for (topic, description) in TOPICS {
        let folder = directory.join(format!("treadle-{topic}"));
        let path = folder.join("SKILL.md");
        match action {
            Action::Install => {
                fs::create_dir_all(&folder)?;
                let text = content(exe, topic, description);
                let existing = read(directory, &path)?;
                ensure!(
                    existing.as_ref().is_none_or(|text| owned(text)),
                    "refusing to overwrite unmarked file {}",
                    path.display()
                );
                if existing.as_deref() != Some(&text) {
                    let temp = folder.join(format!(".treadle-{}.tmp", crate::sessions::uuid()?));
                    let result = (|| -> Result<()> {
                        use std::io::Write;
                        let mut file = fs::OpenOptions::new()
                            .write(true)
                            .create_new(true)
                            .open(&temp)?;
                        file.write_all(text.as_bytes())?;
                        fs::rename(&temp, &path)?;
                        Ok(())
                    })();
                    if result.is_err() {
                        let _ = fs::remove_file(temp);
                    }
                    result?;
                }
            }
            Action::Uninstall => {
                if read(directory, &path)?.is_some_and(|text| owned(&text)) {
                    fs::remove_file(&path)?;
                    match fs::remove_dir(&folder) {
                        Ok(()) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => {}
                        Err(error) => return Err(error.into()),
                    }
                }
            }
            Action::Status => {}
        }
    }
    Ok(())
}

pub fn run(action: Action, locations: &Locations, exe: &Path, selection: Selection) -> Outcome {
    let all = !selection.claude && !selection.codex;
    let mut outcome = Outcome {
        states: Vec::new(),
        errors: Vec::new(),
    };
    for (agent, selected, candidate) in [
        (
            "claude",
            all || selection.claude,
            locations.home.join(".claude/skills"),
        ),
        (
            "codex",
            all || selection.codex,
            locations.codex.join("skills"),
        ),
    ] {
        if !selected {
            continue;
        }
        let unsupported = (agent == "codex")
            .then(|| codex_support(&locations.codex).err())
            .flatten();
        // Cleanup remains possible if Codex later removes its bundled docs.
        let operation = if !matches!(action, Action::Status)
            && (unsupported.is_none() || matches!(action, Action::Uninstall))
        {
            resolve_root(&candidate).and_then(|directory| apply(action, &directory, exe))
        } else {
            Ok(())
        };
        let mut state = status(agent, &candidate);
        if let Some(error) = unsupported {
            state.state = "unsupported".into();
            state.reason = Some(format!("Codex isn't supported yet: {error}"));
        }
        if let Err(error) = operation {
            let reason = format!("{error:#}");
            outcome.errors.push(format!("{agent}: {reason}"));
            state.state = "blocked".into();
            state.reason = Some(reason);
        }
        outcome.states.push(state);
    }
    if all {
        outcome.states.push(AgentSkills {
            agent: "smith".into(),
            state: "unsupported".into(),
            owned_skills: 0,
            directory: None,
            reason: Some("No confirmed skills directory; Smith integration is skipped.".into()),
        });
    }
    outcome
}

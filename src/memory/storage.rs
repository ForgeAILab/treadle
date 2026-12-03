use super::model::{Change, Index, Note, Promotion, Write};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize)]
struct Entry {
    request: String,
    author: String,
    at: u64,
    before: Option<Note>,
    after: Note,
}

#[derive(Default)]
pub struct Store {
    pub promotions: BTreeMap<String, Promotion>,
    pub notes: BTreeMap<String, Note>,
    project: PathBuf,
    user: PathBuf,
    pub index: Index,
    user_stamp: Option<std::time::SystemTime>,
    generation: u64,
    mirrored: BTreeMap<PathBuf, u64>,
}

impl Store {
    pub fn load(project: PathBuf, user: PathBuf) -> Result<Self> {
        let mut store = Self {
            project,
            user,
            ..Self::default()
        };
        if let Ok(bytes) = std::fs::read(store.project.join("promotions.json")) {
            store.promotions = serde_json::from_slice(&bytes)?;
        }
        for (folder, scope) in [(&store.project, "project"), (&store.user, "user")] {
            std::fs::create_dir_all(folder)?;
            let lock = std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(folder.join("write.lock"))?;
            lock.lock()?;
            for file in std::fs::read_dir(folder)? {
                let path = file?.path();
                if path.extension().is_some_and(|ext| ext == "md") {
                    let note = parse(&std::fs::read_to_string(&path)?, scope)
                        .with_context(|| format!("read memory {}", path.display()))?;
                    validate(&note)?;
                    store.notes.insert(note.id.clone(), note);
                }
            }
            // The journal is authoritative if a process stopped between log and note writes.
            for entry in entries(folder)? {
                atomic(
                    &folder.join(format!("{}.md", entry.after.id)),
                    entry.after.markdown().as_bytes(),
                )?;
                store.notes.insert(entry.after.id.clone(), entry.after);
            }
        }
        store.reindex()?;
        Ok(store)
    }

    pub fn apply(&mut self, write: &Write, author: &str) -> Result<Note> {
        ensure!(safe_id(&write.request), "invalid memory request id");
        let user = match &write.change {
            Change::Promote { .. } => bail!("promotion must create a request workspace"),
            Change::Add { user, .. } => *user,
            Change::Edit { id, .. } | Change::Retire { id, .. } => id.starts_with('u'),
        };
        let folder = if user {
            self.user.clone()
        } else {
            self.project.clone()
        };
        ensure!(!folder.as_os_str().is_empty(), "memory storage unavailable");
        std::fs::create_dir_all(&folder)?;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(folder.join("write.lock"))?;
        lock.lock()?;
        let journal = entries(&folder)?;
        for entry in &journal {
            self.notes
                .insert(entry.after.id.clone(), entry.after.clone());
        }
        if let Some(entry) = journal.iter().find(|entry| entry.request == write.request) {
            let note = entry.after.clone();
            atomic(
                &folder.join(format!("{}.md", note.id)),
                note.markdown().as_bytes(),
            )?;
            if user {
                let index = Index::build(
                    self.notes
                        .values()
                        .filter(|note| note.scope == "user")
                        .cloned(),
                );
                atomic(&folder.join("index.json"), &serde_json::to_vec(&index)?)?;
            }
            self.reindex()?;
            return Ok(note);
        }
        let now = crate::model::now_ms();
        let before = match &write.change {
            Change::Promote { .. } => unreachable!(),
            Change::Add { .. } => None,
            Change::Edit {
                id,
                expected_updated,
                ..
            }
            | Change::Retire {
                id,
                expected_updated,
            } => {
                let note = self.notes.get(id).context("unknown memory id")?;
                ensure!(
                    author == "user" || note.author == author,
                    "agents may edit only their own notes"
                );
                ensure!(
                    expected_updated.is_none_or(|version| note.updated == version),
                    "note changed; reload before editing"
                );
                Some(note.clone())
            }
        };
        let mut note = match &write.change {
            Change::Promote { .. } => unreachable!(),
            Change::Add {
                kind,
                area,
                title,
                body,
                ..
            } => Note {
                id: format!("{}{}", if user { "u" } else { "m" }, write.request),
                kind: kind.clone(),
                area: area.clone(),
                title: title.trim().into(),
                body: body.clone(),
                author: author.into(),
                created: now,
                updated: now,
                status: "active".into(),
                scope: if user { "user" } else { "project" }.into(),
            },
            Change::Edit {
                kind,
                area,
                title,
                body,
                ..
            } => {
                let mut note = before.clone().unwrap();
                if let Some(value) = kind {
                    note.kind = value.clone();
                }
                if let Some(value) = area {
                    note.area = value.clone();
                }
                if let Some(value) = title {
                    note.title = value.trim().into();
                }
                if let Some(value) = body {
                    note.body = value.clone();
                }
                note
            }
            Change::Retire { .. } => {
                let mut note = before.clone().unwrap();
                note.status = "retired".into();
                note
            }
        };
        note.updated = now.max(before.as_ref().map_or(0, |old| old.updated + 1));
        if author == "user" {
            note.author = author.into();
        }
        validate(&note)?;
        let entry = Entry {
            request: write.request.clone(),
            author: author.into(),
            at: now,
            before,
            after: note.clone(),
        };
        let mut log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(folder.join("log.jsonl"))?;
        let mut line = serde_json::to_vec(&entry)?;
        line.push(b'\n');
        log.write_all(&line)?;
        log.sync_data()?;
        atomic(
            &folder.join(format!("{}.md", note.id)),
            note.markdown().as_bytes(),
        )?;
        self.notes.insert(note.id.clone(), note.clone());
        if user {
            let index = Index::build(
                self.notes
                    .values()
                    .filter(|note| note.scope == "user")
                    .cloned(),
            );
            atomic(&folder.join("index.json"), &serde_json::to_vec(&index)?)?;
        }
        self.reindex()?;
        Ok(note)
    }

    fn reindex(&mut self) -> Result<()> {
        self.index = Index::build(self.notes.values().cloned());
        self.generation += 1;
        if !self.project.as_os_str().is_empty() {
            atomic(
                &self.project.join("index.json"),
                &serde_json::to_vec(&self.index)?,
            )?;
        }
        Ok(())
    }

    pub fn promotion(&mut self, promotion: Promotion) -> Result<()> {
        self.promotions.insert(promotion.request.clone(), promotion);
        atomic(
            &self.project.join("promotions.json"),
            &serde_json::to_vec(&self.promotions)?,
        )
    }

    pub fn finish_promotion(&mut self, task: &str) -> Result<()> {
        let promotions: Vec<_> = self
            .promotions
            .values()
            .filter(|promotion| promotion.task == task)
            .cloned()
            .collect();
        for promotion in promotions {
            if self
                .notes
                .get(&promotion.note)
                .is_some_and(|note| note.status == "active" && note.updated == promotion.version)
            {
                self.apply(
                    &Write {
                        request: format!("retire-{}", promotion.request),
                        change: Change::Retire {
                            id: promotion.note,
                            expected_updated: Some(promotion.version),
                        },
                    },
                    "user",
                )?;
            }
        }
        Ok(())
    }

    pub fn refresh_user(&mut self) -> Result<bool> {
        let path = self.user.join("index.json");
        let Ok(stamp) = std::fs::metadata(&path).and_then(|meta| meta.modified()) else {
            return Ok(false);
        };
        if self.user_stamp == Some(stamp) {
            return Ok(false);
        }
        let index: Index = serde_json::from_slice(&std::fs::read(path)?)?;
        self.notes.retain(|_, note| note.scope != "user");
        for note in index.notes {
            self.notes.insert(note.id.clone(), note);
        }
        self.user_stamp = Some(stamp);
        self.reindex()?;
        Ok(true)
    }

    pub fn mirror(&mut self, worktree: &Path) -> Result<()> {
        if !worktree.is_dir() {
            return Ok(());
        }
        let folder = worktree.join(".treadle/memory");
        if folder == self.project || self.mirrored.get(&folder) == Some(&self.generation) {
            return Ok(());
        }
        std::fs::create_dir_all(folder.join("user"))?;
        for note in self.notes.values() {
            let target = if note.scope == "user" {
                folder.join("user")
            } else {
                folder.clone()
            }
            .join(format!("{}.md", note.id));
            atomic(&target, note.markdown().as_bytes())?;
            readonly(&target)?;
        }
        let path = folder.join("index.json");
        atomic(&path, &serde_json::to_vec(&self.index)?)?;
        readonly(&path)?;
        self.mirrored.insert(folder, self.generation);
        Ok(())
    }
}

fn readonly(path: &Path) -> Result<()> {
    let mut permissions = std::fs::metadata(path)?.permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(path, permissions)?;
    Ok(())
}

fn entries(folder: &Path) -> Result<Vec<Entry>> {
    match std::fs::read_to_string(folder.join("log.jsonl")) {
        Ok(text) => text
            .lines()
            .filter(|line| !line.is_empty())
            .map(|line| Ok(serde_json::from_str(line)?))
            .collect(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let temporary = path.with_extension(format!("tmp-{}", crate::sessions::uuid()?));
    std::fs::write(&temporary, bytes)?;
    std::fs::rename(temporary, path)?;
    Ok(())
}

fn safe_id(id: &str) -> bool {
    !id.is_empty() && id.len() < 100 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

pub(super) fn validate(note: &Note) -> Result<()> {
    ensure!(safe_id(&note.id), "invalid memory id");
    ensure!(
        !note.title.is_empty() && note.title.chars().count() <= 80,
        "memory title must be 1–80 characters"
    );
    ensure!(note.body.len() <= 2048, "memory body exceeds 2 KB");
    ensure!(safe_id(&note.area), "invalid memory area");
    ensure!(
        matches!(note.status.as_str(), "active" | "retired"),
        "invalid memory status"
    );
    let kinds: &[&str] = if note.scope == "user" {
        &["preference", "environment"]
    } else {
        &["fact", "decision", "convention"]
    };
    ensure!(
        kinds.contains(&note.kind.as_str()),
        "invalid kind for {} memory",
        note.scope
    );
    Ok(())
}

fn parse(text: &str, scope: &str) -> Result<Note> {
    let Some(text) = text.strip_prefix("---\n") else {
        bail!("missing memory frontmatter")
    };
    let (header, body) = text
        .split_once("\n---\n")
        .context("unterminated memory frontmatter")?;
    let mut fields = serde_json::Map::new();
    for line in header.lines() {
        let (key, value) = line.split_once(':').context("invalid memory frontmatter")?;
        fields.insert(
            key.into(),
            serde_json::from_str(value.trim()).unwrap_or_else(|_| value.trim().into()),
        );
    }
    fields.insert("scope".into(), scope.into());
    fields.insert("body".into(), body.trim_end_matches('\n').into());
    Ok(serde_json::from_value(fields.into())?)
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) struct Dir(pub PathBuf);
    impl Dir {
        pub fn new() -> Self {
            let path = std::env::temp_dir()
                .join(format!("tr-memory-{}", crate::sessions::uuid().unwrap()));
            crate::fixture_cleanup::create_fixture_dirs(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = crate::fixture_cleanup::cleanup_fixture(&self.0);
        }
    }

    fn add(request: &str, user: bool) -> Write {
        Write {
            request: request.into(),
            change: Change::Add {
                kind: if user { "preference" } else { "fact" }.into(),
                area: "general".into(),
                title: "Quoted: \"tool\"".into(),
                body: "Durable\nknowledge".into(),
                user,
            },
        }
    }

    #[test]
    fn writes_round_trip_history_author_versions_and_replay() {
        let dir = Dir::new();
        let project = dir.0.join("project");
        let user = dir.0.join("user");
        let mut store = Store::load(project.clone(), user.clone()).unwrap();
        let note = store.apply(&add("one", false), "t1").unwrap();
        assert_eq!(parse(&note.markdown(), "project").unwrap(), note);
        assert_eq!(store.apply(&add("one", false), "t1").unwrap(), note);
        let edit = |request: &str, version| Write {
            request: request.into(),
            change: Change::Edit {
                id: note.id.clone(),
                title: Some("Changed".into()),
                body: None,
                kind: None,
                area: None,
                expected_updated: version,
            },
        };
        assert!(store.apply(&edit("two", None), "t2").is_err());
        let edited = store
            .apply(&edit("three", Some(note.updated)), "user")
            .unwrap();
        assert_eq!(edited.author, "user");
        assert!(
            store
                .apply(&edit("four", Some(note.updated)), "user")
                .is_err()
        );
        let retired = store
            .apply(
                &Write {
                    request: "five".into(),
                    change: Change::Retire {
                        id: note.id.clone(),
                        expected_updated: Some(edited.updated),
                    },
                },
                "user",
            )
            .unwrap();
        assert_eq!(retired.status, "retired");
        store.apply(&add("six", true), "t2").unwrap();
        std::fs::remove_file(project.join(format!("{}.md", note.id))).unwrap();
        let loaded = Store::load(project.clone(), user).unwrap();
        assert_eq!(loaded.notes.len(), 2);
        assert_eq!(loaded.notes[&note.id], retired);
        assert_eq!(entries(&project).unwrap().len(), 3);
    }

    #[test]
    fn two_daemons_serialize_shared_user_writes_without_collisions() {
        let dir = Dir::new();
        let user = dir.0.join("user");
        let threads: Vec<_> = (0..2)
            .map(|agent| {
                let user = user.clone();
                let project = dir.0.join(format!("project-{agent}"));
                std::thread::spawn(move || {
                    let mut store = Store::load(project, user).unwrap();
                    for n in 0..15 {
                        store
                            .apply(&add(&format!("a{agent}-{n}"), true), &format!("t{agent}"))
                            .unwrap();
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(entries(&user).unwrap().len(), 30);
        assert_eq!(
            Store::load(dir.0.join("project"), user)
                .unwrap()
                .notes
                .len(),
            30
        );
    }

    #[test]
    fn indexed_search_and_mirror_survive_inaccessible_note_folders() {
        use super::super::model::Search;
        let dir = Dir::new();
        let project = dir.0.join("project");
        let user = dir.0.join("user");
        let worktree = dir.0.join("worktree");
        crate::fixture_cleanup::create_fixture_dir(&worktree).unwrap();
        let mut store = Store::load(project.clone(), user.clone()).unwrap();
        let mut first = add("one", false);
        if let Change::Add { title, .. } = &mut first.change {
            *title = "Zig toolchain".into();
        }
        store.apply(&first, "t1").unwrap();
        let mut second = add("two", true);
        if let Change::Add { body, .. } = &mut second.change {
            *body = "Prefer Zig tools".into();
        }
        store.apply(&second, "user").unwrap();
        store.mirror(&worktree).unwrap();
        std::fs::remove_dir_all(project).unwrap();
        std::fs::remove_dir_all(user).unwrap();
        let search = Search {
            query: "ZIG".into(),
            ..Default::default()
        };
        assert_eq!(store.index.search(&search).len(), 2);
        assert_eq!(
            store
                .index
                .search(&Search {
                    scope: "user".into(),
                    ..search.clone()
                })
                .len(),
            1
        );
        assert_eq!(
            store.index.search(&Search {
                kind: Some("fact".into()),
                ..search.clone()
            })[0]
                .id,
            "mone"
        );
        let index: Index = serde_json::from_slice(
            &std::fs::read(worktree.join(".treadle/memory/index.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(index.search(&search)[0].id, "mone");
        assert!(
            std::fs::metadata(worktree.join(".treadle/memory/index.json"))
                .unwrap()
                .permissions()
                .readonly()
        );
    }

    #[test]
    fn user_changes_reach_other_projects_and_newer_promoted_notes_stay_active() {
        let dir = Dir::new();
        let user = dir.0.join("user");
        let mut first = Store::load(dir.0.join("first"), user.clone()).unwrap();
        let mut second = Store::load(dir.0.join("second"), user.clone()).unwrap();
        let note = first.apply(&add("portable", true), "user").unwrap();
        assert!(second.refresh_user().unwrap());
        assert_eq!(second.notes[&note.id], note);
        first
            .promotion(Promotion {
                request: "promotion".into(),
                note: note.id.clone(),
                task: "t1".into(),
                target: "AGENTS.md".into(),
                version: note.updated,
            })
            .unwrap();
        second
            .apply(
                &Write {
                    request: "update".into(),
                    change: Change::Edit {
                        id: note.id.clone(),
                        title: Some("New preference".into()),
                        body: None,
                        area: None,
                        kind: None,
                        expected_updated: Some(note.updated),
                    },
                },
                "user",
            )
            .unwrap();
        first.refresh_user().unwrap();
        first.finish_promotion("t1").unwrap();
        assert_eq!(first.notes[&note.id].status, "active");
        let mut restarted = Store::load(dir.0.join("first"), user).unwrap();
        assert_eq!(restarted.promotions.len(), 1);
        restarted.finish_promotion("t1").unwrap();
        assert_eq!(restarted.notes[&note.id].title, "New preference");
        assert_eq!(restarted.notes[&note.id].status, "active");
    }

    #[tokio::test]
    async fn tracking_only_exposes_note_files_and_preserves_other_exclusions() {
        let dir = Dir::new();
        crate::git::run_git(&dir.0, &["init", "--quiet"])
            .await
            .unwrap();
        let common = dir.0.join(".git");
        std::fs::write(common.join("info/exclude"), "custom\n.treadle/\n").unwrap();
        crate::fixture_cleanup::create_fixture_dirs(dir.0.join(".treadle/memory")).unwrap();
        for file in ["note.md", "index.json", "log.jsonl"] {
            std::fs::write(dir.0.join(".treadle/memory").join(file), "test").unwrap();
        }
        let ignored = || crate::git::run_git(&dir.0, &["check-ignore", ".treadle/memory/note.md"]);
        super::super::tracking(&common, false).unwrap();
        assert!(ignored().await.is_ok());
        super::super::tracking(&common, true).unwrap();
        assert!(ignored().await.is_err());
        assert!(
            crate::git::run_git(
                &dir.0,
                &[
                    "check-ignore",
                    ".treadle/memory/index.json",
                    ".treadle/memory/log.jsonl"
                ]
            )
            .await
            .unwrap()
            .contains("index.json")
        );
        super::super::tracking(&common, false).unwrap();
        assert!(ignored().await.is_ok());
        assert!(
            std::fs::read_to_string(common.join("info/exclude"))
                .unwrap()
                .starts_with("custom\n")
        );
    }
}

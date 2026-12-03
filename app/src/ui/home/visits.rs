use super::*;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Visit {
    pub at: u64,
    pub facts: BTreeMap<String, String>,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Visits(pub BTreeMap<PathBuf, Visit>);

impl Home {
    pub(in crate::ui::project_window) fn load(path: Option<&Path>) -> Self {
        Self {
            visits: path
                .and_then(|path| std::fs::read(path).ok())
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .unwrap_or_default(),
            ..Default::default()
        }
    }

    pub(super) fn baseline(&self, id: u64, path: Option<&Path>) -> Option<&Visit> {
        if self.scope == Some(id) {
            self.baseline.as_ref()
        } else {
            path.and_then(|path| self.visits.0.get(path))
        }
    }

    pub(super) fn record_visit(
        &mut self,
        path: &Path,
        now: u64,
        facts: BTreeMap<String, String>,
        storage: Option<&Path>,
    ) -> bool {
        if let Some(visit) = self.visits.0.get_mut(path)
            && visit.facts == facts
        {
            visit.at = now;
            return false;
        }
        self.visits
            .0
            .insert(path.to_path_buf(), Visit { at: now, facts });
        if let Some(storage) = storage {
            let path = storage.with_file_name("home-seen.json");
            let result = (|| -> Result<(), Box<dyn std::error::Error>> {
                std::fs::create_dir_all(path.parent().ok_or("missing parent")?)?;
                let temp = path.with_extension("json.tmp");
                std::fs::write(&temp, serde_json::to_vec(&self.visits)?)?;
                std::fs::rename(temp, path)?;
                Ok(())
            })();
            self.visit_error = result
                .err()
                .map(|error| format!("Could not save last-viewed activity: {error}"));
        }
        true
    }
}

impl Attach {
    pub(in crate::ui::project_window) fn observe_home_visit(
        &mut self,
        id: u64,
        window: &Window,
        cx: &App,
    ) {
        if !window.is_window_active()
            || self.selected != Some(id)
                && !(self.selected.is_none() && self.home.scope == Some(id))
        {
            return;
        }
        let Some(entry) = self.projects.iter().find(|e| e.id == id) else {
            return;
        };
        let Some(path) = &entry.path else { return };
        let Some(state) = &entry.view.read(cx).state else {
            return;
        };
        let now = crate::workspace_report::now_ms();
        let facts = summary::facts(state);
        self.home
            .record_visit(path, now, facts, self.storage.as_deref());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn visits_round_trip_per_project_and_changed_attention_is_new() {
        let mut state = crate::ui::test_support::state(vec![], vec![]);
        let mut task = TaskInfo {
            id: "one".into(),
            title: "Question".into(),
            need_id: Some("first".into()),
            workspace_status: WorkspaceStatus::new("waiting"),
            ..Default::default()
        };
        state.tasks.push(task.clone());
        let baseline = Visit {
            at: 42,
            facts: summary::facts(&state),
        };
        let visits = Visits(BTreeMap::from([(PathBuf::from("/one"), baseline)]));
        let restored: Visits =
            serde_json::from_slice(&serde_json::to_vec(&visits).unwrap()).unwrap();
        let path = PathBuf::from(format!(
            "/private/tmp/t345-home-visits-{}-{}.json",
            std::process::id(),
            crate::workspace_report::now_ms()
        ));
        std::fs::write(&path, serde_json::to_vec(&visits).unwrap()).unwrap();
        let loaded = Home::load(Some(&path));
        std::fs::remove_file(path).unwrap();
        assert_eq!(loaded.visits.0[Path::new("/one")].at, 42);
        assert_eq!(restored.0[Path::new("/one")].at, 42);
        assert!(!restored.0.contains_key(Path::new("/two")));
        assert!(
            Summary::new(&state, Some(&restored.0[Path::new("/one")].facts))
                .digest
                .is_empty()
        );
        task.need_id = Some("second".into());
        state.tasks[0] = task;
        assert_eq!(
            Summary::new(&state, Some(&restored.0[Path::new("/one")].facts)).digest,
            vec!["Newly needs you: Question"]
        );
    }

    #[test]
    fn unchanged_facts_do_not_rewrite_home_seen_json() {
        let dir = std::env::temp_dir().join(format!(
            "treadle-home-visits-noop-{}-{}",
            std::process::id(),
            crate::workspace_report::now_ms()
        ));
        let storage = dir.join("projects.json");
        let seen = dir.join("home-seen.json");
        let repo = PathBuf::from("/repo");
        let mut facts = BTreeMap::from([("task-1".into(), "waiting".into())]);
        let mut home = Home::default();

        assert!(home.record_visit(&repo, 1_000, facts.clone(), Some(&storage)));
        assert!(seen.is_file());
        assert_eq!(Home::load(Some(&seen)).visits.0[&repo].at, 1_000);

        // Remove the file so any subsequent write would recreate it.
        std::fs::remove_file(&seen).unwrap();
        assert!(!home.record_visit(&repo, 61_000, facts.clone(), Some(&storage)));
        assert!(
            !seen.exists(),
            "unchanged facts must not rewrite home-seen.json even after >1s"
        );
        assert_eq!(home.visits.0[&repo].at, 61_000);

        // Changing facts persists immediately.
        facts.insert("task-1".into(), "done".into());
        assert!(home.record_visit(&repo, 62_000, facts.clone(), Some(&storage)));
        let reloaded = Home::load(Some(&seen));
        assert_eq!(reloaded.visits.0[&repo].at, 62_000);
        assert_eq!(reloaded.visits.0[&repo].facts, facts);

        let _ = std::fs::remove_dir_all(&dir);
    }
}

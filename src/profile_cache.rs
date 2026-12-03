//! One machine-level native profile import per project. Tenants ask the cache
//! instead of running `smith`; an import runs only when a watched config
//! file's mtime changes, and concurrent asks share the import in flight.

use super::{Imported, Sources};
use futures_util::FutureExt;
use futures_util::future::{BoxFuture, Shared};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

/// Each watched file's mtime and length; `None` when it doesn't exist.
type Stamp = BTreeMap<PathBuf, Option<(SystemTime, u64)>>;

#[derive(Clone)]
pub struct Cache(Arc<Inner>);

struct Inner {
    sources: Sources,
    timeout: Duration,
    slots: Mutex<HashMap<PathBuf, Slot>>,
}

#[derive(Default)]
struct Slot {
    good: Option<(Stamp, Arc<Imported>)>,
    running: Option<Shared<BoxFuture<'static, Read>>>,
}

#[derive(Clone)]
pub(crate) enum Read {
    /// A new import finished.
    Fresh(Arc<Imported>),
    /// No watched file changed since the last good import.
    Unchanged(Arc<Imported>),
    /// The import took longer than the timeout. The last good list, if any,
    /// stays.
    TimedOut(Option<Arc<Imported>>),
}

impl Default for Cache {
    fn default() -> Self {
        Self::new(Sources::default(), Duration::from_secs(8))
    }
}

impl Cache {
    pub fn new(sources: Sources, timeout: Duration) -> Self {
        Self(Arc::new(Inner {
            sources,
            timeout,
            slots: Mutex::default(),
        }))
    }

    /// One project's view of the cache; timeouts are logged to `log`.
    pub fn tenant(&self, project: &Path, log: PathBuf) -> Tenant {
        Tenant {
            cache: self.clone(),
            project: project.to_path_buf(),
            log,
            seen: Mutex::default(),
        }
    }

    pub(crate) async fn read(&self, project: &Path) -> Read {
        let known = self
            .0
            .slots
            .lock()
            .unwrap()
            .get(project)
            .and_then(|slot| slot.good.as_ref())
            .map(|(stamp, _)| stamp.keys().cloned().collect())
            .unwrap_or_default();
        let now = {
            let (project, sources) = (project.to_path_buf(), self.0.sources.clone());
            tokio::task::spawn_blocking(move || stamp(&watched(&project, &sources, &known)))
                .await
                .unwrap_or_default()
        };
        let running = {
            let mut slots = self.0.slots.lock().unwrap();
            let slot = slots.entry(project.to_path_buf()).or_default();
            if let Some(running) = &slot.running {
                running.clone()
            } else if let Some((stamp, imported)) = &slot.good
                && *stamp == now
            {
                return Read::Unchanged(imported.clone());
            } else {
                let running = self.start(project.to_path_buf(), now);
                slot.running = Some(running.clone());
                running
            }
        };
        running.await
    }

    /// Runs the import as its own task so it ends, and clears the slot, even
    /// when every asker stops waiting. The timeout drops the import, which
    /// kills its `smith` process groups.
    fn start(&self, project: PathBuf, before: Stamp) -> Shared<BoxFuture<'static, Read>> {
        let inner = self.0.clone();
        let project_key = project.clone();
        let task = tokio::spawn(async move {
            let imported =
                tokio::time::timeout(inner.timeout, super::import(&project, &inner.sources)).await;
            let stamp = match &imported {
                Ok(imported) => {
                    let (project, sources) = (project.clone(), inner.sources.clone());
                    let files = imported.config_files.clone();
                    tokio::task::spawn_blocking(move || {
                        // Keep the pre-import mtimes, so an edit during the
                        // import still counts as a change next time.
                        watched(&project, &sources, &files)
                            .into_iter()
                            .map(|path| match before.get(&path) {
                                Some(seen) => (path, *seen),
                                None => {
                                    let seen = modified(&path);
                                    (path, seen)
                                }
                            })
                            .collect()
                    })
                    .await
                    .ok()
                }
                Err(_) => None,
            };
            let mut slots = inner.slots.lock().unwrap();
            let slot = slots.entry(project).or_default();
            slot.running = None;
            match (imported, stamp) {
                (Ok(imported), Some(stamp)) => {
                    let imported = Arc::new(imported);
                    slot.good = Some((stamp, imported.clone()));
                    Read::Fresh(imported)
                }
                _ => Read::TimedOut(slot.good.as_ref().map(|(_, imported)| imported.clone())),
            }
        });
        let (inner, key) = (self.0.clone(), project_key);
        async move {
            task.await.unwrap_or_else(|_| {
                let mut slots = inner.slots.lock().unwrap();
                let slot = slots.entry(key).or_default();
                slot.running = None;
                Read::TimedOut(slot.good.as_ref().map(|(_, imported)| imported.clone()))
            })
        }
        .boxed()
        .shared()
    }
}

/// A tenant's handle on the machine cache for its project.
pub struct Tenant {
    cache: Cache,
    project: PathBuf,
    log: PathBuf,
    seen: Mutex<Option<Arc<Imported>>>,
}

impl Tenant {
    /// The current list when it differs from the one this tenant last took.
    /// An import that times out keeps the previous list.
    pub async fn changed(&self) -> Option<Arc<Imported>> {
        let imported = match self.read().await {
            Read::Fresh(imported) | Read::Unchanged(imported) => Some(imported),
            Read::TimedOut(previous) => previous,
        }?;
        let mut seen = self.seen.lock().unwrap();
        if seen
            .as_ref()
            .is_some_and(|seen| Arc::ptr_eq(seen, &imported))
        {
            return None;
        }
        *seen = Some(imported.clone());
        Some(imported)
    }

    /// Asks the cache, and logs one line to this tenant's log on a timeout.
    async fn read(&self) -> Read {
        let read = self.cache.read(&self.project).await;
        if let Read::TimedOut(_) = read {
            let line = format!(
                "profiles: import timed out after {}s, keeping previous list",
                self.cache.0.timeout.as_secs()
            );
            let log = self.log.clone();
            let written =
                tokio::task::spawn_blocking(move || crate::daemon::log_file::append(&log, &line))
                    .await;
            if let Ok(Err(error)) = written {
                eprintln!("treadle: couldn't log the profile import timeout: {error}");
            }
        }
        read
    }
}

/// The smith and Codex config files that can change a project's import: the
/// files the last import read, the smith config layers, and the Codex config
/// and profile files.
fn watched(project: &Path, sources: &Sources, known: &BTreeSet<PathBuf>) -> BTreeSet<PathBuf> {
    let mut paths = known.clone();
    if let Some(home) = &sources.smith_home {
        paths.insert(home.join("config.toml"));
    }
    paths.insert(project.join(".smith/config.toml"));
    paths.insert(project.join(".smith/config.local.toml"));
    if let Some(home) = &sources.codex_home {
        paths.insert(home.join("config.toml"));
        paths.extend(
            super::codex_profile_files(home)
                .into_iter()
                .map(|(_, path)| path),
        );
    }
    paths
}

fn stamp(paths: &BTreeSet<PathBuf>) -> Stamp {
    paths
        .iter()
        .map(|path| (path.clone(), modified(path)))
        .collect()
}

fn modified(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    struct Fixture {
        dir: PathBuf,
        project: PathBuf,
        config: PathBuf,
        sources: Sources,
    }

    impl Fixture {
        /// A `smith` shim with three profiles that appends one line per call
        /// to `calls`. While `slow` exists it records its own pid and a child's
        /// in `pids`, then waits on that child.
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "treadle-profile-cache-{name}-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            let project = dir.join("project");
            crate::fixture_cleanup::create_fixture_dirs(&project).unwrap();
            crate::fixture_cleanup::create_fixture_dirs(dir.join("codex")).unwrap();
            crate::fixture_cleanup::create_fixture_dirs(dir.join("smith-home")).unwrap();
            let config = dir.join("smith-home/config.toml");
            std::fs::write(&config, "profile_order = 'a, b, c'\n").unwrap();
            let smith = dir.join("smith");
            let d = dir.display();
            std::fs::write(
                &smith,
                format!(
                    r#"#!/bin/sh
echo "$*" >> "{d}/calls"
if [ -f "{d}/slow" ]; then
  sleep 30 &
  echo "$$ $!" >> "{d}/pids"
  wait
fi
key=$3
profile=
while [ $# -gt 0 ]; do
  [ "$1" = --profile ] && profile=$2
  shift
done
src="source: \`{d}/smith-home/config.toml\` key \`$key\`"
case $key in
  profile_order) printf 'profile_order = a, b, c\n%s\n' "$src" ;;
  profile) printf 'profile = a\n%s\n' "$src" ;;
  description) printf 'description = Fixture %s\n%s\n' "$profile" "$src" ;;
  posture) printf 'posture = ask\n%s\n' "$src" ;;
  model) printf 'model = fixture-%s\n%s\n' "$profile" "$src" ;;
  *) exit 1 ;;
esac
"#
                ),
            )
            .unwrap();
            std::fs::set_permissions(&smith, std::fs::Permissions::from_mode(0o755)).unwrap();
            let sources = Sources {
                smith: smith.into(),
                codex_home: Some(dir.join("codex")),
                smith_home: Some(dir.join("smith-home")),
                limit: Arc::new(tokio::sync::Semaphore::new(8)),
            };
            Self {
                dir,
                project,
                config,
                sources,
            }
        }

        fn calls(&self) -> usize {
            std::fs::read_to_string(self.dir.join("calls"))
                .map(|calls| calls.lines().count())
                .unwrap_or(0)
        }

        /// Moves the config's mtime forward, as saving an edit would.
        fn touch(&self, path: &Path) {
            let file = std::fs::File::options().append(true).open(path).unwrap();
            let mtime = std::fs::metadata(path).unwrap().modified().unwrap();
            file.set_modified(mtime + Duration::from_secs(2)).unwrap();
        }

        fn log(&self) -> String {
            std::fs::read_to_string(self.dir.join("daemon.log")).unwrap_or_default()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = crate::fixture_cleanup::cleanup_fixture(&self.dir);
        }
    }

    /// One import: `profile_order` and `profile`, then three keys per profile.
    const IMPORT_CALLS: usize = 2 + 3 * 3;

    #[tokio::test(flavor = "multi_thread")]
    async fn an_unchanged_config_runs_no_smith_and_a_touched_one_imports_once() {
        let fixture = Fixture::new("unchanged");
        let cache = Cache::new(fixture.sources.clone(), Duration::from_secs(8));
        let tenant = cache.tenant(&fixture.project, fixture.dir.join("daemon.log"));
        let first = tenant.changed().await.expect("first import");
        assert_eq!(fixture.calls(), IMPORT_CALLS);
        assert_eq!(
            first
                .profiles
                .keys()
                .filter(|name| name.starts_with("smith:"))
                .count(),
            3
        );
        assert_eq!(
            first.profiles["smith:b"].model.as_deref(),
            Some("fixture-b")
        );
        assert!(first.config_files.contains(&fixture.config));

        for _ in 0..3 {
            assert!(tenant.changed().await.is_none());
            assert!(matches!(
                cache.read(&fixture.project).await,
                Read::Unchanged(same) if Arc::ptr_eq(&same, &first)
            ));
        }
        assert_eq!(
            fixture.calls(),
            IMPORT_CALLS,
            "an unchanged key spawns 0 smith"
        );

        fixture.touch(&fixture.config);
        let second = tenant.changed().await.expect("re-import after touch");
        assert!(!Arc::ptr_eq(&first, &second));
        assert_eq!(
            fixture.calls(),
            2 * IMPORT_CALLS,
            "a touch spawns one import"
        );
        assert!(tenant.changed().await.is_none());
        assert_eq!(fixture.calls(), 2 * IMPORT_CALLS);

        // A new project layer or Codex profile is a change too.
        crate::fixture_cleanup::create_fixture_dirs(fixture.project.join(".smith")).unwrap();
        std::fs::write(fixture.project.join(".smith/config.toml"), "").unwrap();
        assert!(tenant.changed().await.is_some());
        assert_eq!(fixture.calls(), 3 * IMPORT_CALLS);
        std::fs::write(
            fixture.dir.join("codex/fast.config.toml"),
            "model = 'gpt-fast'\n",
        )
        .unwrap();
        let fourth = tenant.changed().await.expect("new codex profile");
        assert_eq!(
            fourth.profiles["codex:fast"].model.as_deref(),
            Some("gpt-fast")
        );
        assert_eq!(fixture.calls(), 4 * IMPORT_CALLS);
        assert!(fixture.log().is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn concurrent_asks_share_one_import() {
        let fixture = Fixture::new("shared");
        let cache = Cache::new(fixture.sources.clone(), Duration::from_secs(8));
        let tenants: Vec<_> = (0..4)
            .map(|_| cache.tenant(&fixture.project, fixture.dir.join("daemon.log")))
            .collect();
        let lists =
            futures_util::future::join_all(tenants.iter().map(|tenant| tenant.changed())).await;
        let lists: Vec<_> = lists.into_iter().map(Option::unwrap).collect();
        assert!(lists.iter().all(|list| Arc::ptr_eq(list, &lists[0])));
        assert_eq!(fixture.calls(), IMPORT_CALLS);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_slow_import_keeps_the_previous_list_logs_once_and_kills_smith() {
        let fixture = Fixture::new("slow");
        let cache = Cache::new(fixture.sources.clone(), Duration::from_secs(3));
        let tenant = cache.tenant(&fixture.project, fixture.dir.join("daemon.log"));
        let good = tenant.changed().await.expect("first import");

        std::fs::write(fixture.dir.join("slow"), "").unwrap();
        fixture.touch(&fixture.config);
        // TimedOut and the log line below show the 3 s timeout fired; the
        // slow import itself runs for 30 s.
        assert!(matches!(
            tenant.read().await,
            Read::TimedOut(Some(kept)) if Arc::ptr_eq(&kept, &good)
        ));
        let log = fixture.log();
        let lines: Vec<_> = log.lines().collect();
        assert_eq!(lines.len(), 1, "one line for the timed-out import: {log}");
        assert!(lines[0].ends_with("profiles: import timed out after 3s, keeping previous list"));

        // Every smith that was running, and the child it started, is gone.
        let pids: Vec<i32> = std::fs::read_to_string(fixture.dir.join("pids"))
            .unwrap()
            .split_whitespace()
            .map(|pid| pid.parse().unwrap())
            .collect();
        assert_eq!(pids.len(), 4, "two slow calls, each with a child: {pids:?}");
        let deadline = crate::test_wait::deadline();
        while pids.iter().any(|&pid| unsafe { libc::kill(pid, 0) } == 0) {
            assert!(
                std::time::Instant::now() < deadline,
                "smith processes outlived the timeout: {pids:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        std::fs::remove_file(fixture.dir.join("slow")).unwrap();
        let recovered = tenant.changed().await.expect("retry once smith is fast");
        assert!(!Arc::ptr_eq(&recovered, &good));
    }
}

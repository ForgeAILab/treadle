//! Follows the projects the machine server has open. A project an agent or the
//! CLI opens joins the sidebar. Rows only ever join: one closed by another
//! client keeps its row until closed here.

use super::*;
use std::collections::BTreeSet;

/// What the window last learned from the server's lease pushes.
#[derive(Default)]
pub(super) struct ServerList {
    /// The latest list, once one has arrived.
    listed: Option<BTreeSet<PathBuf>>,
    /// Closed in this window while the server listed them. The close request
    /// runs in the background and can fail, so these stay out until the server
    /// stops listing them.
    closed: BTreeSet<PathBuf>,
    /// Held while a URL project has not learned its repo yet.
    pending: Option<daemon::ServerProjects>,
}

impl ServerList {
    /// Only a project the server still lists can be pushed again before its
    /// close lands; an unlisted one is not remembered, so a later reopen adds it.
    pub(super) fn closed_here(&mut self, path: PathBuf) {
        let listed = match &self.pending {
            Some(update) => update.repos.contains(&path),
            None => self
                .listed
                .as_ref()
                .is_none_or(|listed| listed.contains(&path)),
        };
        if listed {
            self.closed.insert(path);
        }
    }

    /// The listed projects to add.
    fn follow(&mut self, update: daemon::ServerProjects, open: &BTreeSet<PathBuf>) -> Vec<PathBuf> {
        let repos: BTreeSet<_> = update.repos.into_iter().collect();
        self.closed.retain(|path| repos.contains(path));
        let add = repos
            .iter()
            .filter(|path| !open.contains(*path) && !self.closed.contains(*path))
            .cloned()
            .collect();
        self.listed = Some(repos);
        add
    }
}

impl Attach {
    pub(super) fn watch_server_projects(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let updates = daemon::server_projects();
        cx.spawn_in(window, async move |view, cx| {
            while let Ok(update) = updates.recv().await {
                let followed = view.update_in(cx, |view, window, cx| {
                    view.server_list.pending = Some(update);
                    view.follow_server_projects(window, cx);
                });
                if followed.is_err() {
                    break;
                }
            }
        })
    }

    /// Adds listed projects unselected and saved. A repo the server stops
    /// listing keeps its row.
    pub(super) fn follow_server_projects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Fixtures seed their own projects into an isolated server.
        if self.fixture.is_some()
            || self
                .projects
                .iter()
                .any(|entry| entry.loading && entry.path.is_none())
        {
            return;
        }
        let Some(update) = self.server_list.pending.take() else {
            return;
        };
        let open = self
            .projects
            .iter()
            .filter_map(|entry| entry.path.clone())
            .collect();
        for path in self.server_list.follow(update, &open) {
            if !crate::folder_project::is_scratch(&path) {
                self.add_path(path, true, false, None, window, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn update(repos: &[&str]) -> daemon::ServerProjects {
        daemon::ServerProjects {
            repos: repos.iter().map(PathBuf::from).collect(),
        }
    }

    fn paths(paths: &[&str]) -> BTreeSet<PathBuf> {
        paths.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn connecting_adds_unlisted_projects_and_later_pushes_add_new_ones() {
        let mut list = ServerList::default();
        assert_eq!(
            list.follow(update(&["/a", "/b"]), &paths(&["/a"])),
            [PathBuf::from("/b")]
        );
        assert_eq!(
            list.follow(update(&["/a", "/b", "/c"]), &paths(&["/a", "/b"])),
            [PathBuf::from("/c")]
        );
    }

    #[test]
    fn a_project_closed_here_stays_out_until_the_server_drops_it() {
        let mut list = ServerList::default();
        list.follow(update(&["/a", "/b"]), &paths(&["/a", "/b"]));
        list.closed_here("/b".into());
        // The close is still in flight, and a reconnect lists it again.
        assert!(
            list.follow(update(&["/a", "/b"]), &paths(&["/a"]))
                .is_empty()
        );
        assert!(list.follow(update(&["/a"]), &paths(&["/a"])).is_empty());
        // Opened again later, by anyone, it comes back.
        assert_eq!(
            list.follow(update(&["/a", "/b"]), &paths(&["/a"])),
            [PathBuf::from("/b")]
        );
    }

    #[test]
    fn a_project_closed_elsewhere_keeps_its_row_and_comes_back_after_closing_here() {
        let mut list = ServerList::default();
        list.follow(update(&["/a", "/b"]), &paths(&["/a", "/b"]));
        // Another client closed /b: nothing is removed, and nothing re-added.
        assert!(
            list.follow(update(&["/a"]), &paths(&["/a", "/b"]))
                .is_empty()
        );
        assert!(list.follow(update(&[]), &paths(&["/a", "/b"])).is_empty());
        // Closing the stale row here is not remembered, so a reopen adds it.
        list.follow(update(&["/a"]), &paths(&["/a", "/b"]));
        list.closed_here("/b".into());
        assert_eq!(
            list.follow(update(&["/a", "/b"]), &paths(&["/a"])),
            [PathBuf::from("/b")]
        );
    }

    #[test]
    fn a_close_before_any_push_or_while_one_waits_follows_the_newest_list() {
        let mut list = ServerList::default();
        list.closed_here("/a".into());
        assert!(list.follow(update(&["/a"]), &paths(&[])).is_empty());
        list.pending = Some(update(&["/a", "/b"]));
        list.closed_here("/b".into());
        let waiting = list.pending.take().unwrap();
        list.follow(waiting, &paths(&[]));
        assert!(list.follow(update(&["/a", "/b"]), &paths(&[])).is_empty());
    }
}

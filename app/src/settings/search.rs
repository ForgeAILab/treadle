use super::pages::Page;

#[derive(Clone, Debug)]
pub(super) struct Entry {
    pub page: Page,
    pub section: &'static str,
    pub id: String,
    pub title: String,
    pub description: String,
    keywords: String,
    primary_keywords: String,
}

impl Entry {
    pub fn new(
        page: Page,
        section: &'static str,
        id: &str,
        title: &str,
        description: &str,
    ) -> Self {
        Self {
            page,
            section,
            id: id.into(),
            title: title.into(),
            description: description.into(),
            keywords: String::new(),
            primary_keywords: String::new(),
        }
    }

    pub fn with_keywords(mut self, keywords: &str) -> Self {
        self.keywords = keywords.into();
        self
    }

    fn with_primary_keywords(mut self, keywords: &str) -> Self {
        self.primary_keywords = keywords.into();
        self
    }

    pub fn score(&self, query: &str) -> Option<usize> {
        let fields: [(&str, usize); 6] = [
            (self.title.as_str(), 20),
            (self.page.label(), 15),
            (self.section, 10),
            (self.description.as_str(), 5),
            (self.keywords.as_str(), 0),
            (self.primary_keywords.as_str(), 20),
        ];
        let field_words: Vec<_> = fields
            .iter()
            .flat_map(|(text, weight)| words(text).into_iter().map(move |word| (*weight, word)))
            .collect();
        let mut total = 0;
        for query in words(query) {
            let score = field_words
                .iter()
                .filter_map(|(weight, word)| {
                    if word.starts_with(&query) {
                        Some(100 + usize::from(*word == query) * 20 + weight)
                    } else if query.len() >= 2 && subsequence(&query, word) {
                        Some(10 + weight / 5)
                    } else {
                        None
                    }
                })
                .max()?;
            total += score;
        }
        Some(total)
    }
}

pub(super) fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

fn subsequence(query: &str, word: &str) -> bool {
    let mut letters = word.chars();
    query
        .chars()
        .all(|needle| letters.by_ref().any(|letter| needle == letter))
}

pub(super) fn rows() -> Vec<Entry> {
    use Page::*;
    [
        (Remote, "ACCESS", "remote-enabled", "Allow remote access", "Paired devices can approve work and type commands.", "iphone phone mobile pairing remote enabled"),
        (Remote, "CONNECTION", "remote-address", "Tailscale HTTPS address", "", "remote connection bind port tailscale serve verify https address"),
        (Remote, "PAIR IPHONE", "remote-pairing", "Pair iPhone", "", "phone qr code confirmation pair deny cancel"),
        (Remote, "DEVICES", "remote-devices", "Devices", "", "iphone phone revoke remote device last seen added"),
        (Remote, "RECENT ACTIONS", "remote-actions", "Recent actions", "", "remote activity audit action log result"),
        (Merge, "WORKFLOW", "merge-auto", "Auto-merge", "Finished work joins the merge queue after its review passes or when review is off.", "merge.auto automatic land settle"),
        (Merge, "CHECK COMMANDS", "merge-checks", "Check commands", "", "merge.check paths patterns command"),
        (Merge, "WORKFLOW", "checks-max-parallel", "Parallel checks", "Machine-wide slots for builds and tests.", "checks.max_parallel"),
        (Merge, "TIMEOUTS", "merge-check-timeout", "Check timeout", "Seconds for each check attempt.", "merge.check_timeout"),
        (Merge, "TIMEOUTS", "merge-resolve-timeout", "Resolution timeout", "Seconds to wait for a resolver. Zero holds immediately.", "merge.resolve_timeout"),
        (Workspaces, "REQUESTS", "requests-approve-plan", "Ask me before starting", "Approve a request's proposed steps before work starts.", "request plan approval pause"),
        (Workspaces,"COLLISIONS","collisions-mode","Collision radar","Show conflicts that cannot merge cleanly. Tell agent on the Overlap tab sends only when requested.","overlap tell collisions.mode"),
        (Workspaces,"COLLISIONS","collisions-ignore","Ignored paths","One path pattern per line. Project patterns replace the all-projects list.","overlap generated lockfiles ignore globs collisions.ignore"),
        (Memory, "NOTES", "memory-notes", "Memory", "", "notes conventions facts decisions preferences environment"),
        (Memory, "STORAGE", "memory-track", "Track memory in git", "Project notes can be committed. User memory stays local.", "memory git notes exclusion"),
        (Review, "WORKFLOW", "review-enabled", "Review each finished branch", "", "review gate completed tasks"),
        (Review, "WORKFLOW", "review-human", "Human review", "Require your approval before a task is done.", "review.human awaiting you after agent instead"),
        (Review, "WORKFLOW", "review-profile", "Review profile", "Runs before a task is marked ready.", ""),
        (Review, "WORKFLOW", "review-instructions", "Review instructions", "Added to the end of every review brief.", "review.instructions custom prompt rules"),
        (Review, "WORKFLOW", "review-close-after-verdict", "Close reviewers after their verdict", "The verdict and summary stay in the workspace report.", ""),
        (Review, "WORKFLOW", "review-hibernate-on-pass", "Hibernate the worker after its review passes", "Busy workers wait until idle.", ""),
        (Review, "WORKFLOW", "review-auto-fix", "Send review findings back to the worker", "Wake the worker and wait until idle before sending findings.", ""),
        (Review, "WORKFLOW", "review-auto-fix-rounds", "Automatic fix rounds", "Maximum automatic rounds per task. Zero disables automatic fixes.", ""),
        (Skills, "INSTALLATION", "claude-skills", "Claude Code", "", "install reinstall uninstall agent skills"),
        (Skills, "INSTALLATION", "codex-skills", "Codex", "", "install reinstall uninstall agent skills CODEX_HOME"),
        (Skills, "INSTALLATION", "smith-skills", "Smith", "", "agent skills unsupported"),
        (Monitor, "AGENTS", "max-workers", "Max running agents", "Includes reviewers. Paused agents, shells and manual sessions don't count.", "max_workers"),
        (Monitor, "HIBERNATION", "hibernate-mode", "Hibernation mode", "", "pause resume memory close off automatic"),
        (Monitor, "ACTIVITY", "Mark stuck after", "Mark stuck after", "Minutes without progress. Zero disables detection.", "stuck_after_min"),
        (Monitor, "ACTIVITY", "Hibernate finished after", "Hibernate finished after", "Idle minutes before hibernation. Zero disables the timer.", "hibernate_after_min"),
        (Safety, "APPROVAL POLICY", "allow-yolo", "Allow yolo approval", "Yolo allows agents to run commands and edit files without approval or sandbox protection.", "allow_yolo"),
        (Notifications, "TASK EVENTS", "notify-waiting", "Waiting for your input", "", "task event notifications"),
        (Notifications, "TASK EVENTS", "notify-stuck", "Stuck without progress", "", "task event notifications"),
        (Notifications, "TASK EVENTS", "notify-done", "Task finished", "", "task event notifications"),
        (Notifications, "TASK EVENTS", "notify-hold", "Hold updates while you type", "Waiting, stuck and plan approval notifications arrive immediately.", "notify.hold typing quiet notifications"),
        (Delivery, "DESKTOP", "test-notifications", "Test desktop notifications", "", "delivery diagnostics permission"),
        (Permissions, "COMPUTER USE", "Screen Recording", "Screen Recording", "Allow agents to capture app windows", ""),
        (Permissions, "COMPUTER USE", "Accessibility", "Accessibility", "Allow agents to control app windows", ""),
        (Workspaces, "STORAGE", "worktree-folder", "Worktree folder", "Existing tasks keep their folders.", "worktree_dir .treadle/worktrees project-relative"),
        (Workspaces, "STORAGE", "archive-limit", "Storage limit", "Oldest files are removed first; task records are kept.", "archived files limit_mb storage size limit MB"),
        (Workspaces, "SETUP", "worktree-setup", "Setup command", "Runs once in each new workspace.", "worktree_setup"),
        (Workspaces, "SETUP", "workspace-run", "Run command", "Leave empty to hide Run.", "workspaces.run"),
        (Workspaces, "SETUP", "worktree-setup-timeout", "Setup timeout", "", "worktree_setup_timeout seconds"),
        (Settled, "", "settled-history", "Settled tasks", "", "project task history archive"),
        (Projects, "MACHINE SERVER", "server-row", "Treadle server", "", "daemon server connection url endpoint socket lease connected starting reconnecting unreachable build restart"),
        (Projects, "OPEN PROJECTS", "open-projects", "Project folders", "", "project folder config reveal close"),
        (Projects, "WHEN TREADLE QUITS", "confirm-quit", "Confirm quit while agents work", "App setting", "quit pause confirmation"),
        (Projects, "WHEN TREADLE QUITS", "resume-working", "Resume working agents on launch", "App setting", "resume restart launch"),
        (Projects, "WHEN TREADLE QUITS", "lease-grace", "Server idle timeout", "Stop the server after the app is gone and nothing is running for this many seconds. Default: 600 (10 minutes).", "lease crash grace seconds idle timeout"),
        (Projects, "GLOBAL CONFIG", "config-file", "Global config", "", "config.json configuration file advanced settings"),
    ].into_iter().map(|(page, section, id, title, description, keywords)| Entry::new(page, section, id, title, description).with_keywords(keywords)
        .with_primary_keywords(if id == "server-row" { "connection" } else { "" }))
        .chain(super::terminal::rows()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_queries_still_select_remote_access() {
        for query in ["remote connection", "tailscale", "https", "iphone"] {
            assert_eq!(
                rows()
                    .iter()
                    .filter_map(|row| row.score(query).map(|score| (score, row.page)))
                    .max_by_key(|(score, _)| *score)
                    .unwrap()
                    .1,
                Page::Remote,
                "{query}"
            );
        }
    }

    #[test]
    fn machine_and_project_queries_land_on_projects() {
        for query in [
            "daemon",
            "server",
            "connection",
            "url",
            "socket",
            "lease",
            "project",
        ] {
            assert_eq!(
                rows()
                    .iter()
                    .filter_map(|row| row.score(query).map(|score| (score, row.page)))
                    .max_by_key(|(score, _)| *score)
                    .unwrap()
                    .1,
                Page::Projects,
                "{query}"
            );
        }
    }

    #[test]
    fn each_word_must_prefix_a_word_in_any_field_with_fuzzy_fallback() {
        let row = Entry::new(
            Page::Monitor,
            "AGENTS",
            "workers",
            "Max running agents",
            "Active task agents and reviewers",
        );
        assert!(row.score("MON rev").is_some());
        assert!(row.score("running missing").is_none());
        assert!(row.score("unning").is_some());
        assert!(row.score("rnng").unwrap() < row.score("running").unwrap());
        assert!(row.score("  ").is_some());
        assert!(row.score("!!!").is_some());
    }

    #[test]
    fn configuration_aliases_are_searchable_without_becoming_copy() {
        let rows = rows();
        for (query, id) in [
            ("worktree_setup", "worktree-setup"),
            ("worktree_setup_timeout", "worktree-setup-timeout"),
            ("workspaces.run", "workspace-run"),
            ("notify.hold", "notify-hold"),
            ("COLORTERM truecolor", "terminal-colorterm"),
            ("COLORFGBG", "terminal-colorfgbg"),
            ("scrollback_lines", "terminal-scrollback_lines"),
        ] {
            let row = rows.iter().find(|row| row.id == id).unwrap();
            assert!(row.score(query).is_some(), "{query}");
            assert!(!row.title.contains(query));
            assert!(!row.description.contains(query));
        }
    }

    #[test]
    fn settled_history_keywords_find_only_the_page() {
        for query in ["settled", "history", "archive"] {
            assert_eq!(
                rows()
                    .iter()
                    .filter_map(|row| row.score(query).map(|score| (score, row.page)))
                    .max_by_key(|(score, _)| *score)
                    .unwrap()
                    .1,
                Page::Settled
            );
        }
        let entries: Vec<_> = rows()
            .into_iter()
            .filter(|row| row.page == Page::Settled)
            .collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, "settled-history");
    }

    #[test]
    fn review_query_filters_nav_and_rows_and_ranks_exact_page_first() {
        let rows = rows();
        let hits: Vec<_> = rows
            .iter()
            .filter(|row| row.score("review").is_some())
            .collect();
        assert!(
            hits.iter()
                .all(|row| matches!(row.page, Page::Review | Page::Monitor | Page::Merge))
        );
        assert!(hits.iter().any(|row| row.id == "review-profile"));
        assert!(!hits.iter().any(|row| row.id == "allow-yolo"));
        assert_eq!(
            hits.iter()
                .max_by_key(|row| row.score("review"))
                .unwrap()
                .page,
            Page::Review
        );
        assert!(rows.iter().all(|row| row.score("").is_some()));
        assert!(rows.iter().all(|row| row.score("zzzyyyxxx").is_none()));
    }
}

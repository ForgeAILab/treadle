use super::*;
use crate::daemon::test_support::{TestDir, git_workspace, task};

async fn fixture() -> (TestDir, Shared) {
    let directory = TestDir::new();
    let app = git_workspace(&directory).await;
    app.with_task("t1", |task| {
        task.dispatched_at = Some(1);
        task.base_branch = Some("main".into());
        Ok(())
    })
    .unwrap();
    let peer = directory.0.join("peer");
    crate::git::run_git(
        &app.repo,
        &[
            "worktree",
            "add",
            "-b",
            "peer",
            peer.to_str().unwrap(),
            "main",
        ],
    )
    .await
    .unwrap();
    std::fs::write(peer.join("file.txt"), "peer change\n").unwrap();
    let mut second = task();
    second.id = "t2".into();
    second.title = "Peer task".into();
    second.worktree = Some(peer);
    second.branch = Some("peer".into());
    second.base_branch = Some("main".into());
    second.dispatched_at = Some(2);
    app.store.lock().unwrap().tasks.push(second);
    let selected = hosts(&app.store.lock().unwrap().tasks);
    app.collisions
        .inner
        .lock()
        .unwrap()
        .sync(Config::default(), selected);
    (directory, app)
}

async fn pump(app: &Shared, now: u64) {
    for _ in 0..100 {
        cycle(app, now).await;
        let inner = app.collisions.inner.lock().unwrap();
        if inner.phase == Phase::Idle
            && (inner.config.mode == Mode::Off || inner.hosts.len() < 2 || inner.next_scan > now)
        {
            return;
        }
    }
    panic!("radar did not yield after its finite job queue");
}

#[tokio::test]
#[ignore = "manual collision implementation measurements"]
async fn collision_implementation_measurements() {
    let (_directory, app) = fixture().await;
    let started = Instant::now();
    pump(&app, 0).await;
    pump(&app, 2_000).await;
    let cold_us = started.elapsed().as_micros();
    let cold = app.collisions.inner.lock().unwrap().stats;
    let (snapshot_bytes, pair_bytes) = {
        let inner = app.collisions.inner.lock().unwrap();
        (
            inner
                .workspaces
                .values()
                .filter_map(|entry| entry.snapshot.as_ref())
                .map(|snapshot| snapshot.bytes)
                .sum::<usize>(),
            inner
                .pairs
                .values()
                .map(|(_, pair)| pair.bytes)
                .sum::<usize>(),
        )
    };
    let started = Instant::now();
    pump(&app, 4_000).await;
    let unchanged_us = started.elapsed().as_micros();
    let unchanged = app.collisions.inner.lock().unwrap().stats;
    let started = Instant::now();
    for _ in 0..1_000 {
        assert_eq!(app.collisions.observations("t1", 4_000).len(), 1);
    }
    let reads_us = started.elapsed().as_micros();
    let reads = app.collisions.inner.lock().unwrap().stats;
    assert_eq!(
        (reads.probes, reads.captures, reads.pairs),
        (unchanged.probes, unchanged.captures, unchanged.pairs)
    );
    let peer = app.task("t2").unwrap().worktree.unwrap();
    std::fs::write(peer.join("file.txt"), "changed measurement\n").unwrap();
    let started = Instant::now();
    pump(&app, 6_000).await;
    pump(&app, 8_000).await;
    let dirty_us = started.elapsed().as_micros();
    let dirty = app.collisions.inner.lock().unwrap().stats;
    println!(
        "{}",
        serde_json::json!({
            "fixture":"two real worktrees, one shared dirty text file",
            "units":"microseconds; debounce clock advanced by test, not wall time",
            "cold": {"us":cold_us,"probes":cold.probes,"captures":cold.captures,"pairs":cold.pairs},
        "retained_accounting_bytes":{"snapshots":snapshot_bytes,"pairs":pair_bytes,"shared_budget":MAX_BYTES},
            "unchanged_poll":{"us":unchanged_us,"probes":unchanged.probes-cold.probes,"captures":unchanged.captures-cold.captures,"pairs":unchanged.pairs-cold.pairs},
            "cached_reads_1000":{"us":reads_us,"git_jobs":0},
            "dirty_refresh":{"us":dirty_us,"probes":dirty.probes-unchanged.probes,"captures":dirty.captures-unchanged.captures,"pairs":dirty.pairs-unchanged.pairs}
        })
    );
}

#[tokio::test]
async fn collisions_cache_debounces_reuses_and_invalidates_dirty_base_and_config_generations() {
    let (_directory, app) = fixture().await;
    pump(&app, 0).await;
    assert!(app.collisions.observations("t1", 0).is_empty());
    pump(&app, 2_000).await;
    let observations = app.collisions.observations("t1", 2_000);
    assert_eq!(observations.len(), 1);
    let observation = &observations[0];
    assert_eq!(observation.risk, Some(Risk::MergeTree));
    assert_eq!(observation.peer.id, "t2");
    assert_eq!(observation.peer.title, "Peer task");
    assert_eq!(observation.own[0].path, "file.txt");
    assert_eq!(observation.other[0].path, "file.txt");
    assert!(observation.dirty);
    assert!(!observation.head.is_empty());
    assert_eq!(observation.paths, ["file.txt"]);
    assert!(observation.problem.is_none());
    let before = app.collisions.inner.lock().unwrap().stats;
    pump(&app, 4_000).await;
    let after = app.collisions.inner.lock().unwrap().stats;
    assert!(after.probes > before.probes);
    assert_eq!(after.captures, before.captures);
    assert_eq!(after.pairs, before.pairs);
    let peer = app.task("t2").unwrap().worktree.unwrap();
    std::fs::write(peer.join("file.txt"), "peer CHANGE\n").unwrap();
    pump(&app, 6_000).await;
    assert_eq!(app.collisions.observations("t1", 6_000)[0].risk, None);
    pump(&app, 8_000).await;
    assert_eq!(
        app.collisions.observations("t1", 8_000)[0].risk,
        Some(Risk::MergeTree)
    );
    assert_eq!(
        app.collisions.inner.lock().unwrap().stats.captures,
        after.captures + 1
    );
    std::fs::write(app.repo.join("base-only.txt"), "base moved\n").unwrap();
    crate::git::run_git(&app.repo, &["add", "base-only.txt"])
        .await
        .unwrap();
    crate::git::run_git(&app.repo, &["commit", "-m", "Move base"])
        .await
        .unwrap();
    pump(&app, 10_000).await;
    assert_eq!(app.collisions.observations("t1", 10_000)[0].risk, None);
    pump(&app, 12_000).await;
    assert_eq!(
        app.collisions.observations("t1", 12_000)[0].risk,
        Some(Risk::MergeTree)
    );
    let mut inner = app.collisions.inner.lock().unwrap();
    let selected = inner.hosts.clone();
    let epoch = inner.epoch;
    inner.sync(
        Config {
            ignore: vec!["file.txt".into()],
            ..Default::default()
        },
        selected,
    );
    assert!(inner.epoch > epoch);
    drop(inner);
    pump(&app, 14_000).await;
    pump(&app, 16_000).await;
    assert!(app.collisions.observations("t1", 16_000).is_empty());
}

#[tokio::test]
async fn collisions_skip_off_and_single_workspace_and_drop_inactive_peers() {
    let (_directory, app) = fixture().await;
    let selected = hosts(&app.store.lock().unwrap().tasks);
    app.collisions.inner.lock().unwrap().sync(
        Config {
            mode: Mode::Off,
            ..Default::default()
        },
        selected.clone(),
    );
    pump(&app, 0).await;
    assert_eq!(app.collisions.inner.lock().unwrap().stats.probes, 0);
    app.collisions
        .inner
        .lock()
        .unwrap()
        .sync(Config::default(), selected[..1].to_vec());
    pump(&app, 2_000).await;
    assert_eq!(app.collisions.inner.lock().unwrap().stats.probes, 0);
    app.collisions
        .inner
        .lock()
        .unwrap()
        .sync(Config::default(), selected);
    pump(&app, 4_000).await;
    pump(&app, 6_000).await;
    assert_eq!(app.collisions.observations("t1", 6_000).len(), 1);
    app.with_task("t2", |task| {
        task.settled = true;
        Ok(())
    })
    .unwrap();
    let selected = hosts(&app.store.lock().unwrap().tasks);
    app.collisions
        .inner
        .lock()
        .unwrap()
        .sync(Config::default(), selected);
    assert!(app.collisions.observations("t1", 6_000).is_empty());
    assert!(app.collisions.issue("t1").is_none());
}

#[tokio::test]
async fn collisions_lru_retains_light_evidence_and_missing_paths_are_unavailable() {
    let (_directory, app) = fixture().await;
    pump(&app, 0).await;
    pump(&app, 2_000).await;
    app.collisions.inner.lock().unwrap().trim(1, MAX_BYTES);
    assert_eq!(
        app.collisions
            .inner
            .lock()
            .unwrap()
            .workspaces
            .values()
            .filter(|entry| entry.snapshot.is_some())
            .count(),
        1
    );
    assert_eq!(
        app.collisions.observations("t1", 2_000)[0].risk,
        Some(Risk::MergeTree)
    );
    app.collisions.inner.lock().unwrap().trim(0, 0);
    assert!(app.collisions.inner.lock().unwrap().pairs.is_empty());
    let brief = app.collisions.observations("t1", 2_000);
    assert_eq!(brief[0].risk, Some(Risk::MergeTree));
    assert_eq!(brief[0].paths, ["file.txt"]);
    let mut selected = hosts(&app.store.lock().unwrap().tasks);
    selected[1].path = app.repo.join("missing-workspace");
    app.collisions
        .inner
        .lock()
        .unwrap()
        .sync(Config::default(), selected);
    pump(&app, 4_000).await;
    assert!(app.collisions.issue("t2").is_some());
    assert!(app.collisions.observations("t2", 4_000).is_empty());
}

#[test]
fn collisions_select_hosts_once_and_exclude_guests_reviews_repairs_and_drafts() {
    let mut host = task();
    host.id = "t1".into();
    host.dispatched_at = Some(1);
    host.worktree = Some("/tmp/collision-host".into());
    host.branch = Some("host".into());
    host.base_branch = Some("main".into());
    let mut guest = host.clone();
    guest.id = "t2".into();
    guest.workspace = Some(host.id.clone());
    let mut reviewer = host.clone();
    reviewer.id = "t3".into();
    reviewer.review_of = Some(host.id.clone());
    let mut repair = host.clone();
    repair.id = "t4".into();
    repair.merge_of = Some(host.id.clone());
    let mut draft = host.clone();
    draft.id = "t5".into();
    draft.dispatched_at = None;
    let mut duplicate = host.clone();
    duplicate.id = "t6".into();
    assert_eq!(
        hosts(&[host, guest, reviewer, repair, draft, duplicate]).len(),
        1
    );
}

#[test]
fn collisions_pair_cursor_yields_and_visits_later_workspaces_without_materializing_the_queue() {
    let mut inner = Inner::default();
    for index in 0..40 {
        let id = format!("t{index:03}");
        inner.hosts.push(Host {
            id: id.clone(),
            title: id.clone(),
            branch: id.clone(),
            base: "main".into(),
            path: id.clone().into(),
            dispatched_at: index,
        });
        inner.workspaces.insert(
            id,
            Workspace {
                files: BTreeSet::from(["shared.rs".into()]),
                ..Default::default()
            },
        );
    }
    inner.phase = Phase::Pairs(0, 1);
    let mut seen = BTreeSet::new();
    while let Some(job) = inner.next(0) {
        if let Job::Pair(a, b) = job {
            seen.insert((a.id, b.id));
        }
    }
    assert_eq!(seen.len(), 40 * 39 / 2);
    assert!(seen.contains(&("t038".into(), "t039".into())));
    let mut inner = Inner {
        hosts: inner.hosts,
        phase: Phase::Pairs(0, 1),
        ..Default::default()
    };
    assert!(matches!(inner.next(0), Some(Job::Yield)));
    assert_ne!(inner.phase, Phase::Pairs(0, 1));
}

#[tokio::test]
async fn collisions_cancel_before_first_poll_releases_the_single_worker_slot() {
    let (_directory, app) = fixture().await;
    schedule(&app);
    app.collisions.stop();
    crate::test_wait::timeout(async {
        while app.collisions.running.load(Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("collision worker releases its slot after cancellation");
    assert!(!app.collisions.running.load(Ordering::Acquire));
    let stale = app.collisions.inner.lock().unwrap().epoch;
    app.collisions.inner.lock().unwrap().epoch += 1;
    let host = hosts(&app.store.lock().unwrap().tasks).remove(0);
    assert!(
        refresh(&app, &host, &Config::default(), stale, 0, false)
            .await
            .is_none()
    );
    assert_eq!(app.collisions.inner.lock().unwrap().stats.probes, 0);
}

#[tokio::test]
async fn collisions_sustained_edits_do_not_postpone_capture_forever() {
    let (_directory, app) = fixture().await;
    let peer = app.task("t2").unwrap().worktree.unwrap();
    pump(&app, 0).await;
    for now in [2_000, 4_000, 6_000] {
        std::fs::write(peer.join("file.txt"), format!("edit {now}\n")).unwrap();
        pump(&app, now).await;
    }
    assert_eq!(
        app.collisions.observations("t1", 6_000)[0].risk,
        Some(Risk::MergeTree)
    );
    assert_eq!(app.collisions.inner.lock().unwrap().stats.captures, 2);
}

#[tokio::test]
async fn collisions_pass_limits_cache_hits_and_reads_do_not_schedule_work() {
    let app = crate::daemon::test_support::app();
    let key = Key {
        base: "base".into(),
        head: "head".into(),
        dirty: 0,
    };
    let mut inner = app.collisions.inner.lock().unwrap();
    for index in 0..40 {
        let id = format!("t{index:03}");
        inner.hosts.push(Host {
            id: id.clone(),
            title: id.clone(),
            branch: id.clone(),
            base: "main".into(),
            path: id.clone().into(),
            dispatched_at: index,
        });
        inner.workspaces.insert(
            id,
            Workspace {
                key: Some(key.clone()),
                files: BTreeSet::from(["shared.rs".into()]),
                ..Default::default()
            },
        );
    }
    for index in 1..=8 {
        inner.pairs.insert(
            ("t000".into(), format!("t{index:03}")),
            (
                0,
                Arc::new(ResultPair {
                    bytes: 0,
                    keys: (key.clone(), key.clone()),
                    overlap: None,
                    error: None,
                    at: 0,
                }),
            ),
        );
    }
    inner.phase = Phase::Pairs(0, 1);
    drop(inner);
    cycle(&app, 0).await;
    assert_eq!(
        app.collisions.inner.lock().unwrap().phase,
        Phase::Pairs(0, 9)
    );
    for _ in 0..100 {
        assert!(app.collisions.observations("t000", 0).is_empty());
    }
    let stats = app.collisions.inner.lock().unwrap().stats;
    assert_eq!((stats.probes, stats.captures, stats.pairs), (0, 0, 0));
}

#[tokio::test]
async fn collision_context_is_derived_clears_inactive_peers_immediately_and_does_no_git_on_read() {
    let (_directory, app) = fixture().await;
    pump(&app, 0).await;
    pump(&app, 2_000).await;
    for workspace in app.collisions.inner.lock().unwrap().workspaces.values_mut() {
        workspace.checked_at = u64::MAX;
    }
    let task = app.task("t1").unwrap();
    let status = crate::daemon::workspace_status::workspace_status(&app, &task);
    assert_eq!(status.context.len(), 1);
    assert_eq!(status.context[0].peer.as_deref(), Some("t2"));
    assert!(status.context[0].conflict);
    assert!(status.context[0].wait.is_none());
    assert_eq!(status.context[0].told_at, None);
    assert!(!status.context[0].tell);
    let stats = app.collisions.inner.lock().unwrap().stats;
    for _ in 0..20 {
        let view = app.view(&task);
        assert_eq!(view.workspace_status.context[0].peer.as_deref(), Some("t2"));
    }
    let after = app.collisions.inner.lock().unwrap().stats;
    assert_eq!(
        (stats.probes, stats.captures, stats.pairs),
        (after.probes, after.captures, after.pairs)
    );
    let stored = serde_json::to_value(&task).unwrap();
    assert!(stored.get("workspace_status").is_none());
    assert!(stored.get("context").is_none());
    app.config.lock().unwrap().collisions.mode = Mode::Off;
    assert!(
        crate::daemon::workspace_status::workspace_status(&app, &task)
            .context
            .is_empty()
    );
    app.config.lock().unwrap().collisions.mode = Mode::Show;
    app.with_task("t2", |task| {
        task.settled = true;
        Ok(())
    })
    .unwrap();
    assert_eq!(app.collisions.observations("t1", 2_000).len(), 1);
    assert!(
        crate::daemon::workspace_status::workspace_status(&app, &task)
            .context
            .is_empty()
    );
}

#[test]
fn collision_cached_evidence_beyond_the_row_reason_limit_remains_available_to_show() {
    let app = crate::daemon::test_support::app();
    let mut inner = app.collisions.inner.lock().unwrap();
    let key = Key {
        base: "base".into(),
        head: "head".into(),
        dirty: 0,
    };
    for index in 1..=5 {
        let id = format!("t{index}");
        inner.hosts.push(Host {
            id: id.clone(),
            title: id.clone(),
            branch: id.clone(),
            base: "main".into(),
            path: id.clone().into(),
            dispatched_at: index,
        });
        inner.workspaces.insert(
            id,
            Workspace {
                key: Some(key.clone()),
                files: BTreeSet::from(["src/common.rs".into()]),
                checked_at: u64::MAX,
                ..Default::default()
            },
        );
    }
    let place = Location {
        path: "src/common.rs".into(),
        function: Some("shared".into()),
        line: 1,
        summary: "Separate edits".into(),
        risk: Risk::Clean,
    };
    for index in 2..=5 {
        inner.remember(
            &("t1".into(), format!("t{index}")),
            Arc::new(ResultPair {
                keys: (key.clone(), key.clone()),
                overlap: Some(Overlap {
                    risk: Risk::Clean,
                    left: vec![place.clone()],
                    right: vec![place.clone()],
                }),
                error: None,
                at: 0,
                bytes: 0,
            }),
            0,
        );
    }
    assert_eq!(inner.reasons["t1"].len(), MAX_REASONS);
    drop(inner);
    let all = app.collisions.observations("t1", 0);
    assert_eq!(all.len(), 4);
    assert!(all.iter().any(|observation| observation.peer.id == "t5"));
}

#[tokio::test]
async fn collision_actions_return_persisted_choices_and_keep_landed_resolves_in_the_report() {
    let (_directory, app) = fixture().await;
    pump(&app, 0).await;
    pump(&app, 2_000).await;
    for workspace in app.collisions.inner.lock().unwrap().workspaces.values_mut() {
        workspace.checked_at = u64::MAX;
    }
    app.shutting_down.store(true, Ordering::Relaxed);
    let args = || axum::extract::Path(("t1".into(), "t2".into()));
    let axum::Json(ignored) = ignore(axum::extract::State(app.clone()), args())
        .await
        .unwrap();
    assert!(ignored.workspace_status.context[0].ignored);
    let axum::Json(resolving) = resolve(
        axum::extract::State(app.clone()),
        args(),
        axum::extract::Query(std::collections::HashMap::from([(
            "base".into(),
            "t1".into(),
        )])),
    )
    .await
    .unwrap();
    assert!(resolving.workspace_status.context[0].resolve_pending);
    app.with_task("t2", |task| {
        task.merge = Some(crate::merge::Record {
            state: crate::merge::State::Merged,
            ..Default::default()
        });
        Ok(())
    })
    .unwrap();
    let status = crate::daemon::workspace_status::workspace_status(&app, &app.task("t1").unwrap());
    assert_eq!(status.context.len(), 1);
    assert!(status.context[0].resolve_pending);
    assert!(!status.context[0].conflict);
    assert_eq!(
        status.context[0].shared_part.as_ref().unwrap().state,
        "checking"
    );
}

#[tokio::test]
async fn collision_clean_and_unverified_statuses_have_no_wait_metadata_or_reasons() {
    let (_directory, app) = fixture().await;
    pump(&app, 0).await;
    pump(&app, 2_000).await;
    let task = app.task("t1").unwrap();
    for risk in [Risk::Clean, Risk::Unknown] {
        let mut inner = app.collisions.inner.lock().unwrap();
        for workspace in inner.workspaces.values_mut() {
            workspace.checked_at = u64::MAX;
        }
        for (_, record) in inner.pairs.values_mut() {
            let overlap = Arc::make_mut(record).overlap.as_mut().unwrap();
            overlap.risk = risk;
            for place in overlap.left.iter_mut().chain(overlap.right.iter_mut()) {
                place.risk = risk;
            }
        }
        drop(inner);
        let status = crate::daemon::workspace_status::workspace_status(&app, &task);
        assert_eq!(status.context.len(), 1);
        assert!(!status.context[0].conflict);
        assert!(status.context[0].wait.is_none());
        assert!(!status.context[0].detail.contains("Wait:"));
        assert!(!status.context[0].detail.contains("idle"));
    }
}

#[tokio::test]
async fn collisions_skip_git_probe_when_worktree_and_base_are_unchanged_and_in_error_backoff() {
    let (_directory, app) = fixture().await;
    pump(&app, 0).await;
    pump(&app, 2_000).await;
    let before = app.collisions.inner.lock().unwrap().stats;
    pump(&app, 4_000).await;
    let unchanged = app.collisions.inner.lock().unwrap().stats;
    assert!(unchanged.probes > before.probes);
    assert_eq!(
        unchanged.git_probes, before.git_probes,
        "unchanged worktrees should not spawn git probes every poll"
    );

    // Editing a file invalidates the worktree stamp and triggers a git probe.
    let peer = app.task("t2").unwrap().worktree.unwrap();
    std::fs::write(peer.join("file.txt"), "peer CHANGE 2\n").unwrap();
    pump(&app, 6_000).await;
    let after_edit = app.collisions.inner.lock().unwrap().stats;
    assert!(
        after_edit.git_probes > unchanged.git_probes,
        "editing a file must invalidate the worktree stamp and run a git probe"
    );

    // An errored workspace (e.g. detached HEAD) in its 30s backoff should not re-spawn git
    // on every 2s poll while its filesystem stamp has not changed.
    crate::git::run_git(&peer, &["checkout", "--detach"])
        .await
        .unwrap();
    pump(&app, 8_000).await;
    let after_err = app.collisions.inner.lock().unwrap().stats;
    assert!(
        app.collisions
            .inner
            .lock()
            .unwrap()
            .workspaces
            .get("t2")
            .and_then(|w| w.error.as_deref())
            .is_some()
    );
    pump(&app, 10_000).await;
    let during_backoff = app.collisions.inner.lock().unwrap().stats;
    assert_eq!(
        during_backoff.git_probes, after_err.git_probes,
        "errored worktree in backoff should not spawn git probes while unchanged"
    );
}

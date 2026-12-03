use super::*;
use crate::collisions::detect::{Key, Location};
use crate::daemon::test_support::{self, TestDir};

fn host(id: &str, dispatched_at: u64) -> Host {
    Host {
        id: id.into(),
        title: format!("Feature {id}"),
        branch: format!("treadle/{id}"),
        base: "main".into(),
        path: PathBuf::from(format!("/tmp/{id}")),
        dispatched_at,
    }
}

fn sample_overlap(path: &str, function: &str) -> Overlap {
    let place = Location {
        path: path.into(),
        function: Some(function.into()),
        line: 20,
        summary: "+2/-1; removed: old_value(); added: pending_question();".into(),
        risk: Risk::MergeTree,
    };
    Overlap {
        risk: Risk::MergeTree,
        left: vec![place.clone()],
        right: vec![place],
    }
}

async fn touch(app: &Shared, a: &Host, b: &Host, overlap: &Overlap, times: (u64, u64)) {
    let a = a.id.clone();
    let b = b.id.clone();
    let places = overlap.left.clone();
    app.collisions
        .notices
        .transaction(path(app), move |journal| {
            for (id, at) in [(a, times.0), (b, times.1)] {
                let touches = journal.touches.entry(id).or_default();
                for place in &places {
                    touches
                        .entry(
                            Region {
                                path: place.path.clone(),
                                function: None,
                            }
                            .key(),
                        )
                        .or_insert(at);
                    touches
                        .entry(
                            Region {
                                path: place.path.clone(),
                                function: place.function.clone(),
                            }
                            .key(),
                        )
                        .or_insert(at);
                }
            }
            Ok(((), true))
        })
        .await
        .unwrap();
}

async fn queue(app: &Shared, a: &Host, b: &Host, overlap: &Overlap, mode: Mode) {
    queue_pair(
        app,
        a,
        b,
        [("aaaaaaa".into(), false), ("bbbbbbb".into(), true)],
        overlap,
        10,
        mode,
    )
    .await
    .unwrap();
}

async fn messages(app: &Shared) -> Vec<Message> {
    app.collisions
        .notices
        .transaction(path(app), |journal| {
            Ok((journal.messages.values().cloned().collect(), false))
        })
        .await
        .unwrap()
}

fn events(dir: &TestDir, kind: &str) -> Vec<serde_json::Value> {
    std::fs::read_to_string(dir.0.join("events"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|event| event["event"] == kind)
        .map(|event| event["value"].clone())
        .collect()
}

#[tokio::test]
async fn observations_never_queue_messages_for_clean_or_conflicting_pairs() {
    let app = test_support::app();
    for risk in [Risk::Clean, Risk::Hunks, Risk::MergeTree] {
        let mut overlap = sample_overlap("src/daemon/views.rs", "live_status_at");
        overlap.risk = risk;
        for path in ["src/config.rs", "app/views.rs", "src/daemon/mod.rs"] {
            let mut place = overlap.left[0].clone();
            place.path = path.into();
            overlap.left.push(place.clone());
            overlap.right.push(place);
        }
        queue(&app, &host("t1", 1), &host("t2", 2), &overlap, Mode::Show).await;
        assert!(messages(&app).await.is_empty());
    }
}

#[test]
fn collision_receipt_outcomes_never_treat_held_uncertain_or_reused_text_as_delivered() {
    for (source, expected) in [
        (tell::DeliveryState::Delivered, State::Delivered),
        (tell::DeliveryState::Steered, State::Steered),
        (tell::DeliveryState::Queued, State::Queued),
        (tell::DeliveryState::Held, State::Held),
        (tell::DeliveryState::Unverified, State::Unverified),
        (tell::DeliveryState::Failed, State::Unverified),
    ] {
        assert_eq!(outcome(source, false), expected);
        assert_eq!(outcome(source, true), State::Unverified);
    }
}

#[test]
fn overlap_regions_retain_known_functions_from_both_sides() {
    let mut overlap = sample_overlap("src/lib.rs", "left_function");
    overlap.right[0].function = Some("right_function".into());
    let regions = regions(&overlap);
    assert_eq!(regions.len(), 2);
    assert_eq!(regions[0].function.as_deref(), Some("left_function"));
    assert_eq!(regions[1].function.as_deref(), Some("right_function"));
}

#[tokio::test]
async fn collision_ignore_survives_restart_and_expires_for_new_regions_or_higher_risk() {
    let mut app = test_support::app();
    let a = host("t1", 1);
    let b = host("t2", 2);
    let mut tasks = Vec::new();
    for host in [&a, &b] {
        let mut task = test_support::task();
        task.id = host.id.clone();
        task.dispatched_at = Some(1);
        tasks.push(task);
    }
    app.store.lock().unwrap().tasks = tasks;
    let mut overlap = sample_overlap("src/daemon/views.rs", "live_status_at");
    overlap.risk = Risk::Hunks;
    queue(&app, &a, &b, &overlap, Mode::Show).await;
    actions::ignore(&app, "t2", "t1").await.unwrap();
    assert_eq!(app.collisions.choices("t2", "t1"), (true, false));
    assert_eq!(app.collisions.choices("t1", "t2"), (false, false));
    {
        let _guard = app.collisions.notices.stored.lock().await;
        assert_eq!(app.collisions.choices("t2", "t1"), (true, false));
    }
    Arc::get_mut(&mut app).unwrap().collisions.notices = Notices::default();
    messages(&app).await;
    assert_eq!(app.collisions.choices("t2", "t1"), (true, false));
    queue(&app, &a, &b, &overlap, Mode::Show).await;
    assert!(app.collisions.choices("t2", "t1").0);
    overlap.risk = Risk::MergeTree;
    queue(&app, &a, &b, &overlap, Mode::Show).await;
    assert!(!app.collisions.choices("t2", "t1").0);
    actions::ignore(&app, "t2", "t1").await.unwrap();
    overlap.left[0].function = Some("new_region".into());
    overlap.right = overlap.left.clone();
    queue(&app, &a, &b, &overlap, Mode::Show).await;
    assert!(!app.collisions.choices("t2", "t1").0);
    assert!(actions::ignore(&app, "t2", "unknown").await.is_err());
    overlap.risk = Risk::Clean;
    queue(&app, &a, &b, &overlap, Mode::Show).await;
    assert!(actions::ignore(&app, "t2", "t1").await.is_err());
    assert!(actions::resolve(&app, "t2", "t1", None).await.is_err());
    assert!(app.collisions.notices.stored.lock().await.problem.is_none());
}
#[cfg(unix)]
async fn transport(agent: Agent, mode: &str) -> (TestDir, Shared, Arc<crate::pty::Terminal>) {
    let (directory, app, term) = tell::message_fixture(agent, mode).await;
    app.terms.lock().unwrap().remove(crate::daemon::ROOT);
    app.terms.lock().unwrap().insert("t2".into(), term.clone());
    let mut tasks = Vec::new();
    for (id, at) in [("t1", 1), ("t2", 2)] {
        let mut task = test_support::task();
        task.id = id.into();
        task.title = format!("Feature {id}");
        task.dispatched_at = Some(at);
        task.base_branch = Some("main".into());
        task.agent = Some(agent);
        task.run.running = id == "t2";
        tasks.push(task);
    }
    app.store.lock().unwrap().tasks = tasks;
    app.config.lock().unwrap().collisions.mode = Mode::Show;
    let mut inner = app.collisions.inner.lock().unwrap();
    inner.config.mode = Mode::Show;
    inner.hosts = vec![host("t1", 1), host("t2", 2)];
    for id in ["t1", "t2"] {
        inner.workspaces.insert(
            id.into(),
            super::super::Workspace {
                key: Some(Key {
                    base: "base".into(),
                    head: "head".into(),
                    dirty: 0,
                }),
                files: BTreeSet::from(["src/daemon/views.rs".into()]),
                checked_at: u64::MAX,
                ..Default::default()
            },
        );
    }
    drop(inner);
    let a = host("t1", 1);
    let b = host("t2", 2);
    let overlap = sample_overlap("src/daemon/views.rs", "live_status_at");
    touch(&app, &a, &b, &overlap, (1, 2)).await;
    queue(&app, &a, &b, &overlap, Mode::Show).await;
    {
        let mut inner = app.collisions.inner.lock().unwrap();
        let keys = (
            inner.workspaces["t1"].key.clone().unwrap(),
            inner.workspaces["t2"].key.clone().unwrap(),
        );
        inner.pairs.insert(
            ("t1".into(), "t2".into()),
            (
                now_ms(),
                Arc::new(super::super::ResultPair {
                    keys,
                    overlap: Some(overlap.clone()),
                    error: None,
                    at: now_ms(),
                    bytes: 0,
                }),
            ),
        );
    }
    app.collisions
        .inner
        .lock()
        .unwrap()
        .workspaces
        .get_mut("t2")
        .unwrap()
        .checked_at = 0;
    tell_pair(&app, "t2", "t1", None).await.unwrap();
    app.collisions
        .inner
        .lock()
        .unwrap()
        .workspaces
        .get_mut("t2")
        .unwrap()
        .checked_at = u64::MAX;
    (directory, app, term)
}

#[cfg(unix)]
#[tokio::test]
async fn collision_notice_busy_delivery_uses_verified_steering_without_interrupting_or_repeating() {
    for agent in [Agent::Codex, Agent::Claude] {
        let (directory, app, term) = transport(agent, "busy").await;
        assert_eq!(app.collisions.told_at("t2", "t1"), None);
        let before = now_ms();
        deliver_next(&app, now_ms()).await.unwrap();
        let receipts = messages(&app).await;
        let at = app.collisions.told_at("t2", "t1").unwrap();
        assert!((before..=now_ms()).contains(&at));
        assert_ne!(at, receipts[0].at);
        assert_eq!(app.collisions.told_at("t1", "t2"), None);
        let stored: Journal = serde_json::from_slice(&std::fs::read(path(&app)).unwrap()).unwrap();
        assert_eq!(
            stored.messages.values().next().unwrap().delivered_at,
            Some(at)
        );
        assert!(
            matches!(receipts[0].state, State::Steered | State::Queued),
            "{agent:?}: {:?}",
            receipts[0]
        );
        assert_eq!(events(&directory, "text").len(), 1);
        assert!(
            events(&directory, "text")[0]
                .as_str()
                .unwrap()
                .contains("src/daemon/views.rs")
        );
        assert!(
            !events(&directory, "key")
                .iter()
                .any(|key| key.as_str().is_some_and(|key| key.contains("esc")))
        );
        deliver_next(&app, now_ms() + 60_000).await.unwrap();
        assert_eq!(events(&directory, "text").len(), 1);
        term.kill_and_wait().await;
    }
}

#[cfg(unix)]
#[tokio::test]
async fn collision_notice_preserves_drafts_and_never_wakes_a_sleeping_agent() {
    for mode in ["draft", "dialog"] {
        let (directory, app, term) = transport(Agent::Codex, mode).await;
        deliver_next(&app, now_ms()).await.unwrap();
        assert!(events(&directory, "text").is_empty());
        assert!(events(&directory, "key").is_empty());
        if mode == "draft" {
            assert_eq!(messages(&app).await[0].state, State::Reserved);
            assert_eq!(app.task("t2").unwrap().run.delivery_retries.len(), 1);
            deliver_next(&app, now_ms() + 60_000).await.unwrap();
            assert!(events(&directory, "text").is_empty());
            assert_eq!(app.task("t2").unwrap().run.delivery_retries[0].retries, 0);
        } else {
            assert_eq!(messages(&app).await[0].state, State::Pending);
            assert!(app.task("t2").unwrap().run.delivery_retries.is_empty());
        }
        term.kill_and_wait().await;
    }
    let (directory, app, term) = transport(Agent::Codex, "idle").await;
    app.with_task("t2", |task| {
        task.run.hibernated = true;
        Ok(())
    })
    .unwrap();
    deliver_next(&app, now_ms()).await.unwrap();
    assert!(events(&directory, "text").is_empty());
    assert!(app.run("t2").unwrap().hibernated);
    term.kill_and_wait().await;
}

#[cfg(unix)]
#[tokio::test]
async fn collision_notice_reserved_crash_and_unwritable_journal_never_repaste() {
    let (directory, mut app, term) = transport(Agent::Codex, "idle").await;
    app.collisions
        .notices
        .transaction(path(&app), |journal| {
            for message in journal.messages.values_mut() {
                message.state = State::Reserved;
            }
            Ok(((), true))
        })
        .await
        .unwrap();
    Arc::get_mut(&mut app).unwrap().collisions.notices = Notices::default();
    deliver_next(&app, now_ms()).await.unwrap();
    assert!(events(&directory, "text").is_empty());
    assert_eq!(messages(&app).await[0].state, State::Reserved);
    term.kill_and_wait().await;
    let (directory, app, term) = transport(Agent::Codex, "idle").await;
    let journal = path(&app);
    std::fs::remove_file(&journal).unwrap();
    std::fs::create_dir(&journal).unwrap();
    assert!(deliver_next(&app, now_ms()).await.is_err());
    assert!(events(&directory, "text").is_empty());
    term.kill_and_wait().await;
}

#[cfg(unix)]
#[tokio::test]
async fn collision_notice_drops_unsent_work_when_mode_or_membership_changes() {
    for mode_off in [false, true] {
        let (directory, app, term) = transport(Agent::Codex, "idle").await;
        if mode_off {
            app.config.lock().unwrap().collisions.mode = Mode::Off;
        } else {
            app.with_task("t1", |task| {
                task.settled = true;
                Ok(())
            })
            .unwrap();
        }
        deliver_next(&app, now_ms()).await.unwrap();
        assert_eq!(messages(&app).await[0].state, State::Cancelled);
        assert!(events(&directory, "text").is_empty());
        term.kill_and_wait().await;
    }
}

#[tokio::test]
async fn collision_notice_invalid_receipts_are_preserved_without_repair_or_reset() {
    let app = test_support::app();
    let journal = path(&app);
    let invalid = "{broken journal";
    std::fs::write(&journal, invalid).unwrap();
    assert!(deliver_next(&app, 0).await.is_err());
    assert_eq!(std::fs::read_to_string(journal).unwrap(), invalid);
}

#[cfg(unix)]
#[tokio::test]
async fn collision_notice_defers_stale_observations_and_cancels_a_cleared_region() {
    let (directory, app, term) = transport(Agent::Codex, "idle").await;
    app.collisions
        .inner
        .lock()
        .unwrap()
        .workspaces
        .get_mut("t2")
        .unwrap()
        .pending = Some(super::super::Pending {
        key: Key {
            base: "base".into(),
            head: "new".into(),
            dirty: 1,
        },
        first: 1,
        changed: 1,
    });
    deliver_next(&app, now_ms()).await.unwrap();
    assert_eq!(messages(&app).await[0].state, State::Pending);
    assert!(events(&directory, "text").is_empty());
    {
        let mut inner = app.collisions.inner.lock().unwrap();
        let peer = inner.workspaces.get_mut("t2").unwrap();
        peer.pending = None;
        peer.files.clear();
    }
    deliver_next(&app, now_ms()).await.unwrap();
    assert_eq!(messages(&app).await[0].state, State::Cancelled);
    assert!(events(&directory, "text").is_empty());
    term.kill_and_wait().await;
}

#[cfg(unix)]
#[tokio::test]
async fn collision_notice_uses_a_live_coding_guest_when_the_host_has_no_coding_terminal() {
    let (directory, app, term) = transport(Agent::Codex, "idle").await;
    app.terms.lock().unwrap().remove("t2");
    app.terms.lock().unwrap().insert("t3".into(), term.clone());
    let mut guest = app.task("t2").unwrap();
    guest.id = "t3".into();
    guest.workspace = Some("t2".into());
    guest.run.started_at = Some(3);
    app.store.lock().unwrap().tasks.push(guest);
    app.with_task("t2", |task| {
        task.agent = Some(Agent::Shell);
        Ok(())
    })
    .unwrap();
    deliver_next(&app, now_ms()).await.unwrap();
    let receipts = messages(&app).await;
    assert_eq!(receipts[0].recipient.as_deref(), Some("t3"));
    assert_eq!(events(&directory, "text").len(), 1);
    term.kill_and_wait().await;
}

#[cfg(unix)]
#[tokio::test]
async fn explicit_tell_batches_all_files_and_deduplicates_until_paths_or_risk_change() {
    let (dir, mut app, term) = transport(Agent::Codex, "idle").await;
    assert!(
        tell_pair(&app, "t2", "t1", Some("t2"))
            .await
            .unwrap_err()
            .to_string()
            .contains("Only the lead")
    );
    assert!(tell_pair(&app, "t2", "t1", Some("root")).await.is_err());
    let mut overlap = sample_overlap("src/daemon/views.rs", "live_status_at");
    for number in 0..8 {
        let mut place = overlap.left[0].clone();
        place.path = format!("src/file{number}.rs");
        overlap.left.push(place.clone());
        overlap.right.push(place);
    }
    queue(&app, &host("t1", 1), &host("t2", 2), &overlap, Mode::Show).await;
    {
        let mut inner = app.collisions.inner.lock().unwrap();
        let paths = overlap
            .left
            .iter()
            .map(|place| place.path.clone())
            .collect::<BTreeSet<_>>();
        for workspace in inner.workspaces.values_mut() {
            workspace.files = paths.clone();
        }
        Arc::make_mut(&mut inner.pairs.get_mut(&("t1".into(), "t2".into())).unwrap().1).overlap =
            Some(overlap.clone());
    }
    let (fingerprint, told) = app.collisions.fingerprints("t2", "t1");
    assert_ne!(fingerprint, told);
    tell_pair(&app, "t2", "t1", Some("root")).await.unwrap();
    let queued = messages(&app).await;
    let text = &queued
        .iter()
        .find(|message| message.regions.len() == 9)
        .unwrap()
        .text;
    assert!(text.contains("Will conflict"));
    let peer = app.task("t1").unwrap();
    assert!(text.contains(crate::daemon::workspace_status::name(&peer)));
    for number in 0..8 {
        assert!(text.contains(&format!("src/file{number}.rs (live_status_at)")));
    }
    assert_eq!(events(&dir, "text").len(), 1);
    assert!(
        events(&dir, "text")[0]
            .as_str()
            .unwrap()
            .contains("src/file7.rs")
    );
    assert!(tell_pair(&app, "t2", "t1", None).await.is_err());
    Arc::get_mut(&mut app).unwrap().collisions.notices = Notices::default();
    assert!(tell_pair(&app, "t2", "t1", None).await.is_err());
    overlap.risk = Risk::Clean;
    queue(&app, &host("t1", 1), &host("t2", 2), &overlap, Mode::Show).await;
    {
        let mut inner = app.collisions.inner.lock().unwrap();
        Arc::make_mut(&mut inner.pairs.get_mut(&("t1".into(), "t2".into())).unwrap().1).overlap =
            Some(overlap.clone());
    }
    tell_pair(&app, "t2", "t1", None).await.unwrap();
    assert_eq!(events(&dir, "text").len(), 2);
    assert!(app.collisions.notices.stored.lock().await.problem.is_none());
    assert!(
        messages(&app)
            .await
            .iter()
            .any(|message| message.text.contains("Merges cleanly"))
    );
    term.kill_and_wait().await;
}

#[cfg(unix)]
#[tokio::test]
async fn only_verified_explicit_receipts_show_told_at() {
    let (_dir, app, term) = transport(Agent::Codex, "idle").await;
    assert_eq!(app.collisions.told_at("t2", "t1"), None);
    deliver_next(&app, now_ms()).await.unwrap();
    assert!(app.collisions.told_at("t2", "t1").is_some());
    assert_eq!(app.collisions.told_at("t1", "t2"), None);
    term.kill_and_wait().await;
}

#[cfg(unix)]
#[tokio::test]
async fn explicit_tell_waits_for_a_test_merge_of_the_current_snapshots() {
    let (dir, app, term) = transport(Agent::Codex, "idle").await;
    app.collisions
        .inner
        .lock()
        .unwrap()
        .workspaces
        .get_mut("t2")
        .unwrap()
        .key
        .as_mut()
        .unwrap()
        .head = "changed".into();
    deliver_next(&app, now_ms()).await.unwrap();
    assert!(events(&dir, "text").is_empty());
    assert_eq!(messages(&app).await[0].state, State::Pending);
    {
        let mut inner = app.collisions.inner.lock().unwrap();
        let keys = (
            inner.workspaces["t1"].key.clone().unwrap(),
            inner.workspaces["t2"].key.clone().unwrap(),
        );
        Arc::make_mut(&mut inner.pairs.get_mut(&("t1".into(), "t2".into())).unwrap().1).keys = keys;
    }
    deliver_next(&app, now_ms()).await.unwrap();
    assert_eq!(events(&dir, "text").len(), 1);
    term.kill_and_wait().await;
}

#[cfg(unix)]
#[tokio::test]
async fn collision_resolve_tells_base_to_make_a_part_once_even_in_show_mode() {
    let (directory, mut app, term) = transport(Agent::Codex, "idle").await;
    app.shutting_down.store(true, Ordering::Relaxed);
    app.collisions
        .notices
        .running
        .store(true, Ordering::Relaxed);
    app.collisions
        .notices
        .transaction(path(&app), |journal| {
            journal.messages.clear();
            Ok(((), true))
        })
        .await
        .unwrap();
    actions::resolve(&app, "t2", "t1", Some("t2"))
        .await
        .unwrap();
    actions::resolve(&app, "t2", "t1", Some("t2"))
        .await
        .unwrap();
    crate::daemon::parts::cycle(&app).await.unwrap();
    assert_eq!(messages(&app).await.len(), 1);
    app.config.lock().unwrap().collisions.mode = Mode::Show;
    deliver_next(&app, now_ms()).await.unwrap();
    assert_eq!(events(&directory, "text").len(), 1);
    let text = events(&directory, "text")[0].as_str().unwrap().to_owned();
    assert!(text.contains("Resolve needs your help: make one self-contained commit"));
    assert!(text.contains("src/daemon/views.rs"));
    assert!(text.contains("treadle land-part <sha>"));
    assert!(!app.collisions.choices("t2", "t1").1);
    Arc::get_mut(&mut app).unwrap().collisions.notices = Notices::default();
    crate::daemon::parts::cycle(&app).await.unwrap();
    deliver_next(&app, now_ms() + 60_000).await.unwrap();
    assert_eq!(events(&directory, "text").len(), 1);
    term.kill_and_wait().await;
}

#[cfg(unix)]
#[tokio::test]
async fn collision_part_request_never_touches_a_paused_base_agent() {
    let (directory, app, term) = transport(Agent::Codex, "busy").await;
    app.shutting_down.store(true, Ordering::Relaxed);
    app.collisions
        .notices
        .running
        .store(true, Ordering::Relaxed);
    app.collisions
        .notices
        .transaction(path(&app), |journal| {
            journal.messages.clear();
            Ok(((), true))
        })
        .await
        .unwrap();
    app.with_task("t2", |task| {
        task.run.paused = true;
        Ok(())
    })
    .unwrap();
    actions::resolve(&app, "t2", "t1", Some("t2"))
        .await
        .unwrap();
    crate::daemon::parts::cycle(&app).await.unwrap();
    deliver_next(&app, now_ms()).await.unwrap();
    assert!(events(&directory, "text").is_empty());
    assert!(events(&directory, "key").is_empty());
    assert_eq!(messages(&app).await[0].state, State::Pending);
    term.kill_and_wait().await;
}

#[cfg(unix)]
#[tokio::test]
async fn legacy_automatic_notices_are_cancelled_without_delivery() {
    let (dir, app, term) = transport(Agent::Codex, "idle").await;
    app.collisions
        .notices
        .transaction(path(&app), |journal| {
            for message in journal.messages.values_mut() {
                message.fingerprint = None;
            }
            Ok(((), true))
        })
        .await
        .unwrap();
    deliver_next(&app, now_ms()).await.unwrap();
    assert!(events(&dir, "text").is_empty());
    assert_eq!(messages(&app).await[0].state, State::Cancelled);
    term.kill_and_wait().await;
}

#[cfg(unix)]
#[tokio::test]
async fn explicit_tell_prefers_the_unique_file_owner_and_falls_back_when_ambiguous() {
    let (_dir, app, term) = transport(Agent::Codex, "idle").await;
    let mut guest = app.task("t2").unwrap();
    guest.id = "t3".into();
    guest.workspace = Some("t2".into());
    guest.owns = vec!["src/daemon/views.rs".into()];
    app.store.lock().unwrap().tasks.push(guest);
    app.terms.lock().unwrap().insert("t3".into(), term.clone());
    let regions = regions(&sample_overlap("src/daemon/views.rs", "live_status_at"));
    assert_eq!(recipient(&app, "t2", &regions).as_deref(), Some("t3"));
    app.with_task("t2", |task| {
        task.owns = vec!["src/daemon/views.rs".into()];
        Ok(())
    })
    .unwrap();
    assert_eq!(recipient(&app, "t2", &regions).as_deref(), Some("t2"));
    term.kill_and_wait().await;
}

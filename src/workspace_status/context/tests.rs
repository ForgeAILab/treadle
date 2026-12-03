use super::*;
use crate::workspace_status::{
    self, Check, CheckKind, Gate, Interruption, MergeStatus, Need, Overlays, Work,
};

fn fact(peer: &str, path: &str) -> CollisionFact {
    CollisionFact {
        peer: peer.into(),
        title: if peer == "t248" {
            "home-page"
        } else {
            "report-pages"
        }
        .into(),
        locations: vec![CollisionPlace {
            path: path.into(),
            function: Some("live_status_at".into()),
            line: 251,
            summary: "Adds a pending-question check".into(),
            risk: CollisionRisk::MergeTree,
        }],
        primary: None,
        paths: vec![path.into()],
        risk: CollisionRisk::MergeTree,
        problem: None,
        branch: format!("treadle/{peer}"),
        head: "abcdef012345".into(),
        dirty: true,
        wait: Some(WaitAction {
            cancel: false,
            task: "t251".into(),
            after: peer.into(),
            enabled: true,
            reason: None,
        }),
    }
}

#[test]
fn collision_short_rows_and_report_context_keep_full_paths_for_tooltips_show_and_tell_evidence() {
    let facts = vec![fact("t247", "src/daemon/views.rs")];
    let contexts = format(&facts, None);
    let context = &contexts[0];
    assert_eq!(
        context.text,
        "Overlaps report-pages in live_status_at (views.rs)"
    );
    assert_eq!(
        context.summary,
        "Overlaps report-pages in live_status_at (views.rs) · Will conflict"
    );
    assert_eq!(
        context.full,
        "Overlaps report-pages in live_status_at (src/daemon/views.rs) · Will conflict"
    );
    assert!(
        context
            .detail
            .contains("live_status_at (src/daemon/views.rs)")
    );
    assert!(
        context
            .detail
            .contains("Will conflict: Git reports a conflict.")
    );
    assert!(context.detail.contains("report-pages"));
    assert!(!context.text.contains("t247"));
    assert_eq!(context.peer.as_deref(), Some("t247"));
    assert_eq!(context.peer_name.as_deref(), Some("report-pages"));
    assert!(context.wait.is_none());
    assert!(!context.detail.contains("Wait:"));
    assert_eq!(context.colour, ColourRole::Amber);
    assert_eq!(facts[0].locations[0].path, "src/daemon/views.rs");
    assert_eq!(facts[0].paths, ["src/daemon/views.rs"]);
}

#[test]
fn collision_duplicate_file_names_add_only_the_needed_parent_folders() {
    let facts = vec![
        fact("t247", "src/daemon/views.rs"),
        fact("t248", "app/views.rs"),
    ];
    let contexts = format(&facts, None);
    assert_eq!(
        contexts[0].text,
        "Overlaps report-pages in live_status_at (daemon/views.rs)"
    );
    assert_eq!(
        contexts[1].text,
        "Overlaps home-page in live_status_at (app/views.rs)"
    );
    assert!(!contexts[0].summary.contains("src/daemon"));
    assert!(contexts[0].full.contains("src/daemon/views.rs"));
    let mut reversed = facts.clone();
    reversed.reverse();
    let reversed = format(&reversed, None);
    assert_eq!(contexts[0], reversed[1]);
    assert_eq!(contexts[1], reversed[0]);
}

#[test]
fn collision_deep_suffixes_root_files_and_repeated_paths_are_unambiguous() {
    let facts = vec![
        fact("t1", "one/src/daemon/views.rs"),
        fact("t2", "two/src/daemon/views.rs"),
        fact("t3", "views.rs"),
    ];
    let contexts = format(&facts, None);
    assert!(contexts[0].text.ends_with("(one/src/daemon/views.rs)"));
    assert!(contexts[1].text.ends_with("(two/src/daemon/views.rs)"));
    assert!(contexts[2].text.ends_with("(views.rs)"));
    let mut repeated = fact("t247", "src/daemon/views.rs");
    repeated.paths.push("src/daemon/views.rs".into());
    repeated.locations.push(repeated.locations[0].clone());
    let contexts = format(&[repeated.clone(), repeated], None);
    assert!(
        contexts
            .iter()
            .all(|context| context.text.ends_with("(views.rs)"))
    );
    let root = format(&[fact("t1", "views.rs"), fact("t2", "src/views.rs")], None);
    assert!(root[0].text.ends_with("(views.rs)"));
    assert!(root[1].text.ends_with("(src/views.rs)"));
}

#[test]
fn collision_disambiguation_includes_all_overlapping_paths_even_when_only_some_regions_are_cached()
{
    let mut collision = fact("t247", "src/daemon/views.rs");
    collision.paths.push("app/views.rs".into());
    let context = format(&[collision], None).remove(0);
    assert!(context.text.ends_with("(daemon/views.rs)"));
    assert!(context.detail.contains("app/views.rs"));
}

#[test]
fn collision_unknown_functions_and_binary_changes_do_not_invent_a_symbol_or_line() {
    let mut collision = fact("t247", "src/daemon/views.rs");
    collision.locations[0].function = None;
    assert_eq!(
        format(&[collision.clone()], None)[0].text,
        "Overlaps report-pages in views.rs:251"
    );
    collision.locations[0].line = 0;
    assert_eq!(
        format(&[collision], None)[0].text,
        "Overlaps report-pages in views.rs"
    );
}

#[test]
fn collision_context_keeps_every_primary_status_and_overlay_precedence() {
    for definition in workspace_status::DEFINITIONS {
        let work = Work {
            key: definition.key.into(),
            detail: definition.meaning.into(),
            source_task: Some("t251".into()),
        };
        for gate in [
            Gate::Work,
            Gate::Review,
            Gate::Ready,
            Gate::Queued,
            Gate::Merging,
            Gate::Merged,
            Gate::Settled,
        ] {
            for overlays in [
                Overlays::default(),
                Overlays {
                    needs: Some(Need::Reply {
                        prompt: "Which one?".into(),
                    }),
                    armed: true,
                    ..Default::default()
                },
                Overlays {
                    check: Some(Check {
                        kind: CheckKind::Worker,
                        command: "test feature".into(),
                        index: 1,
                        total: 2,
                        minutes: 0,
                        ahead: 0,
                        slot_wait: false,
                    }),
                    ..Default::default()
                },
                Overlays {
                    interruption: Some(Interruption {
                        key: "held".into(),
                        name: None,
                        reason: "Check failed".into(),
                    }),
                    ..Default::default()
                },
            ] {
                let merge = MergeStatus::new("queued", Some(2));
                let base = workspace_status::display(gate, &work, &overlays, &merge);
                let with = workspace_status::display(
                    gate,
                    &work,
                    &Overlays {
                        collisions: vec![fact("t247", "src/daemon/views.rs")],
                        ..overlays
                    },
                    &merge,
                );
                assert_eq!(
                    (
                        &with.key,
                        &with.name,
                        &with.detail,
                        &with.needs,
                        with.colour,
                        &with.merge,
                        with.gate,
                        with.glyph()
                    ),
                    (
                        &base.key,
                        &base.name,
                        &base.detail,
                        &base.needs,
                        base.colour,
                        &base.merge,
                        base.gate,
                        base.glyph()
                    )
                );
                if matches!(gate, Gate::Merged | Gate::Settled) {
                    assert!(with.context.is_empty());
                } else {
                    assert_eq!(with.context.len(), 1);
                    if matches!(with.key.as_str(), "retrying" | "agent_error") {
                        assert_eq!(with.description(), with.name);
                        assert!(with.description().split_whitespace().count() <= 3);
                    } else {
                        assert!(with.description().contains("src/daemon/views.rs"));
                    }
                    assert!(!with.context_line().unwrap().contains("src/daemon/views.rs"));
                }
            }
        }
    }
}

#[test]
fn collision_pending_unavailable_and_clean_contexts_never_claim_an_unverified_merge_or_tell() {
    for (risk, label, detail) in [
        (
            CollisionRisk::Clean,
            "Same file; merges cleanly",
            "Same file; merges cleanly.",
        ),
        (
            CollisionRisk::Hunks,
            "Will conflict",
            "Will conflict: overlapping hunks.",
        ),
        (
            CollisionRisk::Pending,
            "Overlap check pending",
            "Overlap check pending.",
        ),
        (
            CollisionRisk::Unavailable,
            "Overlap check unavailable",
            "Overlap check unavailable.",
        ),
    ] {
        let mut collision = fact("t247", "src/daemon/views.rs");
        collision.risk = risk;
        collision.locations[0].risk = risk;
        let context = format(&[collision], None).remove(0);
        assert_eq!(context.conflict, risk.conflict());
        assert!(context.wait.is_none());
        if !risk.conflict() {
            assert!(!context.detail.contains("Wait:"));
            assert!(!context.detail.contains("Available when"));
        }
        assert!(context.summary.ends_with(label));
        assert!(context.detail.contains(detail));
        if matches!(risk, CollisionRisk::Pending | CollisionRisk::Unavailable) {
            assert!(!context.detail.contains("merges cleanly"));
            assert_eq!(context.colour, ColourRole::Muted);
        }
    }
    let unavailable = format(&[], Some(&RadarIssue::Unavailable("Git timed out".into()))).remove(0);
    assert_eq!(unavailable.text, "Overlap check unavailable");
    assert!(unavailable.peer.is_none());
    assert!(unavailable.wait.is_none());
    assert!(!unavailable.detail.contains("Will conflict"));
    assert!(unavailable.detail.contains("Git timed out"));
    assert!(format(&[], None).is_empty());
}

#[test]
fn collision_context_round_trips_and_old_status_payloads_default_to_empty_context() {
    let old =
        r#"{"key":"working","name":"Working","detail":"The agent is working.","colour":"accent"}"#;
    let mut status: workspace_status::WorkspaceStatus = serde_json::from_str(old).unwrap();
    assert!(status.context.is_empty());
    status.context = format(
        &[
            fact("t247", "src/daemon/views.rs"),
            fact("t248", "app/views.rs"),
        ],
        None,
    );
    assert_eq!(
        status.context_reason().unwrap(),
        "Overlaps report-pages in live_status_at (daemon/views.rs) · +1 overlap"
    );
    let encoded = serde_json::to_string(&status).unwrap();
    let decoded: workspace_status::WorkspaceStatus = serde_json::from_str(&encoded).unwrap();
    assert_eq!(status, decoded);
    let mut old = serde_json::to_value(&status.context[0]).unwrap();
    let object = old.as_object_mut().unwrap();
    object.remove("conflict");
    object.remove("told_at");
    object.remove("tell");
    object.remove("ignored");
    object.remove("resolve_pending");
    object.remove("peer_landed");
    let old: WorkspaceContext = serde_json::from_value(old).unwrap();
    assert!(!old.conflict);
    assert_eq!(old.told_at, None);
    assert!(!old.tell);
    assert!(!old.ignored);
    assert!(!old.resolve_pending);
    assert!(!old.peer_landed);
}

#[test]
fn collision_reason_points_at_the_conflicting_path_before_a_clean_shared_function() {
    let mut collision = fact("t247", "src/daemon/views.rs");
    let mut clean = collision.locations[0].clone();
    clean.path = "src/clean.rs".into();
    clean.risk = CollisionRisk::Clean;
    collision.primary = Some(clean.clone());
    collision.locations.insert(0, clean);
    let context = format(&[collision], None).remove(0);
    assert_eq!(
        context.text,
        "Overlaps report-pages in live_status_at (views.rs)"
    );
    assert!(!context.text.contains("clean.rs"));
}

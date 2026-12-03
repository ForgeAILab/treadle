use super::*;
use sha2::{Digest, Sha256};

pub(super) fn fingerprint(pair: &actions::PairContext) -> String {
    let regions: BTreeSet<_> = pair.regions.iter().collect();
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(regions, pair.risk)).unwrap())
    )
}

pub(in crate::daemon::collisions) async fn tell_pair(
    app: &Shared,
    host: &str,
    peer: &str,
    sender: Option<&str>,
) -> Result<()> {
    ensure!(
        sender.is_none_or(|sender| sender == crate::daemon::ROOT),
        "Only the lead or the user can message other agents. Write your question in your own terminal."
    );
    for id in [host, peer] {
        let task = app.task(id).map_err(|error| anyhow::anyhow!(error.1))?;
        ensure!(active(&task), "This workspace is no longer active");
        ensure!(task.workspace.is_none(), "Choose the workspace owner");
    }
    ensure!(
        app.config.lock().unwrap().collisions.mode != Mode::Off,
        "Overlap checks are off"
    );
    let peer_task = app.task(peer).map_err(|error| anyhow::anyhow!(error.1))?;
    let name = safe(crate::daemon::workspace_status::name(&peer_task));
    let host = host.to_owned();
    let peer = peer.to_owned();
    app.collisions.notices.transaction(path(app), move |journal| {
        let result: Result<()> = (|| {
        let pair = journal.pairs.get(&actions::pair_key(&host, &peer))
            .context("Overlap is no longer available")?;
        ensure!(pair.risk != Risk::Unknown, "Wait for the overlap check to finish");
        let fingerprint = fingerprint(pair);
        let direction = actions::direction(&host, &peer);
        ensure!(journal.told.get(&direction) != Some(&fingerprint),
            "This agent has already been told about these files and risk. Wait for the overlap to change.");
        let risk = if pair.risk == Risk::Clean { "Merges cleanly" } else { "Will conflict" };
        let mut text = format!("Overlap with {name} ({peer})\nRisk: {risk}\nOverlapping files:\n");
        for region in &pair.regions {
            text.push_str(&format!("- {}", safe(&region.path)));
            if let Some(function) = &region.function { text.push_str(&format!(" ({})", safe(function))); }
            text.push('\n');
        }
        text.push_str("\nKeep overlapping edits small. Coordinate through commits and ask the lead in your own terminal if you need help.");
        ensure!(text.len() <= 64 * 1024, "Overlap message exceeds the delivery limit");
        let key = format!("manual:{direction}:{}:{fingerprint}", now_ms());
        let regions = pair.regions.clone();
        journal.told.insert(direction, fingerprint.clone());
        journal.messages.insert(key, Message {
            fingerprint: Some(fingerprint), part: None, resolve: false,
            host, peer, regions, text, at: now_ms(), delivered_at: None,
            state: State::Pending, recipient: None, attempts: 0, retry_at: 0, reason: None,
        });
        Ok(())
        })();
        let changed = result.is_ok();
        Ok((result, changed))
    }).await??;
    deliver_next(app, now_ms()).await?;
    Ok(())
}

fn safe(text: &str) -> String {
    text.chars()
        .flat_map(|ch| {
            if ch.is_control() {
                format!("\\u{{{:x}}}", ch as u32)
                    .chars()
                    .collect::<Vec<_>>()
            } else {
                vec![ch]
            }
        })
        .collect()
}

pub(super) fn current(app: &Shared, message: &Message, journal: &Journal) -> Current {
    let Some(expected) = &message.fingerprint else {
        return Current::No;
    };
    if app.config.lock().unwrap().collisions.mode == Mode::Off
        || [&message.host, &message.peer]
            .into_iter()
            .any(|id| !app.task(id).is_ok_and(|task| active(&task)))
        || !journal
            .pairs
            .get(&actions::pair_key(&message.host, &message.peer))
            .is_some_and(|pair| fingerprint(pair) == *expected)
    {
        return Current::No;
    }
    let inner = app.collisions.inner.lock().unwrap();
    let (Some(a), Some(b)) = (
        inner.workspaces.get(&message.host),
        inner.workspaces.get(&message.peer),
    ) else {
        return Current::Pending;
    };
    if a.pending.is_some()
        || b.pending.is_some()
        || a.error.is_some()
        || b.error.is_some()
        || now_ms().saturating_sub(a.checked_at.min(b.checked_at)) > 10_000
    {
        return Current::Pending;
    }
    if !message
        .regions
        .iter()
        .all(|region| a.files.contains(&region.path) && b.files.contains(&region.path))
    {
        return Current::No;
    }
    let (left, right) = if message.host < message.peer {
        (&message.host, &message.peer)
    } else {
        (&message.peer, &message.host)
    };
    let Some((_, result)) = inner.pairs.get(&(left.clone(), right.clone())) else {
        return Current::Pending;
    };
    let a = &inner.workspaces[left];
    let b = &inner.workspaces[right];
    if a.key.as_ref() != Some(&result.keys.0)
        || b.key.as_ref() != Some(&result.keys.1)
        || result.error.is_some()
    {
        return Current::Pending;
    }
    let Some(overlap) = &result.overlap else {
        return Current::No;
    };
    if overlap.risk == Risk::Unknown {
        return Current::Pending;
    }
    let actual = actions::PairContext {
        regions: regions(overlap),
        risk: overlap.risk,
        base: None,
    };
    if fingerprint(&actual) == *expected {
        Current::Yes
    } else {
        Current::No
    }
}

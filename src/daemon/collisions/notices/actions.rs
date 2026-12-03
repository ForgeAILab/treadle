use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct PairContext {
    pub(super) regions: Vec<Region>,
    pub(super) risk: Risk,
    #[serde(default)]
    pub(super) base: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Ignore {
    regions: BTreeSet<Region>,
    risk: Risk,
}

pub(super) fn direction(host: &str, peer: &str) -> String {
    serde_json::to_string(&(host, peer)).unwrap()
}

pub(super) fn pair_key(host: &str, peer: &str) -> String {
    if host < peer {
        direction(host, peer)
    } else {
        direction(peer, host)
    }
}

fn severity(risk: Risk) -> u8 {
    match risk {
        Risk::MergeTree => 3,
        Risk::Hunks => 2,
        Risk::Clean => 1,
        Risk::Unknown => 0,
    }
}

pub(super) fn observe(
    journal: &mut Journal,
    a: &str,
    b: &str,
    regions: &[Region],
    risk: Risk,
    base: Option<String>,
) -> bool {
    let value = PairContext {
        regions: regions.to_vec(),
        risk,
        base,
    };
    let changed = journal.pairs.insert(pair_key(a, b), value.clone()).as_ref() != Some(&value);
    let mut changed = changed;
    for key in [direction(a, b), direction(b, a)] {
        if journal.ignored.get(&key).is_some_and(|ignore| {
            severity(risk) > severity(ignore.risk)
                || regions
                    .iter()
                    .any(|region| !ignore.regions.contains(region))
        }) {
            journal.ignored.remove(&key);
            changed = true;
        }
    }
    changed
}

fn pair(journal: &Journal, host: &str, peer: &str) -> Result<PairContext> {
    let pair = journal
        .pairs
        .get(&pair_key(host, peer))
        .cloned()
        .context("Overlap is no longer available")?;
    ensure!(severity(pair.risk) >= 2, "This overlap is not a conflict");
    Ok(pair)
}

pub(in crate::daemon::collisions) async fn ignore(
    app: &Shared,
    host: &str,
    peer: &str,
) -> Result<()> {
    app.task(host).map_err(|error| anyhow::anyhow!(error.1))?;
    app.task(peer).map_err(|error| anyhow::anyhow!(error.1))?;
    let host = host.to_owned();
    let peer = peer.to_owned();
    app.collisions
        .notices
        .transaction(path(app), move |journal| {
            let pair = match pair(journal, &host, &peer) {
                Ok(pair) => pair,
                Err(error) => return Ok((Err(error), false)),
            };
            journal.ignored.insert(
                direction(&host, &peer),
                Ignore {
                    regions: pair.regions.into_iter().collect(),
                    risk: pair.risk,
                },
            );
            Ok((Ok(()), true))
        })
        .await?
}

pub(in crate::daemon::collisions) async fn resolve(
    app: &Shared,
    host: &str,
    peer: &str,
    choice: Option<&str>,
) -> Result<()> {
    let task = app.task(host).map_err(|error| anyhow::anyhow!(error.1))?;
    ensure!(active(&task), "This workspace is no longer active");
    ensure!(
        task.workspace.is_none(),
        "Resolve belongs to the workspace owner"
    );
    app.task(peer).map_err(|error| anyhow::anyhow!(error.1))?;
    let h = host.to_owned();
    let p = peer.to_owned();
    let files = app
        .collisions
        .notices
        .transaction(path(app), move |journal| {
            Ok((
                pair(journal, &h, &p).map(|pair| {
                    pair.regions
                        .into_iter()
                        .map(|region| region.path)
                        .collect::<BTreeSet<_>>()
                        .into_iter()
                        .collect::<Vec<_>>()
                }),
                false,
            ))
        })
        .await??;
    let base = crate::daemon::parts::base_side(app, host, peer, &files, choice).await?;
    let (host, peer) = if base == host {
        (host.to_owned(), peer.to_owned())
    } else {
        (peer.to_owned(), host.to_owned())
    };
    crate::daemon::parts::create(app, &host, &peer, files).await?;
    Ok(())
}

pub(super) fn current(app: &Shared, message: &Message) -> Current {
    let Ok(host) = app.task(&message.host) else {
        return Current::No;
    };
    if !active(&host) {
        return Current::No;
    }
    match app.task(&message.peer) {
        Ok(peer)
            if peer
                .merge
                .as_ref()
                .is_some_and(|merge| merge.state == crate::merge::State::Merged) =>
        {
            Current::Yes
        }
        Ok(_) => Current::Pending,
        Err(_) => Current::No,
    }
}

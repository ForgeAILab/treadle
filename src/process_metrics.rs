//! One process-table sample supplies every owned PTY tree.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Process {
    pub pid: u32,
    pub rss_mb: f64,
    pub cpu: f64,
}

#[derive(Default)]
pub struct Table(HashMap<u32, (u32, f64, f64)>);

impl Table {
    pub fn parse(ps: &str) -> Self {
        Self(
            ps.lines()
                .filter_map(|line| {
                    let mut fields = line.split_whitespace();
                    let pid = fields.next()?.parse().ok()?;
                    let ppid = fields.next()?.parse().ok()?;
                    let rss: f64 = fields.next()?.parse().ok()?;
                    let cpu: f64 = fields.next()?.parse().ok()?;
                    (rss.is_finite() && cpu.is_finite() && rss >= 0. && cpu >= 0.)
                        .then_some((pid, (ppid, rss, cpu)))
                })
                .collect(),
        )
    }

    pub fn tree(&self, pid: u32) -> Option<Process> {
        self.0.get(&pid)?;
        let mut pending = vec![pid];
        let mut seen = HashSet::new();
        let mut process = Process {
            pid,
            rss_mb: 0.,
            cpu: 0.,
        };
        while let Some(next) = pending.pop() {
            if !seen.insert(next) {
                continue;
            }
            let (_, rss, cpu) = self.0[&next];
            process.rss_mb += rss / 1024.;
            process.cpu += cpu;
            pending.extend(
                self.0
                    .iter()
                    .filter_map(|(&child, &(parent, _, _))| (parent == next).then_some(child)),
            );
        }
        Some(process)
    }
}

pub async fn sample() -> Table {
    match tokio::process::Command::new("ps")
        .args(["-axo", "pid=,ppid=,rss=,pcpu="])
        .env("LC_ALL", "C")
        .kill_on_drop(true)
        .output()
        .await
    {
        Ok(output) if output.status.success() => {
            Table::parse(&String::from_utf8_lossy(&output.stdout))
        }
        _ => Table::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_the_child_and_all_descendants_but_not_siblings_or_shared_daemons() {
        let table = Table::parse(
            "10 1 1024 1.5\n11 10 2048 2\n12 11 512 3.5\n13 10 1024 4\n20 1 9000 8\n21 20 8000 9\nbad row\n22 1 NaN 0",
        );
        let sum = table.tree(10).unwrap();
        assert_eq!(sum.pid, 10);
        assert_eq!(sum.rss_mb, 4.5);
        assert_eq!(sum.cpu, 11.);
        assert_eq!(table.tree(11).unwrap().rss_mb, 2.5);
        assert!(table.tree(99).is_none());
        assert!(table.tree(22).is_none());
    }

    #[test]
    fn malformed_cycles_do_not_double_count() {
        let sum = Table::parse("1 2 1024 1\n2 1 1024 1").tree(1).unwrap();
        assert_eq!(sum.rss_mb, 2.);
        assert_eq!(sum.cpu, 2.);
    }
}

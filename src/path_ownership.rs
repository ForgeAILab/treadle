use crate::model::TaskRecord;
use anyhow::{Result, bail, ensure};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

#[derive(Clone)]
struct Class(Vec<(u32, u32)>);
impl Class {
    fn literal(ch: char) -> Self {
        Self(vec![(ch as u32, ch as u32)])
    }
    fn any(slash: bool) -> Self {
        if slash {
            Self(vec![(1, 0x10ffff)])
        } else {
            Self(vec![(1, 46), (48, 0x10ffff)])
        }
    }
    fn accepts(&self, ch: char) -> bool {
        self.0
            .iter()
            .any(|&(a, b)| a <= ch as u32 && ch as u32 <= b)
    }
    fn intersects(&self, other: &Self) -> bool {
        self.0
            .iter()
            .any(|&(a, b)| other.0.iter().any(|&(c, d)| a <= d && c <= b))
    }
}
#[derive(Default)]
struct State {
    epsilon: Vec<usize>,
    edges: Vec<(Class, usize)>,
}
struct Glob(Vec<State>);
impl Glob {
    fn new(pattern: &str) -> Result<Self> {
        let pattern = pattern.strip_prefix("./").unwrap_or(pattern);
        ensure!(
            !pattern.is_empty()
                && !pattern.starts_with('/')
                && !pattern.split('/').any(|p| p == ".."),
            "path glob must be relative to the workspace: {pattern:?}"
        );
        let pattern = if pattern == "." {
            "**".into()
        } else if pattern.ends_with('/') {
            format!("{pattern}**")
        } else {
            pattern.to_owned()
        };
        let mut glob = Self(vec![State::default(), State::default()]);
        for expanded in expand(&pattern)? {
            let mut current = glob.state();
            glob.0[0].epsilon.push(current);
            let mut chars = expanded.chars().peekable();
            while let Some(ch) = chars.next() {
                let next = glob.state();
                match ch {
                    '*' => {
                        let recursive = chars.peek() == Some(&'*');
                        if recursive {
                            chars.next();
                        }
                        glob.0[current].epsilon.push(next);
                        if recursive && chars.peek() == Some(&'/') {
                            chars.next();
                            let looping = glob.state();
                            glob.0[current].epsilon.push(looping);
                            glob.0[looping].edges.push((Class::any(true), looping));
                            glob.0[looping].edges.push((Class::literal('/'), next));
                        } else {
                            glob.0[current].edges.push((Class::any(recursive), current));
                        }
                    }
                    '?' => glob.0[current].edges.push((Class::any(false), next)),
                    '[' => {
                        let negated = matches!(chars.peek(), Some('!' | '^'));
                        if negated {
                            chars.next();
                        }
                        let mut ranges = Vec::new();
                        let mut closed = false;
                        while let Some(start) = chars.next() {
                            if start == ']' {
                                closed = true;
                                break;
                            }
                            let end = if chars.peek() == Some(&'-') {
                                chars.next();
                                chars.next().filter(|c| *c != ']').ok_or_else(|| {
                                    anyhow::anyhow!("invalid character range: {pattern}")
                                })?
                            } else {
                                start
                            };
                            ensure!(start <= end, "invalid character range: {pattern}");
                            ranges.push((start as u32, end as u32));
                        }
                        ensure!(
                            closed && !ranges.is_empty(),
                            "unclosed or empty character class: {pattern}"
                        );
                        if negated {
                            ranges.sort();
                            let mut complement = Vec::new();
                            let mut from = 1;
                            for (a, b) in ranges {
                                if from < a {
                                    complement.push((from, a - 1));
                                }
                                from = from.max(b + 1);
                            }
                            if from <= 0x10ffff {
                                complement.push((from, 0x10ffff));
                            }
                            ranges = complement;
                        }
                        // Character classes, like ?, never consume a path separator.
                        let mut without_slash = Vec::new();
                        for (a, b) in ranges {
                            if a < 47 {
                                without_slash.push((a, b.min(46)));
                            }
                            if b > 47 {
                                without_slash.push((a.max(48), b));
                            }
                        }
                        glob.0[current].edges.push((Class(without_slash), next));
                    }
                    '\\' => {
                        let literal = chars
                            .next()
                            .ok_or_else(|| anyhow::anyhow!("trailing escape: {pattern}"))?;
                        glob.0[current].edges.push((Class::literal(literal), next));
                    }
                    _ => glob.0[current].edges.push((Class::literal(ch), next)),
                }
                current = next;
            }
            glob.0[current].epsilon.push(1);
        }
        Ok(glob)
    }
    fn state(&mut self) -> usize {
        self.0.push(State::default());
        self.0.len() - 1
    }
    fn closure(&self, states: impl IntoIterator<Item = usize>) -> HashSet<usize> {
        let mut pending: Vec<_> = states.into_iter().collect();
        let mut seen = HashSet::new();
        while let Some(at) = pending.pop() {
            if seen.insert(at) {
                pending.extend(&self.0[at].epsilon);
            }
        }
        seen
    }
    fn matches(&self, path: &str) -> bool {
        let mut states = self.closure([0]);
        for ch in path.chars() {
            states = self.closure(states.into_iter().flat_map(|at| {
                self.0[at]
                    .edges
                    .iter()
                    .filter_map(|(class, to)| class.accepts(ch).then_some(*to))
            }));
            if states.is_empty() {
                return false;
            }
        }
        states.contains(&1)
    }
    fn overlaps(&self, other: &Self) -> bool {
        let mut pending = vec![(0, 0)];
        let mut seen = HashSet::new();
        while let Some((a, b)) = pending.pop() {
            if !seen.insert((a, b)) {
                continue;
            }
            if (a, b) == (1, 1) {
                return true;
            }
            pending.extend(self.0[a].epsilon.iter().map(|&to| (to, b)));
            pending.extend(other.0[b].epsilon.iter().map(|&to| (a, to)));
            for (left, to_a) in &self.0[a].edges {
                for (right, to_b) in &other.0[b].edges {
                    if left.intersects(right) {
                        pending.push((*to_a, *to_b));
                    }
                }
            }
        }
        false
    }
}

fn expand(pattern: &str) -> Result<Vec<String>> {
    let mut pending = vec![pattern.to_owned()];
    let mut result = Vec::new();
    while let Some(pattern) = pending.pop() {
        if let Some(open) = pattern.find('{') {
            let close = pattern[open..]
                .find('}')
                .map(|at| at + open)
                .ok_or_else(|| anyhow::anyhow!("unclosed alternatives: {pattern}"))?;
            ensure!(
                !pattern[open + 1..close].contains('{'),
                "nested glob alternatives are unsupported: {pattern}"
            );
            for alternative in pattern[open + 1..close].split(',') {
                pending.push(format!(
                    "{}{alternative}{}",
                    &pattern[..open],
                    &pattern[close + 1..]
                ));
            }
            ensure!(
                pending.len() + result.len() <= 128,
                "too many glob alternatives"
            );
        } else {
            result.push(pattern);
        }
    }
    Ok(result)
}

pub fn validate(patterns: &[String]) -> Result<()> {
    for pattern in patterns {
        Glob::new(pattern)?;
    }
    Ok(())
}

pub fn matches(patterns: &[String], path: &str) -> bool {
    patterns
        .iter()
        .any(|pattern| Glob::new(pattern).is_ok_and(|glob| glob.matches(path)))
}

pub fn allowed(task: &TaskRecord, path: &str) -> bool {
    task.owns.is_empty() || matches(&task.owns, path) || matches(&task.shares, path)
}

pub fn join(
    task: &TaskRecord,
    peers: &[TaskRecord],
    root: &Path,
    force: bool,
) -> Result<Vec<String>> {
    for peer in peers {
        for left in &task.owns {
            for right in &peer.owns {
                if Glob::new(left)?.overlaps(&Glob::new(right)?) && !force {
                    bail!(
                        "{} ({}) owns {left}, overlapping {} ({}) owns {right}; use --force to join",
                        task.id,
                        task.title,
                        peer.id,
                        peer.title
                    );
                }
            }
        }
    }
    if task.owns.is_empty() {
        return Ok(Vec::new());
    }
    let includes = includes(root);
    let own = units(root, &task.owns, &includes);
    let mut warnings = Vec::new();
    for peer in peers.iter().filter(|p| !p.owns.is_empty()) {
        let theirs = units(root, &peer.owns, &includes);
        for (unit, files) in &own {
            if let Some(other_files) = theirs.get(unit) {
                let shared: BTreeSet<_> = files.union(other_files).collect();
                warnings.push(format!("{} and {} both build {}; a half-finished edit by one breaks the other's build{}", peer.id, task.id, unit.display(),
                    if shared.is_empty() { String::new() } else { format!(" (Rust #[path] includes: {})", shared.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ")) }));
            }
        }
    }
    Ok(warnings)
}

fn unit(root: &Path, path: &Path) -> Option<PathBuf> {
    for dir in path.ancestors().take_while(|p| p.starts_with(root)) {
        if ["Cargo.toml", "package.json", "go.mod", "pyproject.toml"]
            .iter()
            .any(|name| dir.join(name).is_file())
        {
            return Some(dir.strip_prefix(root).unwrap().to_path_buf());
        }
    }
    None
}

type Includes = BTreeMap<PathBuf, BTreeSet<PathBuf>>;
fn includes(root: &Path) -> Includes {
    let mut includes = Includes::new();
    let attribute = regex::Regex::new(r#"#\s*\[\s*path\s*=\s*"([^"]+)"\s*\]"#).unwrap();
    let root = root.canonicalize().unwrap_or_else(|_| root.to_owned());
    for entry in ignore::WalkBuilder::new(&root)
        .build()
        .filter_map(Result::ok)
    {
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "rs") {
            continue;
        }
        let Some(unit) = unit(&root, path) else {
            continue;
        };
        let Ok(source) = std::fs::read_to_string(path) else {
            continue;
        };
        for capture in attribute.captures_iter(&source) {
            let Ok(included) = path.parent().unwrap().join(&capture[1]).canonicalize() else {
                continue;
            };
            if let Ok(relative) = included.strip_prefix(&root) {
                includes
                    .entry(relative.to_owned())
                    .or_default()
                    .insert(unit.clone());
            }
        }
    }
    includes
}

fn units(root: &Path, patterns: &[String], includes: &Includes) -> Includes {
    let mut units = Includes::new();
    for pattern in patterns {
        let prefix = pattern
            .split(['*', '?', '[', '{', '\\'])
            .next()
            .unwrap_or("");
        if let Some(dir) = unit(root, &root.join(prefix)) {
            units
                .entry(if dir.as_os_str().is_empty() {
                    PathBuf::from(".")
                } else {
                    dir
                })
                .or_default();
        }
    }
    for (file, importers) in includes {
        if matches(patterns, &file.to_string_lossy()) {
            for importer in importers {
                units
                    .entry(if importer.as_os_str().is_empty() {
                        PathBuf::from(".")
                    } else {
                        importer.clone()
                    })
                    .or_default()
                    .insert(file.clone());
            }
        }
    }
    units
}

#[cfg(test)]
mod tests {
    use super::*;
    fn task(id: &str, owns: &[&str]) -> TaskRecord {
        TaskRecord {
            id: id.into(),
            title: id.into(),
            owns: owns.iter().map(|s| (*s).into()).collect(),
            ..Default::default()
        }
    }
    #[test]
    fn globs_match_and_intersect_without_existing_files() {
        for (pattern, path, yes) in [
            ("src/", "src/new/mod.rs", true),
            ("src/*.rs", "src/nested/a.rs", false),
            ("src/**/*.rs", "src/a.rs", true),
            ("src/**/*.rs", "src/nested/a.rs", true),
            ("src/[ab]?.{rs,ts}", "src/ab.ts", true),
            ("src/[!a]*", "src/a.rs", false),
        ] {
            assert_eq!(
                Glob::new(pattern).unwrap().matches(path),
                yes,
                "{pattern} {path}"
            );
        }
        for (a, b, yes) in [
            ("src/**", "src/new.rs", true),
            ("src/*.rs", "src/*.ts", false),
            ("**/core.rs", "app/src/*.rs", true),
            ("src/[a-c]*", "src/[d-f]*", false),
            ("src/{one,two}/**", "src/two/a.rs", true),
            ("app/**", "src/**", false),
        ] {
            assert_eq!(
                Glob::new(a).unwrap().overlaps(&Glob::new(b).unwrap()),
                yes,
                "{a} {b}"
            );
        }
        for bad in ["../src/**", "/src/**", "", "src/[", "src/{a"] {
            assert!(Glob::new(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn joins_refuse_overlap_allow_force_and_warn_for_build_units_and_includes() {
        let root = std::env::temp_dir().join(format!(
            "ownership-{}-{}",
            std::process::id(),
            crate::model::now_ms()
        ));
        for dir in ["src", "app/src"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        for manifest in ["Cargo.toml", "app/Cargo.toml"] {
            std::fs::write(root.join(manifest), "[package]\n").unwrap();
        }
        std::fs::write(root.join("src/shared.rs"), "pub fn shared() {}\n").unwrap();
        std::fs::write(
            root.join("app/src/main.rs"),
            "#[path = \"../../src/shared.rs\"]\nmod shared;\n",
        )
        .unwrap();
        let peer = task("t81", &["src/one.rs"]);
        let joining = task("t83", &["src/*.rs"]);
        let error = join(&joining, &[peer.clone()], &root, false)
            .unwrap_err()
            .to_string();
        assert!(error.contains("t81") && error.contains("t83") && error.contains("src/*.rs"));
        assert!(
            !join(&joining, &[peer.clone()], &root, true)
                .unwrap()
                .is_empty()
        );
        let warnings = join(&task("t83", &["src/two.rs"]), &[peer], &root, false).unwrap();
        assert!(warnings[0].contains("t81 and t83 both build .;"));
        assert!(
            join(
                &task("t83", &["app/src/other.rs"]),
                &[task("t81", &["src/one.rs"])],
                &root,
                false
            )
            .unwrap()
            .is_empty()
        );
        let warnings = join(
            &task("t83", &["src/shared.rs"]),
            &[task("t81", &["app/src/**"])],
            &root,
            false,
        )
        .unwrap();
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("both build app;") && w.contains("src/shared.rs"))
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}

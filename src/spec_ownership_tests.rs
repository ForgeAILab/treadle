use super::*;
use std::path::PathBuf;

fn files(path: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(path).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            out.extend(files(&entry.path()));
        } else {
            out.push(entry.path());
        }
    }
    out
}

#[test]
fn every_core_and_app_source_file_has_exactly_one_spec_owner() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let specs = scan(root);
    let mut owners: BTreeMap<PathBuf, BTreeSet<String>> = BTreeMap::new();
    for spec in specs.iter().filter(|spec| {
        matches!(spec.id.as_str(), "module-core" | "module-app")
            || matches!(spec.parent.as_deref(), Some("module-core" | "module-app"))
    }) {
        let text = std::fs::read_to_string(root.join(&spec.path)).unwrap();
        let section = text
            .split_once("## Owned files\n")
            .unwrap_or_else(|| panic!("{} needs an Owned files section", spec.path))
            .1
            .split("\n## ")
            .next()
            .unwrap();
        let mut owned = BTreeSet::from([root.join(&spec.path)]);
        for line in section
            .lines()
            .filter(|line| line.starts_with("- ") || line.starts_with("  "))
        {
            for path in line
                .split('`')
                .skip(1)
                .step_by(2)
                .filter(|path| path.starts_with("src/") || path.starts_with("app/src/"))
            {
                let path = root.join(path);
                assert!(
                    path.exists(),
                    "{} owns missing path {}",
                    spec.id,
                    path.display()
                );
                if path.is_dir() {
                    owned.extend(files(&path));
                } else {
                    owned.insert(path);
                }
            }
        }
        for path in owned {
            owners.entry(path).or_default().insert(spec.id.clone());
        }
    }
    let errors: Vec<_> = files(&root.join("src"))
        .into_iter()
        .chain(files(&root.join("app/src")))
        .filter_map(|path| {
            let assigned = owners.get(&path).cloned().unwrap_or_default();
            (assigned.len() != 1).then(|| {
                format!(
                    "{}: {assigned:?}",
                    path.strip_prefix(root).unwrap().display()
                )
            })
        })
        .collect();
    assert!(
        errors.is_empty(),
        "Source ownership errors:\n{}",
        errors.join("\n")
    );
}

#[test]
fn feature_graph_is_two_levels_and_existing_task_parent_ids_still_resolve() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let specs = scan(root);
    assert_eq!(validate(&specs), Vec::<String>::new());
    for (parent, expected) in [
        (
            "module-core",
            vec![
                ("core-board", "Board"),
                ("core-merge", "Merge queue and checks"),
                ("core-review", "Review"),
                ("core-memory", "Memory"),
                ("core-cua", "Computer use"),
                ("core-machine", "Machine server"),
                ("sessions-and-profiles", "Agents and sessions"),
                ("core-cli", "CLI"),
                ("core-http-api", "HTTP API"),
                ("core-terminals", "Terminals"),
            ],
        ),
        (
            "module-app",
            vec![
                ("app-workspaces", "Workspaces sidebar"),
                ("app-terminals", "Terminals"),
                ("app-report", "Workspace report and Merge tab"),
                ("app-specs-and-changes", "Specs and Changes"),
                ("app-settings", "Settings"),
                ("app-notifications", "Notifications"),
                ("app-sessions", "Sessions"),
                ("app-projects", "Windows and projects"),
            ],
        ),
    ] {
        let actual: BTreeSet<_> = specs
            .iter()
            .filter(|spec| spec.parent.as_deref() == Some(parent))
            .map(|spec| {
                assert_eq!(spec.kind, "submodule-design");
                assert!(
                    !specs
                        .iter()
                        .any(|child| child.parent.as_deref() == Some(&spec.id))
                );
                (spec.id.as_str(), spec.title.as_str())
            })
            .collect();
        assert_eq!(actual, expected.into_iter().collect(), "{parent} features");
    }
    for parent in ["core-board", "app-workspaces"] {
        let task = format!(
            "---\nid: historical-parent\ntype: task-spec\ntitle: Existing task\nparent: {parent}\nstatus: active\n---\n"
        );
        assert_eq!(parse_task(&task, &specs).unwrap().parent, parent);
    }
}

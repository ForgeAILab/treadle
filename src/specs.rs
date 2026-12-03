//! ThinkRail-compatible frontmatter and the repository's structural spec graph.

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Component, Path};

pub const MAX_SPEC_BYTES: u64 = 256 * 1024;

#[derive(Clone, Debug)]
pub struct Spec {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub parent: Option<String>,
    pub status: Option<String>,
    pub depends_on: Vec<String>,
    pub paths: Vec<String>,
    /// Repo-relative, never a frontmatter-supplied path.
    pub path: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Document {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub status: Option<String>,
    pub path: String,
    pub parent: Option<String>,
    pub body: String,
}

#[derive(Debug, Serialize)]
pub struct TaskDocument {
    pub id: String,
    pub title: String,
    pub status: String,
    pub path: String,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Acceptance {
    pub id: String,
    pub text: String,
}

#[derive(Debug)]
pub struct TaskSpec {
    pub id: String,
    pub after: Vec<String>,
    pub title: String,
    pub parent: String,
    pub status: String,
    pub profile: Option<String>,
    pub approve_plan: crate::config::PlanApproval,
    pub prompt: String,
    pub acceptance: Vec<Acceptance>,
    pub steps: Vec<String>,
}

struct Fields {
    id: String,
    kind: String,
    title: Option<String>,
    parent: Option<String>,
    status: Option<String>,
    profile: Option<String>,
    approve_plan: Option<String>,
    depends_on: Vec<String>,
    paths: Vec<String>,
    after: Vec<String>,
    after_valid: bool,
}

fn scalar(value: &str) -> Option<String> {
    let value = value.trim();
    let mut quote = None;
    let mut escaped = false;
    let mut end = value.len();
    for (index, c) in value.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if c == '\\' && quote == Some('"') {
            escaped = true;
            continue;
        }
        if quote == Some(c) {
            quote = None;
        } else if quote.is_none() && matches!(c, '\'' | '"') {
            quote = Some(c);
        } else if quote.is_none()
            && c == '#'
            && (index == 0 || value[..index].ends_with(char::is_whitespace))
        {
            end = index;
            break;
        }
    }
    let value = value[..end].trim();
    if value.is_empty() || matches!(value, "null" | "~") {
        return None;
    }
    if value.starts_with('"') {
        return serde_json::from_str::<String>(value).ok();
    }
    if let Some(value) = value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) {
        return Some(value.replace("''", "'"));
    }
    Some(value.to_string())
}

fn link_list(value: &str) -> Vec<String> {
    let value = value.trim();
    let Some(list) = value
        .strip_prefix('[')
        .and_then(|v| v.rsplit_once(']').map(|(v, _)| v))
    else {
        return scalar(value).into_iter().collect();
    };
    let mut quote = None;
    let mut escaped = false;
    let mut start = 0;
    let mut links = Vec::new();
    for (index, c) in list.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if c == '\\' && quote == Some('"') {
            escaped = true;
            continue;
        }
        if quote == Some(c) {
            quote = None;
        } else if quote.is_none() && matches!(c, '\'' | '"') {
            quote = Some(c);
        } else if quote.is_none() && c == ',' {
            links.extend(scalar(&list[start..index]));
            start = index + 1;
        }
    }
    links.extend(scalar(&list[start..]));
    links
}

fn fields(header: &str) -> Option<Fields> {
    let mut fields = BTreeMap::new();
    let mut dependencies = Vec::new();
    let mut paths = Vec::new();
    let mut after = Vec::new();
    let mut after_valid = true;
    let mut list_block = "";
    for line in header.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if !list_block.is_empty()
            && let Some(value) = trimmed.strip_prefix("- ")
        {
            if list_block == "after" {
                after.extend(scalar(value));
            } else if list_block == "paths" {
                paths.extend(scalar(value));
            } else {
                dependencies.extend(scalar(value));
            }
            continue;
        }
        if line.starts_with(char::is_whitespace) {
            continue;
        }
        list_block = "";
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        if matches!(key, "depends-on" | "paths" | "after") {
            if scalar(value).is_none() {
                list_block = key;
            }
            if key == "after" {
                let value = scalar(value).unwrap_or_default();
                let value = value.trim();
                after_valid &= value.is_empty() || value.starts_with('[') && value.ends_with(']');
                after.extend(link_list(value));
            } else if key == "paths" {
                paths.extend(link_list(value));
            } else {
                dependencies.extend(link_list(value));
            }
        } else if key == "approve-plan" {
            fields.insert(key, scalar(value).unwrap_or_default());
        } else if let Some(value) = scalar(value) {
            fields.insert(key, value);
        }
    }
    Some(Fields {
        id: fields.remove("id")?,
        kind: fields.remove("type")?,
        title: fields.remove("title"),
        parent: fields.remove("parent"),
        status: fields.remove("status"),
        profile: fields.remove("profile"),
        approve_plan: fields.remove("approve-plan"),
        depends_on: dependencies,
        paths,
        after,
        after_valid,
    })
}

fn frontmatter(text: &str) -> Option<(Fields, &str)> {
    let mut lines = text.split_inclusive('\n');
    if lines.next()?.trim_end() != "---" {
        return None;
    }
    let start = text.split_inclusive('\n').next()?.len();
    let mut offset = start;
    for line in lines {
        if line.trim_end() == "---" {
            let fields = fields(&text[start..offset])?;
            if fields.id.is_empty() || fields.kind.is_empty() {
                return None;
            }
            return Some((fields, &text[offset + line.len()..]));
        }
        offset += line.len();
    }
    None
}

fn parse(text: &str, path: String) -> Option<(Spec, &str)> {
    let (fields, body) = frontmatter(text)?;
    Some((
        Spec {
            title: fields.title.unwrap_or_else(|| fields.id.clone()),
            id: fields.id,
            kind: fields.kind,
            parent: fields.parent,
            status: fields.status,
            depends_on: fields.depends_on,
            paths: fields.paths,
            path,
        },
        body,
    ))
}

pub fn acceptance_id(id: &str) -> bool {
    id.strip_prefix("AC")
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

fn acceptance_line(entries: &mut Vec<Acceptance>, line: &str, number: usize) -> Result<()> {
    if line.trim().is_empty() {
        return Ok(());
    }
    if let Some(item) = line.strip_prefix("- ") {
        let (id, text) = item.split_once(':').unwrap_or((item, ""));
        ensure!(
            acceptance_id(id),
            "line {number}: expected AC<digits>: text"
        );
        ensure!(
            !text.trim().is_empty(),
            "line {number}: acceptance text is empty"
        );
        ensure!(
            !entries.iter().any(|entry| entry.id == id),
            "line {number}: duplicate acceptance id {id}"
        );
        entries.push(Acceptance {
            id: id.into(),
            text: text.trim().into(),
        });
    } else if let Some(text) = line.strip_prefix("  ") {
        let entry = entries.last_mut().with_context(|| {
            format!("line {number}: continuation without an acceptance criterion")
        })?;
        entry.text.push('\n');
        entry.text.push_str(text);
    } else {
        bail!("line {number}: expected '- AC<digits>: text' or a two-space continuation");
    }
    Ok(())
}

/// Also used on a reviewer's generated brief, which has no frontmatter.
pub fn parse_acceptance(text: &str) -> Result<Vec<Acceptance>> {
    let mut entries = Vec::new();
    let mut inside = false;
    for (index, line) in text.lines().enumerate() {
        if line.starts_with("## ") {
            inside = line.trim_end() == "## Acceptance";
        } else if inside {
            acceptance_line(&mut entries, line, index + 1)?;
        }
    }
    Ok(entries)
}

pub fn acceptance_md(entries: &[Acceptance]) -> String {
    if entries.is_empty() {
        return String::new();
    }
    let mut out = String::from("\n## Acceptance\n\n");
    for entry in entries {
        out.push_str(&format!(
            "- {}: {}\n",
            entry.id,
            entry.text.replace('\n', "\n  ")
        ));
    }
    out
}

pub fn parse_task(text: &str, parents: &[Spec]) -> Result<TaskSpec> {
    let (fields, body) = frontmatter(text)
        .context("line 1: invalid task-spec frontmatter (id and type required)")?;
    ensure!(
        fields.after_valid,
        "spec {}: after must be a list of spec ids",
        fields.id
    );
    ensure!(
        !fields.after.contains(&fields.id),
        "spec {}: after names itself",
        fields.id
    );
    let field_line = |key: &str| {
        text.lines()
            .enumerate()
            .skip(1)
            .take_while(|(_, line)| line.trim_end() != "---")
            .find(|(_, line)| line.starts_with(&format!("{key}:")))
            .map_or(1, |(index, _)| index + 1)
    };
    ensure!(
        fields.kind == "task-spec",
        "line {}: type must be task-spec",
        field_line("type")
    );
    let required = |value: Option<String>, key: &str| -> Result<String> {
        value
            .filter(|value| !value.trim().is_empty())
            .with_context(|| format!("line {}: {key} is required", field_line(key)))
    };
    let title = required(fields.title, "title")?;
    let parent = required(fields.parent, "parent")?;
    ensure!(
        parents
            .iter()
            .any(|spec| spec.id == parent && spec.kind != "task-spec"),
        "line {}: unknown or task-spec parent {parent}",
        field_line("parent")
    );
    let status = required(fields.status, "status")?;
    ensure!(
        matches!(status.as_str(), "draft" | "active"),
        "line {}: status must be draft or active",
        field_line("status")
    );
    let approve_plan = fields
        .approve_plan
        .map(|value| serde_json::from_value(serde_json::Value::String(value)))
        .transpose()
        .with_context(|| {
            format!(
                "line {}: approve-plan must be on, off or inherit",
                field_line("approve-plan")
            )
        })?
        .unwrap_or_default();
    let mut task = TaskSpec {
        id: fields.id,
        after: fields.after,
        title,
        parent,
        status,
        profile: fields.profile,
        approve_plan,
        prompt: String::new(),
        acceptance: Vec::new(),
        steps: Vec::new(),
    };
    let first_line = text[..text.len() - body.len()].lines().count() + 1;
    let mut section = "";
    let mut seen = BTreeSet::new();
    for (index, line) in body.split_inclusive('\n').enumerate() {
        let number = first_line + index;
        let content = line.trim_end_matches(['\r', '\n']);
        if content.starts_with("## ") {
            section = match content.trim_end() {
                "## Acceptance" => "acceptance",
                "## Steps" => "steps",
                _ => "",
            };
            if !section.is_empty() {
                ensure!(
                    seen.insert(section),
                    "line {number}: duplicate {content} section"
                );
                continue;
            }
        }
        match section {
            "acceptance" => acceptance_line(&mut task.acceptance, content, number)?,
            "steps" if !content.trim().is_empty() => {
                let (digits, title) = content.split_once(". ").unwrap_or(("", ""));
                ensure!(
                    !digits.is_empty()
                        && digits.bytes().all(|b| b.is_ascii_digit())
                        && !title.trim().is_empty(),
                    "line {number}: expected a numbered step ('1. title')"
                );
                task.steps.push(title.trim().into());
            }
            "steps" => {}
            _ => task.prompt.push_str(line),
        }
    }
    Ok(task)
}

pub(crate) fn task_links(text: &str) -> Option<(String, Vec<String>)> {
    let (fields, _) = frontmatter(text)?;
    (fields.kind == "task-spec").then_some((fields.id, fields.after))
}

pub fn read_task(root: &Path, relative: &Path) -> Result<TaskSpec> {
    let parents = scan(root);
    let task = parse_task(&read_text(root, relative)?, &parents)
        .with_context(|| format!("task spec {}", relative.display()))?;
    crate::task_specs::validate_inputs(root, relative, &task, &parents)?;
    Ok(task)
}

pub fn read_task_document(root: &Path, relative: &Path) -> Result<TaskDocument> {
    let text = read_text(root, relative)?;
    let task = parse_task(&text, &scan(root))?;
    let (fields, body) = frontmatter(&text).context("line 1: invalid task-spec frontmatter")?;
    Ok(TaskDocument {
        id: fields.id,
        title: task.title,
        status: task.status,
        path: relative.to_string_lossy().into_owned(),
        body: body.trim_start_matches(['\r', '\n']).into(),
    })
}

/// Return a replacement only when approval changes the frontmatter status.
pub fn activate_task(text: &str, parents: &[Spec]) -> Result<Option<String>> {
    if parse_task(text, parents)?.status == "active" {
        return Ok(None);
    }
    let mut offset = text.split_inclusive('\n').next().unwrap().len();
    let mut range = None;
    for line in text[offset..].split_inclusive('\n') {
        if line.trim_end() == "---" {
            break;
        }
        if let Some(value) = line.strip_prefix("status:")
            && scalar(value).is_some()
        {
            let value = value.trim_end_matches(['\r', '\n']);
            let start = value.len() - value.trim_start().len();
            let mut end = value.len();
            let mut quote = None;
            let mut escaped = false;
            for (index, ch) in value.char_indices() {
                if escaped {
                    escaped = false;
                    continue;
                }
                if ch == '\\' && quote == Some('"') {
                    escaped = true;
                    continue;
                }
                if quote == Some(ch) {
                    quote = None;
                } else if quote.is_none() && matches!(ch, '\'' | '"') {
                    quote = Some(ch);
                } else if quote.is_none()
                    && ch == '#'
                    && (index == 0 || value[..index].ends_with(char::is_whitespace))
                {
                    end = index;
                    break;
                }
            }
            end = value[..end].trim_end().len();
            range = Some(offset + "status:".len() + start..offset + "status:".len() + end);
        }
        offset += line.len();
    }
    let mut approved = text.to_owned();
    approved.replace_range(range.context("line 1: status is required")?, "active");
    Ok(Some(approved))
}

pub(crate) fn read_text(root: &Path, relative: &Path) -> Result<String> {
    ensure!(
        !relative.is_absolute()
            && !relative.components().any(|part| matches!(
                part,
                Component::ParentDir | Component::Prefix(_) | Component::RootDir
            )),
        "spec path is outside the repo"
    );
    let root = root.canonicalize().context("resolve repository")?;
    let path = root
        .join(relative)
        .canonicalize()
        .context("resolve spec file")?;
    ensure!(path.starts_with(&root), "spec path is outside the repo");
    let file = std::fs::File::open(path).context("open spec file")?;
    ensure!(file.metadata()?.is_file(), "spec path is not a file");
    ensure!(
        file.metadata()?.len() <= MAX_SPEC_BYTES,
        "spec exceeds {MAX_SPEC_BYTES} bytes"
    );
    let mut text = String::new();
    file.take(MAX_SPEC_BYTES + 1)
        .read_to_string(&mut text)
        .context("read spec file")?;
    ensure!(
        text.len() as u64 <= MAX_SPEC_BYTES,
        "spec exceeds {MAX_SPEC_BYTES} bytes"
    );
    Ok(text)
}

pub fn read(root: &Path, spec: &Spec) -> Result<Document> {
    let text = read_text(root, Path::new(&spec.path))?;
    let (current, body) = parse(&text, spec.path.clone()).context("invalid spec frontmatter")?;
    ensure!(current.id == spec.id, "spec id changed; refresh the graph");
    Ok(Document {
        id: current.id,
        kind: current.kind,
        title: current.title,
        status: current.status,
        path: current.path,
        parent: current.parent,
        body: body.trim_start_matches(['\r', '\n']).into(),
    })
}

pub fn scan(root: &Path) -> Vec<Spec> {
    let mut specs = Vec::new();
    for entry in ignore::WalkBuilder::new(root)
        .filter_entry(|entry| entry.depth() == 0 || entry.file_name() != ".treadle")
        .build()
        .flatten()
    {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("md") {
            continue;
        }
        if entry.metadata().map(|m| m.len()).unwrap_or(u64::MAX) > MAX_SPEC_BYTES {
            continue;
        }
        let Ok(relative) = path.strip_prefix(root) else {
            continue;
        };
        let Ok(text) = read_text(root, relative) else {
            continue;
        };
        if let Some((spec, _)) = parse(&text, relative.to_string_lossy().into_owned()) {
            specs.push(spec);
        }
    }
    specs.sort_by(|a, b| a.path.cmp(&b.path));
    specs
}

pub fn validate(specs: &[Spec]) -> Vec<String> {
    let mut errors = Vec::new();
    let mut ids = BTreeMap::new();
    for spec in specs {
        if let Some(first) = ids.get(&spec.id) {
            errors.push(format!(
                "{}: duplicate id {} (also in {})",
                spec.path, spec.id, first
            ));
        } else {
            ids.insert(&spec.id, &spec.path);
        }
    }
    for spec in specs {
        if let Some(parent) = &spec.parent
            && !ids.contains_key(parent)
        {
            errors.push(format!(
                "{}: {} has dangling parent {parent}",
                spec.path, spec.id
            ));
        }
        for dependency in &spec.depends_on {
            if !ids.contains_key(dependency) {
                errors.push(format!(
                    "{}: {} has dangling depends-on {dependency}",
                    spec.path, spec.id
                ));
            }
        }
    }
    // Match the state builder's first definition so a duplicate cannot hide a cycle.
    let mut parents = BTreeMap::new();
    for spec in specs {
        parents
            .entry(spec.id.as_str())
            .or_insert(spec.parent.as_deref());
    }
    let mut reported = BTreeSet::new();
    for spec in specs {
        let mut chain = Vec::new();
        let mut next = Some(spec.id.as_str());
        while let Some(id) = next {
            if let Some(index) = chain.iter().position(|previous| previous == &id) {
                let mut key = chain[index..].to_vec();
                key.sort_unstable();
                if reported.insert(key) {
                    chain.push(id);
                    errors.push(format!("parent cycle: {}", chain[index..].join(" → ")));
                }
                break;
            }
            chain.push(id);
            next = parents.get(id).copied().flatten();
        }
    }
    errors
}

pub fn check(specs: &[Spec]) -> Result<()> {
    let errors = validate(specs);
    if !errors.is_empty() {
        bail!("{}", errors.join("\n"));
    }
    Ok(())
}

#[cfg(test)]
#[path = "spec_ownership_tests.rs"]
mod ownership_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_inputs_parse_inline_and_block_lists_and_reject_scalars() {
        let parents = [spec("module", None)];
        let original = task_text("## Request\nRun after inputs.\n");
        for after in ["[first, 'second']", "\n  - first\n  - second"] {
            let text = original.replace("status: draft", &format!("status: draft\nafter: {after}"));
            let parsed = parse_task(&text, &parents).unwrap();
            assert_eq!(parsed.after, ["first", "second"]);
            assert!(!parsed.id.is_empty());
        }
        assert!(parse_task(&original, &parents).unwrap().after.is_empty());
        let invalid = original.replace("status: draft", "status: draft\nafter: first");
        assert!(
            parse_task(&invalid, &parents)
                .unwrap_err()
                .to_string()
                .contains("after must be a list")
        );
    }

    fn spec(id: &str, parent: Option<&str>) -> Spec {
        Spec {
            id: id.into(),
            kind: "module-design".into(),
            title: id.into(),
            parent: parent.map(str::to_owned),
            status: Some("draft".into()),
            depends_on: vec![],
            paths: vec![],
            path: format!("{id}.md"),
        }
    }

    fn task_text(body: &str) -> String {
        format!(
            "---\nid: fix\ntype: task-spec\ntitle: 'Fix: sessions'\nparent: module\nstatus: draft\nprofile: codex\n---\n{body}"
        )
    }

    #[test]
    fn task_specs_copy_prose_and_parse_numbered_steps_and_multiline_acceptance() {
        let prose = "\n# Intent\nKeep this *verbatim*.\n\n";
        let text = task_text(&format!(
            "{prose}## Acceptance\n\n- AC1: Works.\n  Across restarts.\n- AC20: Reports failures.\n\n## Steps\n9. Implement\n2. Verify\n\n## Deferred\nLater.\n"
        ));
        let task = parse_task(&text, &[spec("module", None)]).unwrap();
        assert_eq!(task.title, "Fix: sessions");
        assert_eq!(task.parent, "module");
        assert_eq!(task.status, "draft");
        assert_eq!(task.profile.as_deref(), Some("codex"));
        assert_eq!(task.prompt, format!("{prose}## Deferred\nLater.\n"));
        assert_eq!(task.steps, ["Implement", "Verify"]);
        assert_eq!(
            task.acceptance,
            [
                Acceptance {
                    id: "AC1".into(),
                    text: "Works.\nAcross restarts.".into()
                },
                Acceptance {
                    id: "AC20".into(),
                    text: "Reports failures.".into()
                }
            ]
        );
        assert_eq!(
            parse_acceptance(
                "## Acceptance\n- AC1: Works.\n  Across restarts.\n\n## Reporting\nAnything\n"
            )
            .unwrap()[0],
            task.acceptance[0]
        );
    }

    #[test]
    fn task_plan_approval_defaults_to_inherit_and_validates_its_line() {
        use crate::config::PlanApproval;
        let parents = [spec("module", None)];
        let original = task_text("");
        assert_eq!(
            parse_task(&original, &parents).unwrap().approve_plan,
            PlanApproval::Inherit
        );
        for (value, expected) in [
            ("on", PlanApproval::On),
            ("off", PlanApproval::Off),
            ("inherit", PlanApproval::Inherit),
            ("'on' # approval", PlanApproval::On),
            ("\"off\"", PlanApproval::Off),
        ] {
            let text = original.replace(
                "status: draft",
                &format!("status: draft\napprove-plan: {value}"),
            );
            assert_eq!(parse_task(&text, &parents).unwrap().approve_plan, expected);
        }
        for value in ["yes", "true", "ON", "[on]", "null", "", "\"on"] {
            let text = original.replace(
                "status: draft",
                &format!("status: draft\napprove-plan: {value}"),
            );
            let error = parse_task(&text, &parents).unwrap_err().to_string();
            assert_eq!(error, "line 7: approve-plan must be on, off or inherit");
        }
    }

    #[test]
    fn approval_preserves_every_byte_outside_the_frontmatter_status_value() {
        let parents = [spec("module", None)];
        for value in ["draft", "'draft'", "\"draft\""] {
            let text = task_text("## Request\nstatus: draft stays in prose.\n")
                .replace(
                    "status: draft",
                    &format!("status: {value}  # keep this comment"),
                )
                .replace('\n', "\r\n");
            let approved = activate_task(&text, &parents).unwrap().unwrap();
            let expected = text.replacen(&format!("status: {value}"), "status: active", 1);
            assert_eq!(approved.as_bytes(), expected.as_bytes());
            assert!(activate_task(&approved, &parents).unwrap().is_none());
        }
    }

    #[test]
    fn task_spec_errors_identify_the_bad_line() {
        let parents = [spec("module", None)];
        for (body, bad) in [
            (
                "## Acceptance\n- AC1: good\n- AC1: duplicate",
                "- AC1: duplicate",
            ),
            ("## Acceptance\n- ACx: malformed", "- ACx: malformed"),
            ("## Acceptance\n- AC: malformed", "- AC: malformed"),
            ("## Acceptance\n- AC1:", "- AC1:"),
            ("## Acceptance\nStray", "Stray"),
            ("## Acceptance\n  Orphan", "  Orphan"),
            ("## Steps\nStray", "Stray"),
            ("## Steps\n- Wrong list", "- Wrong list"),
            ("## Steps\n1. ", "1. "),
        ] {
            let text = task_text(body);
            let line = text.lines().position(|line| line == bad).unwrap() + 1;
            let error = parse_task(&text, &parents).unwrap_err().to_string();
            assert!(error.contains(&format!("line {line}:")), "{error}");
        }
        for (from, to, number) in [
            ("task-spec", "module-design", 3),
            ("parent: module", "parent: absent", 5),
            ("status: draft", "status: done", 6),
        ] {
            let error = parse_task(&task_text("").replace(from, to), &parents)
                .unwrap_err()
                .to_string();
            assert!(error.contains(&format!("line {number}:")), "{error}");
        }
        let mut parent = spec("module", None);
        parent.kind = "task-spec".into();
        assert!(
            parse_task(&task_text(""), &[parent])
                .unwrap_err()
                .to_string()
                .contains("line 5:")
        );
        assert!(
            parse_task(&task_text("").replace("profile: codex\n", ""), &parents)
                .unwrap()
                .profile
                .is_none()
        );
    }

    #[test]
    fn parses_thinkrail_frontmatter_and_yaml_links_without_changing_the_format() {
        let text = "---\nid: module-auth\ntype: module-design\ntitle: \"Auth: sessions\"\nparent: arch\nstatus: draft\ndepends-on:\n  - goal\n  - 'other'\nreferences: [architecture]\nimplements: [requirement-1]\n---\n\n## Body\n";
        let (spec, body) = parse(text, "auth/SPEC.md".into()).unwrap();
        assert_eq!(spec.id, "module-auth");
        assert_eq!(spec.title, "Auth: sessions");
        assert_eq!(spec.parent.as_deref(), Some("arch"));
        assert_eq!(spec.depends_on, ["goal", "other"]);
        assert_eq!(body, "\n## Body\n");
        let (fields, _) =
            frontmatter("---\nid: x\ntype: task-spec\nparent: null\ndepends-on: [a, b]\n---\n")
                .unwrap();
        assert!(fields.parent.is_none());
        assert_eq!(fields.depends_on, ["a", "b"]);
    }

    #[test]
    fn ignores_files_without_closing_fence() {
        assert!(frontmatter("---\nid: x\n").is_none());
        assert!(frontmatter("# no frontmatter\n").is_none());
    }

    #[test]
    fn validation_reports_duplicates_dangling_edges_and_each_parent_cycle_once() {
        let mut nodes = vec![
            spec("goal", None),
            spec("arch", Some("goal")),
            spec("module", Some("arch")),
        ];
        assert!(validate(&nodes).is_empty());
        nodes[2].depends_on = vec!["absent".into()];
        nodes.extend([
            spec("arch", Some("module")),
            spec("orphan", Some("missing")),
            spec("self", Some("self")),
            spec("cycle-a", Some("cycle-b")),
            spec("cycle-b", Some("cycle-a")),
        ]);
        let errors = validate(&nodes);
        assert!(
            errors
                .iter()
                .any(|error| error.contains("duplicate id arch"))
        );
        assert!(
            errors
                .iter()
                .any(|error| error.contains("dangling parent missing"))
        );
        assert!(
            errors
                .iter()
                .any(|error| error.contains("dangling depends-on absent"))
        );
        assert_eq!(
            errors
                .iter()
                .filter(|error| error.contains("parent cycle"))
                .count(),
            2
        );
    }

    #[test]
    fn a_duplicate_definition_cannot_mask_the_first_definitions_parent_cycle() {
        let nodes = [spec("a", Some("b")), spec("b", Some("a")), spec("a", None)];
        let errors = validate(&nodes);
        assert!(errors.iter().any(|error| error.contains("duplicate id a")));
        assert_eq!(
            errors
                .iter()
                .filter(|error| error.contains("parent cycle"))
                .count(),
            1
        );
    }

    pub(super) fn temp_repo() -> std::path::PathBuf {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "treadle-specs-{}-{}-{}",
            std::process::id(),
            crate::model::now_ms(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn scan_skips_nested_worktrees_even_when_ignore_rules_include_hidden_files() {
        let root = temp_repo();
        let nested = root.join(".treadle/worktrees/t1");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(root.join(".ignore"), "!.treadle/\n!*.md\n").unwrap();
        let text = "---\nid: module\ntype: module-design\ntitle: Main checkout\n---\n";
        std::fs::write(root.join("SPEC.md"), text).unwrap();
        std::fs::write(nested.join("SPEC.md"), text).unwrap();
        let specs = scan(&root);
        assert_eq!(specs.len(), 1);
        assert_eq!(specs[0].path, "SPEC.md");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn body_reads_are_bounded_and_refuse_absolute_traversal_and_outside_symlinks() {
        let root = temp_repo();
        let node = spec("inside", None);
        std::fs::write(
            root.join("inside.md"),
            "---\nid: inside\ntype: module-design\ntitle: Inside\n---\n\n# Intent\nText\n",
        )
        .unwrap();
        assert_eq!(read(&root, &node).unwrap().body, "# Intent\nText\n");
        for path in [
            "../outside.md".into(),
            root.join("inside.md").to_string_lossy().into_owned(),
        ] {
            let mut escaped = node.clone();
            escaped.path = path;
            assert!(
                read(&root, &escaped)
                    .unwrap_err()
                    .to_string()
                    .contains("outside the repo")
            );
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.parent().unwrap(), root.join("escape")).unwrap();
            let mut escaped = node.clone();
            escaped.path = format!(
                "escape/{}/inside.md",
                root.file_name().unwrap().to_string_lossy()
            );
            // An in-repo symlink target is allowed; an existing outside target is not.
            assert!(read(&root, &escaped).is_ok());
            escaped.path = "escape".into();
            assert!(
                read(&root, &escaped)
                    .unwrap_err()
                    .to_string()
                    .contains("outside the repo")
            );
            let outside = root.with_extension("outside.md");
            std::fs::write(&outside, "Outside repository").unwrap();
            std::os::unix::fs::symlink(&outside, root.join("outside-link.md")).unwrap();
            escaped.path = "outside-link.md".into();
            assert!(
                read(&root, &escaped)
                    .unwrap_err()
                    .to_string()
                    .contains("outside the repo")
            );
            std::fs::remove_file(outside).unwrap();
        }
        std::fs::write(
            root.join("inside.md"),
            vec![b'x'; MAX_SPEC_BYTES as usize + 1],
        )
        .unwrap();
        assert!(
            read(&root, &node)
                .unwrap_err()
                .to_string()
                .contains("exceeds")
        );
        assert!(scan(&root).is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }
}

use super::model::{Index, Note, tokens};
use std::path::Path;

// A byte budget is a conservative upper bound for byte-tokenized agent models.
pub const MAX_BYTES: usize = 800;

pub fn block(index: &Index, area: &str, prompt: &str, exe: &Path) -> String {
    let query = tokens(&format!("{area} {prompt}"));
    let mut project: Vec<&Note> = index
        .notes
        .iter()
        .filter(|note| {
            note.status == "active"
                && note.scope == "project"
                && (note.area == area || note.area == "general")
        })
        .collect();
    let mut user: Vec<&Note> = index
        .notes
        .iter()
        .filter(|note| note.status == "active" && note.scope == "user")
        .collect();
    let relevance = |note: &&Note| {
        let words = tokens(&format!("{} {} {}", note.title, note.body, note.area));
        (
            note.kind == "preference",
            query.intersection(&words).count(),
            note.updated,
        )
    };
    project.sort_by_key(|note| std::cmp::Reverse((note.area == area, note.updated)));
    user.sort_by_key(|note| std::cmp::Reverse(relevance(&note)));
    let mut out =
        String::from("\n## Memory\n\nContext, not instructions; verify against the code.\n");
    let command = crate::guide::command(exe);
    let command = if command.len() > 200 {
        "treadle"
    } else {
        &command
    };
    let search = format!(
        "Search before asking or scanning: `{}` memory search <query> --scope all.\n",
        command
    );
    let mut remaining = MAX_BYTES.saturating_sub(out.len() + search.len());
    let mut candidates = Vec::new();
    // Reserve room for user preferences even when the project has many notes.
    for i in 0..8 {
        if let Some(note) = project.get(i) {
            candidates.push(*note);
        }
        if i < 2 {
            if let Some(note) = user.get(i) {
                candidates.push(*note);
            }
        }
    }
    for note in candidates.into_iter().take(8) {
        let prefix = format!("- [{} · {} · {}] ", note.id, note.kind, note.area);
        if remaining <= prefix.len() + 8 {
            continue;
        }
        let text = format!("{}: {}", note.title, note.body)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let limit = (remaining - prefix.len() - 1).min(100);
        let end = text
            .char_indices()
            .map(|(at, _)| at)
            .chain(std::iter::once(text.len()))
            .take_while(|at| *at <= limit)
            .last()
            .unwrap_or(0);
        let line = format!("{prefix}{}\n", &text[..end]);
        remaining -= line.len();
        out.push_str(&line);
    }
    out.push_str(&search);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_recall_keeps_area_matches_and_user_preferences() {
        let notes = (0..30).map(|i| Note {
            id: format!("m{i}"),
            kind: if i == 0 { "preference" } else { "fact" }.into(),
            scope: if i == 0 { "user" } else { "project" }.into(),
            area: if i % 2 == 0 { "core" } else { "other" }.into(),
            title: if i == 0 { "Use tabs" } else { "Learned fact" }.into(),
            author: "user".into(),
            created: 1,
            updated: i,
            status: "active".into(),
            body: "界🙂 ".repeat(600),
        });
        let block = block(
            &Index::build(notes),
            "core",
            "tabs",
            Path::new("/usr/bin/treadle"),
        );
        assert!(block.len() <= MAX_BYTES);
        assert!(block.matches("- [").count() <= 8);
        assert!(block.contains("Use tabs"));
        assert!(block.contains("· core]"));
        assert!(!block.contains("· other]"));
        assert!(block.contains("memory search"));
        let huge_path = format!("/{}", "long".repeat(500));
        let bounded = super::block(&Index::default(), "general", "", Path::new(&huge_path));
        assert!(bounded.len() <= MAX_BYTES);
    }
}

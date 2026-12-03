//! Whether an agent's closing message asks the human something.
//!
//! Only the message's final paragraph outside code counts. It asks when it
//! ends with a question mark or contains a direct request.

const REQUESTS: [&str; 5] = [
    "please confirm",
    "should i",
    "do you want",
    "which do you prefer",
    "let me know",
];

/// The first line of the final paragraph of `text`, when that paragraph asks
/// for a reply.
pub fn question(text: &str) -> Option<String> {
    let paragraph = final_paragraph(text)?;
    if !asks(&paragraph.join(" ")) {
        return None;
    }
    Some(paragraph[0].trim().to_owned())
}

fn final_paragraph(text: &str) -> Option<Vec<&str>> {
    let mut last = Vec::new();
    let mut current = Vec::new();
    let mut fence: Option<&str> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(marker) = fence {
            if trimmed.starts_with(marker) {
                fence = None;
            }
            continue;
        }
        let opens = ["```", "~~~"]
            .into_iter()
            .find(|marker| trimmed.starts_with(marker));
        if opens.is_some() || trimmed.is_empty() {
            fence = opens;
            if !current.is_empty() {
                last = std::mem::take(&mut current);
            }
            continue;
        }
        current.push(trimmed);
    }
    if !current.is_empty() {
        last = current;
    }
    (!last.is_empty()).then_some(last)
}

fn asks(paragraph: &str) -> bool {
    // Inline code such as `a?` is not prose.
    let prose: String = paragraph
        .split('`')
        .step_by(2)
        .collect::<Vec<_>>()
        .join(" ");
    let end = prose.trim_end_matches(|c: char| {
        c.is_whitespace() || matches!(c, '*' | '_' | '"' | '\'' | '”' | '’' | ')' | ']')
    });
    if end.ends_with(['?', '？']) {
        return true;
    }
    let words = prose
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    REQUESTS.iter().any(|phrase| {
        words.match_indices(phrase).any(|(at, _)| {
            let before = words[..at].chars().next_back();
            let after = words[at + phrase.len()..].chars().next();
            !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::question;

    #[test]
    fn closing_questions_and_requests_ask() {
        for (text, first_line) in [
            (
                "I kept the old route and flagged four choices in the spec.\n\nPlease confirm or reject the four choices I flagged",
                "Please confirm or reject the four choices I flagged",
            ),
            (
                "Should I also update the iOS client, or leave that for a follow-up?",
                "Should I also update the iOS client, or leave that for a follow-up?",
            ),
            (
                "The fix is committed.\n\nDo you want me to merge main first.",
                "Do you want me to merge main first.",
            ),
            (
                "Which do you prefer: one shared cache or a cache per tenant.",
                "Which do you prefer: one shared cache or a cache per tenant.",
            ),
            (
                "Both options work. Let me know which one to take and I'll continue.",
                "Both options work. Let me know which one to take and I'll continue.",
            ),
            (
                "Step 2 is done.\n\n**Want me to open the PR now?**",
                "**Want me to open the PR now?**",
            ),
            (
                "Summary of the change.\n\nTwo open questions:\n1. Keep the old flag?\n2. Rename the endpoint?",
                "Two open questions:",
            ),
            (
                "Should I run the full `treadle check` now?",
                "Should I run the full `treadle check` now?",
            ),
            (
                "Is 4318 fine for the dev server, or should it stay on 4317? ",
                "Is 4318 fine for the dev server, or should it stay on 4317?",
            ),
            (
                "Should I apply this patch?\n\n```diff\n- let a = 1;\n+ let a = 2;\n```",
                "Should I apply this patch?",
            ),
            (
                "Before I continue: should I keep the deprecated route? (It has two callers.)",
                "Before I continue: should I keep the deprecated route? (It has two callers.)",
            ),
            ("迁移已完成。\n\n要我继续合并吗？", "要我继续合并吗？"),
            (
                "Ready to ship (or should we wait for the review?)",
                "Ready to ship (or should we wait for the review?)",
            ),
        ] {
            assert_eq!(question(text).as_deref(), Some(first_line), "{text}");
        }
    }

    #[test]
    fn summaries_code_and_mid_text_question_marks_do_not_ask() {
        for text in [
            "",
            "  \n\n ",
            "Done. All 42 tests pass and the branch is committed.",
            "Why did it fail? The cache key ignored the tenant. Fixed and tested.",
            "Should I keep the flag? I kept it, since two callers use it.\n\nAll checks pass.",
            "## Why did the merge fail?\n\nA stale lock. I removed it and re-ran the merge.",
            "Added the operator:\n\n```rust\nlet value = parse(input)?;\n```",
            "Kept the prompt text verbatim:\n\n```\nAre you sure?\n```",
            "The parser now accepts `a?`",
            "I'll let you know when the review finishes.",
            "Next I should implement the cache, then the tests.",
            "If you do want the old behaviour, set `legacy: true` in config.",
            "Asked earlier: which port? Answered: 4318. The server restarted.",
            "Opened https://github.com/org/repo/pulls?q=is%3Aopen for the list.",
            "(Was it a race? Yes.) Fixed by taking the lock first.",
            "Step 2 done: Stop now reads the transcript; `treadle check --focused` → pass.",
            "- Added `question()`\n- Wired it into Stop\n- Tests pass",
        ] {
            assert_eq!(question(text), None, "{text}");
        }
    }
}

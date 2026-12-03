use std::ops::Range;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Inline {
    pub text: String,
    pub code: Vec<Range<usize>>,
}

impl Inline {
    fn new(source: &str) -> Self {
        let mut text = String::new();
        let mut code = Vec::new();
        let mut rest = source;
        while let Some(open) = rest.find('`') {
            let Some(close) = rest[open + 1..].find('`') else {
                break;
            };
            text.push_str(&rest[..open]);
            let start = text.len();
            text.push_str(&rest[open + 1..open + 1 + close]);
            code.push(start..text.len());
            rest = &rest[open + close + 2..];
        }
        text.push_str(rest);
        Self { text, code }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Block {
    Paragraph(Inline),
    Numbered(usize, Inline),
    Bullet(Inline),
    Verification(Inline),
}

// Markers inside a paired code span are literal text, including on UTF-8 input.
fn text_positions(source: &str) -> impl Iterator<Item = (usize, char)> + '_ {
    let mut code_end = 0;
    source.char_indices().filter(move |&(index, ch)| {
        if index < code_end {
            return false;
        }
        if ch == '`'
            && let Some(close) = source[index + 1..].find('`')
        {
            code_end = index + close + 2;
            return false;
        }
        true
    })
}

fn verification_start(source: &str) -> Option<usize> {
    text_positions(source)
        .filter(|&(index, _)| {
            ["Verified:", "Checked:", "Verified OK:"]
                .iter()
                .any(|label| source[index..].starts_with(label))
                && (source[..index].trim().is_empty()
                    || source[..index]
                        .rsplit('\n')
                        .next()
                        .is_some_and(|line| line.trim().is_empty())
                    || (source[..index].ends_with(char::is_whitespace)
                        && source[..index].trim_end().ends_with(['.', '!', '?'])))
        })
        .map(|(index, _)| index)
        .last()
}

fn numbered_markers(line: &str) -> Vec<(usize, usize, usize)> {
    text_positions(line)
        .filter_map(|(index, ch)| {
            if !ch.is_ascii_digit() || (index > 0 && !line[..index].ends_with(char::is_whitespace))
            {
                return None;
            }
            let digits = line[index..].bytes().take_while(u8::is_ascii_digit).count();
            let end = index + digits;
            if !matches!(line.as_bytes().get(end), Some(b')' | b'.'))
                || !line[end + 1..].starts_with(char::is_whitespace)
                || line[end + 1..].trim().is_empty()
            {
                return None;
            }
            Some((index, end + 1, line[index..end].parse().ok()?))
        })
        .collect()
}

fn line_blocks(line: &str, blocks: &mut Vec<Block>) {
    let line = line.trim();
    if line.is_empty() {
        return;
    }
    if let Some(body) = line.strip_prefix("- ") {
        blocks.push(Block::Bullet(Inline::new(body.trim())));
        return;
    }
    let markers = numbered_markers(line);
    let start = markers.iter().position(|&(index, _, number)| {
        index == 0 || (number == 1 && markers.iter().any(|&(i, _, n)| i > index && n == 2))
    });
    let Some(start) = start else {
        blocks.push(Block::Paragraph(Inline::new(line)));
        return;
    };
    let mut expected = markers[start].2;
    let markers: Vec<_> = markers[start..]
        .iter()
        .copied()
        .filter(|&(_, _, number)| {
            if number != expected {
                return false;
            }
            expected = expected.saturating_add(1);
            true
        })
        .collect();
    let prefix = line[..markers[0].0].trim();
    if !prefix.is_empty() {
        blocks.push(Block::Paragraph(Inline::new(prefix)));
    }
    for (i, &(_, body, number)) in markers.iter().enumerate() {
        let end = markers.get(i + 1).map_or(line.len(), |marker| marker.0);
        blocks.push(Block::Numbered(number, Inline::new(line[body..end].trim())));
    }
}

pub(super) fn format(summary: &str) -> Vec<Block> {
    let (body, verification) = verification_start(summary)
        .map(|at| (&summary[..at], Some(&summary[at..])))
        .unwrap_or((summary, None));
    let mut blocks = Vec::new();
    for line in body.lines() {
        line_blocks(line, &mut blocks);
    }
    if let Some(note) = verification {
        blocks.push(Block::Verification(Inline::new(
            &note.lines().map(str::trim).collect::<Vec<_>>().join(" "),
        )));
    }
    blocks
}

/// The words `treadle show` prints for a pinned round: `passed at 3f2a91c`,
/// with `, stale (branch is at fdd1441)` once the branch has moved past it.
pub(super) fn pin_words(review: &crate::daemon::Review) -> Option<String> {
    use crate::daemon::ReviewState;
    let short = |sha: &str| sha.get(..7).unwrap_or(sha).to_owned();
    let head = review.pin.head.as_deref()?;
    let state = match review.state {
        ReviewState::Running => "running",
        ReviewState::Passed => "passed",
        ReviewState::Changes => "changes requested",
        ReviewState::Failed => "failed",
    };
    let mut words = format!("{state} at {}", short(head));
    if review.state == ReviewState::Passed && review.pin.stale {
        words.push_str(", stale");
        if let Some(branch) = review.pin.moved_to.as_deref() {
            words.push_str(&format!(" (branch is at {})", short(branch)));
        }
    }
    Some(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paragraph(text: &str) -> Block {
        Block::Paragraph(Inline::new(text))
    }

    #[test]
    fn newlines_and_blank_lines_separate_paragraphs() {
        assert_eq!(
            format("  First paragraph.\r\nSecond paragraph.\n\nThird.  \n"),
            vec![
                paragraph("First paragraph."),
                paragraph("Second paragraph."),
                paragraph("Third.")
            ]
        );
        assert!(format(" \n\n ").is_empty());
    }

    #[test]
    fn inline_findings_support_both_number_styles_and_a_preface() {
        let findings = vec![
            paragraph("Findings:"),
            Block::Numbered(1, Inline::new("First finding.")),
            Block::Numbered(2, Inline::new("Second finding.")),
        ];
        assert_eq!(
            format("Findings: 1) First finding. 2) Second finding."),
            findings
        );
        assert_eq!(
            format("Findings: 1. First finding. 2. Second finding."),
            findings
        );
    }

    #[test]
    fn line_numbering_and_multi_digit_markers_are_preserved() {
        assert_eq!(
            format("9) Ninth. 10) Tenth.\n11. Eleventh."),
            vec![
                Block::Numbered(9, Inline::new("Ninth.")),
                Block::Numbered(10, Inline::new("Tenth.")),
                Block::Numbered(11, Inline::new("Eleventh.")),
            ]
        );
    }

    #[test]
    fn dash_lines_become_bullets() {
        assert_eq!(
            format("Findings\n- Fix the layout.\n  - Keep `TEXT` ink."),
            vec![
                paragraph("Findings"),
                Block::Bullet(Inline::new("Fix the layout.")),
                Block::Bullet(Inline::new("Keep `TEXT` ink.")),
            ]
        );
    }

    #[test]
    fn code_spans_use_byte_ranges_and_keep_unmatched_ticks() {
        assert_eq!(
            Inline::new("Use `café` and `状态`, then `unfinished"),
            Inline {
                text: "Use café and 状态, then `unfinished".into(),
                code: vec![4..9, 14..20],
            }
        );
    }

    #[test]
    fn trailing_verification_is_a_separate_sentence_group() {
        for label in ["Verified:", "Checked:", "Verified OK:"] {
            let note = format!("{label} Tests passed. No warnings.\nFormatting is clean.");
            assert_eq!(
                format(&format!("1) Fixed it. {note}")),
                vec![
                    Block::Numbered(1, Inline::new("Fixed it.")),
                    Block::Verification(Inline::new(&note.replace('\n', " "))),
                ]
            );
        }
        assert!(matches!(
            format("Checked: tests passed.").as_slice(),
            [Block::Verification(_)]
        ));
        assert_eq!(
            format("Fixed it\n  Verified: tests passed."),
            vec![
                paragraph("Fixed it"),
                Block::Verification(Inline::new("Verified: tests passed.")),
            ]
        );
    }

    #[test]
    fn ordinary_numbers_and_code_do_not_create_structure() {
        for text in [
            "Rust 1.84 uses 3.5 MB.",
            "See section 1. Details follow.",
            "Use `1) literal 2) code` and `Verified: literal`.",
            "The Verified: field is plain text.",
            "Keep (1) parenthetical references (2) intact.",
        ] {
            assert_eq!(format(text), vec![paragraph(text)]);
        }
    }

    #[test]
    fn pinned_rounds_use_the_show_words_and_old_rounds_have_none() {
        let review = |extra: serde_json::Value| {
            let mut value = serde_json::json!({"reviewer":"r1","state":"passed","summary":"ok","at_steps":1,"requested_at":1,"finished_at":2});
            value
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            serde_json::from_value::<crate::daemon::Review>(value).unwrap()
        };
        assert_eq!(pin_words(&review(serde_json::json!({}))), None);
        assert_eq!(
            pin_words(&review(serde_json::json!({"head":"3f2a91c","stale":false}))).as_deref(),
            Some("passed at 3f2a91c")
        );
        assert_eq!(
            pin_words(&review(
                serde_json::json!({"head":"3f2a91c","moved_to":"fdd1441","stale":true})
            ))
            .as_deref(),
            Some("passed at 3f2a91c, stale (branch is at fdd1441)")
        );
        assert_eq!(
            pin_words(&review(
                serde_json::json!({"state":"running","head":"3f2a91c0c0ffee"})
            ))
            .as_deref(),
            Some("running at 3f2a91c")
        );
    }

    #[test]
    fn real_t8_review_has_two_findings_and_a_verification_group() {
        // t8's t23 review, captured verbatim from the main checkout's /api/state.
        let summary = include_str!("../../tests/data/review-t8.txt");
        let blocks = format(summary);
        assert_eq!(blocks.len(), 3);
        assert!(
            matches!(&blocks[0], Block::Numbered(1, text) if text.text.starts_with("Merge-blocking:"))
        );
        assert!(
            matches!(&blocks[1], Block::Numbered(2, text) if text.text.contains("schedule_reviews"))
        );
        assert!(
            matches!(&blocks[2], Block::Verification(text) if text.text.starts_with("Verified OK:") && text.text.ends_with("both crates."))
        );
        let reconstructed = blocks
            .iter()
            .map(|block| match block {
                Block::Numbered(number, text) => format!("{number}) {}", text.text),
                Block::Verification(text) => text.text.clone(),
                _ => panic!("unexpected review block"),
            })
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(reconstructed, summary.trim());
    }
}

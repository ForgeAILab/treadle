#[derive(Clone, Copy)]
pub enum Limit {
    Tooltip,
    Row,
    Notification,
    Menu,
}

impl Limit {
    pub const fn chars(self) -> usize {
        match self {
            Self::Tooltip => 60,
            Self::Row => 80,
            Self::Notification => 120,
            Self::Menu => 40,
        }
    }
}

pub fn clip(text: &str, limit: Limit) -> String {
    let line = text
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("");
    let text = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= limit.chars() {
        return text;
    }
    let mut end = text.char_indices().nth(limit.chars() - 1).unwrap().0;
    if !text[end..].starts_with(' ')
        && let Some(boundary) = text[..end].rfind(' ')
    {
        end = boundary;
    }
    format!("{}…", text[..end].trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_first_nonempty_line_and_collapses_whitespace() {
        assert_eq!(
            clip("\n  \n  First\t  line  \r\nMore detail", Limit::Tooltip),
            "First line"
        );
        assert_eq!(clip(" \t\n", Limit::Row), "");
        assert_eq!(clip("", Limit::Notification), "");
    }

    #[test]
    fn preserves_fitting_text_and_cuts_at_a_word_boundary() {
        assert_eq!(clip("Open report", Limit::Tooltip), "Open report");
        assert_eq!(clip(&"a".repeat(40), Limit::Menu), "a".repeat(40));
        assert_eq!(
            clip(
                "A command with a rather long argument that should be clipped",
                Limit::Menu
            ),
            "A command with a rather long argument…"
        );
        assert_eq!(
            clip(&format!("{} word", "a".repeat(39)), Limit::Menu),
            format!("{}…", "a".repeat(39))
        );
    }

    #[test]
    fn all_limits_count_characters_including_the_ellipsis() {
        for limit in [Limit::Tooltip, Limit::Row, Limit::Notification, Limit::Menu] {
            for character in ['x', '界', '🧶'] {
                let result = clip(&character.to_string().repeat(150), limit);
                assert_eq!(result.chars().count(), limit.chars());
                assert!(result.ends_with('…'));
            }
        }
    }
}

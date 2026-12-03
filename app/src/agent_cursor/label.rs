pub fn shorten(text: &str, max_width: f64, measure: impl Fn(&str) -> f64) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if measure(&text) <= max_width {
        return text;
    }
    for separator in ['/', '-'] {
        if let (Some(first), Some(last)) = (text.find(separator), text.rfind(separator))
            && first < last
        {
            let candidate = format!("{}…{}", &text[..first + 1], &text[last..]);
            if measure(&candidate) <= max_width {
                return candidate;
            }
        }
    }
    let boundaries: Vec<_> = text
        .char_indices()
        .map(|(index, _)| index)
        .chain([text.len()])
        .collect();
    let count = boundaries.len() - 1;
    for keep in (2..count).rev() {
        let left = keep.div_ceil(2);
        let right = keep / 2;
        let candidate = format!(
            "{}…{}",
            &text[..boundaries[left]],
            &text[boundaries[count - right]..]
        );
        if measure(&candidate) <= max_width {
            return candidate;
        }
    }
    if measure("…") <= max_width {
        "…".into()
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn measure(s: &str) -> f64 {
        s.chars().count() as f64
    }

    #[test]
    fn keeps_short_names_and_flattens_line_breaks() {
        assert_eq!(
            shorten("request-workspaces", 18., measure),
            "request-workspaces"
        );
        assert_eq!(
            shorten("Login\n fix\r\nnow\u{2028}please", 100., measure),
            "Login fix now please"
        );
    }
    #[test]
    fn prefers_path_and_branch_components() {
        assert_eq!(
            shorten("treadle/some/really/long/request-workspaces", 29., measure),
            "treadle/…/request-workspaces"
        );
        assert_eq!(
            shorten("request-some-really-long-workspaces", 22., measure),
            "request-…-workspaces"
        );
    }
    #[test]
    fn long_components_keep_both_ends_with_measured_width() {
        let text = "request-workspaces";
        let result = shorten(text, 12., measure);
        assert!(result.starts_with("reque") && result.ends_with("paces"));
        assert!(result.contains('…'));
        assert!(measure(&result) <= 12.);
        assert_eq!(shorten("abcdef", 1., measure), "…");
        assert_eq!(shorten("abcdef", 0., measure), "");
    }
    #[test]
    fn shortening_preserves_unicode_and_uses_the_supplied_measurement() {
        let measure = |s: &str| {
            s.chars()
                .map(|c| if c == 'W' { 10. } else { 1. })
                .sum::<f64>()
        };
        assert_eq!(shorten("iiiiiiii", 10., measure), "iiiiiiii");
        let result = shorten("WWWiiiWWW", 45., measure);
        assert!(result.starts_with('W') && result.ends_with('W') && result.contains('…'));
        assert!(measure(&result) <= 45.);
        let unicode = shorten("修复登录问题工作空间", 7., |s| {
            s.chars().count() as f64
        });
        assert!(unicode.starts_with('修') && unicode.ends_with('间') && unicode.contains('…'));
    }
}

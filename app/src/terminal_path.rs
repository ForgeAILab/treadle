pub fn token_at(text: &str, byte: usize) -> Option<&str> {
    if byte >= text.len() || !text.is_char_boundary(byte) {
        return None;
    }
    let boundary = |c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '(' | ')' | '[' | ']');
    let start = text[..byte]
        .char_indices()
        .rev()
        .find(|(_, c)| boundary(*c))
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(0);
    let end = text[byte..]
        .char_indices()
        .find(|(_, c)| boundary(*c))
        .map(|(i, _)| byte + i)
        .unwrap_or(text.len());
    (start < end).then_some(&text[start..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paths_with_line_suffixes_are_detected_at_the_clicked_byte() {
        assert_eq!(
            token_at("error at src/main.rs:42:7 here", 15),
            Some("src/main.rs:42:7")
        );
        assert_eq!(token_at("(src/main.rs:42)", 5), Some("src/main.rs:42"));
        assert_eq!(token_at("x", 2), None);
    }
}

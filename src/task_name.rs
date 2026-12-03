pub fn validate(name: &str) -> Result<(), String> {
    if (2..=40).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        && !name.contains("--")
        && !name.ends_with('-')
    {
        Ok(())
    } else {
        Err(format!(
            "invalid name `{name}`: use 2–40 lowercase letters, digits or hyphens, starting with a letter, with no consecutive or trailing hyphens; try `{}`",
            derive(name)
        ))
    }
}

pub fn derive(title: &str) -> String {
    let mut slug = String::new();
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    if slug.is_empty() {
        return "task".into();
    }
    if !slug.starts_with(|c: char| c.is_ascii_lowercase()) {
        slug.insert_str(0, "task-");
    }
    slug.truncate(40);
    let mut slug = slug.trim_end_matches('-').to_string();
    if slug.len() < 2 {
        slug.push_str("-task");
    }
    slug
}

pub fn validate_label(label: &str) -> Result<(), String> {
    if label.trim().is_empty()
        || label.trim().chars().count() > 32
        || label.chars().any(char::is_control)
    {
        Err("Use a label of 1–32 characters on one line.".into())
    } else {
        Ok(())
    }
}

#[allow(dead_code)] // Shared with native workspace surfaces; CLI status retains full titles.
pub fn display<'a>(label: Option<&'a str>, branch: Option<&'a str>, title: &'a str) -> &'a str {
    label
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            branch
                .map(|branch| branch.strip_prefix("treadle/").unwrap_or(branch))
                .filter(|value| !value.is_empty())
        })
        .unwrap_or(title)
}

#[allow(dead_code)] // Shared with the native workspace form.
pub fn request_slug(request: &str) -> String {
    let sentence = request
        .split(['.', '!', '?', '\n'])
        .next()
        .unwrap_or(request);
    derive(
        &sentence
            .split_whitespace()
            .take(5)
            .collect::<Vec<_>>()
            .join(" "),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_names_prefer_labels_and_request_slugs_stop_at_five_words() {
        assert_eq!(
            display(
                Some("Login repair"),
                Some("treadle/login"),
                "A long task title"
            ),
            "Login repair"
        );
        assert_eq!(
            display(None, Some("treadle/login"), "A long task title"),
            "login"
        );
        assert_eq!(
            display(None, None, "A long task title"),
            "A long task title"
        );
        assert_eq!(
            request_slug("Fix the flaky login test. Keep the assertions."),
            "fix-the-flaky-login-test"
        );
        assert_eq!(
            request_slug("Add the requested file viewer with zoom"),
            "add-the-requested-file-viewer"
        );
        assert!(validate_label(&"界".repeat(32)).is_ok());
        for label in ["", "  ", "two\nlines", &"界".repeat(33)] {
            assert!(validate_label(label).is_err());
        }
    }

    #[test]
    fn validates_slugs_and_always_suggests_a_valid_name() {
        for name in ["ab", "settings-zed", "t47", &"a".repeat(40)] {
            assert!(validate(name).is_ok(), "{name}");
        }
        for name in [
            "",
            "a",
            "Fix login bug",
            "0task",
            "a--b",
            "ab-",
            "../ab",
            "日本語",
            &"a".repeat(41),
        ] {
            let error = validate(name).unwrap_err();
            assert!(error.contains(&format!("try `{}`", derive(name))));
            assert!(validate(&derive(name)).is_ok());
        }
        assert_eq!(derive("Fix login bug"), "fix-login-bug");
        assert_eq!(derive("  Settings / Zed!  "), "settings-zed");
    }
}

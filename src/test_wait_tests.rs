#[test]
fn ready_conditions_return_on_the_first_poll() {
    let mut polls = 0;
    assert_eq!(
        until("ready", || {
            polls += 1;
            Some(7)
        }),
        7
    );
    assert_eq!(polls, 1);
}

#[test]
fn fixture_waits_use_the_shared_budget() {
    fn scan(dir: &std::path::Path, violations: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                scan(&path, violations);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let source = code_only(&std::fs::read_to_string(&path).unwrap());
                let tests =
                    regex::Regex::new(r"#\[cfg\([^\n]*test[^\n]*\)\]\s*mod (?:tests|test_support)")
                        .unwrap();
                let start = tests
                    .find(&source)
                    .map(|matched| matched.start())
                    .or_else(|| {
                        path.components()
                            .any(|part| part.as_os_str() == "tests")
                            .then_some(0)
                    })
                    .or_else(|| {
                        path.file_stem()
                            .unwrap()
                            .to_string_lossy()
                            .contains("test")
                            .then_some(0)
                    });
                let Some(start) = start else { continue };
                let short = regex::Regex::new(r"(?:tokio::time::timeout\(\s*|recv_timeout\(\s*|set_(?:read|write)_timeout\(\s*Some\(\s*|(?:Instant::now\(\)\s*\+\s*))(?:std::time::)?Duration::from_secs\([1-5]\)").unwrap();
                if short.is_match(&source[start..]) {
                    violations.push(path.display().to_string());
                }
            }
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = if root.ends_with("app") {
        root.parent().unwrap()
    } else {
        root
    };
    let mut violations = Vec::new();
    scan(&root.join("src"), &mut violations);
    scan(&root.join("app/src"), &mut violations);
    scan(&root.join("tests"), &mut violations);
    scan(&root.join("app/tests"), &mut violations);
    assert!(violations.is_empty(), "short fixture waits: {violations:?}");
}

/// The source with comments and string and char literal contents replaced
/// by spaces, keeping byte offsets and newlines, so braces and waits inside
/// literals don't count as code.
fn code_only(source: &str) -> String {
    let chars: Vec<(usize, char)> = source.char_indices().collect();
    let at = |i: usize| chars.get(i).map(|&(_, c)| c);
    let offset = |i: usize| chars.get(i).map_or(source.len(), |&(o, _)| o);
    let ident = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let token_start = |i: usize| i == 0 || !ident(at(i - 1));
    let mut out = source.as_bytes().to_vec();
    let mut i = 0;
    while i < chars.len() {
        let start = i;
        let c = chars[i].1;
        // `r"…"`, `r#"…"#` or `br"…"`, but not the `r` ending an identifier.
        let raw_hashes = (c == 'r'
            && (token_start(i) || (at(i - 1) == Some('b') && token_start(i - 1))))
        .then(|| {
            let hashes = (i + 1..chars.len())
                .take_while(|&j| chars[j].1 == '#')
                .count();
            (at(i + 1 + hashes) == Some('"')).then_some(hashes)
        })
        .flatten();
        if c == '/' && at(i + 1) == Some('/') {
            while i < chars.len() && chars[i].1 != '\n' {
                i += 1;
            }
        } else if c == '/' && at(i + 1) == Some('*') {
            let mut depth = 0;
            while i < chars.len() {
                if chars[i].1 == '/' && at(i + 1) == Some('*') {
                    depth += 1;
                    i += 2;
                } else if chars[i].1 == '*' && at(i + 1) == Some('/') {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
        } else if let Some(hashes) = raw_hashes {
            i += hashes + 2;
            while i < chars.len()
                && !(chars[i].1 == '"' && (1..=hashes).all(|k| at(i + k) == Some('#')))
            {
                i += 1;
            }
            i += hashes + 1;
        } else if c == '"' {
            i += 1;
            while i < chars.len() && chars[i].1 != '"' {
                i += if chars[i].1 == '\\' { 2 } else { 1 };
            }
            i += 1;
        } else if c == '\'' && at(i + 1) == Some('\\') {
            i += 3;
            while i < chars.len() && chars[i].1 != '\'' {
                i += 1;
            }
            i += 1;
        } else if c == '\'' && at(i + 2) == Some('\'') {
            i += 3;
        } else {
            i += 1;
            continue;
        }
        for byte in &mut out[offset(start)..offset(i.min(chars.len()))] {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
    }
    String::from_utf8(out).unwrap()
}

/// Byte ranges of test code: the whole file for test files, otherwise each
/// item under `#[cfg(test)]`-style or `#[test]` attributes.
fn test_spans(test_file: bool, code: &str) -> Vec<std::ops::Range<usize>> {
    if test_file {
        return std::iter::once(0..code.len()).collect();
    }
    let attribute =
        regex::Regex::new(r"#\[(?:cfg\(([^\]\n]*)\)|(?:tokio::)?test\b[^\]\n]*)\]").unwrap();
    let test = regex::Regex::new(r"\btest\b").unwrap();
    let bytes = code.as_bytes();
    let mut spans = Vec::new();
    for found in attribute.captures_iter(code) {
        if found
            .get(1)
            .is_some_and(|cfg| !test.is_match(cfg.as_str()) || cfg.as_str().contains("not("))
        {
            continue;
        }
        let whole = found.get(0).unwrap();
        // The item's body is its first `{` outside brackets; `mod name;` has none.
        let mut depth = 0i32;
        let mut open = None;
        for (i, &byte) in bytes.iter().enumerate().skip(whole.end()) {
            match byte {
                b'(' | b'[' => depth += 1,
                b')' | b']' => depth -= 1,
                b';' if depth == 0 => break,
                b'{' if depth == 0 => {
                    open = Some(i);
                    break;
                }
                _ => {}
            }
        }
        let Some(open) = open else { continue };
        let mut braces = 0;
        let mut end = code.len();
        for (i, &byte) in bytes.iter().enumerate().skip(open) {
            match byte {
                b'{' => braces += 1,
                b'}' => {
                    braces -= 1;
                    if braces == 0 {
                        end = i + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        spans.push(whole.start()..end);
    }
    spans
}

/// Lines in test code that wait a fixed short time or bound `elapsed()` by
/// anything other than `LIMIT`. Such a line passes when it, or the comment
/// block just above it, says `// test-wait: <why>` (for example `// test-wait:
/// timeout path` for a test that checks a timeout on purpose).
fn strict_wait_violations(test_file: bool, source: &str) -> Vec<usize> {
    let code = code_only(source);
    let wait = regex::Regex::new(
        r"(?:tokio::time::timeout\(\s*|recv_timeout\(\s*|set_(?:read|write)_timeout\(\s*Some\(\s*|Instant::now\(\)\s*\+\s*)((?:std::time::)?Duration::from_millis\(|(?:std::time::)?Duration::from_secs\([1-5]\)|(?:\w+::)*[A-Z][A-Z0-9_]*\b)",
    )
    .unwrap();
    let budget = regex::Regex::new(r"\belapsed(?:\(\))?\s*<=?\s*([^,;\n]+)").unwrap();
    let lines: Vec<&str> = source.lines().collect();
    let allowed = |line: usize| {
        lines[line].contains("test-wait:")
            || lines[..line]
                .iter()
                .rev()
                .take_while(|text| text.trim_start().starts_with("//"))
                .any(|text| text.contains("test-wait:"))
    };
    let mut found = Vec::new();
    for span in test_spans(test_file, &code) {
        let section = &code[span.clone()];
        let starts = wait
            .captures_iter(section)
            .filter(|hit| !hit[1].ends_with("LIMIT"))
            .chain(
                budget
                    .captures_iter(section)
                    .filter(|hit| !hit[1].contains("LIMIT")),
            )
            .map(|hit| span.start + hit.get(0).unwrap().start());
        for start in starts {
            let line = code[..start].matches('\n').count();
            if !allowed(line) {
                found.push(line + 1);
            }
        }
    }
    found.sort_unstable();
    found.dedup();
    found
}

/// The stricter check for core test code. `fixture_waits_use_the_shared_budget`
/// above still covers app/ until its remaining sites move.
#[test]
fn core_test_waits_use_the_shared_budget_or_say_why_not() {
    fn scan(dir: &std::path::Path, violations: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                scan(&path, violations);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let test_file = path.components().any(|part| part.as_os_str() == "tests")
                    || path.file_stem().unwrap().to_string_lossy().contains("test");
                let source = std::fs::read_to_string(&path).unwrap();
                for line in strict_wait_violations(test_file, &source) {
                    violations.push(format!("{}:{line}", path.display()));
                }
            }
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut violations = Vec::new();
    // Core only; app/ still has sites of its own to move before it can join.
    scan(&root.join("src"), &mut violations);
    scan(&root.join("tests"), &mut violations);
    assert!(
        violations.is_empty(),
        "fixed short waits or elapsed() budgets in test code; use test_wait::LIMIT, \
         timeout, until or deadline, show it by ordering, or mark a deliberate \
         one with `// test-wait: <why>`: {violations:#?}"
    );
}

#[test]
fn the_strict_wait_lint_catches_a_bad_sample_and_accepts_the_allow_comment() {
    let sample = r#####"fn product() {
    let _ = tokio::time::timeout(Duration::from_millis(5), work());
}
#[cfg(test)]
mod tests {
    const HOLD: Duration = Duration::from_secs(5);
    async fn waits() {
        let _ = tokio::time::timeout(Duration::from_millis(250), work()).await;
        let _ = tokio::time::timeout(HOLD, work()).await;
        let _ = rx.recv_timeout(Duration::from_secs(2));
        assert!(started.elapsed() < Duration::from_millis(50));
        assert!(elapsed < PROMPT);
        let _ = "} a brace in a string does not end the module";
        let _ = '}';
        // test-wait: timeout path; the waiter must still be blocked.
        let _ = tokio::time::timeout(Duration::from_millis(100), work()).await;
        let _ = tokio::time::timeout(Duration::from_millis(100), work()); // test-wait: timeout path
        let _ = crate::test_wait::timeout(work()).await;
        let _ = rx.recv_timeout(crate::test_wait::LIMIT);
        assert!(started.elapsed() < crate::test_wait::LIMIT);
        assert!(started.elapsed() >= Duration::from_secs(3));
        // tokio::time::timeout(Duration::from_millis(1), work())
        let _ = "tokio::time::timeout(Duration::from_millis(1), work())";
        let _ = Instant::now() + Duration::from_millis(1);
    }
}
fn more_product() {
    let _ = tokio::time::timeout(Duration::from_millis(5), work());
}
#[tokio::test]
async fn top_level_test() {
    let _ = set_read_timeout(Some(SHORT));
}
"#####;
    assert_eq!(
        strict_wait_violations(false, sample),
        [8, 9, 10, 11, 12, 24, 32]
    );
    // In a test file, product-looking code counts too.
    assert_eq!(strict_wait_violations(true, sample)[..2], [2, 8]);
}

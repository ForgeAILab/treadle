// Lexical policy guard: retain offsets and exclude cfg(test) items, including inline test modules.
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

fn production_code(source: &str) -> String {
    let code = code_only(source);
    let spans = test_spans(false, &code);
    let mut bytes = code.into_bytes();
    for span in spans {
        for byte in &mut bytes[span] {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
    }
    String::from_utf8(bytes).unwrap()
}

fn violations(source: &str, forbid_runtime_bridge: bool) -> Vec<&'static str> {
    let code = production_code(source);
    let mut found = Vec::new();
    let legacy = regex::Regex::new(
        r"\b(?:git_output_sync|read_git|branch_blocking|branch_exists_blocking|object_id_blocking)\s*\("
    ).unwrap();
    if legacy.is_match(&code) {
        found.push("synchronous git helper");
    }
    if forbid_runtime_bridge
        && (regex::Regex::new(r"\.\s*block_on\s*\(")
            .unwrap()
            .is_match(&code)
            || code.contains("std::thread::scope"))
    {
        found.push("runtime/thread join bridge");
    }

    let mut constructors = vec![regex::escape("std::process::Command")];
    for captures in regex::Regex::new(r"\buse\s+std::process::Command(?:\s+as\s+(\w+))?")
        .unwrap()
        .captures_iter(&code)
    {
        constructors.push(regex::escape(
            captures.get(1).map_or("Command", |name| name.as_str()),
        ));
    }
    for captures in regex::Regex::new(r"\buse\s+std::process::\{([^}]+)\}")
        .unwrap()
        .captures_iter(&code)
    {
        for name in captures[1].split(',').map(str::trim) {
            if name == "Command" {
                constructors.push("Command".into());
            }
            if let Some(alias) = name.strip_prefix("Command as ") {
                constructors.push(regex::escape(alias.trim()));
            }
        }
    }
    let constructor = regex::Regex::new(&format!(
        r"\b(?:{})\s*::\s*new\s*\(",
        constructors.join("|")
    ))
    .unwrap();
    let git_argument = regex::Regex::new(r##"^(?:"git"|r#*"git"#*)\s*[,)]"##).unwrap();
    for call in constructor.find_iter(&code) {
        if git_argument.is_match(source[call.end()..].trim_start()) {
            found.push("std::process::Command git");
        }
    }
    found
}

#[test]
fn request_paths_do_not_use_synchronous_git_or_runtime_bridges() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files: Vec<_> = [
        "src/git.rs",
        "src/daemon/merges.rs",
        "src/daemon/tasks.rs",
        "src/daemon/dispatch.rs",
        "src/daemon/parts.rs",
        "src/daemon/views.rs",
        "src/daemon/workspace_status.rs",
        "src/daemon/review/pin.rs",
        "src/daemon/review/module_scope.rs",
        "src/task_specs.rs",
        "src/daemon/remote/state.rs",
    ]
    .iter()
    .map(|path| root.join(path))
    .collect();
    for entry in std::fs::read_dir(root.join("src/daemon/merges")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|extension| extension == "rs")
            && !path.file_stem().unwrap().to_string_lossy().contains("test")
        {
            files.push(path);
        }
    }
    let mut failures = Vec::new();
    for path in files {
        let strict = path.ends_with("git.rs")
            || path.ends_with("rounds.rs")
            || path.ends_with("module_scope.rs");
        for finding in violations(&std::fs::read_to_string(&path).unwrap(), strict) {
            failures.push(format!("{}: {finding}", path.display()));
        }
    }
    assert!(
        failures.is_empty(),
        "git must use the async runner before acquiring store/cache locks: {failures:#?}"
    );
}

#[test]
fn the_guard_catches_old_bridges_direct_processes_and_import_aliases() {
    for source in [
        "fn landed() { git_output_sync(repo, args); }",
        "fn landed() { read_git(repo, args); }",
        "fn landed() { runtime.block_on(git_output(repo, args)); }",
        r#"fn landed() { std::process::Command::new("git").output(); }"#,
        r#"use std::process::Command as Process; fn landed() { Process::new("git").output(); }"#,
        r#"use std::process::{Command, Stdio}; fn landed() { Command::new("git").output(); }"#,
    ] {
        assert!(
            !violations(source, true).is_empty(),
            "guard accepted {source}"
        );
    }
}

#[test]
fn the_guard_checks_production_after_tests_and_ignores_test_only_commands() {
    let tests = r#"#[cfg(test)] mod tests { fn fixture() { std::process::Command::new("git").output(); } }"#;
    assert!(violations(tests, true).is_empty());
    let after = format!("{tests}\nfn live() {{ read_git(repo, args); }}");
    assert!(!violations(&after, true).is_empty());
    assert!(
        violations(
            "async fn live() { git::git_output(repo, args).await; }",
            true
        )
        .is_empty()
    );
}

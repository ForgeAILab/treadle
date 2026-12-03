use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq, Eq)]
pub struct Location {
    pub path: String,
    pub line: u32,
    pub column: u32,
}

pub fn parse(text: &str) -> Location {
    let text = text
        .trim()
        .trim_matches(['"', '\'', '(', ')', '[', ']', ',', ';', ':']);
    let mut path = text;
    let mut line = 1;
    let mut column = 1;
    if let Some((head, number)) = path.rsplit_once(':')
        && let Ok(n) = number.parse::<u32>()
    {
        path = head;
        line = n.max(1);
        if let Some((head, number)) = path.rsplit_once(':')
            && let Ok(n) = number.parse::<u32>()
        {
            path = head;
            column = line;
            line = n.max(1);
        }
    }
    Location {
        path: path.into(),
        line,
        column,
    }
}

pub fn resolve(location: &Location, cwd: &Path, roots: &[PathBuf]) -> Option<PathBuf> {
    let roots: Vec<_> = roots
        .iter()
        .filter_map(|path| path.canonicalize().ok())
        .collect();
    std::iter::once(cwd.to_path_buf())
        .chain(roots.iter().cloned())
        .filter_map(|base| base.join(&location.path).canonicalize().ok())
        .find(|path| path.is_file() && roots.iter().any(|root| path.starts_with(root)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cli_and_terminal_locations_share_one_based_line_and_column_parsing() {
        assert_eq!(
            parse("src/main.rs:42:7"),
            Location {
                path: "src/main.rs".into(),
                line: 42,
                column: 7
            }
        );
        assert_eq!(
            parse("(src/main.rs:42):"),
            Location {
                path: "src/main.rs".into(),
                line: 42,
                column: 1
            }
        );
        assert_eq!(
            parse("a file.txt:0"),
            Location {
                path: "a file.txt".into(),
                line: 1,
                column: 1
            }
        );
    }
    #[test]
    fn resolution_rejects_missing_paths_directories_and_symlink_escapes() {
        let root = std::env::temp_dir().join(format!("treadle-paths-{}", std::process::id()));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/main.rs"), "hello").unwrap();
        assert_eq!(
            resolve(&parse("src/main.rs:2"), &root, &[root.clone()]),
            Some(root.join("src/main.rs").canonicalize().unwrap())
        );
        assert!(resolve(&parse("missing"), &root, &[root.clone()]).is_none());
        assert!(resolve(&parse("src"), &root, &[root.clone()]).is_none());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc/hosts", root.join("outside")).unwrap();
            assert!(resolve(&parse("outside"), &root, &[root.clone()]).is_none());
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}

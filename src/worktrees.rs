use std::path::{Path, PathBuf};

pub fn root(repo: &Path, configured: Option<&str>, home: Option<&Path>) -> Result<PathBuf, String> {
    let Some(folder) = configured else {
        return Ok(repo.join(".treadle/worktrees"));
    };
    if folder.trim().is_empty() || folder.contains('\0') {
        return Err("worktree_dir must be a nonempty folder path without NUL bytes".into());
    }
    if folder == "~" || folder.starts_with("~/") {
        let home = home.ok_or("cannot expand worktree_dir: no home directory")?;
        return Ok(home.join(folder.strip_prefix("~/").unwrap_or("")));
    }
    if folder.starts_with('~') {
        return Err("worktree_dir supports ~ or ~/ followed by a folder".into());
    }
    Ok(repo.join(folder))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_default_absolute_home_and_repo_relative_folders() {
        let repo = Path::new("/fixture/repo");
        let home = Some(Path::new("/fixture/home"));
        for (configured, expected) in [
            (None, "/fixture/repo/.treadle/worktrees"),
            (Some("/other/volume/tasks"), "/other/volume/tasks"),
            (Some("~/tasks"), "/fixture/home/tasks"),
            (Some("~"), "/fixture/home/"),
            (Some("local tasks"), "/fixture/repo/local tasks"),
            (Some("../tasks"), "/fixture/repo/../tasks"),
        ] {
            assert_eq!(root(repo, configured, home).unwrap(), Path::new(expected));
        }
        assert!(root(repo, None, None).is_ok());
        assert!(root(repo, Some("~/tasks"), None).is_err());
        for invalid in ["", "  ", "bad\0path", "~someone/tasks"] {
            assert!(root(repo, Some(invalid), home).is_err());
        }
    }
}

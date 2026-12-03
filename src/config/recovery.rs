use super::*;
use serde_json::{Value, json};

#[derive(Clone, Debug, Serialize)]
pub struct ConfigIssue {
    pub scope: &'static str,
    pub path: PathBuf,
    pub line: usize,
    pub message: String,
    pub can_restore: bool,
}

fn cache_path(path: &Path) -> PathBuf {
    path.with_file_name(format!(
        "{}.last-good",
        path.file_name().unwrap().to_string_lossy()
    ))
}

fn parse(text: &str) -> Result<Value> {
    let value: Value = serde_json::from_str(text)?;
    anyhow::ensure!(
        value.is_object(),
        "configuration must contain a JSON object"
    );
    Ok(value)
}

fn validate_values(config: &Config) -> Result<()> {
    config.recovery.validate()?;
    let registry = config.registry()?;
    for profile in config.profiles.values() {
        registry.get(profile.agent)?;
    }
    anyhow::ensure!(
        config.worktree_setup_timeout > 0,
        "worktree_setup_timeout must be at least 1 second"
    );
    anyhow::ensure!(
        config.stuck_after_min <= u64::MAX / 60_000
            && config.hibernate_after_min <= u64::MAX / 60_000,
        "session timer is too large"
    );
    for (name, profile) in &config.profiles {
        anyhow::ensure!(
            !name.trim().is_empty() && name == name.trim() && !name.chars().any(char::is_control),
            "profile names must be nonempty and trimmed"
        );
        anyhow::ensure!(
            profile.model.as_deref().is_none_or(super::valid_model),
            "profile `{name}` has an invalid model id"
        );
        anyhow::ensure!(
            !profile.args.iter().any(|arg| arg.contains('\0')),
            "profile `{name}` arguments contain a NUL byte"
        );
    }
    Ok(())
}

pub fn reload(previous: &Config, global: &Path, project: &Path) -> Config {
    reload_with(previous, global, project, |path| {
        std::fs::read_to_string(path)
    })
}

/// `read` is injected so a failed read (for example `EMFILE`) can be tested.
fn reload_with(
    previous: &Config,
    global: &Path,
    project: &Path,
    read: impl Fn(&Path) -> std::io::Result<String>,
) -> Config {
    let mut values = [
        previous.layers.global.clone(),
        previous.layers.project.clone(),
    ];
    let mut texts = [
        previous.layers.global_text.clone(),
        previous.layers.project_text.clone(),
    ];
    let mut issues = Vec::new();
    let mut read_errors = Vec::new();
    for (index, path) in [global, project].into_iter().enumerate() {
        if texts[index].is_none()
            && let Ok(text) = std::fs::read_to_string(cache_path(path))
            && let Ok(value) = parse(&text)
            && if index == 0 {
                Config::from_layers(value.clone(), json!({})).is_ok()
            } else {
                Config::from_layers(values[0].clone(), value.clone()).is_ok()
            }
        {
            values[index] = value;
            texts[index] = Some(text);
        }
        match read(path).map_err(anyhow::Error::from).and_then(|text| {
            let value = parse(&text)?;
            let (g, p) = if index == 0 {
                (value.clone(), values[1].clone())
            } else {
                (values[0].clone(), value.clone())
            };
            validate_values(&Config::from_layers(g, p)?)?;
            Ok((value, text))
        }) {
            Ok((value, text)) => {
                values[index] = value;
                if texts[index].as_deref() != Some(&text) {
                    let _ = document::write(&text, &cache_path(path));
                }
                texts[index] = Some(text);
            }
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                values[index] = json!({});
                texts[index] = None;
            }
            // The file could not be read (too many open files, permissions):
            // its contents are not at fault, so keep the last layer and say so.
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() != std::io::ErrorKind::InvalidData) =>
            {
                read_errors.push(format!("couldn't read {}: {error}", path.display()));
            }
            Err(error) => {
                issues.push(ConfigIssue {
                    scope: if index == 0 { "global" } else { "project" },
                    path: path.to_owned(),
                    line: error
                        .downcast_ref::<serde_json::Error>()
                        .map_or(1, |e| e.line().max(1)),
                    message: error.to_string(),
                    can_restore: texts[index].is_some(),
                });
            }
        }
    }
    let mut config = Config::from_layers(values[0].clone(), values[1].clone())
        .unwrap_or_else(|_| previous.clone());
    config.layers.global_text = texts[0].clone();
    config.layers.project_text = texts[1].clone();
    config.layers.errors = issues
        .iter()
        .map(|issue| {
            format!(
                "{} has an error on line {}: {}",
                issue.path.display(),
                issue.line,
                issue.message
            )
        })
        .chain(read_errors)
        .collect();
    config.layers.issues = issues;
    config
}

pub fn recover(
    config: &Config,
    path: &Path,
    global: bool,
    action: &str,
) -> Result<Option<PathBuf>> {
    match action {
        "restore" => {
            if config.layers.issues.iter().all(|issue| issue.path != path) {
                return Ok(None);
            }
            let text = if global {
                &config.layers.global_text
            } else {
                &config.layers.project_text
            };
            let text = text
                .as_ref()
                .context("no last good copy is available yet")?;
            parse(text)?;
            let backup = document::backup(path, "broken")?;
            document::write(text, path)?;
            Ok(Some(backup))
        }
        _ => anyhow::bail!("unknown configuration recovery action"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absolute_global_worktree_folder_cannot_enter_or_restore_from_the_last_good_cache() {
        let dir = super::super::tests::TestDir::new();
        let global = dir.0.join("global.json");
        let project = dir.0.join("project.json");
        let invalid = r#"{"worktree_dir":"/shared/tasks"}"#;
        std::fs::write(&global, invalid).unwrap();
        std::fs::write(cache_path(&global), invalid).unwrap();
        let config = Config::load_layers(&global, &project).unwrap();
        assert!(config.worktree_dir.is_none());
        assert_eq!(config.layers.issues.len(), 1);
        assert!(!config.layers.issues[0].can_restore);

        let good = r#"{"worktree_dir":".treadle/custom","max_workers":3}"#;
        std::fs::write(&global, good).unwrap();
        let config = config.reload_layers(&global, &project);
        assert!(config.layers.errors.is_empty());
        std::fs::write(&global, invalid).unwrap();
        std::fs::write(&project, r#"{"notify":{"done":true}}"#).unwrap();
        for loaded in [
            config.reload_layers(&global, &project),
            Config::load_layers(&global, &project).unwrap(),
        ] {
            assert_eq!(loaded.worktree_dir.as_deref(), Some(".treadle/custom"));
            assert_eq!(loaded.max_workers, 3);
            assert!(loaded.notify.done);
            assert!(loaded.layers.issues[0].can_restore);
            assert!(loaded.layers.issues[0].message.contains("relative folder"));
        }
        assert_eq!(std::fs::read_to_string(cache_path(&global)).unwrap(), good);
        config
            .reload_layers(&global, &project)
            .recover(&global, true, "restore")
            .unwrap();
        assert_eq!(std::fs::read_to_string(&global).unwrap(), good);
    }

    #[test]
    fn a_failed_read_is_an_io_error_not_a_line_one_parse_error() {
        let dir = super::super::tests::TestDir::new();
        let global = dir.0.join("global.json");
        let project = dir.0.join("project.json");
        std::fs::write(&global, r#"{"max_workers":3}"#).unwrap();
        let config = Config::load_layers(&global, &project).unwrap();
        let reloaded = reload_with(&config, &global, &project, |path| {
            if path == global {
                Err(std::io::Error::from_raw_os_error(libc::EMFILE))
            } else {
                std::fs::read_to_string(path)
            }
        });
        assert_eq!(reloaded.max_workers, 3, "the last good layer stays");
        assert!(reloaded.layers.issues.is_empty(), "nothing to restore");
        assert_eq!(
            reloaded.layers.errors,
            [format!(
                "couldn't read {}: {}",
                global.display(),
                std::io::Error::from_raw_os_error(libc::EMFILE)
            )]
        );
        assert!(reloaded.layers.errors[0].contains("Too many open files"));
        assert!(!reloaded.layers.errors[0].contains("line 1"));
        std::fs::write(&project, b"{\"max_workers\": \xff}").unwrap();
        let invalid = config.reload_layers(&global, &project);
        assert_eq!(
            invalid.layers.issues.len(),
            1,
            "unreadable bytes are the file's own error"
        );
    }

    #[test]
    fn tell_collision_mode_is_a_file_error_and_keeps_the_original_bytes() {
        let dir = super::super::tests::TestDir::new();
        let project = dir.0.join("config.json");
        let global = dir.0.join("global.json");
        let invalid = r#"{"collisions":{"mode":"tell"}}"#;
        std::fs::write(&project, invalid).unwrap();
        let config = Config::load_layers(&global, &project).unwrap();
        assert_eq!(config.layers.issues.len(), 1);
        assert!(config.layers.issues[0].message.contains("tell"));
        assert!(!config.layers.issues[0].can_restore);
        assert_eq!(std::fs::read_to_string(&project).unwrap(), invalid);
        assert!(!cache_path(&project).exists());
        assert!(Config::from_layers(json!({}), json!({"collisions":{"mode":"tell"}})).is_err());
    }

    #[test]
    fn collisions_reload_keeps_last_good_layer_and_releases_removed_overrides() {
        use crate::collisions::Mode;
        let dir = super::super::tests::TestDir::new();
        let global = dir.0.join("global.json");
        let project = dir.0.join("project.json");
        std::fs::write(
            &global,
            r#"{"collisions":{"mode":"show","ignore":["generated/**"]}}"#,
        )
        .unwrap();
        let good = r#"{"collisions":{"mode":"off","ignore":[]},"notify":{"done":true}}"#;
        std::fs::write(&project, good).unwrap();
        let config = Config::load_layers(&global, &project).unwrap();
        assert_eq!(config.collisions.mode, Mode::Off);
        assert!(config.collisions.ignore.is_empty());
        let global_good = std::fs::read_to_string(&global).unwrap();
        std::fs::write(
            &global,
            r#"{"collisions":{"mode":"auto","ignore":["../src/**"]}}"#,
        )
        .unwrap();
        for loaded in [
            config.reload_layers(&global, &project),
            Config::load_layers(&global, &project).unwrap(),
        ] {
            assert_eq!(loaded.collisions, config.collisions);
            assert_eq!(loaded.layers.global["collisions"]["mode"], "show");
            assert_eq!(loaded.layers.issues.len(), 1);
            assert_eq!(loaded.layers.issues[0].scope, "global");
        }
        assert_eq!(
            std::fs::read_to_string(cache_path(&global)).unwrap(),
            global_good
        );
        std::fs::write(&global, global_good).unwrap();
        for bad in [
            r#"{"collisions":{"mode":"automatic"}}"#,
            r#"{"collisions":{"ignore":["../src/**"]}}"#,
            r#"{"collisions":{"ignores":[]}}"#,
        ] {
            std::fs::write(&project, bad).unwrap();
            for loaded in [
                config.reload_layers(&global, &project),
                Config::load_layers(&global, &project).unwrap(),
            ] {
                assert_eq!(loaded.collisions, config.collisions);
                assert!(loaded.notify.done);
                assert_eq!(loaded.layers.issues.len(), 1);
                assert_eq!(loaded.layers.issues[0].scope, "project");
                assert!(loaded.layers.issues[0].can_restore);
            }
            assert_eq!(std::fs::read_to_string(cache_path(&project)).unwrap(), good);
        }
        std::fs::write(&project, r#"{"collisions":{"mode":"show"}}"#).unwrap();
        let config = config.reload_layers(&global, &project);
        assert!(config.layers.errors.is_empty());
        assert_eq!(config.collisions.mode, Mode::Show);
        assert_eq!(config.collisions.ignore, ["generated/**"]);
        std::fs::remove_file(&project).unwrap();
        let config = config.reload_layers(&global, &project);
        assert_eq!(config.collisions.mode, Mode::Show);
        std::fs::remove_file(&global).unwrap();
        let config = config.reload_layers(&global, &project);
        assert_eq!(config.collisions, crate::collisions::Config::default());
        assert!(config.layers.errors.is_empty());
    }

    #[test]
    fn semantic_file_errors_keep_last_good_values_and_do_not_replace_the_recovery_copy() {
        let dir = super::super::tests::TestDir::new();
        let path = dir.0.join("config.json");
        let global = dir.0.join("global.json");
        let good = r#"{"max_workers":9}"#;
        std::fs::write(&path, good).unwrap();
        let config = Config::load_layers(&global, &path).unwrap();
        for bad in [
            r#"{"worktree_setup_timeout":0}"#,
            r#"{"profiles":{"bad":{"agent":"codex","model":"two words"}}}"#,
        ] {
            std::fs::write(&path, bad).unwrap();
            let loaded = config.reload_layers(&global, &path);
            assert_eq!(loaded.max_workers, 9);
            assert_eq!(loaded.layers.issues.len(), 1);
            assert_eq!(std::fs::read_to_string(cache_path(&path)).unwrap(), good);
        }
    }

    #[test]
    fn broken_config_keeps_last_values_after_restart_and_restore_backs_up_exact_bytes() {
        let dir = super::super::tests::TestDir::new();
        let path = dir.0.join("config.json");
        let global = dir.0.join("global.json");
        let good = "{\n  \"max_workers\": 9,\n  \"notify\": {\"done\": true}\n}\n";
        std::fs::write(&path, good).unwrap();
        let config = Config::load_layers(&global, &path).unwrap();
        let broken = "{\n  \"max_workers\": ";
        std::fs::write(&path, broken).unwrap();
        for config in [
            config.reload_layers(&global, &path),
            Config::load_layers(&global, &path).unwrap(),
        ] {
            assert_eq!(config.max_workers, 9);
            assert_eq!(config.layers.issues[0].line, 2);
            let backup = config.recover(&path, false, "restore").unwrap().unwrap();
            assert_eq!(std::fs::read_to_string(backup).unwrap(), broken);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), good);
            std::fs::write(&path, broken).unwrap();
        }
    }

    #[test]
    fn unknown_keys_use_the_normal_error_and_recovery_path() {
        let dir = super::super::tests::TestDir::new();
        let path = dir.0.join("config.json");
        let global = dir.0.join("global.json");
        std::fs::write(&path, r#"{"max_workers":9}"#).unwrap();
        let config = Config::load_layers(&global, &path).unwrap();
        for key in ["roles", "typo"] {
            let invalid = format!(r#"{{"{key}":null}}"#);
            std::fs::write(&path, &invalid).unwrap();
            let loaded = config.reload_layers(&global, &path);
            assert_eq!(loaded.max_workers, 9);
            assert!(loaded.layers.issues[0].message.contains(key));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), invalid);
            let backup = loaded.recover(&path, false, "restore").unwrap().unwrap();
            assert_eq!(std::fs::read_to_string(backup).unwrap(), invalid);
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                r#"{"max_workers":9}"#
            );
        }
        assert!(config.recover(&path, false, "cleanup").is_err());
    }
}

use super::{ApiError, ApiResult, App, Shared};
use crate::config::{Config, ProfileView};
use crate::profiles;
use anyhow::{Result, anyhow};
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use std::path::PathBuf;
use std::sync::Arc;

impl App {
    /// Re-read config.json so edits apply without a restart; keep the last good one on error.
    pub(super) fn reload_config(&self) -> Config {
        type Stamp = Option<(u64, std::time::SystemTime)>;
        type Paths = (std::path::PathBuf, std::path::PathBuf);
        static STAMPS: std::sync::Mutex<std::collections::BTreeMap<Paths, [Stamp; 2]>> =
            std::sync::Mutex::new(std::collections::BTreeMap::new());
        let mut current = self.config.lock().unwrap();
        let paths = (self.global_config_file.clone(), self.config_file.clone());
        let stamps = [&paths.0, &paths.1].map(|path| {
            std::fs::metadata(path)
                .ok()
                .and_then(|metadata| Some((metadata.len(), metadata.modified().ok()?)))
        });
        {
            let mut seen = STAMPS.lock().unwrap();
            if seen.get(&paths) == Some(&stamps) {
                current.repair_review(&self.native_profiles.lock().unwrap());
                return current.clone();
            }
            seen.insert(paths, stamps);
        }
        #[cfg(test)]
        CONFIG_READS.with(|reads| reads.set(reads.get() + 2));
        let mut config = current.reload_layers(&self.global_config_file, &self.config_file);
        config.repair_review(&self.native_profiles.lock().unwrap());
        for error in config
            .layers
            .errors
            .iter()
            .filter(|error| !current.layers.errors.contains(error))
        {
            eprintln!("treadle: {error}");
        }
        let tracking_changed = current.memory != config.memory;
        *current = config.clone();
        if tracking_changed && self.git.load(std::sync::atomic::Ordering::Relaxed) {
            if let Err(error) = crate::memory::tracking(&self.common, config.memory.track_in_git) {
                eprintln!("treadle: memory git tracking: {error}");
            }
        }
        *self.terminal_settings.write().unwrap() = config.terminal.clone();
        config
    }
}

#[cfg(test)]
thread_local! {
    static CONFIG_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
#[test]
fn unchanged_config_ticks_read_neither_file_and_metadata_changes_reload() {
    let app = super::test_support::app();
    std::fs::write(&app.global_config_file, "{}").unwrap();
    std::fs::write(&app.config_file, r#"{"stuck_after_min":7}"#).unwrap();
    assert_eq!(app.reload_config().stuck_after_min, 7);
    CONFIG_READS.with(|reads| reads.set(0));
    for _ in 0..10 {
        assert_eq!(app.reload_config().stuck_after_min, 7);
    }
    assert_eq!(CONFIG_READS.with(|reads| reads.get()), 0);
    std::fs::write(&app.config_file, r#"{"stuck_after_min":13}"#).unwrap();
    assert_eq!(app.reload_config().stuck_after_min, 13);
    assert_eq!(CONFIG_READS.with(|reads| reads.get()), 2);
    std::fs::remove_file(&app.config_file).unwrap();
    assert_eq!(
        app.reload_config().stuck_after_min,
        Config::default().stuck_after_min
    );
}

pub(super) async fn get_profiles(State(app): State<Shared>) -> Json<Vec<ProfileView>> {
    let config = app.reload_config();
    let mut views = config.profile_views(&app.native_profiles.lock().unwrap());
    let paths = app.native_config_paths.lock().unwrap();
    for view in &mut views {
        if view.source == "native" {
            view.config_path = paths.get(&view.name).cloned();
        } else if view.source == "global" {
            view.config_path = Some(app.global_config_file.display().to_string());
        } else {
            view.config_path = Some(app.config_file.display().to_string());
        }
    }
    Json(views)
}

pub(super) async fn get_config(State(app): State<Shared>) -> Json<Config> {
    Json(app.reload_config())
}

struct SkillsService {
    locations: crate::skills::Locations,
    exe: PathBuf,
}

pub(super) fn skills_routes(locations: crate::skills::Locations, exe: PathBuf) -> Router {
    Router::new()
        .route(
            "/api/skills",
            get(get_skills)
                .post(install_skills)
                .delete(uninstall_skills),
        )
        .with_state(Arc::new(SkillsService { locations, exe }))
}

async fn agent_skills(
    service: Arc<SkillsService>,
    action: crate::skills::Action,
    selection: crate::skills::Selection,
) -> ApiResult<Vec<crate::skills::AgentSkills>> {
    let outcome = tokio::task::spawn_blocking(move || {
        crate::skills::run(action, &service.locations, &service.exe, selection)
    })
    .await
    .map_err(|error| anyhow!(error))?;
    outcome.check()?;
    Ok(Json(outcome.states))
}

async fn get_skills(
    State(service): State<Arc<SkillsService>>,
) -> ApiResult<Vec<crate::skills::AgentSkills>> {
    agent_skills(service, crate::skills::Action::Status, Default::default()).await
}

async fn install_skills(
    State(service): State<Arc<SkillsService>>,
    Json(selection): Json<crate::skills::Selection>,
) -> ApiResult<Vec<crate::skills::AgentSkills>> {
    agent_skills(service, crate::skills::Action::Install, selection).await
}

async fn uninstall_skills(
    State(service): State<Arc<SkillsService>>,
    Json(selection): Json<crate::skills::Selection>,
) -> ApiResult<Vec<crate::skills::AgentSkills>> {
    agent_skills(service, crate::skills::Action::Uninstall, selection).await
}

pub(super) async fn get_models(State(app): State<Shared>) -> Json<profiles::Models> {
    Json(app.models.lock().unwrap().clone())
}

pub(super) async fn put_config(
    State(app): State<Shared>,
    body: Result<Json<Config>, axum::extract::rejection::JsonRejection>,
) -> ApiResult<Config> {
    let Json(mut config) = body.map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))?;
    config.repair_review(&app.native_profiles.lock().unwrap());
    config
        .validate(&app.native_profiles.lock().unwrap())
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.to_string()))?;
    let mut current = app.config.lock().unwrap();
    let merged = Config::from_layers(
        current.layers.global.clone(),
        serde_json::to_value(&config).map_err(anyhow::Error::from)?,
    )?;
    config.write_atomic(&app.config_file)?;
    if current.memory != merged.memory && app.git.load(std::sync::atomic::Ordering::Relaxed) {
        crate::memory::tracking(&app.common, merged.memory.track_in_git)?;
    }
    *current = merged.reload_layers(&app.global_config_file, &app.config_file);
    Ok(Json(current.clone()))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn terminal_reload_reaches_existing_headless_pty_and_future_environments() {
        use crate::pty::{Spawn, Terminal};
        use std::{path::Path, sync::Arc, time::Duration};
        let dir = TestDir::new();
        let mut app = app();
        let inner = Arc::get_mut(&mut app).unwrap();
        inner.global_config_file = dir.0.join("global.json");
        inner.config_file = dir.0.join("project.json");
        let response = b"\x1b]11;rgb:ffff/ffff/ffff\x07";
        let script = format!(
            "stty raw -echo; printf READY; dd bs=1 count=1 >/dev/null 2>/dev/null; printf '\\033]11;?\\007'; dd bs=1 count={} 2>/dev/null | od -An -v -tx1; printf CHECKED; exec sleep 30",
            response.len()
        );
        let term = Terminal::spawn_hosted_with_settings(
            Spawn {
                program: "/bin/sh",
                args: &["-c".into(), script],
                cwd: Path::new("/"),
                env: &[("PATH".into(), "/usr/bin:/bin".into())],
                cols: 120,
                rows: 20,
            },
            app.terminal_settings.clone(),
            |_| {},
        )
        .unwrap();
        async fn until(term: &Terminal, text: &str) -> String {
            crate::test_wait::timeout(async {
                loop {
                    let output = term.read_screen(20, 0).lines.join("");
                    if output.contains(text) {
                        break output;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap()
        }
        until(&term, "READY").await;
        std::fs::write(&app.global_config_file,
            r##"{"terminal":{"background":"#ffffff","term":"vt100","colorterm":"","colorfgbg":"auto","scrollback_lines":2}}"##).unwrap();
        app.reload_config();
        term.write(b"g").unwrap();
        let output = until(&term, "CHECKED").await;
        let hex: String = response.iter().map(|byte| format!("{byte:02x}")).collect();
        assert!(output.replace(' ', "").contains(&hex), "{output}");
        term.kill_and_wait().await;
        let settings = app.terminal_settings.read().unwrap().clone();
        let env = crate::agents::env(
            "t1",
            Path::new("/"),
            &app.exe,
            &settings,
            &Default::default(),
        );
        let output = std::process::Command::new("/usr/bin/env")
            .env_clear()
            .envs(env)
            .output()
            .unwrap();
        let env = String::from_utf8(output.stdout).unwrap();
        assert!(env.contains("TERM=vt100\n"));
        assert!(env.contains("COLORFGBG=0;15\n"));
        assert!(!env.lines().any(|line| line.starts_with("COLORTERM=")));
        std::fs::write(&app.global_config_file, r#"{"terminal":{"colorfgbg":""}}"#).unwrap();
        app.reload_config();
        let env = crate::agents::env(
            "t1",
            Path::new("/"),
            &app.exe,
            &app.terminal_settings.read().unwrap(),
            &Default::default(),
        );
        assert!(!env.iter().any(|(key, _)| key == "COLORFGBG"));
    }
    use super::super::ApiError;
    use super::{get_config, get_profiles, put_config, skills_routes};
    use crate::config::Config;
    use axum::Json;
    use axum::extract::State;
    use axum::http::StatusCode;
    use std::path::PathBuf;
    use std::sync::Arc;

    use super::super::test_support::{TestDir, app};

    #[tokio::test]
    async fn global_profiles_resolve_in_two_projects_and_reload_without_restart() {
        let dir = TestDir::new();
        let global = dir.0.join("global.json");
        let mut first = app();
        let mut second = app();
        for (app, file) in [(&mut first, "first.json"), (&mut second, "second.json")] {
            let app = Arc::get_mut(app).unwrap();
            app.global_config_file = global.clone();
            app.config_file = dir.0.join(file);
        }
        std::fs::write(
            &global,
            r#"{"profiles":{"shared":{"agent":"codex","model":"one"}}}"#,
        )
        .unwrap();
        for app in [&first, &second] {
            let config = app.reload_config();
            assert_eq!(
                config
                    .resolve(&Default::default(), None, Some("shared"), None)
                    .unwrap()
                    .args,
                ["-m", "one"]
            );
        }
        std::fs::write(
            &first.config_file,
            r#"{"profiles":{"shared":{"about":"project description"}}}"#,
        )
        .unwrap();
        std::fs::write(
            &global,
            r#"{"profiles":{"shared":{"agent":"codex","model":"two"}}}"#,
        )
        .unwrap();
        let Json(first_views) = get_profiles(State(first.clone())).await;
        let shared = first_views
            .iter()
            .find(|view| view.name == "shared")
            .unwrap();
        assert_eq!(shared.model.as_deref(), Some("two"));
        assert_eq!(shared.source, "override");
        assert_eq!(shared.overrides, ["about"]);
        let Json(second_views) = get_profiles(State(second.clone())).await;
        let shared = second_views
            .iter()
            .find(|view| view.name == "shared")
            .unwrap();
        assert_eq!(shared.model.as_deref(), Some("two"));
        assert_eq!(shared.source, "global");
        std::fs::write(&global, "{").unwrap();
        assert_eq!(
            first.reload_config().profiles["shared"].model.as_deref(),
            Some("two")
        );
        assert!(!first.reload_config().layers.errors.is_empty());
    }

    #[tokio::test]
    async fn config_get_defaults_does_not_create_a_file_and_only_put_writes() {
        let dir = TestDir::new();
        let mut app = app();
        Arc::get_mut(&mut app).unwrap().config_file = dir.0.join("config.json");
        let router = axum::Router::new()
            .route(
                "/api/config",
                axum::routing::get(get_config).put(put_config),
            )
            .with_state(app.clone());
        let (_socket_dir, listener) = super::super::test_support::socket_listener();
        let url = "http://localhost/api/config".to_string();
        let client = reqwest::Client::builder()
            .unix_socket(listener.local_addr().unwrap().as_pathname().unwrap())
            .build()
            .unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let defaults = serde_json::to_value(Config::default()).unwrap();
        for _ in 0..2 {
            let response = client.get(&url).send().await.unwrap();
            assert!(response.status().is_success());
            assert_eq!(
                response.json::<serde_json::Value>().await.unwrap(),
                defaults
            );
            assert!(!app.config_file.exists());
            assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 0);
        }
        let response = client.put(&url).json(&defaults).send().await.unwrap();
        assert!(response.status().is_success());
        assert!(app.config_file.exists());
        std::fs::remove_file(&app.config_file).unwrap();
        assert_eq!(
            get_config(State(app.clone())).await.0.stuck_after_min,
            Config::default().stuck_after_min
        );
        assert!(!app.config_file.exists());
        server.abort();
    }

    #[tokio::test]
    async fn worker_hibernate_on_pass_applies_live_and_survives_reload() {
        let dir = TestDir::new();
        let mut app = app();
        Arc::get_mut(&mut app).unwrap().config_file = dir.0.join("config.json");
        for enabled in [false, true] {
            let mut config = app.config.lock().unwrap().clone();
            config.review.hibernate_on_pass = enabled;
            let Json(saved) = put_config(State(app.clone()), Ok(Json(config)))
                .await
                .unwrap();
            assert_eq!(saved.review.hibernate_on_pass, enabled);
            assert_eq!(app.config.lock().unwrap().review.hibernate_on_pass, enabled);
            assert_eq!(
                get_config(State(app.clone()))
                    .await
                    .0
                    .review
                    .hibernate_on_pass,
                enabled
            );
            let document: Config =
                serde_json::from_slice(&std::fs::read(&app.config_file).unwrap()).unwrap();
            assert_eq!(document.review.hibernate_on_pass, enabled);
        }
    }

    #[tokio::test]
    async fn skills_api_reads_and_mutates_only_the_selected_temporary_home() {
        let home = std::env::temp_dir().join(format!(
            "treadle-skills-api-{}",
            crate::sessions::uuid().unwrap()
        ));
        std::fs::create_dir_all(&home).unwrap();
        let router = skills_routes(
            crate::skills::Locations::discover(Some(home.clone())).unwrap(),
            PathBuf::from("/fixture/Treadle app/treadle"),
        );
        let (_socket_dir, listener) = super::super::test_support::socket_listener();
        let url = "http://localhost/api/skills".to_string();
        let client = reqwest::Client::builder()
            .unix_socket(listener.local_addr().unwrap().as_pathname().unwrap())
            .build()
            .unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let states: serde_json::Value =
            client.get(&url).send().await.unwrap().json().await.unwrap();
        assert_eq!(states[0]["state"], "not_installed");
        assert_eq!(states[0]["owned_skills"], 0);
        assert_eq!(std::fs::read_dir(&home).unwrap().count(), 0);
        let selection = serde_json::json!({"claude": true});
        let installed = client.post(&url).json(&selection).send().await.unwrap();
        assert!(installed.status().is_success());
        let installed: serde_json::Value = installed.json().await.unwrap();
        assert_eq!(installed[0]["state"], "installed");
        assert_eq!(installed[0]["owned_skills"], 3);
        let setup = home.join(".claude/skills/treadle-setup/SKILL.md");
        assert!(
            std::fs::read_to_string(&setup)
                .unwrap()
                .contains("'/fixture/Treadle app/treadle' help agent setup")
        );
        let plan = home.join(".claude/skills/treadle-plan/SKILL.md");
        std::fs::write(&plan, "user's skill").unwrap();
        let partial: serde_json::Value =
            client.get(&url).send().await.unwrap().json().await.unwrap();
        assert_eq!(partial[0]["state"], "blocked");
        assert_eq!(partial[0]["owned_skills"], 2);
        let conflict = client.post(&url).json(&selection).send().await.unwrap();
        assert_eq!(conflict.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert!(conflict.text().await.unwrap().contains("unmarked"));
        assert!(
            client
                .delete(&url)
                .json(&selection)
                .send()
                .await
                .unwrap()
                .status()
                .is_success()
        );
        assert!(!setup.exists());
        assert_eq!(std::fs::read_to_string(plan).unwrap(), "user's skill");
        let removed: serde_json::Value =
            client.get(&url).send().await.unwrap().json().await.unwrap();
        assert_eq!(removed[0]["owned_skills"], 0);
        assert_eq!(
            client
                .post(&url)
                .json(&serde_json::json!({"dir": "/unexpected"}))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        server.abort();
        std::fs::remove_dir_all(home).unwrap();
    }

    #[tokio::test]
    async fn profile_api_reports_cached_native_locations_without_config_content() {
        let app = app();
        let recipe = app.config.lock().unwrap().profiles["codex"].clone();
        app.native_profiles
            .lock()
            .unwrap()
            .insert("codex:fast".into(), recipe);
        app.native_config_paths
            .lock()
            .unwrap()
            .insert("codex:fast".into(), "~/.codex/fast.config.toml".into());
        let Json(views) = get_profiles(State(app)).await;
        let native = views.iter().find(|view| view.name == "codex:fast").unwrap();
        assert_eq!(native.source, "native");
        assert_eq!(native.native_source.as_deref(), Some("codex"));
        assert_eq!(
            native.config_path.as_deref(),
            Some("~/.codex/fast.config.toml")
        );
        assert!(
            views
                .iter()
                .filter(|view| view.source == "global")
                .all(|view| view
                    .config_path
                    .as_deref()
                    .is_some_and(|path| path.ends_with("global-config.json")))
        );
        assert_eq!(
            serde_json::to_value(native).unwrap()["config_path"],
            "~/.codex/fast.config.toml"
        );
    }

    #[tokio::test]
    async fn config_put_is_atomic_immediate_and_rejects_invalid_writes() {
        let dir = TestDir::new();
        let mut app = app();
        Arc::get_mut(&mut app).unwrap().config_file = dir.0.join("config.json");
        let mut config = Config::default();
        config.stuck_after_min = 7;
        config.notify.waiting = false;
        config.worktree_dir = Some(".treadle/custom".into());
        let saved = put_config(State(app.clone()), Ok(Json(config)))
            .await
            .unwrap_or_else(|error| panic!("{}", error.1))
            .0;
        assert_eq!(saved.stuck_after_min, 7);
        assert_eq!(get_config(State(app.clone())).await.0.stuck_after_min, 7);
        let bytes = std::fs::read(&app.config_file).unwrap();
        let disk: Config = serde_json::from_slice(&bytes).unwrap();
        assert!(!disk.notify.waiting);
        assert_eq!(disk.worktree_dir.as_deref(), Some(".treadle/custom"));
        assert!(!app.config_file.with_extension("json.tmp").exists());

        let mut invalid = saved;
        invalid.max_workers = 0;
        assert!(matches!(
            put_config(State(app.clone()), Ok(Json(invalid))).await,
            Err(ApiError(StatusCode::BAD_REQUEST, _))
        ));
        assert_eq!(std::fs::read(&app.config_file).unwrap(), bytes);
        assert_eq!(get_config(State(app.clone())).await.0.stuck_after_min, 7);

        use axum::extract::FromRequest;
        let request = axum::http::Request::builder()
            .header("content-type", "application/json")
            .body(axum::body::Body::from(r#"{"stuck_after_min":-1}"#))
            .unwrap();
        let body = Json::<Config>::from_request(request, &()).await;
        assert!(matches!(
            put_config(State(app.clone()), body).await,
            Err(ApiError(StatusCode::BAD_REQUEST, _))
        ));
        assert_eq!(std::fs::read(&app.config_file).unwrap(), bytes);
    }

    #[tokio::test]
    async fn config_disk_failure_preserves_the_active_config() {
        let dir = TestDir::new();
        let mut app = app();
        Arc::get_mut(&mut app).unwrap().config_file = dir.0.join("missing/config.json");
        let mut config = Config::default();
        config.stuck_after_min = 99;
        assert!(matches!(
            put_config(State(app.clone()), Ok(Json(config))).await,
            Err(ApiError(StatusCode::INTERNAL_SERVER_ERROR, _))
        ));
        assert_eq!(app.config.lock().unwrap().stuck_after_min, 10);
    }
}

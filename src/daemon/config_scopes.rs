use super::{ApiError, ApiResult, Shared};
use crate::config::Config;
use axum::{Json, extract::State, http::StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Scope {
    #[default]
    Project,
    Global,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Patch {
    path: Vec<String>,
    #[serde(default)]
    value: Value,
    #[serde(default)]
    remove: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Edit {
    #[serde(default)]
    scope: Scope,
    #[serde(default)]
    patches: Vec<Patch>,
    move_profile: Option<String>,
}

fn bad(error: impl std::fmt::Display) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, error.to_string())
}

fn view(app: &Shared, config: &Config, scope: Scope) -> anyhow::Result<Value> {
    let global = Config::from_layers(config.layers.global.clone(), json!({}))?;
    let global_effective = serde_json::to_value(&global)?;
    let mut value = if scope == Scope::Global {
        global_effective.clone()
    } else {
        serde_json::to_value(config)?
    };
    value["_global"] = json!(scope == Scope::Global);
    value["_layers"] = json!({
        "global": config.layers.global,
        "project": config.layers.project,
        "global_effective": global_effective,
        "project_effective": serde_json::to_value(config)?,
        "global_path": app.global_config_file,
        "project_path": app.config_file,
        "errors": config.layers.errors,
        "issues": config.layers.issues,
    });
    Ok(value)
}

#[derive(Deserialize)]
pub(super) struct Recovery {
    #[serde(default)]
    scope: Scope,
    action: String,
}

pub(super) async fn recover_config(
    State(app): State<Shared>,
    Json(recovery): Json<Recovery>,
) -> ApiResult<Value> {
    let parent = app
        .global_config_file
        .parent()
        .ok_or_else(|| bad("global config folder unavailable"))?;
    std::fs::create_dir_all(parent).map_err(bad)?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(parent.join("config.lock"))
        .map_err(bad)?;
    lock.lock().map_err(bad)?;
    let mut current = app.config.lock().unwrap();
    let config = current.reload_layers(&app.global_config_file, &app.config_file);
    let global = recovery.scope == Scope::Global;
    let path = if global {
        &app.global_config_file
    } else {
        &app.config_file
    };
    config
        .recover(path, global, &recovery.action)
        .map_err(bad)?;
    let recovered = config.reload_layers(&app.global_config_file, &app.config_file);
    if current.memory != recovered.memory && app.git.load(std::sync::atomic::Ordering::Relaxed) {
        crate::memory::tracking(&app.common, recovered.memory.track_in_git)?;
    }
    *current = recovered;
    *app.terminal_settings.write().unwrap() = current.terminal.clone();
    Ok(Json(view(&app, &current, recovery.scope)?))
}

pub(super) async fn get_config_scopes(State(app): State<Shared>) -> ApiResult<Value> {
    let config = app.reload_config();
    Ok(Json(view(&app, &config, Scope::Project)?))
}

fn patch(document: &mut Value, patch: Patch) -> Result<(), ApiError> {
    if patch.path.is_empty() || patch.path.iter().any(|key| key.starts_with('_')) {
        return Err(bad("invalid configuration path"));
    }
    let mut parent = document;
    for key in &patch.path[..patch.path.len() - 1] {
        if !parent[key].is_object() {
            if patch.remove {
                return Ok(());
            }
            parent[key] = json!({});
        }
        parent = &mut parent[key];
    }
    let key = patch.path.last().unwrap();
    if patch.remove {
        if let Some(parent) = parent.as_object_mut() {
            parent.remove(key);
        }
    } else {
        parent[key] = patch.value;
    }
    Ok(())
}

pub(super) async fn edit_config(
    State(app): State<Shared>,
    body: Result<Json<Edit>, axum::extract::rejection::JsonRejection>,
) -> ApiResult<Value> {
    let Json(edit) = body.map_err(bad)?;
    let parent = app
        .global_config_file
        .parent()
        .ok_or_else(|| bad("global config folder unavailable"))?;
    std::fs::create_dir_all(parent).map_err(anyhow::Error::from)?;
    // All project daemons serialize changes to the same global file.
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(parent.join("config.lock"))
        .map_err(anyhow::Error::from)?;
    lock.lock().map_err(anyhow::Error::from)?;
    let mut current = app.config.lock().unwrap();
    let config = current.reload_layers(&app.global_config_file, &app.config_file);
    if !config.layers.errors.is_empty() {
        return Err(bad(config.layers.errors.join("; ")));
    }
    let mut global = config.layers.global.clone();
    let mut project = config.layers.project.clone();
    let terminal_edit = edit
        .patches
        .iter()
        .any(|patch| patch.path.first().is_some_and(|key| key == "terminal"));
    if terminal_edit && edit.scope == Scope::Global {
        let valid = global
            .get("terminal")
            .and_then(|value| {
                serde_json::from_value::<crate::terminal_colors::TerminalSettings>(value.clone())
                    .ok()
            })
            .is_some_and(|settings| settings.validate().is_ok());
        if !valid {
            let defaults = serde_json::to_value(&config.terminal).map_err(bad)?;
            if !global["terminal"].is_object() {
                global["terminal"] = json!({});
            }
            for (key, value) in defaults.as_object().unwrap() {
                global["terminal"][key] = value.clone();
            }
        }
    }
    let moving = edit.move_profile.is_some();
    if let Some(name) = edit.move_profile {
        if edit.scope != Scope::Project || global["profiles"].get(&name).is_some() {
            return Err(bad("only a project-only profile can be moved to Treadle"));
        }
        let recipe = project["profiles"]
            .as_object_mut()
            .and_then(|profiles| profiles.remove(&name))
            .ok_or_else(|| bad("project profile not found"))?;
        if !global["profiles"].is_object() {
            global["profiles"] = json!({});
        }
        global["profiles"][&name] = recipe;
    }
    for change in edit.patches {
        if change.path.first().is_some_and(|key| key == "memory") && edit.scope != Scope::Project {
            return Err(bad("memory tracking belongs to the project scope"));
        }
        if change.path.first().is_some_and(|key| key == "terminal") && edit.scope != Scope::Global {
            return Err(bad("terminal settings belong to the Treadle scope"));
        }
        patch(
            if edit.scope == Scope::Global {
                &mut global
            } else {
                &mut project
            },
            change,
        )?;
    }
    let native = app.native_profiles.lock().unwrap();
    let mut scoped = Config::from_layers(
        global.clone(),
        if edit.scope == Scope::Global {
            json!({})
        } else {
            project.clone()
        },
    )
    .map_err(bad)?;
    if scoped.repair_review(&native) {
        let document = if edit.scope == Scope::Global {
            &mut global
        } else {
            &mut project
        };
        if !document["review"].is_object() {
            document["review"] = json!({});
        }
        document["review"]["profile"] = json!(scoped.review.profile);
        document["review"]["enabled"] = json!(scoped.review.enabled);
    }
    let mut merged = Config::from_layers(global.clone(), project.clone()).map_err(bad)?;
    let repaired_project = merged.repair_review(&native);
    if repaired_project {
        if !project["review"].is_object() {
            project["review"] = json!({});
        }
        project["review"]["profile"] = json!(merged.review.profile);
        project["review"]["enabled"] = json!(merged.review.enabled);
        merged = Config::from_layers(global.clone(), project.clone()).map_err(bad)?;
    }
    if terminal_edit && let Some(terminal) = global.get("terminal") {
        serde_json::from_value::<crate::terminal_colors::TerminalSettings>(terminal.clone())
            .map_err(bad)?
            .validate()
            .map_err(bad)?;
    }
    merged.validate(&native).map_err(bad)?;
    if edit.scope == Scope::Global || moving {
        Config::from_layers(global.clone(), json!({}))
            .and_then(|config| config.validate(&native))
            .map_err(bad)?;
        Config::write_document_atomic(&global, &app.global_config_file)?;
    }
    if edit.scope == Scope::Project || repaired_project {
        if let Err(error) = Config::write_document_atomic(&project, &app.config_file) {
            if moving || (edit.scope == Scope::Global && repaired_project) {
                Config::write_document_atomic(&config.layers.global, &app.global_config_file)?;
            }
            return Err(error.into());
        }
    }
    if current.memory != merged.memory && app.git.load(std::sync::atomic::Ordering::Relaxed) {
        crate::memory::tracking(&app.common, merged.memory.track_in_git)?;
    }
    *current = merged.reload_layers(&app.global_config_file, &app.config_file);
    *app.terminal_settings.write().unwrap() = merged.terminal.clone();
    Ok(Json(view(&app, &current, edit.scope)?))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn adapter_errors_reach_status_and_settings_and_preserve_the_last_good_scope() {
        for (adapter, reason) in [
            (json!({}), "missing command"),
            (
                json!({"command":"tool","args":["{unknown}"]}),
                "unknown placeholder",
            ),
            (
                json!({"command":"tool","screens":{"trust":["["]}}),
                "bad regex",
            ),
        ] {
            let dir = TestDir::new();
            let mut app = app();
            let inner = Arc::get_mut(&mut app).unwrap();
            inner.global_config_file = dir.0.join("global.json");
            inner.config_file = dir.0.join("project.json");
            std::fs::write(&inner.config_file, r#"{"max_workers":9}"#).unwrap();
            app.reload_config();
            std::fs::write(
                &app.config_file,
                json!({"agents":{"broken":adapter}}).to_string(),
            )
            .unwrap();
            let settings = get_config_scopes(State(app.clone())).await.unwrap().0;
            assert_eq!(settings["max_workers"], 9);
            let issue = &settings["_layers"]["issues"][0];
            assert_eq!(issue["scope"], "project");
            assert_eq!(issue["can_restore"], true);
            assert!(issue["message"].as_str().unwrap().contains(reason));
            let state = super::super::views::get_state(State(app.clone()))
                .await
                .unwrap()
                .0;
            assert_eq!(state.config_errors.len(), 1);
            assert!(state.config_errors[0].contains(reason));
        }
    }

    #[tokio::test]
    async fn global_worktree_folders_are_relative_to_each_project_and_project_paths_can_be_absolute()
     {
        let dir = TestDir::new();
        let mut first = app();
        let mut second = app();
        for (app, name) in [(&mut first, "first"), (&mut second, "second")] {
            let inner = Arc::get_mut(app).unwrap();
            inner.repo = dir.0.join(name);
            inner.config_file = inner.repo.join(".treadle/config.json");
            inner.global_config_file = dir.0.join("global/config.json");
            std::fs::create_dir_all(inner.config_file.parent().unwrap()).unwrap();
        }
        for folder in ["/shared/tasks", "~/tasks", "~", "../tasks"] {
            let edit = serde_json::from_value(json!({"scope":"global","patches":[
                {"path":["worktree_dir"],"value":folder}
            ]}))
            .unwrap();
            let error = edit_config(State(first.clone()), Ok(Json(edit)))
                .await
                .unwrap_err();
            assert_eq!(error.0, StatusCode::BAD_REQUEST);
            assert!(
                error
                    .1
                    .contains("global worktree_dir must be a relative folder")
            );
            assert!(!first.global_config_file.exists());
            assert!(!first.config_file.exists());
        }
        let edit = serde_json::from_value(json!({"scope":"global","patches":[
            {"path":["worktree_dir"],"value":".treadle/custom"}
        ]}))
        .unwrap();
        let _ = edit_config(State(first.clone()), Ok(Json(edit)))
            .await
            .unwrap();
        for app in [&first, &second] {
            let config = app.reload_config();
            assert!(config.layers.errors.is_empty());
            assert_eq!(
                crate::worktrees::root(&app.repo, config.worktree_dir.as_deref(), None).unwrap(),
                app.repo.join(".treadle/custom")
            );
        }
        for folder in ["/project/tasks", "~/project-tasks"] {
            let edit = serde_json::from_value(json!({"scope":"project","patches":[
                {"path":["worktree_dir"],"value":folder}
            ]}))
            .unwrap();
            let result = edit_config(State(second.clone()), Ok(Json(edit)))
                .await
                .unwrap()
                .0;
            assert_eq!(result["worktree_dir"], folder);
            assert_eq!(second.reload_config().worktree_dir.as_deref(), Some(folder));
            assert_eq!(
                first.reload_config().worktree_dir.as_deref(),
                Some(".treadle/custom")
            );
        }
        let edit = serde_json::from_value(json!({"scope":"project","patches":[
            {"path":["worktree_dir"],"remove":true}
        ]}))
        .unwrap();
        let _ = edit_config(State(second.clone()), Ok(Json(edit)))
            .await
            .unwrap();
        assert_eq!(
            second.reload_config().worktree_dir.as_deref(),
            Some(".treadle/custom")
        );
    }

    #[tokio::test]
    async fn invalid_global_worktree_folder_is_ignored_and_reported_in_config_scopes() {
        let dir = TestDir::new();
        let mut app = app();
        let inner = Arc::get_mut(&mut app).unwrap();
        inner.global_config_file = dir.0.join("global.json");
        inner.config_file = dir.0.join("project.json");
        let invalid = r#"{"worktree_dir":"/shared/tasks"}"#;
        std::fs::write(&inner.global_config_file, invalid).unwrap();
        std::fs::write(&inner.config_file, r#"{"max_workers":9}"#).unwrap();
        let value = get_config_scopes(State(app.clone())).await.unwrap().0;
        assert!(value.get("worktree_dir").is_none());
        assert_eq!(value["max_workers"], 9);
        let issue = &value["_layers"]["issues"][0];
        assert_eq!(issue["scope"], "global");
        assert_eq!(issue["path"], app.global_config_file.to_str().unwrap());
        assert!(
            issue["message"]
                .as_str()
                .unwrap()
                .contains("relative folder")
        );
        assert_eq!(issue["can_restore"], false);
        assert_eq!(value["_layers"]["errors"].as_array().unwrap().len(), 1);
        assert_eq!(
            std::fs::read_to_string(&app.global_config_file).unwrap(),
            invalid
        );
        std::fs::write(&app.config_file, r#"{"worktree_dir":"/project/tasks"}"#).unwrap();
        let value = get_config_scopes(State(app.clone())).await.unwrap().0;
        assert_eq!(value["worktree_dir"], "/project/tasks");
        assert_eq!(value["_layers"]["issues"][0]["scope"], "global");
    }

    #[tokio::test]
    async fn global_edits_reach_another_daemons_next_tick_and_dispatch_with_project_overrides() {
        use super::super::dispatch::{Dispatch, dispatch};
        use super::super::monitor::ticker;
        use super::super::test_support::{task, test_terminal};
        use axum::extract::Path as UrlPath;
        use std::sync::atomic::Ordering;
        use std::time::Duration;

        let dir = TestDir::new();
        let mut first = app();
        let mut second = app();
        for (app, name) in [(&mut first, "first"), (&mut second, "second")] {
            let inner = Arc::get_mut(app).unwrap();
            inner.repo = dir.0.join(name);
            inner.dot = inner.repo.join(".treadle");
            inner.config_file = inner.dot.join("config.json");
            inner.state_file = inner.dot.join("state.json");
            inner.global_config_file = dir.0.join("global/config.json");
            std::fs::create_dir_all(&inner.dot).unwrap();
            std::fs::write(
                &inner.config_file,
                json!({"agents":{"claude":{"command":std::env::current_exe().unwrap()}}})
                    .to_string(),
            )
            .unwrap();
            inner.reload_config();
        }
        let term = test_terminal().await;
        let pid = term.pid().unwrap();
        second.store.lock().unwrap().tasks.extend([
            crate::model::TaskRecord {
                agent: Some(crate::model::Agent::Claude),
                ..task()
            },
            crate::model::TaskRecord {
                id: "t2".into(),
                ..task()
            },
        ]);
        second
            .terms
            .lock()
            .unwrap()
            .insert("t1".into(), term.clone());
        let monitor = tokio::spawn(ticker(second.clone()));
        let edit = serde_json::from_value(json!({"scope":"global","patches":[
            {"path":["max_workers"],"value":1},
            {"path":["stuck_after_min"],"value":3},
            {"path":["hibernate"],"value":"off"},
            {"path":["restore_limit"],"value":2},
            {"path":["notify","done"],"value":true},
            {"path":["review","enabled"],"value":true},
            {"path":["review","profile"],"value":"claude"},
            {"path":["review","close_after_verdict"],"value":true},
            {"path":["worktree_dir"],"value":".treadle/custom"},
            {"path":["worktree_setup"],"value":"echo setup"},
            {"path":["worktree_setup_timeout"],"value":30},
            {"path":["settle_cleanup"],"value":"keep"},
            {"path":["allow_yolo"],"value":true},
            {"path":["profiles","shared"],"value":{"agent":"codex","model":"shared-model"}},
            {"path":["disabled_profiles"],"value":["codex"]}
        ]}))
        .unwrap();
        let _ = edit_config(State(first.clone()), Ok(Json(edit)))
            .await
            .unwrap();
        crate::test_wait::timeout(async {
            while second.config.lock().unwrap().max_workers != 1 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the other daemon reloads on its next monitor tick");
        {
            let config = second.config.lock().unwrap();
            assert!(config.notify.done);
            assert!(config.review.enabled && config.review.close_after_verdict);
            assert_eq!(config.review.profile.as_deref(), Some("claude"));
            assert_eq!(config.worktree_dir.as_deref(), Some(".treadle/custom"));
            assert_eq!(config.worktree_setup.as_deref(), Some("echo setup"));
            assert_eq!(config.worktree_setup_timeout, 30);
            assert_eq!(config.settle_cleanup, crate::config::SettleCleanup::Keep);
            assert_eq!(config.hibernate, crate::config::Hibernate::Off);
            assert_eq!(config.restore_limit, 2);
            assert!(config.allow_yolo);
            assert_eq!(
                config.profiles["shared"].model.as_deref(),
                Some("shared-model")
            );
            assert_eq!(config.disabled_profiles, ["codex"]);
        }
        let Json(queued) = dispatch(
            State(second.clone()),
            UrlPath("t2".into()),
            Json(Dispatch {
                queued_only: false,
                force: false,
                owns: None,
                shares: None,
                fresh: false,
                skip_setup: false,
                agent: Some(crate::model::Agent::Claude),
                profile: None,
                args: vec![],
                workspace: None,
                sender: None,
            }),
        )
        .await
        .unwrap();
        assert_eq!(queued.status, crate::model::TaskStatus::Starting);
        assert_eq!(
            queued.starting_reason.as_deref(),
            Some("Waiting for a slot")
        );
        assert!(second.task("t2").unwrap().run.queued_dispatch.is_some());
        assert!(second.term("t2").is_none());
        assert_eq!(term.pid(), Some(pid));
        assert!(!term.paused());
        let _ = super::super::lifecycle::kill(State(second.clone()), UrlPath("t2".into()))
            .await
            .unwrap();

        let edit = serde_json::from_value(json!({"patches":[
            {"path":["max_workers"],"value":7},
            {"path":["notify","done"],"value":false}
        ]}))
        .unwrap();
        let _ = edit_config(State(second.clone()), Ok(Json(edit)))
            .await
            .unwrap();
        let project = std::fs::read(&second.config_file).unwrap();
        let edit = serde_json::from_value(json!({"scope":"global","patches":[
            {"path":["max_workers"],"value":2},
            {"path":["notify","done"],"value":true},
            {"path":["stuck_after_min"],"value":4}
        ]}))
        .unwrap();
        let _ = edit_config(State(first.clone()), Ok(Json(edit)))
            .await
            .unwrap();
        crate::test_wait::timeout(async {
            while second.config.lock().unwrap().stuck_after_min != 4 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("inherited keys reload even when other keys are overridden");
        let value = get_config_scopes(State(second.clone())).await.unwrap().0;
        assert_eq!(value["max_workers"], 7);
        assert_eq!(value["notify"]["done"], false);
        assert_eq!(value["_layers"]["global_effective"]["max_workers"], 2);
        assert_eq!(value["_layers"]["global_effective"]["notify"]["done"], true);
        assert_eq!(std::fs::read(&second.config_file).unwrap(), project);
        assert_eq!(term.pid(), Some(pid));
        second.shutting_down.store(true, Ordering::Relaxed);
        monitor.await.unwrap();
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn removing_a_global_profile_repairs_the_projects_reviewer() {
        let dir = TestDir::new();
        let mut app = app();
        let inner = std::sync::Arc::get_mut(&mut app).unwrap();
        inner.global_config_file = dir.0.join("global/config.json");
        inner.config_file = dir.0.join("project.json");
        std::fs::create_dir_all(inner.global_config_file.parent().unwrap()).unwrap();
        std::fs::write(
            &inner.global_config_file,
            r#"{"profiles":{"global-review":{"agent":"claude"}}}"#,
        )
        .unwrap();
        std::fs::write(
            &inner.config_file,
            r#"{"review":{"enabled":true,"profile":"global-review"}}"#,
        )
        .unwrap();
        let edit = serde_json::from_value(json!({"scope":"global","patches":[{"path":["profiles","global-review"],"remove":true}]})).unwrap();
        let response = edit_config(State(app.clone()), Ok(Json(edit)))
            .await
            .unwrap()
            .0;
        assert_eq!(
            response["_layers"]["project"]["review"]["profile"],
            "claude"
        );
        assert_eq!(
            app.config.lock().unwrap().review.profile.as_deref(),
            Some("claude")
        );
    }

    #[tokio::test]
    async fn ui_edits_preserve_hand_ordered_global_and_project_files_and_recovery_backs_up() {
        let dir = TestDir::new();
        let mut app = app();
        let inner = std::sync::Arc::get_mut(&mut app).unwrap();
        inner.global_config_file = dir.0.join("global/config.json");
        inner.config_file = dir.0.join("config.json");
        std::fs::create_dir_all(inner.global_config_file.parent().unwrap()).unwrap();
        let text =
            "{\n  \"stuck_after_min\" : 7,\n  \"max_workers\" : 6,\n  \"restore_limit\" : 3\n}\n";
        for (scope, path) in [
            ("global", app.global_config_file.clone()),
            ("project", app.config_file.clone()),
        ] {
            std::fs::write(&path, text).unwrap();
            let edit = serde_json::from_value(
                json!({"scope":scope,"patches":[{"path":["max_workers"],"value":8}]}),
            )
            .unwrap();
            let _ = edit_config(State(app.clone()), Ok(Json(edit)))
                .await
                .unwrap();
            let good = text.replace(": 6", ": 8");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), good);
            std::fs::write(&path, "{\n broken").unwrap();
            let value = get_config_scopes(State(app.clone())).await.unwrap().0;
            assert!(!value["_layers"]["issues"].as_array().unwrap().is_empty());
            let request =
                serde_json::from_value(json!({"scope":scope,"action":"restore"})).unwrap();
            let result = recover_config(State(app.clone()), Json(request))
                .await
                .unwrap()
                .0;
            assert!(result["_layers"]["errors"].as_array().unwrap().is_empty());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), good);
            assert!(
                std::fs::read_dir(path.parent().unwrap())
                    .unwrap()
                    .any(|entry| entry
                        .unwrap()
                        .file_name()
                        .to_string_lossy()
                        .starts_with("config.json.broken-"))
            );
        }
    }

    #[tokio::test]
    async fn review_toggle_and_profile_removal_repair_the_saved_reference() {
        let dir = TestDir::new();
        let mut app = app();
        let inner = std::sync::Arc::get_mut(&mut app).unwrap();
        inner.global_config_file = dir.0.join("global/config.json");
        inner.config_file = dir.0.join("config.json");
        std::fs::write(
            &inner.config_file,
            r#"{"profiles":{"claude":{"agent":"claude"},"code-review":{"agent":"codex"}}}"#,
        )
        .unwrap();
        for (change, selected) in [
            (
                json!({"path":["review","enabled"],"value":true}),
                "code-review",
            ),
            (
                json!({"path":["profiles","code-review"],"remove":true}),
                "claude",
            ),
        ] {
            let edit = serde_json::from_value(json!({"patches":[change]})).unwrap();
            let response = edit_config(State(app.clone()), Ok(Json(edit)))
                .await
                .unwrap()
                .0;
            assert_eq!(response["review"]["profile"], selected);
            assert_eq!(response["review"]["enabled"], true);
            let saved: Value =
                serde_json::from_slice(&std::fs::read(&app.config_file).unwrap()).unwrap();
            assert_eq!(saved["review"]["profile"], selected);
        }
    }

    #[tokio::test]
    async fn terminal_edits_reset_reload_and_repair_preserve_unknown_keys() {
        let dir = TestDir::new();
        let mut app = app();
        let inner = Arc::get_mut(&mut app).unwrap();
        inner.global_config_file = dir.0.join("global.json");
        inner.config_file = dir.0.join("project.json");
        std::fs::write(
            &inner.global_config_file,
            r#"{"terminal":{"future_terminal":true}}"#,
        )
        .unwrap();
        async fn edit(app: &Shared, scope: &str, patch: Value) -> Result<Json<Value>, ApiError> {
            edit_config(
                State(app.clone()),
                Ok(Json(
                    serde_json::from_value(json!({"scope":scope,"patches":[patch]})).unwrap(),
                )),
            )
            .await
        }
        let result = edit(
            &app,
            "global",
            json!({"path":["terminal","background"],"value":"#112233"}),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(result["terminal"]["background"], 0x112233);
        let mut terminal = crate::terminal_screen::new(24, 80, 0);
        crate::terminal_screen::configure(&mut terminal, &app.terminal_settings.read().unwrap());
        terminal.vt_write(b"\x1b]11;?\x07");
        assert_eq!(
            crate::terminal_screen::replies(&mut terminal),
            b"\x1b]11;rgb:1111/2222/3333\x07"
        );
        assert!(
            edit(
                &app,
                "project",
                json!({"path":["terminal","background"],"value":0})
            )
            .await
            .is_err()
        );
        let before = std::fs::read(&app.global_config_file).unwrap();
        assert!(
            edit(
                &app,
                "global",
                json!({"path":["terminal","font_size"],"value":0})
            )
            .await
            .is_err()
        );
        assert_eq!(std::fs::read(&app.global_config_file).unwrap(), before);
        let result = edit(
            &app,
            "global",
            json!({"path":["terminal","background"],"remove":true}),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(
            result["terminal"]["background"],
            crate::terminal_colors::DEFAULT_BACKGROUND
        );
        assert_eq!(result["terminal"]["future_terminal"], true);
        std::fs::write(
            &app.global_config_file,
            r#"{"terminal":{"font_size":0,"future_terminal":true}}"#,
        )
        .unwrap();
        let result = edit(
            &app,
            "global",
            json!({"path":["terminal","background"],"value":0x123456}),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(result["terminal"]["background"], 0x123456);
        assert_eq!(result["terminal"]["font_size"], 13);
        assert_eq!(result["terminal"]["future_terminal"], true);
    }
    use super::super::test_support::{TestDir, app};
    use super::*;
    use std::sync::Arc;

    #[tokio::test]
    async fn collisions_scoped_edits_validate_reset_and_preserve_unrelated_values() {
        let dir = TestDir::new();
        let mut app = app();
        let inner = Arc::get_mut(&mut app).unwrap();
        inner.global_config_file = dir.0.join("global/config.json");
        inner.config_file = dir.0.join("project.json");
        std::fs::write(&inner.config_file, r#"{"notify":{"done":true}}"#).unwrap();
        async fn edit(app: &Shared, scope: &str, patches: Value) -> Result<Value, ApiError> {
            edit_config(
                State(app.clone()),
                Ok(Json(
                    serde_json::from_value(json!({
                        "scope":scope,"patches":patches
                    }))
                    .unwrap(),
                )),
            )
            .await
            .map(|value| value.0)
        }
        let result = edit(
            &app,
            "global",
            json!([
                {"path":["collisions","mode"],"value":"off"},
                {"path":["collisions","ignore"],"value":["generated/**"]}
            ]),
        )
        .await
        .unwrap();
        assert_eq!(result["collisions"]["mode"], "off");
        let result = edit(
            &app,
            "project",
            json!([
                {"path":["collisions","mode"],"value":"show"},
                {"path":["collisions","ignore"],"value":[]}
            ]),
        )
        .await
        .unwrap();
        assert_eq!(result["collisions"], json!({"mode":"show","ignore":[]}));
        assert_eq!(result["_layers"]["global"]["collisions"]["mode"], "off");
        assert_eq!(result["notify"]["done"], true);
        edit(
            &app,
            "global",
            json!([
                {"path":["collisions","mode"],"value":"show"}
            ]),
        )
        .await
        .unwrap();
        assert_eq!(
            app.reload_config().collisions.mode,
            crate::collisions::Mode::Show
        );
        let before = std::fs::read(&app.config_file).unwrap();
        for change in [
            json!({"path":["collisions","mode"],"value":"tell"}),
            json!({"path":["collisions","mode"],"value":"auto"}),
            json!({"path":["collisions","ignore"],"value":["src/["]}),
            json!({"path":["collisions","sensitivity"],"value":"hunk"}),
        ] {
            let error = edit(&app, "project", json!([change])).await.unwrap_err();
            assert_eq!(error.0, StatusCode::BAD_REQUEST);
            assert_eq!(std::fs::read(&app.config_file).unwrap(), before);
        }
        let result = edit(
            &app,
            "project",
            json!([
                {"path":["collisions","mode"],"remove":true},
                {"path":["collisions","ignore"],"remove":true}
            ]),
        )
        .await
        .unwrap();
        assert_eq!(
            result["collisions"],
            json!({"mode":"show","ignore":["generated/**"]})
        );
        assert_eq!(
            result["_layers"]["project"],
            json!({"collisions":{},"notify":{"done":true}})
        );
        let result = edit(
            &app,
            "global",
            json!([
                {"path":["collisions"],"remove":true}
            ]),
        )
        .await
        .unwrap();
        assert_eq!(
            result["collisions"],
            serde_json::to_value(crate::collisions::Config::default()).unwrap()
        );
        assert_eq!(
            app.reload_config().collisions,
            crate::collisions::Config::default()
        );
    }

    #[tokio::test]
    async fn scoped_edits_reset_and_move_preserve_sparse_overrides() {
        let dir = TestDir::new();
        let mut app = app();
        let inner = Arc::get_mut(&mut app).unwrap();
        inner.global_config_file = dir.0.join("global/config.json");
        inner.config_file = dir.0.join("project.json");
        std::fs::write(
            &inner.config_file,
            r#"{"profiles":{"local":{"agent":"claude"}}}"#,
        )
        .unwrap();
        async fn edit(app: &Shared, value: Value) -> Value {
            edit_config(
                State(app.clone()),
                Ok(Json(serde_json::from_value(value).unwrap())),
            )
            .await
            .unwrap_or_else(|error| panic!("{}", error.1))
            .0
        }
        edit(&app, json!({"scope":"global","patches":[
            {"path":["profiles","shared"],"value":{"agent":"codex","model":"global","args":["--search"]}}
        ]})).await;
        let result = edit(
            &app,
            json!({"patches":[{"path":["profiles","shared","model"],"value":"local"}]}),
        )
        .await;
        assert_eq!(result["profiles"]["shared"]["args"], json!(["--search"]));
        let project: Value =
            serde_json::from_slice(&std::fs::read(&app.config_file).unwrap()).unwrap();
        assert_eq!(project["profiles"]["shared"], json!({"model":"local"}));
        let result = edit(
            &app,
            json!({"patches":[{"path":["profiles","shared","model"],"remove":true}]}),
        )
        .await;
        assert_eq!(result["profiles"]["shared"]["model"], "global");
        edit(
            &app,
            json!({"patches":[{"path":["profiles","shared"],"remove":true}]}),
        )
        .await;
        let result = edit(&app, json!({"move_profile":"local"})).await;
        assert!(
            result["_layers"]["project"]["profiles"]
                .get("local")
                .is_none()
        );
        assert_eq!(
            result["_layers"]["global"]["profiles"]["local"]["agent"],
            "claude"
        );
    }
}

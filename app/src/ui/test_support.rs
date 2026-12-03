use crate::daemon::{self, Module, State, TaskInfo};

pub(super) fn module(id: &str, parent: Option<&str>) -> Module {
    Module {
        id: id.into(),
        title: id.into(),
        parent: parent.map(str::to_owned),
        ..Default::default()
    }
}

pub(super) fn task(id: &str, module: &str) -> TaskInfo {
    TaskInfo {
        id: id.into(),
        module: module.into(),
        ..Default::default()
    }
}

pub(super) fn state(modules: Vec<Module>, tasks: Vec<TaskInfo>) -> State {
    State {
        archive_bad_rows: 0,
        board_write_error: None,
        update: None,
        checks: Default::default(),
        agents: agents(),
        memory: Vec::new(),
        run_command: None,
        open_files: vec![],
        permission_required_at: 0,
        cua_captures: vec![],
        cua_points: vec![],
        build_id: Some(crate::build_id::BUILD_ID.into()),
        server_busy_agents: None,
        git: true,
        has_commits: true,
        disk_free_bytes: None,
        repo: "/repo".into(),
        name: "Goal".into(),
        root: task("root", ""),
        modules,
        tasks,
    }
}

pub(crate) fn agents() -> Vec<daemon::AgentChoice> {
    ["claude", "codex", "smith", "grok", "pi", "custom", "shell"]
        .into_iter()
        .map(|name| daemon::AgentChoice {
            name: name.into(),
            label: if name == "custom" {
                "custom"
            } else {
                crate::workspaces::identity(Some(name)).name
            }
            .into(),
            installed: true,
        })
        .collect()
}

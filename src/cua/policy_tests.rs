use super::*;

fn action(value: Value) -> Action {
    serde_json::from_value(value).unwrap()
}
fn target(pid: u32) -> Window {
    Window {
        id: 42,
        pid,
        app: "Fixture".into(),
        title: "Test".into(),
        x: 0.,
        y: 0.,
        width: 100.,
        height: 100.,
        frontmost: false,
        onscreen: true,
    }
}
fn launch(service: &Service, task: &str) -> Window {
    let mut command = Command::new("/bin/sleep");
    command.arg("120");
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let child = command.spawn().unwrap();
    let window = target(child.id());
    service
        .children
        .lock()
        .unwrap()
        .entry(task.into())
        .or_default()
        .push(Process(child));
    window
}
fn assert_refused(service: &Service, task: &str, action: &Action, window: &Window, code: &str) {
    let error = service
        .authorize(task, action, window)
        .err()
        .expect("input was allowed");
    let value = error_value(&error);
    assert_eq!(value["code"], code);
    assert_eq!(value["retry"], "safe");
    assert_eq!(value["changes"]["ax"]["available"], false);
}

#[test]
fn every_input_requires_this_tasks_live_launch_even_with_force_or_selected_target() {
    let service = Service::default();
    let owned = launch(&service, "t1");
    let other = launch(&service, "t2");
    service
        .targets
        .lock()
        .unwrap()
        .insert("t1".into(), other.id);
    for action in [
        json!({"action":"click","x":1,"y":2}),
        json!({"action":"type","text":"hello"}),
        json!({"action":"key","combo":"enter"}),
        json!({"action":"key","combo":"cmd+q","force":true}),
        json!({"action":"scroll","x":1,"y":2,"dx":0,"dy":3}),
        json!({"action":"drag","x1":1,"y1":2,"x2":3,"y2":4}),
    ]
    .map(action)
    {
        drop(service.authorize("t1", &action, &owned).unwrap());
        assert_refused(&service, "t1", &action, &other, "input_not_task_launched");
        assert_refused(&service, "t3", &action, &owned, "input_not_task_launched");
        assert_refused(
            &service,
            "t1",
            &action,
            &target(std::process::id()),
            "input_not_task_launched",
        );
    }
    let key = action(json!({"action":"key","combo":"enter"}));
    {
        let mut children = service.children.lock().unwrap();
        let child = &mut children.get_mut("t1").unwrap()[0].0;
        child.kill().unwrap();
        child.wait().unwrap();
    }
    assert_refused(&service, "t1", &key, &owned, "input_not_task_launched");
}

#[test]
fn shortcut_policy_normalizes_modifiers_and_force_never_grants_ownership() {
    let service = Service::default();
    let owned = launch(&service, "t1");
    for combo in [
        "cmd+q",
        "command+Q",
        "super+shift+q",
        "shift+cmd+q",
        "ctrl+cmd+q",
        "cmd+shift+alt+q",
        "cmd+opt+esc",
        "option+command+escape",
        "alt+super+esc",
    ] {
        let key = action(json!({"action":"key","combo":combo}));
        key.validate().unwrap();
        assert_refused(&service, "t1", &key, &owned, "shortcut_requires_force");
        let forced = action(json!({"action":"key","combo":combo,"force":true}));
        drop(service.authorize("t1", &forced, &owned).unwrap());
        assert_refused(&service, "t2", &forced, &owned, "input_not_task_launched");
    }
    for combo in ["cmd+w", "cmd+,", "ctrl+q", "q", "opt+esc"] {
        drop(
            service
                .authorize("t1", &action(json!({"action":"key","combo":combo})), &owned)
                .unwrap(),
        );
    }
}

#[test]
fn force_is_available_in_cli_and_http_but_not_on_other_actions() {
    use clap::Parser;
    #[derive(Parser)]
    struct Args {
        #[command(subcommand)]
        action: Action,
    }
    let args =
        Args::try_parse_from(["cua", "key", "cmd+opt+esc", "--force", "--pid", "42"]).unwrap();
    assert!(matches!(args.action, Action::Key { force: true, .. }));
    assert!(Args::try_parse_from(["cua", "click", "1", "2", "--force"]).is_err());
    assert!(
        serde_json::from_value::<Action>(json!({"action":"click","x":1,"y":2,"force":true}))
            .is_err()
    );
}

//! Native menus and the key bindings shared with window commands.

use gpui_kit::{base::input, *};

use crate::{ui, workbench};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

actions!(
    app_menu,
    [
        About,
        Hide,
        HideOthers,
        ShowAll,
        Quit,
        NewWorkspace,
        CloseProject,
        ToggleProjects,
        ToggleSpecs,
        ToggleChanges,
        ToggleSessions,
        NextNeedingYou,
        GoToWorkspace,
        FullScreen,
        Minimize,
        Zoom,
        BringAllToFront,
        ShowDaemonLog,
    ]
);

pub const ABOUT_NAME: &str = "Treadle";
pub const ABOUT_VERSION: &str = crate::build_id::BUILD_ID;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MenuContext {
    pub project: bool,
    pub git: bool,
    pub new_shell: bool,
    pub close_tab: bool,
    pub log: bool,
    pub projects_open: bool,
    pub specs_open: bool,
    pub changes_open: bool,
    pub sessions_open: bool,
}
impl Global for MenuContext {}

pub fn daemon_log(repo: &Path) -> Option<PathBuf> {
    let path = repo.join(".treadle/daemon.log");
    path.is_file().then_some(path)
}

const DAEMON_LOG_CACHE_TTL: Duration = Duration::from_secs(2);
static DAEMON_LOG_CACHE: OnceLock<Mutex<HashMap<PathBuf, (bool, Instant)>>> = OnceLock::new();

pub fn has_daemon_log_cached(repo: &Path) -> bool {
    has_daemon_log_cached_at(repo, Instant::now(), DAEMON_LOG_CACHE_TTL)
}

fn has_daemon_log_cached_at(repo: &Path, now: Instant, ttl: Duration) -> bool {
    let cache = DAEMON_LOG_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&(exists, checked_at)) = guard.get(repo)
        && now.saturating_duration_since(checked_at) < ttl
    {
        return exists;
    }
    let exists = daemon_log(repo).is_some();
    if guard.len() >= 64 && !guard.contains_key(repo) {
        guard.clear();
    }
    guard.insert(repo.to_path_buf(), (exists, now));
    exists
}

pub fn bindings() -> Vec<KeyBinding> {
    let mut keys = gpui_cn::terminal::default_key_bindings();
    keys.extend([
        KeyBinding::new("cmd-,", workbench::OpenSettings, None),
        KeyBinding::new("cmd-o", ui::OpenProject, None),
        KeyBinding::new("cmd-n", NewWorkspace, None),
        KeyBinding::new("cmd-shift-u", NextNeedingYou, None),
        KeyBinding::new("cmd-p", GoToWorkspace, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("ctrl-cmd-f", FullScreen, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("cmd-w", workbench::CloseSettings, Some("TreadleSettings")),
        KeyBinding::new("escape", workbench::EscapeSettings, Some("TreadleSettings")),
        KeyBinding::new("cmd-z", input::Undo, Some("Input")),
        KeyBinding::new("shift-cmd-z", input::Redo, Some("Input")),
        KeyBinding::new("cmd-x", input::Cut, Some("Input")),
        KeyBinding::new("cmd-c", input::Copy, Some("Input")),
        KeyBinding::new("cmd-v", input::Paste, Some("Input")),
        KeyBinding::new("cmd-a", input::SelectAll, Some("Input")),
    ]);
    for context in ["TreadleWorkbench", "Terminal"] {
        keys.extend([
            KeyBinding::new("cmd-t", ui::NewShell, Some(context)),
            KeyBinding::new("cmd-w", ui::CloseTab, Some(context)),
            KeyBinding::new("cmd-d", ui::SplitRight, Some(context)),
            KeyBinding::new("cmd-shift-d", ui::SplitDown, Some(context)),
            KeyBinding::new("cmd-alt-left", ui::PaneLeft, Some(context)),
            KeyBinding::new("cmd-alt-right", ui::PaneRight, Some(context)),
            KeyBinding::new("cmd-alt-up", ui::PaneUp, Some(context)),
            KeyBinding::new("cmd-alt-down", ui::PaneDown, Some(context)),
            KeyBinding::new("cmd-shift-[", ui::PreviousTab, Some(context)),
            KeyBinding::new("cmd-shift-]", ui::NextTab, Some(context)),
        ]);
    }
    keys
}

pub fn menus(state: MenuContext) -> Vec<Menu> {
    vec![
        Menu::new("Treadle").items([
            MenuItem::action("About Treadle", About),
            MenuItem::separator(),
            MenuItem::action("Settings…", workbench::OpenSettings).disabled(!state.project),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("Hide Treadle", Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action("Quit Treadle", Quit),
        ]),
        Menu::new("File").items([
            MenuItem::action("Open Project…", ui::OpenProject),
            MenuItem::action("New Workspace…", NewWorkspace).disabled(!state.project || !state.git),
            MenuItem::action("New Shell", ui::NewShell).disabled(!state.new_shell),
            MenuItem::separator(),
            MenuItem::action("Close Tab", ui::CloseTab).disabled(!state.close_tab),
            MenuItem::action("Close Project", CloseProject).disabled(!state.project),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", input::Undo, OsAction::Undo),
            MenuItem::os_action("Redo", input::Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", input::Cut, OsAction::Cut),
            MenuItem::os_action("Copy", input::Copy, OsAction::Copy),
            MenuItem::os_action("Paste", input::Paste, OsAction::Paste),
            MenuItem::os_action("Select All", input::SelectAll, OsAction::SelectAll),
        ]),
        Menu::new("View").items([
            MenuItem::action("Projects", ToggleProjects).checked(state.projects_open),
            MenuItem::action("Specs", ToggleSpecs)
                .checked(state.specs_open)
                .disabled(!state.project),
            MenuItem::action("Changes", ToggleChanges)
                .checked(state.changes_open)
                .disabled(!state.project),
            MenuItem::action("Sessions", ToggleSessions).checked(state.sessions_open),
            MenuItem::action("Next Needing You", NextNeedingYou),
            MenuItem::action("Go to Workspace…", GoToWorkspace),
            MenuItem::separator(),
            MenuItem::action("Enter Full Screen", FullScreen),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Zoom", Zoom),
            MenuItem::separator(),
            MenuItem::action("Bring All to Front", BringAllToFront),
        ]),
        Menu::new("Help")
            .items([MenuItem::action("Show Daemon Log", ShowDaemonLog).disabled(!state.log)]),
    ]
}

pub fn refresh(state: MenuContext, cx: &mut App) {
    if cx.has_global::<MenuContext>() && *cx.global::<MenuContext>() != state {
        cx.set_global(state);
        cx.set_menus(menus(state));
        configure_native_menus();
    }
}

pub fn init(cx: &mut App) {
    cx.bind_keys(bindings());
    cx.set_global(MenuContext::default());
    cx.on_action(|_: &About, cx| cx.defer(|_| about()));
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());

    cx.on_action(|_: &FullScreen, cx| active_window(cx, |window| window.toggle_fullscreen()));
    cx.on_action(|_: &Minimize, cx| active_window(cx, |window| window.minimize_window()));
    cx.on_action(|_: &Zoom, cx| active_window(cx, |window| window.zoom_window()));
    cx.on_action(|_: &BringAllToFront, cx| {
        let active = cx.active_window();
        let windows = cx.windows();
        cx.defer(move |cx| {
            for handle in windows {
                let _ = handle.update(cx, |_, window, _| window.activate_window());
            }
            if let Some(active) = active {
                let _ = active.update(cx, |_, window, _| window.activate_window());
            }
        });
    });
    cx.set_menus(menus(MenuContext::default()));
    configure_native_menus();
}

fn uses_project_validation(menu: &str) -> bool {
    matches!(menu, "Treadle" | "File" | "View" | "Help")
}

#[cfg(target_os = "macos")]
fn configure_native_menus() {
    use objc2::{MainThreadMarker, class, msg_send, rc::Retained, runtime::AnyObject};
    use objc2_foundation::{NSString, ns_string};
    let _main = MainThreadMarker::new().expect("menus must update on the main thread");
    // GPUI 0.3.9's automatic validation only checks for a handler and can
    // re-enable an explicitly disabled project command. Edit keeps native validation.
    // SAFETY: AppKit menu objects are accessed on the main thread at valid indices.
    unsafe {
        let app: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
        let Some(menu): Option<Retained<AnyObject>> = msg_send![&*app, mainMenu] else {
            return;
        };
        let count: isize = msg_send![&*menu, numberOfItems];
        for index in 0..count {
            let item: Retained<AnyObject> = msg_send![&*menu, itemAtIndex: index];
            let Some(submenu): Option<Retained<AnyObject>> = msg_send![&*item, submenu] else {
                continue;
            };
            let title: Retained<NSString> = msg_send![&*submenu, title];
            if uses_project_validation(&title.to_string()) {
                let _: () = msg_send![&*submenu, setAutoenablesItems: false];
            }
            if title.to_string() == "Treadle" {
                let services: Option<Retained<AnyObject>> =
                    msg_send![&*submenu, itemWithTitle: ns_string!("Services")];
                if let Some(services) = services {
                    let services_menu: Option<Retained<AnyObject>> = msg_send![&*services, submenu];
                    if let Some(services_menu) = services_menu {
                        // The backend registers the item; AppKit requires its NSMenu.
                        let _: () = msg_send![&*app, setServicesMenu: &*services_menu];
                    }
                }
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn configure_native_menus() {}

fn active_window(cx: &mut App, action: impl FnOnce(&Window) + 'static) {
    let handle = cx.active_window();
    cx.defer(move |cx| {
        if let Some(handle) = handle {
            let _ = handle.update(cx, |_, window, _| action(window));
        }
    });
}

/// The native Edit menu uses input actions; terminals keep their own input pipeline.
pub fn terminal_edits(element: Div) -> Div {
    element
        .on_action(|action: &input::Copy, window, cx| {
            window.dispatch_action(terminal_edit_action(action).unwrap(), cx);
        })
        .on_action(|action: &input::Paste, window, cx| {
            window.dispatch_action(terminal_edit_action(action).unwrap(), cx);
        })
        .on_action(|action: &input::SelectAll, window, cx| {
            window.dispatch_action(terminal_edit_action(action).unwrap(), cx);
        })
}

fn terminal_edit_action(action: &dyn Action) -> Option<Box<dyn Action>> {
    use gpui_cn::terminal::actions as terminal;
    if action.partial_eq(&input::Copy) {
        Some(Box::new(terminal::Copy))
    } else if action.partial_eq(&input::Paste) {
        Some(Box::new(terminal::Paste))
    } else if action.partial_eq(&input::SelectAll) {
        Some(Box::new(terminal::SelectAll))
    } else {
        None
    }
}

#[cfg(target_os = "macos")]
fn about() {
    use objc2::{MainThreadMarker, class, msg_send, rc::Retained, runtime::AnyObject};
    use objc2_foundation::{NSDictionary, NSString, ns_string};
    let _main = MainThreadMarker::new().expect("About panel must run on the main thread");
    let name = NSString::from_str(ABOUT_NAME);
    let version = NSString::from_str(ABOUT_VERSION);
    let options = NSDictionary::from_slices(
        &[
            ns_string!("ApplicationName"),
            ns_string!("ApplicationVersion"),
            ns_string!("Version"),
        ],
        &[&*name, &*version, ns_string!("")],
    );
    // AppKit supplies the existing bundle icon when ApplicationIcon is omitted.
    // SAFETY: NSApplication runs on the main thread; the options contain NSString values.
    unsafe {
        let app: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![&*app, orderFrontStandardAboutPanelWithOptions: &*options];
    }
}

#[cfg(not(target_os = "macos"))]
fn about() {
    eprintln!("{ABOUT_NAME} {ABOUT_VERSION}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{daemon::TaskInfo, workspaces::agent_close_warning};
    use core::prelude::v1::test;

    fn labels(menu: &Menu) -> Vec<&str> {
        menu.items
            .iter()
            .map(|item| match item {
                MenuItem::Separator => "—",
                MenuItem::SystemMenu(menu) => menu.name.as_ref(),
                MenuItem::Submenu(menu) => menu.name.as_ref(),
                MenuItem::Action { name, .. } => name.as_ref(),
            })
            .collect()
    }

    fn find<'a>(menus: &'a [Menu], label: &str) -> &'a MenuItem {
        menus
            .iter()
            .flat_map(|menu| &menu.items)
            .find(|item| matches!(item, MenuItem::Action { name, .. } if name == label))
            .unwrap()
    }

    #[test]
    fn native_menu_names_items_and_system_services_are_in_order() {
        let menus = menus(MenuContext::default());
        assert_eq!(
            menus
                .iter()
                .map(|menu| menu.name.as_ref())
                .collect::<Vec<_>>(),
            ["Treadle", "File", "Edit", "View", "Window", "Help"]
        );
        for (menu, expected) in menus.iter().zip([
            vec![
                "About Treadle",
                "—",
                "Settings…",
                "—",
                "Services",
                "—",
                "Hide Treadle",
                "Hide Others",
                "Show All",
                "—",
                "Quit Treadle",
            ],
            vec![
                "Open Project…",
                "New Workspace…",
                "New Shell",
                "—",
                "Close Tab",
                "Close Project",
            ],
            vec!["Undo", "Redo", "—", "Cut", "Copy", "Paste", "Select All"],
            vec![
                "Projects",
                "Specs",
                "Changes",
                "Sessions",
                "Next Needing You",
                "Go to Workspace…",
                "—",
                "Enter Full Screen",
            ],
            vec!["Minimize", "Zoom", "—", "Bring All to Front"],
            vec!["Show Daemon Log"],
        ]) {
            assert_eq!(labels(menu), expected);
        }
        assert!(
            matches!(&menus[0].items[4], MenuItem::SystemMenu(menu) if menu.menu_type == SystemMenuType::Services)
        );
        assert_eq!(ABOUT_NAME, "Treadle");
        assert_eq!(ABOUT_VERSION, crate::build_id::BUILD_ID);
    }

    #[test]
    fn native_shortcuts_come_from_the_bindings_used_by_the_key_handlers() {
        let mut keymap = Keymap::default();
        keymap.add_bindings(bindings());
        let menus = menus(MenuContext::default());
        let expected = [
            ("Settings…", "cmd-,"),
            ("Hide Treadle", "cmd-h"),
            ("Hide Others", "alt-cmd-h"),
            ("Quit Treadle", "cmd-q"),
            ("Open Project…", "cmd-o"),
            ("New Workspace…", "cmd-n"),
            ("Next Needing You", "cmd-shift-u"),
            ("Go to Workspace…", "cmd-p"),
            ("New Shell", "cmd-t"),
            ("Close Tab", "cmd-w"),
            ("Undo", "cmd-z"),
            ("Redo", "shift-cmd-z"),
            ("Cut", "cmd-x"),
            ("Copy", "cmd-c"),
            ("Paste", "cmd-v"),
            ("Select All", "cmd-a"),
            ("Enter Full Screen", "ctrl-cmd-f"),
            ("Minimize", "cmd-m"),
        ];
        for item in menus.iter().flat_map(|menu| &menu.items) {
            let MenuItem::Action { name, action, .. } = item else {
                continue;
            };
            let actual = keymap.bindings_for_action(&**action).collect::<Vec<_>>();
            if let Some((_, shortcut)) = expected.iter().find(|(label, _)| *label == name.as_ref())
            {
                assert!(!actual.is_empty(), "{name} has no binding");
                let expected = KeyBinding::new(shortcut, NoAction, None);
                assert!(
                    actual
                        .iter()
                        .all(|binding| binding.keystrokes() == expected.keystrokes()),
                    "{name}"
                );
            } else {
                assert!(
                    actual.is_empty(),
                    "{name} unexpectedly advertises a shortcut"
                );
            }
        }
    }

    #[test]
    fn next_attention_shortcut_reaches_the_window_from_terminal_or_input_focus() {
        let mut keymap = Keymap::default();
        keymap.add_bindings(bindings());
        for context in ["Terminal", "Input", "TreadleWorkbench"] {
            let (actions, pending) = keymap.bindings_for_input(
                &[Keystroke::parse("cmd-shift-u").unwrap()],
                &[KeyContext::parse(context).unwrap()],
            );
            assert!(!pending);
            assert_eq!(actions.len(), 1);
            assert!(actions[0].action().partial_eq(&NextNeedingYou));
        }
    }

    #[test]
    fn go_to_workspace_is_cmd_p_from_terminal_or_input_focus_and_listed_in_view() {
        let mut keymap = Keymap::default();
        keymap.add_bindings(bindings());
        for context in ["Terminal", "Input", "TreadleWorkbench"] {
            let (actions, pending) = keymap.bindings_for_input(
                &[Keystroke::parse("cmd-p").unwrap()],
                &[KeyContext::parse(context).unwrap()],
            );
            assert!(!pending);
            assert_eq!(actions.len(), 1, "{context}");
            assert!(actions[0].action().partial_eq(&GoToWorkspace), "{context}");
        }
        for state in [
            MenuContext::default(),
            MenuContext {
                project: true,
                git: true,
                ..Default::default()
            },
        ] {
            let menus = menus(state);
            let item = find(&menus, "Go to Workspace…");
            let MenuItem::Action { action, .. } = item else {
                panic!()
            };
            assert!(action.partial_eq(&GoToWorkspace));
            assert!(!item.is_disabled());
        }
    }

    #[test]
    fn project_capabilities_disable_items_and_dock_state_sets_checkmarks() {
        for menu in ["Treadle", "File", "View", "Help"] {
            assert!(uses_project_validation(menu));
        }
        for menu in ["Edit", "Window", "Services"] {
            assert!(!uses_project_validation(menu));
        }
        for (project, git, enabled) in [
            (false, false, false),
            (true, false, false),
            (true, true, true),
        ] {
            let menus = menus(MenuContext {
                project,
                git,
                ..Default::default()
            });
            assert_eq!(find(&menus, "New Workspace…").is_disabled(), !enabled);
            assert_eq!(find(&menus, "Close Project").is_disabled(), !project);
            assert_eq!(find(&menus, "Settings…").is_disabled(), !project);
            assert!(find(&menus, "New Shell").is_disabled());
            assert!(find(&menus, "Close Tab").is_disabled());
        }
        let menus = menus(MenuContext {
            project: true,
            projects_open: true,
            specs_open: true,
            sessions_open: true,
            ..Default::default()
        });
        for label in ["Projects", "Specs", "Sessions"] {
            assert!(find(&menus, label).is_checked());
        }
        assert!(!find(&menus, "Changes").is_checked());
        assert!(!find(&menus, "Sessions").is_disabled());
    }

    #[test]
    fn edit_targets_keep_terminal_bindings_and_control_keys_unchanged() {
        use gpui_cn::terminal::actions as terminal;
        let mut keymap = Keymap::default();
        keymap.add_bindings(bindings());
        for (key, editor, term) in [
            (
                "cmd-c",
                &input::Copy as &dyn Action,
                &terminal::Copy as &dyn Action,
            ),
            ("cmd-v", &input::Paste, &terminal::Paste),
            ("cmd-a", &input::SelectAll, &terminal::SelectAll),
        ] {
            for (context, expected) in [("Input", editor), ("Terminal", term)] {
                let (bindings, _) = keymap.bindings_for_input(
                    &[Keystroke::parse(key).unwrap()],
                    &[KeyContext::parse(context).unwrap()],
                );
                assert!(bindings[0].action().partial_eq(expected));
            }
            assert!(terminal_edit_action(editor).unwrap().partial_eq(term));
        }
        assert!(terminal_edit_action(&input::Undo).is_none());
        assert!(terminal_edit_action(&input::Cut).is_none());
        for key in [
            "ctrl-c", "ctrl-v", "ctrl-z", "ctrl-a", "ctrl-x", "ctrl-n", "ctrl-t",
        ] {
            assert!(
                keymap
                    .bindings_for_input(
                        &[Keystroke::parse(key).unwrap()],
                        &[KeyContext::parse("Terminal").unwrap()]
                    )
                    .0
                    .is_empty(),
                "{key}"
            );
        }
        for (key, action) in [
            ("cmd-z", &input::Undo as &dyn Action),
            ("shift-cmd-z", &input::Redo),
            ("cmd-x", &input::Cut),
        ] {
            let (bindings, _) = keymap.bindings_for_input(
                &[Keystroke::parse(key).unwrap()],
                &[KeyContext::parse("Input").unwrap()],
            );
            assert!(bindings[0].action().partial_eq(action));
        }
    }

    #[test]
    fn close_tab_is_the_keyboard_action_using_the_existing_activity_confirmation() {
        let menus = menus(MenuContext {
            close_tab: true,
            ..Default::default()
        });
        let MenuItem::Action { action, .. } = find(&menus, "Close Tab") else {
            panic!()
        };
        assert!(action.partial_eq(&ui::CloseTab));
        for (status, confirm) in [
            ("starting", true),
            ("working", true),
            ("waiting", true),
            ("stuck", true),
            ("idle", false),
            ("hibernated", false),
            ("exited", false),
        ] {
            let task = TaskInfo {
                agent: Some("claude".into()),
                status: status.into(),
                ..Default::default()
            };
            assert_eq!(agent_close_warning(&task).is_some(), confirm);
        }
    }

    #[test]
    fn daemon_log_item_requires_an_existing_file() {
        let repo = std::env::temp_dir().join(format!(
            "treadle-menu-log-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let enabled = || {
            menus(MenuContext {
                project: true,
                log: daemon_log(&repo).is_some(),
                ..Default::default()
            })
        };
        assert!(find(&enabled(), "Show Daemon Log").is_disabled());
        std::fs::create_dir_all(repo.join(".treadle")).unwrap();
        std::fs::write(repo.join(".treadle/daemon.log"), "ready\n").unwrap();
        assert!(!find(&enabled(), "Show Daemon Log").is_disabled());
        std::fs::remove_dir_all(&repo).unwrap();
        assert!(find(&enabled(), "Show Daemon Log").is_disabled());
    }

    #[test]
    fn daemon_log_cache_avoids_repeated_checks_until_ttl_elapses() {
        let repo = std::env::temp_dir().join(format!(
            "treadle-menu-log-cache-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let start = Instant::now();
        let ttl = Duration::from_secs(2);
        assert!(!has_daemon_log_cached_at(&repo, start, ttl));

        std::fs::create_dir_all(repo.join(".treadle")).unwrap();
        std::fs::write(repo.join(".treadle/daemon.log"), "ready\n").unwrap();

        // Within TTL, returns cached false without re-checking disk.
        assert!(!has_daemon_log_cached_at(
            &repo,
            start + Duration::from_millis(500),
            ttl
        ));
        // Once TTL elapses, re-checks disk and picks up the new file.
        assert!(has_daemon_log_cached_at(&repo, start + ttl, ttl));

        std::fs::remove_dir_all(&repo).unwrap();
        // Still cached true within TTL after refresh.
        assert!(has_daemon_log_cached_at(
            &repo,
            start + ttl + Duration::from_millis(500),
            ttl
        ));
        // Refresh after TTL picks up removal.
        assert!(!has_daemon_log_cached_at(&repo, start + ttl * 2, ttl));
    }
}

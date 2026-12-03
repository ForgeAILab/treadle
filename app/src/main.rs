//! Local PTY and daemon attachment stack tests for GPUI and Ghostty.

mod app_lifecycle;
#[cfg(test)]
#[allow(dead_code)]
#[path = "../../tests/support/mod.rs"]
mod fixture_cleanup;
#[cfg(test)]
#[allow(dead_code)]
#[path = "../../src/test_wait.rs"]
mod test_wait;

mod agent_cursor;
mod agent_stops;
mod assets;
#[path = "../../src/build_id.rs"]
mod build_id;
mod command_menu;
mod daemon;
mod evidence;
#[path = "../../src/evidence_terminal.rs"]
mod evidence_terminal;
#[path = "../../src/evidence_types.rs"]
mod evidence_types;
mod file_data;
#[path = "../../src/file_location.rs"]
mod file_location;
mod file_tree;
mod file_viewer;
mod fixture;
mod folder_project;
mod image_viewer;
#[cfg(unix)]
#[path = "../../src/daemon/machine/limits.rs"]
mod limits;
#[path = "../../src/memory/model.rs"]
#[allow(dead_code)] // Shared wire types also include daemon-only journal records.
mod memory_model;
mod menu_bar;
mod monitor;
mod notifications;
mod panel_widths;
mod panes;
mod permissions;
mod picker;
mod plan_expansion;
#[path = "../../src/profile_fallback.rs"]
mod profile_fallback;
mod project_store;
mod relative_time;
mod remote;
mod settings;
#[path = "../../src/daemon/machine/shell_path.rs"]
#[allow(dead_code)]
mod shell_path;
mod short_text;
mod snapshot;
mod tab_actions;
#[path = "../../src/task_name.rs"]
#[allow(dead_code)] // Shared validation also serves the CLI and daemon.
mod task_name;
#[path = "../../src/terminal_colors.rs"]
mod terminal_colors;
mod terminal_input;
mod terminal_pane;
mod terminal_path;
mod terminal_preferences;
mod theme;
mod tree_row;
mod ui;
#[path = "../../src/cua/capture.rs"]
mod window_capture;
mod workbench;
mod workspace_form;
mod workspace_report;
#[path = "../../src/workspace_status.rs"]
#[allow(dead_code)] // The daemon derives status; this client uses the shared payload and helpers.
mod workspace_status;
mod workspace_tabs;
mod workspaces;

use daemon::Endpoint;
use gpui_cn::terminal::{
    LocalTerminalOptions, Terminal, TerminalConfig, TerminalState, WorkingDirectory,
};
use gpui_kit::*;
use ui::Attach;

enum Mode {
    Local(LocalTerminalOptions),
    Attach(Option<Endpoint>, Option<usize>),
    Fixture(fixture::Options),
}

fn parse_args() -> Result<Mode, String> {
    let endpoint = std::env::var("TREADLE_SOCKET")
        .ok()
        .map(|path| format!("unix://{path}"))
        .or_else(|| std::env::var("TREADLE_URL").ok());
    parse_launch_args(
        std::env::args().skip(1),
        notifications::is_bundled(),
        endpoint.as_deref(),
    )
}

fn parse_launch_args(
    mut args: impl Iterator<Item = String>,
    _bundled: bool,
    treadle_url: Option<&str>,
) -> Result<Mode, String> {
    let args: Vec<_> = args.by_ref().collect();
    if args.first().is_some_and(|arg| arg == "--fixture") {
        return fixture::Options::parse(&args).map(Mode::Fixture);
    }
    let mut args = args.into_iter();
    let program = args.next().or_else(|| Some("attach".into()));
    if program.as_deref() != Some("attach") {
        let options = LocalTerminalOptions::default().with_cwd(WorkingDirectory::Inherit);
        return Ok(Mode::Local(match program {
            Some(program) => options.with_program(program, args),
            None => options,
        }));
    }

    let mut url = treadle_url.map(str::to_owned);
    let mut grid = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--url" => url = Some(args.next().ok_or("--url requires an HTTP URL")?),
            "--socket" => {
                url = Some(format!(
                    "unix://{}",
                    args.next().ok_or("--socket requires a path")?
                ))
            }
            "--grid" => {
                let count = args
                    .next()
                    .and_then(|n| n.parse::<usize>().ok())
                    .filter(|n| (1..=6).contains(n))
                    .ok_or("--grid requires a number from 1 to 6")?;
                grid = Some(count);
            }
            _ => return Err(format!("unknown attach option: {arg}")),
        }
    }
    Ok(Mode::Attach(
        url.as_deref().map(Endpoint::parse).transpose()?,
        grid,
    ))
}

struct Shell {
    terminal: Entity<TerminalState>,
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        menu_bar::terminal_edits(div())
            .size_full()
            .child(Terminal::new("shell", &self.terminal))
    }
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("Treadle {}", build_id::BUILD_ID);
        return;
    }
    #[cfg(unix)]
    limits::raise_open_files();
    let mut mode = parse_args().unwrap_or_else(|error| {
        eprintln!("{error}");
        std::process::exit(2);
    });
    if let Mode::Attach(Some(endpoint), _) = &mut mode {
        if endpoint.project_id().is_none() {
            if let Ok(cwd) = std::env::current_dir() {
                if let Ok((repo, _)) = project_store::resolve(&cwd) {
                    if let Ok(bytes) = std::fs::read(repo.join(".treadle/daemon.json")) {
                        if let Ok(marker) = serde_json::from_slice::<project_store::Marker>(&bytes)
                        {
                            if let Some(id) = marker.project {
                                *endpoint = endpoint.clone().project(id);
                            }
                        }
                    }
                }
            }
        }
    }
    let fixture = if let Mode::Fixture(options) = &mode {
        Some(fixture::launch(options).unwrap_or_else(|error| {
            eprintln!("fixture: {error}");
            std::process::exit(2);
        }))
    } else {
        None
    };
    if let Some(fixture) = &fixture {
        mode = Mode::Attach(Some(fixture.endpoint.clone()), None);
    }
    let fixture_options = fixture.as_ref().map(|fixture| fixture.options.clone());
    let fixture_projects = fixture
        .as_ref()
        .map(|fixture| fixture.extra_endpoints.clone())
        .unwrap_or_default();
    if fixture_options.is_none() && matches!(&mode, Mode::Attach(None, None)) {
        if let Err(error) = project_store::ensure_machine() {
            eprintln!("treadle: {error}");
        }
    }
    gpui_kit::application()
        .with_assets(assets::AppAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            let notification_clicks = if fixture_options.is_some() {
                None
            } else {
                notifications::initialize()
            };
            menu_bar::init(cx);
            app_lifecycle::install_shutdown_signal(cx);
            if matches!(&mode, Mode::Local(_) | Mode::Attach(_, Some(_))) {
                cx.on_action(|_: &menu_bar::Quit, cx| cx.quit());
            }
            cx.on_app_quit(|_| {
                daemon::release_server_leases();
                async {}
            })
            .detach();
            if matches!(&mode, Mode::Attach(_, None)) {
                workspace_form::bind_keys(cx);
            }
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            match mode {
                Mode::Local(options) => {
                    gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                        cx.new(|cx| {
                            let terminal = cx.new(|cx| {
                                TerminalState::local(options, TerminalConfig::default(), window, cx)
                            });
                            terminal.read(cx).focus_handle().clone().focus(window, cx);
                            cx.observe(&terminal, |_, _, cx| cx.notify()).detach();
                            Shell { terminal }
                        })
                    })
                    .expect("failed to open window");
                }
                Mode::Fixture(_) => unreachable!(),
                Mode::Attach(endpoint, grid) => {
                    theme::init(cx);
                    workbench::init(
                        endpoint
                            .clone()
                            .unwrap_or_else(|| Endpoint::parse("http://127.0.0.1:9").unwrap()),
                        cx,
                    );
                    let options = if grid.is_some() {
                        WindowOptions::default()
                    } else {
                        let mut chrome = gpui_cn::TitleBar::window_options(cx);
                        if let Some(titlebar) = &mut chrome.titlebar {
                            titlebar.traffic_light_position = Some(theme::traffic_light_position());
                        }
                        WindowOptions {
                            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                                None,
                                size(px(1440.), px(920.)),
                                cx,
                            ))),
                            window_min_size: Some(size(px(1000.), px(640.))),
                            ..chrome
                        }
                    };
                    if grid.is_some() {
                        gpui_kit::open_window(options, cx, |window, cx| {
                            cx.new(|cx| {
                                ui::Project::new(
                                    endpoint.unwrap(),
                                    grid,
                                    notification_clicks,
                                    window,
                                    cx,
                                )
                            })
                        })
                        .expect("failed to open window");
                    } else {
                        gpui_kit::open_window(options, cx, |window, cx| {
                            cx.new(|cx| {
                                let mut view =
                                    Attach::new(endpoint, notification_clicks, window, cx);
                                if let Some(options) = &fixture_options {
                                    view.fixture_selection(
                                        options.clone(),
                                        fixture_projects.clone(),
                                        window,
                                        cx,
                                    );
                                }
                                view
                            })
                        })
                        .expect("failed to open window");
                    }
                }
            }
            if fixture_options.is_some() {
                cx.activate(true);
            }
        });
    drop(fixture);
}

#[cfg(test)]
mod tests {
    use super::{Mode, parse_launch_args};

    fn parse(args: &[&str], bundled: bool, url: Option<&str>) -> Result<Mode, String> {
        parse_launch_args(args.iter().map(|arg| (*arg).into()), bundled, url)
    }

    #[test]
    fn no_arguments_open_the_saved_project_window_without_a_default_daemon() {
        assert!(matches!(parse(&[], true, None), Ok(Mode::Attach(_, None))));
        assert!(matches!(
            parse(&[], false, None),
            Ok(Mode::Attach(None, None))
        ));
        assert!(parse(&[], false, Some("invalid")).is_err());
    }

    #[test]
    fn bundled_launch_uses_environment_url_and_explicit_url_takes_precedence() {
        assert!(parse(&[], true, Some("invalid")).is_err());
        assert!(matches!(
            parse(&[], true, Some("http://localhost:9000")),
            Ok(Mode::Attach(_, None))
        ));
        assert!(matches!(
            parse(
                &["attach", "--url", "http://localhost:8000"],
                true,
                Some("invalid")
            ),
            Ok(Mode::Attach(_, None))
        ));
        assert!(parse(&["attach"], false, Some("invalid")).is_err());
    }

    #[test]
    fn fixture_options_ignore_real_daemon_environment() {
        assert!(
            matches!(parse(&["--fixture", "/tmp/review", "--screen", "report"], false, Some("invalid")), Ok(Mode::Fixture(options)) if options.select == "report")
        );
        assert!(parse(&["--fixture"], false, None).is_err());
    }

    #[test]
    fn explicit_program_and_attach_options_keep_their_behavior() {
        for bundled in [false, true] {
            assert!(matches!(
                parse(&["/bin/zsh", "-l"], bundled, None),
                Ok(Mode::Local(_))
            ));
            assert!(matches!(
                parse(&["attach", "--grid", "4"], bundled, None),
                Ok(Mode::Attach(_, Some(4)))
            ));
            assert!(parse(&["attach", "--grid", "0"], bundled, None).is_err());
            assert!(parse(&["attach", "--url"], bundled, None).is_err());
            assert!(parse(&["attach", "--unknown"], bundled, None).is_err());
        }
    }
}

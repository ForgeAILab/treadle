//! The agent hover card (`docs/design/DESIGN.md` §5, Menu and tooltip):
//! the agent and its status, its latest words and how old they are.
//!
//! The words come from `GET /api/tasks/<id>/glance` only while a card is
//! open, never from the board poll: once when the card opens, then every
//! `REFRESH` while it stays open.

use super::*;
use gpui_kit::base::{ElementExt as _, TooltipRequest, async_util::Receiver};
use serde::Deserialize;

pub(super) const SHOW_DELAY: Duration = Duration::from_millis(400);
pub(super) const REFRESH: Duration = Duration::from_secs(5);
const BODY_LINES: usize = 3;

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub(crate) struct Glance {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub at_ms: Option<u64>,
    /// `codex_log`, `claude_transcript`, `screen`, `snapshot` or `none`.
    #[serde(default)]
    pub source: String,
}

impl Glance {
    /// Screen lines keep their columns; log text is prose.
    fn mono(&self) -> bool {
        matches!(self.source.as_str(), "screen" | "snapshot")
    }
}

/// How a card asks the daemon for a glance. Tests install their own.
#[derive(Clone)]
pub(crate) struct Fetch(pub Rc<dyn Fn(&Endpoint, &str) -> Receiver<Result<Glance, String>>>);
impl Global for Fetch {}

/// The last glance each agent showed, so a card reopens with it while the
/// next one arrives.
#[derive(Default)]
struct Shown(HashMap<String, Glance>);
impl Global for Shown {}

fn shown_key(endpoint: &Endpoint, task: &str) -> String {
    format!(
        "{}\n{}\n{task}",
        endpoint.url(),
        endpoint.project_id().unwrap_or_default()
    )
}

/// Gives an agent row, agent tab or Overview row the hover card. It shows
/// after `SHOW_DELAY` on the trigger and closes when the pointer leaves.
pub(super) fn trigger<E>(
    element: E,
    id: SharedString,
    owner: WeakEntity<Project>,
    task: impl Into<String>,
) -> E
where
    E: StatefulInteractiveElement + ParentElement,
{
    let task = task.into();
    // The gpui-cn trigger keeps the window's requester bookkeeping, so a
    // neighbor's late leave cannot cancel this card; its own request is
    // replaced below by one with the card's delay.
    let bookkeeping = Rc::new(TooltipTrigger::new(
        id.clone().into(),
        Some(Placement::Bottom),
        |cx| cx.new(|_| Blank).into(),
    ));
    let bounds = Rc::new(Cell::new(Bounds::default()));
    let tracked = bounds.clone();
    let fixture = (owner.clone(), task.clone());
    element
        .on_prepaint(move |resolved, window, cx| {
            tracked.set(resolved);
            fixture_open(&id, resolved, &fixture.0, &fixture.1, window, cx);
        })
        .on_hover(move |hovered, window, cx| {
            bookkeeping.hovered(*hovered, window, cx);
            if !*hovered {
                return;
            }
            if let Some(overlay) = gpui_cn::TooltipHost::overlay(window, cx) {
                let request = request(bounds.get(), owner.clone(), task.clone(), SHOW_DELAY);
                overlay.update(cx, |overlay, cx| overlay.request_show(request, window, cx));
            }
        })
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            TooltipTrigger::pressed(window, cx);
        })
}

fn request(
    bounds: Bounds<Pixels>,
    owner: WeakEntity<Project>,
    task: String,
    delay: Duration,
) -> TooltipRequest {
    // The overlay builds its view on every frame; one card per show.
    let card: Rc<RefCell<Option<AnyView>>> = Rc::default();
    TooltipRequest::new(bounds, move |_, cx| {
        card.borrow_mut()
            .get_or_insert_with(|| GlanceCard::build(owner.clone(), task.clone(), cx))
            .clone()
    })
    .with_placement(Placement::Bottom)
    .with_show_delay(delay)
}

/// Fixture runs open a card without a pointer: `TREADLE_FIXTURE_GLANCE`
/// names a file holding one trigger id, and that trigger's card opens
/// through the same overlay each time the file names it anew.
fn fixture_open(
    id: &SharedString,
    bounds: Bounds<Pixels>,
    owner: &WeakEntity<Project>,
    task: &str,
    window: &mut Window,
    cx: &mut App,
) {
    static FILE: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    thread_local! {
        static OPENED: RefCell<String> = const { RefCell::new(String::new()) };
    }
    let Some(file) = FILE.get_or_init(|| {
        std::env::var_os("TREADLE_FIXTURE_RUN")?;
        std::env::var_os("TREADLE_FIXTURE_GLANCE").map(Into::into)
    }) else {
        return;
    };
    let target = std::fs::read_to_string(file).unwrap_or_default();
    if target.trim() != id.as_ref() || OPENED.with(|opened| *opened.borrow() == target) {
        return;
    }
    OPENED.with(|opened| *opened.borrow_mut() = target);
    let (owner, task) = (owner.clone(), task.to_owned());
    window.defer(cx, move |window, cx| {
        if let Some(overlay) = gpui_cn::TooltipHost::overlay(window, cx) {
            let request = request(bounds, owner, task, Duration::ZERO);
            overlay.update(cx, |overlay, cx| overlay.request_show(request, window, cx));
        }
    });
}

/// The agent an Overview row's card speaks for: the workspace's own agent,
/// else its first listed agent. Shells have no words of their own.
pub(super) fn workspace_agent(state: &State, workspace: &str) -> Option<String> {
    crate::workspaces::sidebar_agents(state, workspace)
        .into_iter()
        .filter(|task| task.agent.as_deref().is_some_and(|agent| agent != "shell"))
        .min_by_key(|task| task.id != workspace)
        .map(|task| task.id.clone())
}

struct Blank;
impl Render for Blank {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

pub(super) struct GlanceCard {
    owner: WeakEntity<Project>,
    task: String,
    glance: Option<Glance>,
    _refresh: Task<()>,
    _observe: Option<Subscription>,
}

impl GlanceCard {
    fn build(owner: WeakEntity<Project>, task: String, cx: &mut App) -> AnyView {
        cx.new(|cx| Self::new(owner, task, cx)).into()
    }

    fn new(owner: WeakEntity<Project>, task: String, cx: &mut Context<Self>) -> Self {
        let observe = owner
            .upgrade()
            .map(|owner| cx.observe(&owner, |_, _, cx| cx.notify()));
        let glance = owner.upgrade().and_then(|owner| {
            let key = shown_key(&owner.read(cx).endpoint, &task);
            cx.try_global::<Shown>()?.0.get(&key).cloned()
        });
        // Dropped with the card, which ends the refreshes.
        let refresh = cx.spawn(async move |card, cx| {
            loop {
                let Ok(Some(receiver)) = card.update(cx, |card, cx| card.fetch(cx)) else {
                    break;
                };
                if let Ok(Ok(glance)) = receiver.recv().await
                    && card.update(cx, |card, cx| card.show(glance, cx)).is_err()
                {
                    break;
                }
                cx.background_executor().timer(REFRESH).await;
            }
        });
        Self {
            owner,
            task,
            glance,
            _refresh: refresh,
            _observe: observe,
        }
    }

    fn fetch(&self, cx: &mut App) -> Option<Receiver<Result<Glance, String>>> {
        let endpoint = self.owner.upgrade()?.read(cx).endpoint.clone();
        if let Some(fetch) = cx.try_global::<Fetch>().cloned() {
            return Some((fetch.0)(&endpoint, &self.task));
        }
        let path = format!("/api/tasks/{}/glance", daemon::path_segment(&self.task));
        Some(crate::settings::background(move || {
            daemon::request_json(&endpoint, "GET", &path, None)
        }))
    }

    fn show(&mut self, glance: Glance, cx: &mut Context<Self>) {
        if let Some(owner) = self.owner.upgrade() {
            let key = shown_key(&owner.read(cx).endpoint, &self.task);
            cx.default_global::<Shown>().0.insert(key, glance.clone());
        }
        if self.glance.as_ref() != Some(&glance) {
            self.glance = Some(glance);
            cx.notify();
        }
    }
}

impl Render for GlanceCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let owner = self.owner.upgrade();
        let task = owner.as_ref().and_then(|owner| {
            owner
                .read(cx)
                .state
                .as_ref()?
                .workspace(&self.task)
                .cloned()
        });
        let description = TooltipText::Agent(self.owner.clone(), self.task.clone()).current(cx);
        card(
            task.as_ref(),
            self.glance.as_ref(),
            description,
            crate::workspace_report::now_ms(),
        )
    }
}

/// Line 1: who and in what state. Body: the latest words. Footer: their age.
pub(super) fn card(
    task: Option<&TaskInfo>,
    glance: Option<&Glance>,
    description: String,
    now: u64,
) -> AnyElement {
    let surface = kit::popover()
        .id("glance-card")
        .test_support()
        .role(Role::Tooltip)
        .w(px(TOOLTIP_MAX_WIDTH))
        .py(px(kit::GAP))
        .px(px(SPACE_2))
        .flex()
        .flex_col()
        .gap(px(SPACE_1))
        .text_size(px(SMALL_TEXT))
        .line_height(px(SETTINGS_ROW_LINE_HEIGHT))
        .text_color(rgb(TEXT));
    let Some(task) = task else {
        return surface
            .aria_label(description.clone())
            .child(description)
            .into_any_element();
    };
    let status = crate::workspaces::agent_presentation(task);
    let name = heading(task, glance);
    let words = glance
        .map(|glance| glance.text.trim())
        .filter(|text| !text.is_empty());
    let footer = footer(task, glance, now);
    let label = [Some(description.as_str()), words, footer.as_deref()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(". ");
    let mono = glance.is_some_and(Glance::mono);
    surface
        .aria_label(label)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(SPACE_2))
                .min_w_0()
                .child(crate::workspaces::agent_icon(task.agent.as_deref()).flex_none())
                .child(
                    div()
                        .id("glance-title")
                        .test_support()
                        .role(Role::Label)
                        .aria_label(name.clone())
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(name),
                )
                .child(div().flex_none().text_color(rgb(FAINT)).child("·"))
                .child(
                    div()
                        .id("glance-status")
                        .test_support()
                        .role(Role::Label)
                        .aria_label(status.short_name().to_owned())
                        .flex_none()
                        .text_color(rgb(status.color()))
                        .child(status.short_name().to_owned()),
                ),
        )
        .when_some(words, |surface, words| {
            surface.child(
                div()
                    .id("glance-words")
                    .test_support()
                    .role(Role::Label)
                    .aria_label(words.to_owned())
                    .w_full()
                    .text_color(rgb(MUTED))
                    .when(mono, |body| {
                        body.font_family("JetBrains Mono")
                            .text_size(px(DETAIL_TEXT))
                            .children(
                                words
                                    .lines()
                                    .take(BODY_LINES)
                                    .map(|line| {
                                        div()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .child(line.to_owned())
                                    })
                                    .collect::<Vec<_>>(),
                            )
                    })
                    .when(!mono, |body| {
                        body.whitespace_normal()
                            .line_clamp(BODY_LINES)
                            .text_ellipsis()
                            .child(words.to_owned())
                    }),
            )
        })
        .when_some(footer, |surface, footer| {
            surface.child(
                div()
                    .id("glance-footer")
                    .test_support()
                    .role(Role::Label)
                    .aria_label(footer.clone())
                    .text_size(px(DETAIL_TEXT))
                    .text_color(rgb(FAINT))
                    .child(footer),
            )
        })
        .into_any_element()
}

/// The chat title the agent set, or the agent's name.
pub(super) fn heading(task: &TaskInfo, glance: Option<&Glance>) -> String {
    glance
        .and_then(|glance| glance.title.as_deref())
        .or(task.chat_title.as_deref())
        .filter(|title| !title.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| crate::workspaces::agent_name(task).to_owned())
}

/// `updated 2m ago`, `hibernated` for a saved screen, and how long an open
/// question has waited.
pub(super) fn footer(task: &TaskInfo, glance: Option<&Glance>, now: u64) -> Option<String> {
    let mut parts = Vec::new();
    if glance.is_some_and(|glance| glance.source == "snapshot") {
        parts.push("hibernated".to_owned());
    }
    if let Some(at) = glance.and_then(|glance| glance.at_ms) {
        parts.push(format!(
            "updated {}",
            crate::relative_time::relative(Some(at), now)
        ));
    }
    // Like the row trail, an age shows only from 1 minute on, never `0m`.
    if task.need_id.is_some()
        && task
            .need_since
            .is_some_and(|since| now.saturating_sub(since) >= 60_000)
        && let Some((age, _)) = crate::workspaces::waiting_age(task.need_since, now)
    {
        parts.push(format!("waiting {age}"));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::base::{Root, async_util};
    use gpui_kit::test::TestWindowExt as _;

    fn agent(id: &str, agent: &str, status: &str) -> TaskInfo {
        TaskInfo {
            id: id.into(),
            title: format!("Task {id}"),
            agent: Some(agent.into()),
            status: status.into(),
            activity_status: Some(status.into()),
            has_terminal: true,
            worktree: Some(format!("/fixture/{id}")),
            workspace_status: crate::workspace_status::WorkspaceStatus::new(status),
            ..Default::default()
        }
    }

    fn words(task: &str, now: u64) -> Glance {
        match task {
            "t1" => Glance {
                title: Some("Fix lease expiry".into()),
                text: "Renewed the lease on the server clock. The skew tests pass.".into(),
                at_ms: Some(now - 120_000),
                source: "codex_log".into(),
            },
            "t2" => Glance {
                title: None,
                text: "Which migration should I run first?".into(),
                at_ms: Some(now - 5_000),
                source: "claude_transcript".into(),
            },
            _ => Glance {
                title: None,
                text: "Saved the lease fix.\nWorked for 2m".into(),
                at_ms: None,
                source: "snapshot".into(),
            },
        }
    }

    struct Host(Entity<Project>);
    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0.update(cx, |view, cx| {
                let tab = view.tabs["t1"].get("t1").cloned().unwrap();
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(div().w(px(250.)).child(view.workspace_tree(window, cx)))
                    .child(div().h(px(TAB_HEIGHT)).flex().child(view.workspace_tab(
                        0,
                        1,
                        tab,
                        Some("t1"),
                        cx,
                    )))
                    .child(
                        div()
                            .h(px(420.))
                            .child(view.empty_workspace("root", px(700.), cx)),
                    )
                    .child(div().id("elsewhere").test_support().size(px(40.)))
            })
        }
    }

    #[gpui_kit::test]
    fn the_card_waits_400ms_fetches_only_while_open_and_closes_on_leave(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
        let now = crate::workspace_report::now_ms();
        let calls: Rc<RefCell<Vec<String>>> = Rc::default();
        // While set, fetches never answer: the card keeps what it showed.
        let hold = Rc::new(Cell::new(false));
        let held = Rc::new(RefCell::new(Vec::new()));
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
            let (calls, hold, held) = (calls.clone(), hold.clone(), held.clone());
            cx.set_global(Fetch(Rc::new(move |_, task| {
                calls.borrow_mut().push(task.to_owned());
                let (sender, receiver) = async_util::unbounded();
                if hold.get() {
                    held.borrow_mut().push(sender);
                } else {
                    let _ = sender.try_send(Ok(words(task, now)));
                }
                receiver
            })));
        });
        let mut waiting = agent("t2", "claude", "waiting");
        waiting.need_id = Some("question:t2".into());
        waiting.need_since = Some(now - 4 * 60_000);
        let mut working = agent("t1", "codex", "working");
        working.chat_title = Some("Fix lease expiry".into());
        // A `workspace new` workspace: its rows take the chat title.
        working.manual = true;
        let saved = Rc::new(RefCell::new(None));
        let captured = saved.clone();
        let window = cx.open_window(size(px(800.), px(900.)), |window, cx| {
            let project = cx.new(|cx| {
                let mut project = Project::new(endpoint, None, None, window, cx);
                project.state = Some(crate::ui::test_support::state(
                    vec![],
                    vec![working, waiting, agent("t3", "claude", "hibernated")],
                ));
                let mut tabs = WorkspaceTabs::default();
                tabs.sync_agents(&crate::workspaces::agents(
                    project.state.as_ref().unwrap(),
                    "t1",
                ));
                project.tabs.insert("t1".into(), tabs);
                project.regroup_workspaces();
                project.contract_open_agents("t1");
                project
            });
            captured.replace(Some(project.clone()));
            Root::new(cx.new(|_| Host(project)), window, cx)
        });
        let _project = saved.borrow_mut().take().unwrap();
        let advance = |cx: &mut TestAppContext, by: Duration| {
            cx.executor().advance_clock(by);
            cx.run_until_parked();
        };
        let card = |cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.try_find("glance-card").map(|_| {
                    [
                        "glance-title",
                        "glance-status",
                        "glance-words",
                        "glance-footer",
                    ]
                    .map(|id| {
                        window
                            .try_find(id)
                            .and_then(|e| e.label().map(str::to_owned))
                    })
                })
            })
            .unwrap()
        };
        let hover = |cx: &mut TestAppContext, id: &str| {
            let id = SharedString::from(id.to_owned());
            cx.update_window(window.into(), |_, window, cx| window.hover(id, cx))
                .unwrap();
            cx.run_until_parked();
        };
        assert!(card(cx).is_none());
        assert!(
            calls.borrow().is_empty(),
            "nothing is fetched without a hover"
        );
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            for id in ["workspace-t1", "overview-workspace-t1"] {
                let label = window.find(id).label().unwrap().to_owned();
                assert!(label.contains("Fix lease expiry"), "{id}: {label}");
            }
            let label = window
                .find("overview-workspace-t2")
                .label()
                .unwrap()
                .to_owned();
            assert!(label.contains("Task t2"), "{label}");
        })
        .unwrap();

        for (target, task) in [
            ("workspace-agent-t1", "t1"),
            ("t1", "t1"),
            ("overview-workspace-t1", "t1"),
            ("overview-workspace-t2", "t2"),
            ("overview-workspace-t3", "t3"),
        ] {
            let before = calls.borrow().len();
            hover(cx, target);
            advance(cx, SHOW_DELAY - Duration::from_millis(1));
            assert!(card(cx).is_none(), "{target}: not before 400 ms");
            assert_eq!(
                calls.borrow().len(),
                before,
                "{target}: no fetch before it opens"
            );
            advance(cx, Duration::from_millis(1));
            let [title, status, body, footer] = card(cx).unwrap_or_else(|| panic!("{target}"));
            assert_eq!(
                calls.borrow()[before..],
                [task.to_owned()],
                "{target}: one fetch on open"
            );
            let expected = words(task, now);
            assert_eq!(body.as_deref(), Some(expected.text.as_str()), "{target}");
            match task {
                "t1" => {
                    assert_eq!(title.as_deref(), Some("Fix lease expiry"));
                    assert_eq!(status.as_deref(), Some("Working"));
                    assert_eq!(footer.as_deref(), Some("updated 2m ago"));
                }
                "t2" => {
                    assert_eq!(title.as_deref(), Some("Claude"));
                    assert_eq!(
                        status.as_deref(),
                        Some(crate::workspace_status::WorkspaceStatus::new("waiting").short_name())
                    );
                    assert_eq!(footer.as_deref(), Some("updated just now · waiting 4m"));
                }
                _ => {
                    assert_eq!(
                        status.as_deref(),
                        Some(
                            crate::workspace_status::WorkspaceStatus::new("hibernated")
                                .short_name()
                        )
                    );
                    assert_eq!(footer.as_deref(), Some("hibernated"));
                }
            }
            hover(cx, "elsewhere");
            advance(cx, Duration::from_secs(1));
            assert!(card(cx).is_none(), "{target}: leaving closes the card");
        }

        // Open for over 5 s: one more fetch at 5 s, then every 5 s.
        let before = calls.borrow().len();
        hover(cx, "workspace-agent-t1");
        advance(cx, SHOW_DELAY);
        assert_eq!(calls.borrow().len(), before + 1);
        advance(cx, REFRESH - Duration::from_millis(1));
        assert_eq!(calls.borrow().len(), before + 1, "no refetch before 5 s");
        advance(cx, Duration::from_millis(1));
        assert_eq!(calls.borrow().len(), before + 2);
        advance(cx, REFRESH);
        assert_eq!(calls.borrow().len(), before + 3);
        hover(cx, "elsewhere");
        advance(cx, Duration::from_secs(1));
        assert!(card(cx).is_none());
        advance(cx, REFRESH * 3);
        assert_eq!(
            calls.borrow().len(),
            before + 3,
            "a closed card stops fetching"
        );

        // Reopened, it shows the previous glance until the next one arrives.
        hold.set(true);
        hover(cx, "workspace-agent-t1");
        advance(cx, SHOW_DELAY);
        assert_eq!(calls.borrow().len(), before + 4);
        let [_, _, body, _] = card(cx).unwrap();
        assert_eq!(body.as_deref(), Some(words("t1", now).text.as_str()));
        assert_eq!(held.borrow().len(), 1, "that fetch is still outstanding");
    }

    #[test]
    fn heading_and_footer_name_the_chat_its_age_and_an_open_question() {
        let now = 10 * 60_000;
        let mut task = agent("t1", "codex", "working");
        assert_eq!(heading(&task, None), "Codex");
        task.chat_title = Some("Fix lease expiry".into());
        assert_eq!(heading(&task, None), "Fix lease expiry");
        let glance = Glance {
            title: Some("Newer title".into()),
            at_ms: Some(now - 3 * 60_000),
            source: "screen".into(),
            ..Default::default()
        };
        assert_eq!(heading(&task, Some(&glance)), "Newer title");
        assert!(glance.mono());
        assert_eq!(footer(&task, None, now), None);
        assert_eq!(
            footer(&task, Some(&glance), now).as_deref(),
            Some("updated 3m ago")
        );
        task.need_id = Some("question:t1".into());
        task.need_since = Some(now - 7 * 60_000);
        assert_eq!(
            footer(&task, Some(&glance), now).as_deref(),
            Some("updated 3m ago · waiting 7m")
        );
        task.need_since = Some(now - 59_000);
        assert_eq!(
            footer(&task, Some(&glance), now).as_deref(),
            Some("updated 3m ago"),
            "no 0m age"
        );
        let saved = Glance {
            source: "snapshot".into(),
            ..Default::default()
        };
        task.need_id = None;
        assert_eq!(
            footer(&task, Some(&saved), now).as_deref(),
            Some("hibernated")
        );
        assert!(saved.mono());
        assert!(!Glance::default().mono());
    }
}

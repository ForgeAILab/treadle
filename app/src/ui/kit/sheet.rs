//! `--screen components`: the primitive sheet, laid out like
//! `docs/design/components.html` (1200 × 1040, two 544px columns) with the
//! same states, for comparison with `docs/design/out/components.png`.

use super::*;
use gpui_cn::{InputState, SelectItem, SelectState};
use gpui_kit::{
    AppContext as _, Bounds, Context, Div, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Styled as _, TitlebarOptions, Window, WindowBounds,
    WindowOptions, assets::IconName, div, px, size,
};

const WIDTH: f32 = 1200.;
const HEIGHT: f32 = 1040.;
const COLUMN: f32 = 544.;
const COLUMN_GAP: f32 = 48.;
const CAPTION: f32 = 64.;
const MONO: &str = "JetBrains Mono";

pub(crate) struct ComponentsSheet {
    off: Entity<SelectState<String>>,
    show: Entity<SelectState<String>>,
    auto: Entity<SelectState<String>>,
    human_review: Entity<SelectState<String>>,
    command: Entity<InputState>,
    sync: Entity<InputState>,
    rounds: Entity<InputState>,
    search: Entity<InputState>,
}

impl ComponentsSheet {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut select = |value: &str| {
            let items =
                ["Off", "Show", "Auto"].map(|label| SelectItem::new(label.to_lowercase(), label));
            cx.new(|cx| SelectState::new(items, cx).with_selected([value.to_string()]))
        };
        let (off, show, auto, human_review) =
            (select("off"), select("show"), select("auto"), select("off"));
        let mut input = |value: &str, placeholder: &str| {
            let (value, placeholder) = (value.to_string(), placeholder.to_string());
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(value)
            })
        };
        Self {
            off,
            show,
            auto,
            human_review,
            command: input("", "npm run dev"),
            sync: input("codegraph sync .", ""),
            rounds: input("-4", ""),
            search: input("", "Search settings\u{2026}"),
        }
    }
}

/// `.block h2`.
fn heading(text: &str) -> Div {
    div()
        .mb(px(SPACE_3))
        .text_size(px(DETAIL_TEXT))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(ink(FAINT))
        .child(text.to_uppercase())
}

/// `.line`: a wrapping row of samples.
fn line() -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(SPACE_3))
        .mb(px(SPACE_3))
}

/// `.cap`.
fn caption(text: &str) -> Div {
    div()
        .w(px(CAPTION))
        .flex_none()
        .text_size(px(DETAIL_TEXT))
        .text_color(ink(FAINT))
        .child(text.to_string())
}

fn swatch(color: u32) -> Div {
    div()
        .w(px(36.))
        .h(px(CONTROL))
        .rounded(px(SETTINGS_CHIP_RADIUS))
        .bg(ink(color))
        .shadow(vec![ring(ink(BORDER), 1.)])
}

/// A later heading in a block. CSS collapses the line's 12px bottom margin
/// into the heading's 24px top margin; flex layout doesn't.
fn subheading(text: &str) -> Div {
    heading(text).mt(px(SECTION_SPACE - SPACE_3))
}

fn block() -> Div {
    div()
        .w(px(COLUMN))
        .flex_none()
        .flex()
        .flex_col()
        .items_start()
}

fn pair(left: impl IntoElement, right: impl IntoElement) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(COLUMN_GAP))
        .child(left)
        .child(right)
}

impl ComponentsSheet {
    fn surfaces(&self) -> Div {
        block()
            .child(heading("Surfaces and text"))
            .child(
                line().children(
                    [
                        BACKGROUND, PANEL, FIELD, TAB_BAR, HOVER, SELECTED, CHROME, POPOVER,
                    ]
                    .map(swatch),
                ),
            )
            .child(line().children(
                [TEXT, MUTED, FAINT, ACCENT, GREEN, AMBER, RED, CLAUDE_ORANGE].map(swatch),
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(GAP))
                    .child(
                        crate::theme::page_title("Page title 18 / 500")
                            .line_height(px(SETTINGS_TITLE_LINE_HEIGHT)),
                    )
                    .child(section_heading_line("Section heading 13 / 600"))
                    .child(div().child("UI text 13 / 400: Review each finished branch"))
                    .child(
                        div()
                            .text_size(px(SMALL_TEXT))
                            .text_color(ink(MUTED))
                            .child("Small 12, muted: Runs before a task is marked ready."),
                    )
                    .child(
                        div()
                            .text_size(px(DETAIL_TEXT))
                            .text_color(ink(FAINT))
                            .child("Detail 11, faint: 4m \u{b7} placeholder"),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(SPACE_2))
                            .font_family(MONO)
                            .text_size(px(SMALL_TEXT))
                            .text_color(ink(MUTED))
                            .child("treadle/fixture-workspace")
                            .child(diffstat(128, 14)),
                    ),
            )
    }

    fn marks(&self) -> Div {
        let mark = |id: &'static str, kind, seen| Mark::new(id, kind).seen(seen);
        block()
            .child(heading("Status marks: full strength = unseen, half = seen"))
            .child(
                line()
                    .child(caption("needs you"))
                    .child(mark("needs", MarkKind::Needs, false))
                    .child(mark("needs-seen", MarkKind::Needs, true))
                    .child(caption("held"))
                    .child(mark("held", MarkKind::Held, false))
                    .child(caption("failed"))
                    .child(mark("failed", MarkKind::Failed, false)),
            )
            .child(
                line()
                    .child(caption("working"))
                    .child(mark("working", MarkKind::Working, false))
                    .child(caption("ready"))
                    .child(mark("ready", MarkKind::Ready, false))
                    .child(mark("ready-seen", MarkKind::Ready, true))
                    .child(caption("idle"))
                    .child(mark("idle", MarkKind::Idle, false)),
            )
            .child(subheading("Chips and keys"))
            .child(
                line()
                    .child(Chip::new("settled", "Settled"))
                    .child(Chip::new("project", "Project").tone(ChipTone::Accent))
                    .child(Chip::new("plan", "Plan ready").tone(ChipTone::Amber))
                    .child(
                        Chip::new("passed", "Passed")
                            .tone(ChipTone::Green)
                            .icon(IconName::Check),
                    )
                    .child(Chip::new("failed", "Checks failed").tone(ChipTone::Red))
                    .child(kbd("\u{2318}"))
                    .child(kbd("\u{21e7}"))
                    .child(kbd("U")),
            )
    }

    fn buttons(&self) -> Div {
        let secondary = |id: &'static str, shown| Button::new(id, "Restart server").shown(shown);
        let primary = |id: &'static str, shown| {
            Button::new(id, "Approve plan")
                .kind(ButtonKind::Primary)
                .shown(shown)
        };
        block()
            .child(heading("Buttons: default, hover, active, focus, disabled"))
            .child(
                line()
                    .child(caption("secondary"))
                    .child(secondary("secondary", Shown::Live))
                    .child(secondary("secondary-hover", Shown::Hover))
                    .child(secondary("secondary-active", Shown::Active))
                    .child(secondary("secondary-focus", Shown::Focus))
                    .child(secondary("secondary-disabled", Shown::Live).disabled(true)),
            )
            .child(
                line()
                    .child(caption("primary"))
                    .child(primary("primary", Shown::Live))
                    .child(primary("primary-hover", Shown::Hover))
                    .child(primary("primary-focus", Shown::Focus))
                    .child(primary("primary-disabled", Shown::Live).disabled(true)),
            )
            .child(
                line()
                    .child(caption("small"))
                    .child(
                        Button::new("add-check", "Add check")
                            .small()
                            .icon(IconName::Plus),
                    )
                    .child(
                        Button::new("show-all", "Show all")
                            .small()
                            .kind(ButtonKind::Ghost),
                    )
                    .child(
                        Button::new("remove", "Remove")
                            .small()
                            .kind(ButtonKind::Danger),
                    )
                    .child(
                        Button::new("open-log", "Open log")
                            .small()
                            .kind(ButtonKind::Link),
                    ),
            )
            .child(
                line()
                    .child(caption("icon"))
                    .child(IconButton::new("add", IconName::Plus, "Add"))
                    .child(
                        IconButton::new("filters", IconName::SlidersHorizontal, "Filters")
                            .shown(Shown::Hover),
                    )
                    .child(
                        IconButton::new("sidebar", IconName::PanelLeft, "Sidebar")
                            .shown(Shown::Active),
                    )
                    .child(IconButton::new("specs", IconName::BookOpen, "Specs").on(true))
                    .child(IconButton::new("more", IconName::Ellipsis, "More")),
            )
    }

    fn fields(&self) -> Div {
        let select = |id: &'static str, state| Select::new(id, state, id).width(120.);
        block()
            .child(heading("Fields: default, hover, focus, error, disabled"))
            .child(
                line()
                    .child(select("select-off", &self.off))
                    .child(select("select-show", &self.show).shown(Shown::Focus))
                    .child(select("select-auto", &self.auto).disabled(true)),
            )
            .child(
                line()
                    .child(Stepper::new("steps", "Rounds", 2))
                    .child(Stepper::new("timeout", "Timeout", 1800).unit("s").step(60))
                    .child(Stepper::new("after", "After", 10).unit("min")),
            )
            .child(
                line()
                    .child(TextField::new("command", &self.command, "Run command").width(200.))
                    .child(
                        TextField::new("sync", &self.sync, "Setup command")
                            .width(200.)
                            .mono()
                            .shown(Shown::Focus),
                    )
                    .child(
                        TextField::new("rounds", &self.rounds, "Fix rounds")
                            .width(120.)
                            .error(true),
                    ),
            )
            .child(
                line().child(
                    search_field("search", &self.search, "Search settings", Some("\u{2318}F"))
                        .width(420.),
                ),
            )
    }

    fn switches(&self) -> Div {
        let switch = |id: &'static str| Switch::new(id, id);
        block()
            .child(heading("Switch: off, on, focus, disabled"))
            .child(
                line()
                    .child(switch("off"))
                    .child(switch("on").checked(true))
                    .child(switch("focus").checked(true).shown(Shown::Focus))
                    .child(switch("disabled-off").disabled(true))
                    .child(switch("disabled-on").checked(true).disabled(true)),
            )
            .child(subheading("Segmented and tabs"))
            .child(
                line()
                    .child(Segmented::new(
                        "scope",
                        [
                            TabItem::new("all", "All projects"),
                            TabItem::new("project", "treadle").icon(IconName::ChevronDown),
                        ],
                        "all",
                    ))
                    .child(
                        Segmented::new(
                            "view",
                            [TabItem::new("list", "List"), TabItem::new("tree", "Tree")],
                            "list",
                        )
                        .small(),
                    ),
            )
            .child(
                PanelTabs::new(
                    "inspector",
                    [
                        TabItem::new("specs", "Specs"),
                        TabItem::new("files", "Files"),
                        TabItem::new("merge", "Merge").dot(true),
                        TabItem::new("changes", "Changes").count("3"),
                    ],
                    "specs",
                )
                .w(px(420.))
                .border_1()
                .rounded(px(CONTROL_RADIUS)),
            )
    }

    fn rows(&self) -> Div {
        block()
            .child(heading("Rows: default, hover, selected, focus, dim"))
            .child(
                div()
                    .w(px(PROJECT_WIDTH))
                    .py(px(SPACE_1))
                    .bg(ink(PANEL))
                    .border_1()
                    .border_color(ink(BORDER))
                    .rounded(px(CONTROL_RADIUS))
                    .flex()
                    .flex_col()
                    .child(
                        Row::new("project", "treadle")
                            .lead(icon(IconName::ChevronDown, ICON_SM, FAINT))
                            .lead(icon(IconName::Folder, ICON, MUTED))
                            .trail(badge_dot(BADGE_DOT)),
                    )
                    .child(
                        Row::new("needs", "settings-zed-search")
                            .lead(Mark::new("mark", MarkKind::Needs))
                            .age(12, true)
                            .trail(row_count("2/5")),
                    )
                    .child(
                        Row::new("working", "daemon-down")
                            .lead(Mark::new("mark", MarkKind::Working))
                            .trail(row_count("1/5"))
                            .shown(Shown::Hover),
                    )
                    .child(
                        Row::new("ready", "attention-marks")
                            .lead(Mark::new("mark", MarkKind::Ready))
                            .trail(row_count("6/6"))
                            .selected(true),
                    )
                    .child(
                        Row::new("failed", "notify-quiet")
                            .lead(Mark::new("mark", MarkKind::Failed))
                            .trail(row_count("3/4"))
                            .shown(Shown::Focus),
                    )
                    .child(
                        Row::new("settled", "Settled")
                            .lead(icon(IconName::Archive, ICON, MUTED))
                            .trail(row_count("33"))
                            .dim(true),
                    ),
            )
    }

    fn settings(&self) -> Div {
        block().child(heading("Settings rows")).child(
            div()
                .w(px(540.))
                .flex()
                .flex_col()
                .child(section_heading("Workflow"))
                .child(
                    SettingRow::new("human-review", "Human review")
                        .description("Require your approval before a task is done.")
                        .control(Select::new(
                            "human-review-select",
                            &self.human_review,
                            "Human review",
                        )),
                )
                .child(
                    SettingRow::new("review-each", "Review each finished branch")
                        .description("Set for treadle. All projects: on.")
                        .overridden(|_, _, _| {})
                        .shown(Shown::Hover)
                        .control(
                            Switch::new("review-each-switch", "Review each finished branch")
                                .behind(HOVER),
                        ),
                )
                .child(
                    SettingRow::new("fix-rounds", "Automatic fix rounds")
                        .description("Zero disables automatic fixes.")
                        .control(Stepper::new(
                            "fix-rounds-stepper",
                            "Automatic fix rounds",
                            2,
                        )),
                ),
        )
    }

    fn floating(&self) -> Div {
        let menu_row = |id: &'static str, glyph, label: &'static str| {
            Row::new(id, label)
                .height(MENU_ROW)
                .lead(icon(glyph, ICON, MUTED))
        };
        block()
            .relative()
            .min_h(px(200.))
            .child(heading("Floating: menu and tooltip"))
            .child(
                menu()
                    .relative()
                    .top(px(28.))
                    .child(
                        menu_row("new", IconName::Plus, "New workspace\u{2026}")
                            .trail(kbd("\u{2318}N")),
                    )
                    .child(
                        menu_row("reveal", IconName::FolderOpen, "Reveal in Finder")
                            .shown(Shown::Hover),
                    )
                    .child(menu_separator())
                    .child(menu_row("start", IconName::Power, "Start server")),
            )
            .child(
                KitTooltip::new(
                    "fixture-request \u{b7} Plan ready",
                    Some("Waiting 4 min \u{b7} approve or send back".into()),
                )
                .surface()
                .absolute()
                .left(px(240.))
                .top(px(40.)),
            )
            .child(
                Callout::new(
                    CalloutTone::Amber,
                    "Plan ready.",
                    "Approve it to start work, or send it back with notes.",
                )
                .render()
                .w(px(520.))
                .mt(px(56.)),
            )
    }
}

fn section_heading_line(text: &str) -> Div {
    div()
        .text_size(px(SECTION_HEADING_TEXT))
        .font_weight(SECTION_HEADING_WEIGHT)
        .child(text.to_string())
}

impl Render for ComponentsSheet {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let blocks: [(Div, Div); 4] = [
            (self.surfaces(), self.marks()),
            (self.buttons(), self.fields()),
            (self.switches(), self.rows()),
            (self.settings(), self.floating()),
        ];
        div()
            .id("components-sheet")
            .size_full()
            .overflow_hidden()
            .bg(ink(BACKGROUND))
            .p(px(SETTINGS_CONTENT_PADDING))
            .text_size(px(UI_TEXT))
            .line_height(px(SETTINGS_ROW_LINE_HEIGHT))
            .text_color(ink(TEXT))
            .flex()
            .flex_col()
            .gap(px(SETTINGS_CONTENT_PADDING))
            .children(
                blocks
                    .into_iter()
                    .map(|(left, right)| pair(left, right).into_any_element()),
            )
    }
}

/// Opens the sheet in an app of its own and exits when its window closes.
/// The fixture calls this instead of starting a daemon.
pub(crate) fn run() -> ! {
    gpui_kit::application()
        .with_assets(crate::assets::AppAssets)
        .run(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(WIDTH), px(HEIGHT)),
                    cx,
                ))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Treadle primitives".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| ComponentsSheet::new(window, cx))
            })
            .expect("failed to open the components window");
            cx.activate(true);
        });
    std::process::exit(0)
}

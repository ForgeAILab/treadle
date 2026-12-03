use crate::theme::ICON;
use gpui_cn::Icon;
use gpui_kit::*;

pub(crate) fn plan_icon() -> Icon {
    Icon::from(gpui_kit::assets::IconName::ListChecks).size(px(ICON))
}

pub(crate) fn observed_icon(icon: Icon) -> AnyElement {
    #[cfg(test)]
    {
        use gpui_kit::test::TestSupportExt as _;
        let mut icon = icon;
        let facts = icon_facts(&mut icon);
        div()
            .id("status-icon")
            .test_support()
            .role(Role::Label)
            .aria_label("Status icon")
            .aria_description(facts)
            .size(px(ICON))
            .flex_none()
            .child(icon)
            .into_any_element()
    }
    #[cfg(not(test))]
    icon.into_any_element()
}

pub(crate) fn observed_glyph(mark: &'static str, color: u32) -> Div {
    #[cfg(test)]
    let child = {
        use gpui_kit::test::TestSupportExt as _;
        div()
            .id("status-glyph")
            .test_support()
            .role(Role::Label)
            .aria_label(mark)
            .aria_description(format!("{color:06x}"))
            .child(mark)
            .into_any_element()
    };
    #[cfg(not(test))]
    let child = mark.into_any_element();
    div()
        .w(px(ICON))
        .flex_none()
        .text_size(px(14.))
        .line_height(px(16.))
        .text_color(rgb(color))
        .child(child)
}

#[cfg(test)]
fn icon_facts(icon: &mut Icon) -> String {
    let source = format!("{:?}", icon.source());
    let style = icon.style();
    format!(
        "{source}; ink={:?}; size={:?}",
        style.text.color, style.size
    )
}

#[cfg(test)]
mod contract {
    use super::*;
    use crate::{theme::*, workspaces};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) enum Row {
        Project,
        Default,
        Workspace,
        Overlap,
        Agent,
        Reviewer,
        Shell,
        Run,
        Check,
        SpecTask,
        SpecModule,
        SpecArchitecture,
        SpecGoal,
        SpecReview,
        CenterTab,
        ReportChip,
        MergeTab,
    }
    #[derive(Clone, Copy, Debug)]
    pub(super) enum Image {
        Folder,
        House,
        Branch,
        Merge,
        Cli,
        Terminal,
        Play,
        Box,
        Network,
        BookOpen,
        ListChecks,
        TriangleAlert,
        Glyph(&'static str),
        Same,
        NoIcon,
    }
    #[derive(Clone, Copy, Debug)]
    pub(super) enum Ink {
        Muted,
        Accent,
        Amber,
        Green,
        Red,
        Identity,
        Inherit,
        Same,
    }
    #[derive(Clone, Copy, Debug)]
    pub(super) enum Dot {
        None,
        Badge(Ink),
        Trailing(Ink),
        Indicator(Ink),
        Same,
    }
    #[derive(Clone, Copy, Debug)]
    pub(super) struct Rule {
        pub rows: &'static [Row],
        pub states: &'static [&'static str],
        pub image: Image,
        pub ink: Ink,
        pub dot: Dot,
        pub trailing: Option<&'static str>,
        pub dim: bool,
    }
    macro_rules! rule {
        ($rows:expr,$states:expr,$image:expr,$ink:ident,$dot:expr,$trailing:expr) => {
            Rule {
                rows: $rows,
                states: $states,
                image: $image,
                ink: Ink::$ink,
                dot: $dot,
                trailing: $trailing,
                dim: false,
            }
        };
    }
    use self::Image::*;
    use Dot::{Badge, Trailing};
    use Ink::{Accent, Amber, Green, Muted, Red};
    use Row::*;

    pub(super) const MARKS: &[Rule] = &[
        rule!(
            &[Overlap],
            &["conflicting_overlap", "resolving_overlap"],
            TriangleAlert,
            Amber,
            Dot::None,
            None
        ),
        rule!(
            &[Overlap],
            &[
                "clean_overlap",
                "pending_overlap",
                "unavailable_overlap",
                "ignored_overlap"
            ],
            NoIcon,
            Muted,
            Dot::None,
            None
        ),
        rule!(
            &[Project],
            &["working"],
            Folder,
            Inherit,
            Badge(Green),
            None
        ),
        rule!(
            &[Project],
            &["idle", "reconnecting"],
            Folder,
            Inherit,
            Badge(Muted),
            None
        ),
        rule!(
            &[Project],
            &["waiting"],
            Folder,
            Inherit,
            Badge(Amber),
            None
        ),
        rule!(
            &[Project],
            &["disconnected"],
            Folder,
            Inherit,
            Badge(Red),
            None
        ),
        rule!(
            &[Project],
            &["check_waiting"],
            Folder,
            Inherit,
            Badge(Muted),
            Some("Clock (MUTED)")
        ),
        rule!(
            &[Default],
            &[
                "starting",
                "setting_up",
                "working",
                "reviewing",
                "fixing",
                "checking"
            ],
            House,
            Muted,
            Badge(Green),
            None
        ),
        rule!(
            &[Default],
            &[
                "draft",
                "idle",
                "hibernated",
                "exited",
                "done",
                "workspace_wait",
                "review_queued"
            ],
            House,
            Muted,
            Badge(Muted),
            None
        ),
        rule!(
            &[Default],
            &["plan_pending"],
            ListChecks,
            Amber,
            Badge(Amber),
            Some("◐")
        ),
        rule!(
            &[Default],
            &[
                "waiting",
                "no_plan",
                "changes",
                "review_blocked",
                "awaiting_you",
                "agent_error"
            ],
            House,
            Amber,
            Badge(Amber),
            Some("◐")
        ),
        rule!(
            &[Default],
            &["retrying"],
            House,
            Muted,
            Badge(Muted),
            Some("◐")
        ),
        rule!(
            &[Default],
            &["stuck", "setup_failed", "blocked"],
            House,
            Amber,
            Badge(Amber),
            Some("!")
        ),
        rule!(
            &[Workspace],
            &[
                "starting",
                "setting_up",
                "working",
                "reviewing",
                "fixing",
                "checking",
                "merging"
            ],
            Branch,
            Muted,
            Badge(Green),
            None
        ),
        rule!(
            &[Workspace],
            &[
                "draft",
                "idle",
                "hibernated",
                "exited",
                "done",
                "workspace_wait",
                "review_queued",
                "ready",
                "merge_queued"
            ],
            Branch,
            Muted,
            Badge(Muted),
            None
        ),
        rule!(
            &[Workspace],
            &["plan_pending"],
            ListChecks,
            Amber,
            Badge(Amber),
            Some("◐")
        ),
        rule!(
            &[Workspace],
            &[
                "waiting",
                "no_plan",
                "changes",
                "review_blocked",
                "awaiting_you",
                "held",
                "main_failing",
                "queue_stopped",
                "agent_error"
            ],
            Branch,
            Amber,
            Badge(Amber),
            Some("◐")
        ),
        rule!(
            &[Workspace],
            &["retrying"],
            Branch,
            Muted,
            Badge(Muted),
            Some("◐")
        ),
        rule!(
            &[Workspace],
            &[
                "stuck",
                "setup_failed",
                "blocked",
                "conflicts",
                "check_failed"
            ],
            Branch,
            Amber,
            Badge(Amber),
            Some("!")
        ),
        rule!(&[Workspace], &["merged"], Merge, Muted, Badge(Muted), None),
        rule!(
            &[Workspace],
            &["settled_unmerged"],
            Branch,
            Muted,
            Dot::None,
            None
        ),
        rule!(
            &[Workspace],
            &["settled_merged"],
            Merge,
            Muted,
            Dot::None,
            None
        ),
        rule!(
            &[Workspace],
            &["check_waiting"],
            Branch,
            Muted,
            Badge(Muted),
            Some("Clock (MUTED)")
        ),
        rule!(
            &[Agent, Reviewer],
            &["starting", "working", "checking"],
            Cli,
            Identity,
            Badge(Green),
            None
        ),
        rule!(
            &[Agent, Reviewer],
            &["draft", "idle", "exited"],
            Cli,
            Identity,
            Badge(Muted),
            None
        ),
        Rule {
            rows: &[Agent, Reviewer],
            states: &["hibernated", "paused"],
            image: Cli,
            ink: Ink::Identity,
            dot: Badge(Muted),
            trailing: None,
            dim: true,
        },
        rule!(
            &[Agent, Reviewer],
            &["waiting", "retrying", "agent_error"],
            Cli,
            Identity,
            Badge(Amber),
            Some("◐")
        ),
        rule!(
            &[Agent, Reviewer],
            &["stuck"],
            Cli,
            Identity,
            Badge(Amber),
            Some("!")
        ),
        rule!(
            &[Shell],
            &["working"],
            Terminal,
            Inherit,
            Badge(Green),
            None
        ),
        rule!(
            &[Shell],
            &["idle", "exited"],
            Terminal,
            Inherit,
            Badge(Muted),
            None
        ),
        rule!(&[Run], &["working"], Play, Inherit, Badge(Green), None),
        rule!(
            &[Run],
            &["idle", "exited"],
            Play,
            Inherit,
            Badge(Muted),
            None
        ),
        rule!(
            &[Check],
            &["waiting", "idle"],
            Terminal,
            Inherit,
            Badge(Muted),
            None
        ),
        rule!(
            &[Check],
            &["working"],
            Terminal,
            Inherit,
            Badge(Accent),
            None
        ),
        rule!(&[Check], &["passed"], Terminal, Inherit, Badge(Green), None),
        rule!(&[Check], &["failed"], Terminal, Inherit, Badge(Red), None),
        rule!(
            &[SpecTask],
            &["starting", "setting_up", "working", "checking", "reviewing"],
            Glyph("●"),
            Accent,
            Dot::None,
            None
        ),
        rule!(
            &[SpecTask],
            &["merging"],
            Glyph("●"),
            Green,
            Dot::None,
            None
        ),
        rule!(&[SpecTask], &["draft"], Glyph("·"), Muted, Dot::None, None),
        rule!(&[SpecTask], &["idle"], Glyph("○"), Muted, Dot::None, None),
        rule!(
            &[SpecTask],
            &["hibernated"],
            Glyph("◇"),
            Muted,
            Dot::None,
            None
        ),
        rule!(&[SpecTask], &["exited"], Glyph("✕"), Red, Dot::None, None),
        rule!(
            &[SpecTask],
            &[
                "setup_failed",
                "stuck",
                "blocked",
                "conflicts",
                "check_failed"
            ],
            Glyph("!"),
            Amber,
            Dot::None,
            None
        ),
        rule!(
            &[SpecTask],
            &[
                "waiting",
                "no_plan",
                "plan_pending",
                "changes",
                "review_blocked",
                "held",
                "queue_stopped",
                "agent_error"
            ],
            Glyph("◐"),
            Amber,
            Dot::None,
            None
        ),
        rule!(&[SpecTask], &["fixing"], Glyph("◐"), Green, Dot::None, None),
        rule!(
            &[SpecTask],
            &["retrying"],
            Glyph("◐"),
            Muted,
            Dot::None,
            None
        ),
        rule!(
            &[SpecTask],
            &["awaiting_you"],
            Glyph("◐"),
            Accent,
            Dot::None,
            None
        ),
        rule!(
            &[SpecTask],
            &["done", "ready"],
            Glyph("✓"),
            Green,
            Dot::None,
            None
        ),
        rule!(
            &[SpecTask],
            &["merged", "settled"],
            Glyph("✓"),
            Muted,
            Dot::None,
            None
        ),
        rule!(
            &[SpecTask],
            &["workspace_wait", "review_queued"],
            Glyph("◷"),
            Muted,
            Dot::None,
            None
        ),
        rule!(
            &[SpecTask],
            &["merge_queued"],
            Glyph("◷"),
            Green,
            Dot::None,
            None
        ),
        rule!(&[SpecModule], &["quiet"], Box, Inherit, Dot::None, None),
        rule!(
            &[SpecModule],
            &["working"],
            Box,
            Inherit,
            Trailing(Accent),
            Some("●")
        ),
        rule!(
            &[SpecModule],
            &["waiting"],
            Box,
            Inherit,
            Trailing(Amber),
            Some("●")
        ),
        rule!(
            &[SpecArchitecture],
            &["quiet"],
            Network,
            Inherit,
            Dot::None,
            None
        ),
        rule!(
            &[SpecArchitecture],
            &["working"],
            Network,
            Inherit,
            Trailing(Accent),
            Some("●")
        ),
        rule!(
            &[SpecArchitecture],
            &["waiting"],
            Network,
            Inherit,
            Trailing(Amber),
            Some("●")
        ),
        rule!(&[SpecGoal], &["quiet"], BookOpen, Inherit, Dot::None, None),
        rule!(
            &[SpecGoal],
            &["working"],
            BookOpen,
            Inherit,
            Trailing(Accent),
            Some("●")
        ),
        rule!(
            &[SpecGoal],
            &["waiting"],
            BookOpen,
            Inherit,
            Trailing(Amber),
            Some("●")
        ),
        rule!(
            &[SpecReview],
            &["running"],
            Glyph("◐"),
            Accent,
            Dot::None,
            None
        ),
        rule!(
            &[SpecReview],
            &["passed"],
            Glyph("✓"),
            Green,
            Dot::None,
            None
        ),
        rule!(
            &[SpecReview],
            &["changes"],
            Glyph("!"),
            Amber,
            Dot::None,
            None
        ),
        rule!(&[SpecReview], &["failed"], Glyph("×"), Red, Dot::None, None),
        rule!(
            &[SpecReview],
            &["pending"],
            Glyph("○"),
            Muted,
            Dot::None,
            None
        ),
        rule!(&[CenterTab], &["Plan"], ListChecks, Muted, Dot::None, None),
        rule!(
            &[CenterTab],
            &["agent, reviewer, shell, Run, Check: all states"],
            Image::Same,
            Same,
            Dot::Same,
            None
        ),
        rule!(
            &[ReportChip],
            &["workspace, Default, agent: all states"],
            Image::Same,
            Same,
            Dot::Same,
            None
        ),
        rule!(
            &[MergeTab],
            &["empty"],
            Image::NoIcon,
            Inherit,
            Dot::None,
            None
        ),
        rule!(
            &[MergeTab],
            &[
                "selected_repair",
                "selected_repair_with_unattended",
                "selected_guest_repair",
                "aggregate_work"
            ],
            Image::NoIcon,
            Inherit,
            Dot::Indicator(Accent),
            None
        ),
        rule!(
            &[MergeTab],
            &["selected_unattended", "aggregate_unattended"],
            Image::NoIcon,
            Inherit,
            Dot::Indicator(Amber),
            None
        ),
    ];

    impl Row {
        fn label(self) -> &'static str {
            match self {
                Project => "Project",
                Default => "Default workspace",
                Workspace => "Workspace / branch",
                Overlap => "Workspace overlap",
                Agent => "Agent",
                Reviewer => "Reviewer agent",
                Shell => "Shell",
                Run => "Run",
                Check => "Check",
                SpecTask => "Specs task",
                SpecModule => "Specs module",
                SpecArchitecture => "Specs architecture",
                SpecGoal => "Specs goal",
                SpecReview => "Specs review",
                CenterTab => "Center tab",
                ReportChip => "Report chip",
                MergeTab => "Merge inspector tab",
            }
        }
    }
    impl Image {
        pub(super) fn path(self, agent: &str) -> SharedString {
            use gpui_kit::assets::IconName;
            match self {
                Folder => IconName::Folder.path(),
                House => IconName::House.path(),
                Branch => IconName::GitBranch.path(),
                Merge => IconName::GitMerge.path(),
                Cli => workspaces::identity(Some(agent)).icon,
                Terminal => IconName::Terminal.path(),
                Play => IconName::Play.path(),
                Box => IconName::Box.path(),
                Network => IconName::Network.path(),
                BookOpen => IconName::BookOpen.path(),
                ListChecks => IconName::ListChecks.path(),
                TriangleAlert => IconName::TriangleAlert.path(),
                _ => panic!("glyph has no SVG path"),
            }
        }
        fn label(self) -> String {
            match self {
                Branch => "GitBranch".into(),
                Merge => "GitMerge".into(),
                Glyph(mark) => format!("`{mark}`"),
                Cli => "CLI logo".into(),
                Image::Same => "Same as associated row".into(),
                Image::NoIcon => "none".into(),
                other => format!("{other:?}"),
            }
        }
    }
    impl Ink {
        pub(super) fn color(self, agent: &str) -> u32 {
            match self {
                Muted => MUTED,
                Accent => ACCENT,
                Amber => AMBER,
                Green => GREEN,
                Red => RED,
                Ink::Identity => workspaces::identity(Some(agent)).tint,
                Ink::Inherit => TEXT,
                Ink::Same => panic!("tab delegates its ink"),
            }
        }
        fn label(self) -> &'static str {
            match self {
                Muted => "MUTED",
                Accent => "ACCENT",
                Amber => "AMBER",
                Green => "GREEN",
                Red => "RED",
                Ink::Identity => "CLI colour",
                Ink::Inherit => "row ink",
                Ink::Same => "Same as row",
            }
        }
    }
    pub(super) fn markdown() -> String {
        let mut text = "| Row | State | Icon | Icon ink | Dot colour | Trailing mark | Name |\n|---|---|---|---|---|---|---|\n".to_string();
        for rule in MARKS {
            let rows = rule
                .rows
                .iter()
                .map(|row| row.label())
                .collect::<Vec<_>>()
                .join(" / ");
            let dot = match rule.dot {
                Dot::None => "none".into(),
                Badge(ink) => ink.label().into(),
                Trailing(ink) => format!("{} (trailing)", ink.label()),
                Dot::Indicator(ink) => format!("{} (indicator)", ink.label()),
                Dot::Same => "Same as row".into(),
            };
            text.push_str(&format!(
                "| {rows} | {} | {} | {} | {dot} | {} | {} |\n",
                rule.states.join(", "),
                rule.image.label(),
                rule.ink.label(),
                rule.trailing.unwrap_or("none"),
                if rule.dim { "MUTED" } else { "normal" }
            ));
        }
        text.push_str(&format!("\nSVG icons are {ICON}px. Badge dots are {BADGE_DOT}px with a {BADGE_RING}px background ring and {BADGE_OVERHANG}px overhang.\n"));
        text.push_str(&format!(
            "The Merge inspector indicator is {BADGE_DOT}px without a ring.\n"
        ));
        text.push_str("Workspace and Default trailing ◐ marks use the activity dot's ink, including\nmuted retries and seen needs. All workspace surfaces aggregate members' seen\nstate with the same workspace-level helper.\n");
        text.push_str(&format!("MUTED `#{MUTED:06x}`; ACCENT `#{ACCENT:06x}`; GREEN `#{GREEN:06x}`; RED `#{RED:06x}`; AMBER `#{AMBER:06x}`.\n"));
        text.push_str("Merged workspaces add a small verified check until settled. Settled workspaces have no activity dot.\nWorkspace rows show only the name. Hovering the row shows `<name> (<id>)`;\nDefault shows just its name. The row tooltip omits the title, branch, progress\nand status; status marks keep their own tooltips, and details stay in the Report.\nAgent badges stay at normal opacity when names are muted. Ended non-Check terminal views retain 55% opacity.\nCenter tabs share their row's icon and dot, with no trailing status mark. Active/inactive tab chrome keeps its existing ink.\nReport chips share their workspace, Default or agent row's icon and dot, without trailing text marks or the merged check. Their coloured label names the state.\nVisible ACCENT/GREEN Specs busy dots breathe together at 15Hz over a 2s cycle, from 40% to 100% opacity; reduced motion uses full opacity.\nSpecs metadata tags (draft, stale, deprecated), progress, ports, menus and close buttons retain their existing layout.\n");
        text
    }
}

#[cfg(test)]
mod tests;

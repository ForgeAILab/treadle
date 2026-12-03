//! Measurements from Zed's UI primitives; surfaces from zed-ref.png.

use gpui_cn::{Theme, ThemeMode};
use gpui_kit::{App, Div, FontWeight, Pixels, Point, SharedString, Styled, div, point, px, rgb};

use crate::terminal_colors::TerminalSettings;
pub const BACKGROUND: u32 = crate::terminal_colors::DEFAULT_BACKGROUND;
pub const TEXT: u32 = crate::terminal_colors::DEFAULT_FOREGROUND;
pub const PANEL: u32 = 0x0e0f11;
pub const TAB_BAR: u32 = 0x202226;
pub const CHROME: u32 = 0x303236;
pub const BORDER: u32 = 0x30343b;
pub const GUIDE: u32 = 0x252a32;
pub const MUTED: u32 = 0xa0a4ab;
pub const ACCENT: u32 = 0x74ade8;
pub const SELECTED: u32 = 0x293b5b;
pub const HOVER: u32 = 0x242a33;
pub const GREEN: u32 = 0xa1c181;
pub const AMBER: u32 = 0xdec184;
pub const RED: u32 = 0xd07277;
pub const CLAUDE_ORANGE: u32 = 0xd97757;
pub const FIELD: u32 = 0x15181d;
pub const POPOVER: u32 = 0x1a1d22;
pub const FAINT: u32 = 0x6e737b;
/// Tints are 0xRRGGBBAA for `rgba`: the color at 14% (accent) or 12% alpha,
/// rounded to the nearest byte.
pub const ACCENT_SOFT: u32 = 0x74ade824;
pub const AMBER_SOFT: u32 = 0xdec1841f;
pub const RED_SOFT: u32 = 0xd072771f;
pub const GREEN_SOFT: u32 = 0xa1c1811f;
/// Diff filler cells beside added or removed lines, also the fold rows.
pub const DIFF_FILLER: u32 = 0x13161c;
/// Changed words inside diff rows, at 42% (red) and 38% (green) alpha.
pub const RED_WORD: u32 = 0xd072776b;
pub const GREEN_WORD: u32 = 0xa1c18161;

pub const SPACE_1: f32 = 4.;
pub const SPACE_2: f32 = 8.;
pub const SPACE_3: f32 = 12.;
pub const SPACE_4: f32 = 16.;
pub const INDENT: f32 = 14.;
pub const TREE_INDENT: f32 = 18.;
pub const TREE_TRAILING_WIDTH: f32 = 88.;
pub const TREE_SELECTED_OPACITY: f32 = 0.35;
pub const ICON: f32 = 14.;
pub const ICON_SM: f32 = 12.;
pub const ICON_LG: f32 = 16.;
pub const BADGE_DOT: f32 = 6.;
pub const BADGE_RING: f32 = 1.5;
pub const BADGE_OVERHANG: f32 = 2.;
pub const CONTROL: f32 = 24.;
pub const ROW: f32 = 28.;
pub const FIELD_HEIGHT: f32 = 28.;
pub const TAB_HEIGHT: f32 = 32.;
pub const TITLE_HEIGHT: f32 = 34.;
pub const TRAFFIC_LIGHT_SIZE: f32 = 16.;
pub const TRAFFIC_LIGHT_PADDING: f32 = if cfg!(macos_sdk_26_or_later) {
    78.
} else {
    71.
};

pub fn traffic_light_position() -> Point<Pixels> {
    let inset = (TITLE_HEIGHT - TRAFFIC_LIGHT_SIZE) / 2.;
    point(px(inset), px(inset))
}
pub const STATUS_HEIGHT: f32 = 28.;
pub const UI_TEXT: f32 = 13.;
pub const SMALL_TEXT: f32 = 12.;
pub const DETAIL_TEXT: f32 = 11.;
pub const PAGE_TITLE_TEXT: f32 = 18.;
pub const SECTION_HEADING_TEXT: f32 = 13.;
pub const STAT_VALUE_TEXT: f32 = 20.;
pub const PAGE_TITLE_WEIGHT: FontWeight = FontWeight::MEDIUM;
pub const SECTION_HEADING_WEIGHT: FontWeight = FontWeight::SEMIBOLD;
pub const STAT_VALUE_WEIGHT: FontWeight = FontWeight::MEDIUM;
pub const BODY_LINE_HEIGHT: f32 = 20.;
pub const BODY_MAX_WIDTH: f32 = 680.;
pub const SECTION_SPACE: f32 = 24.;
pub const REPORT_SCREENSHOT_WIDTH: f32 = 240.;
pub const REPORT_SCREENSHOT_HEIGHT: f32 = 150.;
pub const TOOLTIP_MAX_WIDTH: f32 = 320.;
pub const PROJECT_WIDTH: f32 = 250.;
pub const INSPECTOR_WIDTH: f32 = 380.;
pub const SETTINGS_WIDTH: f32 = 900.;
pub const SETTINGS_HEIGHT: f32 = 750.;
pub const SETTINGS_NAV_WIDTH: f32 = 226.;
pub const SETTINGS_SELECT_WIDTH: f32 = 220.;
pub const SETTINGS_NUMBER_WIDTH: f32 = 88.;
pub const SETTINGS_CONTENT_PADDING: f32 = 32.;
pub const SETTINGS_NAV_PADDING: f32 = 10.;
pub const NAV_CHILD: f32 = 24.;
pub const SETTINGS_NAV_LABEL_INSET: f32 = SPACE_2 + CONTROL + SPACE_2 + ICON + SPACE_2;
pub const SETTINGS_ROW_PADDING: f32 = 10.;
pub const SETTINGS_ROW_MIN_HEIGHT: f32 = 40.;
pub const SETTINGS_SETTLED_ROW_HEIGHT: f32 = 36.;
pub const SETTINGS_ROW_CONTROL_GAP: f32 = 24.;
pub const HOVER_BLEED: f32 = 8.;
pub const SETTINGS_RESET_SIZE: f32 = 20.;
pub const SETTINGS_ROW_DESCRIPTION_GAP: f32 = 2.;
pub const SETTINGS_ROW_LINE_HEIGHT: f32 = 16.;
pub const SETTINGS_SECTION_SPACE: f32 = 20.;
pub const SETTINGS_SECTION_BODY_GAP: f32 = 0.;
pub const SETTINGS_SECTION_RULE_GAP: f32 = 6.;
pub const SETTINGS_HEADER_HEIGHT: f32 = 22.;
pub const SETTINGS_HEADER_TOP: f32 = 24.;
pub const SETTINGS_PAGE_TITLE_GAP: f32 = 16.;
pub const SETTINGS_TITLE_LINE_HEIGHT: f32 = 24.;
pub const SETTINGS_TITLE_SECTION_GAP: f32 = 16.;
pub const SETTINGS_SEARCH_TOP: f32 = 40.;
pub const SETTINGS_NAV_SEARCH_GAP: f32 = 12.;
pub const SETTINGS_CHIP_RADIUS: f32 = 4.;
pub const SETTINGS_SCOPE_RADIUS: f32 = 6.;
pub const SETTINGS_SCOPE_PADDING: f32 = 2.;
pub const SETTINGS_SCOPE_SEGMENT_HEIGHT: f32 = 24.;
pub const SETTINGS_SCOPE_SEGMENT_RADIUS: f32 = 4.;
pub const SETTINGS_SELECT_MIN_WIDTH: f32 = 120.;
pub const ROW_INSET: f32 = 4.;
pub const ROW_RADIUS: f32 = 3.;
pub const CONTROL_RADIUS: f32 = 6.;
pub const TERMINAL_PADDING_X: f32 = 9.;
pub const TERMINAL_PADDING_Y: f32 = 5.;
pub const LINE_TERMINAL: f32 = 16.;
pub const EMPTY_WORDMARK: f32 = 32.;
pub const EMPTY_APP_ICON: f32 = 96.;
pub const EMPTY_APP_TITLE: f32 = 20.;
pub const EMPTY_MAX_WIDTH: f32 = 540.;
pub const EMPTY_PROJECT_WIDTH: f32 = 240.;
pub const EMPTY_PROJECT_HEIGHT: f32 = 132.;
pub const EMPTY_AGENT_WIDTH: f32 = 112.;
pub const EMPTY_AGENT_HEIGHT: f32 = 80.;

pub fn page_title(text: impl Into<SharedString>) -> Div {
    use gpui_kit::ParentElement;
    div()
        .text_size(px(PAGE_TITLE_TEXT))
        .font_weight(PAGE_TITLE_WEIGHT)
        .text_color(rgb(TEXT))
        .whitespace_normal()
        .child(text.into())
}

pub fn section_heading(text: impl Into<SharedString>) -> Div {
    use gpui_kit::ParentElement;
    div()
        .text_size(px(SECTION_HEADING_TEXT))
        .font_weight(SECTION_HEADING_WEIGHT)
        .text_color(rgb(TEXT))
        .child(text.into())
}

pub fn stat_value(text: impl Into<SharedString>) -> Div {
    use gpui_kit::ParentElement;
    div()
        .text_size(px(STAT_VALUE_TEXT))
        .font_weight(STAT_VALUE_WEIGHT)
        .text_color(rgb(TEXT))
        .child(text.into())
}

pub fn terminal_colors(settings: &TerminalSettings) -> gpui_cn::terminal::TerminalColors {
    use gpui_cn::terminal::{TerminalColors, frame::Rgb};
    let to_rgb = |color: u32| Rgb((color >> 16) as u8, (color >> 8) as u8, color as u8);
    let mut colors = TerminalColors::new(to_rgb(settings.foreground), to_rgb(settings.background))
        .with_cursor(to_rgb(settings.cursor));
    for (index, color) in settings.ansi.into_iter().enumerate() {
        colors = colors.with_palette_entry(index as u8, to_rgb(color));
    }
    colors
}

pub fn init(cx: &mut App) {
    if cx.try_global::<gpui_kit::component::Theme>().is_none() {
        gpui_kit::component::init(cx);
    }
    gpui_kit::component::Theme::change(gpui_kit::component::ThemeMode::Dark, None, cx);
    gpui_kit::component::Theme::update(cx, |theme| {
        theme.colors.background = rgb(BACKGROUND).into();
        theme.colors.foreground = rgb(TEXT).into();
        theme.colors.muted_foreground = rgb(MUTED).into();
        theme.colors.caret = rgb(ACCENT).into();
        theme.colors.selection = rgb(SELECTED).into();
        theme.colors.border = rgb(BORDER).into();
        theme.colors.input = rgb(BORDER).into();
        theme.font_size = px(UI_TEXT);
        theme.mono_font_family = "JetBrains Mono".into();
        theme.mono_font_size = px(UI_TEXT);
        let highlight = std::sync::Arc::make_mut(&mut theme.highlight_theme);
        highlight.style.editor_background = Some(rgb(BACKGROUND).into());
        highlight.style.editor_foreground = Some(rgb(TEXT).into());
        highlight.style.editor_gutter_background = Some(rgb(PANEL).into());
        highlight.style.editor_line_number = Some(rgb(MUTED).into());
        highlight.style.editor_active_line_number = Some(rgb(TEXT).into());
        highlight.style.editor_active_line = Some(rgb(HOVER).into());
        highlight.style.editor_invisible = Some(rgb(GUIDE).into());
        let mut syntax = serde_json::to_value(&highlight.style.syntax).expect("syntax theme");
        for (name, style) in syntax.as_object_mut().expect("syntax colors") {
            let token = if name.starts_with("comment") || name.starts_with("punctuation") {
                MUTED
            } else if name.starts_with("string") {
                GREEN
            } else if name.starts_with("keyword") || name.starts_with("function") {
                ACCENT
            } else if [
                "number",
                "boolean",
                "constant",
                "type",
                "constructor",
                "attribute",
            ]
            .iter()
            .any(|prefix| name.starts_with(prefix))
            {
                AMBER
            } else {
                TEXT
            };
            *style = serde_json::json!({"color":format!("#{token:06x}")});
        }
        highlight.style.syntax = serde_json::from_value(syntax).expect("token colors");
    });
    Theme::update(cx, |theme| {
        theme.mode = ThemeMode::Dark;
        theme.dark.surface = rgb(BACKGROUND).into();
        theme.dark.ink = rgb(TEXT).into();
        theme.dark.accent = rgb(ACCENT).into();
        theme.dark.semantic.success = rgb(GREEN).into();
        theme.dark.semantic.warning = rgb(AMBER).into();
        theme.dark.semantic.destructive = rgb(RED).into();
        theme.ui_font_size = px(UI_TEXT);
        theme.shadow = false;
        // Menus, select lists and popovers take the select's corners.
        theme.menu_radius = Some(px(CONTROL_RADIUS));
        theme.menu_row_radius = Some(px(ROW_RADIUS));
    });
}

#[cfg(test)]
mod tests {
    use crate::assets::AppAssets;
    use gpui_kit::{AssetSource, assets::IconName};

    #[test]
    fn terminal_theme_matches_daemon_defaults_and_ghosttys_palette() {
        let settings = super::TerminalSettings::default();
        use gpui_cn::terminal::{TerminalColors, frame::Rgb};
        let colors = super::terminal_colors(&settings);
        let packed = |Rgb(r, g, b)| u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b);
        assert_eq!(packed(colors.foreground()), settings.foreground);
        assert_eq!(packed(colors.background()), settings.background);
        assert_eq!(packed(colors.cursor().unwrap()), settings.cursor);
        assert_eq!(colors.palette(), TerminalColors::default().palette());
        assert_eq!(
            colors.palette()[..16]
                .iter()
                .copied()
                .map(packed)
                .collect::<Vec<_>>(),
            settings.ansi
        );
    }

    #[gpui_kit::test]
    fn menus_dropdowns_and_popovers_take_the_selects_radius(cx: &mut gpui_kit::TestAppContext) {
        use gpui_cn::ActiveTheme as _;
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            super::init(cx);
            let theme = cx.theme();
            assert_eq!(theme.menu_radius, gpui_kit::px(super::CONTROL_RADIUS));
            assert_eq!(theme.menu_row_radius, gpui_kit::px(super::ROW_RADIUS));
        });
    }

    #[test]
    fn traffic_lights_are_centered_in_the_title_bar() {
        let y = f32::from(super::traffic_light_position().y);
        assert_eq!(y + super::TRAFFIC_LIGHT_SIZE / 2., super::TITLE_HEIGHT / 2.);
        assert_eq!(y, 9.);
    }

    #[test]
    fn dock_and_header_icons_are_embedded_in_the_registered_asset_source() {
        for name in [
            IconName::X,
            IconName::BookOpen,
            IconName::Files,
            IconName::File,
            IconName::Folder,
            IconName::PanelLeft,
            IconName::PanelLeftClose,
            IconName::Terminal,
            IconName::GitBranch,
            IconName::ChevronDown,
            IconName::ChevronRight,
            IconName::CircleCheck,
            IconName::CircleAlert,
            IconName::House,
            IconName::Moon,
            IconName::Sun,
            IconName::TriangleAlert,
            IconName::Archive,
            IconName::ArchiveRestore,
            IconName::Square,
            IconName::Copy,
            IconName::RotateCcw,
            IconName::FolderOpen,
        ] {
            let path = name.path();
            assert!(AppAssets.load(&path).unwrap().is_some(), "missing {path}");
        }
    }

    /// `docs/design/tokens.css` names the constant each value mirrors in the
    /// comment after it. These tests keep the two from drifting.
    mod design_tokens {
        use super::super::*;

        const TOKENS_CSS: &str = include_str!("../../docs/design/tokens.css");

        #[derive(Clone, Copy, Debug, PartialEq)]
        enum Value {
            Color(u32),
            /// 0xRRGGBBAA, the alpha rounded to the nearest byte.
            Rgba(u32),
            Px(f32),
        }

        /// The constants a value is checked against. Colors are 0xRRGGBB.
        fn rust_value(name: &str) -> Option<Value> {
            use Value::*;
            Some(match name {
                "BACKGROUND" => Color(BACKGROUND),
                "PANEL" => Color(PANEL),
                "TAB_BAR" => Color(TAB_BAR),
                "CHROME" => Color(CHROME),
                "HOVER" => Color(HOVER),
                "SELECTED" => Color(SELECTED),
                "BORDER" => Color(BORDER),
                "GUIDE" => Color(GUIDE),
                "TEXT" => Color(TEXT),
                "MUTED" => Color(MUTED),
                "ACCENT" => Color(ACCENT),
                "GREEN" => Color(GREEN),
                "AMBER" => Color(AMBER),
                "RED" => Color(RED),
                "CLAUDE_ORANGE" => Color(CLAUDE_ORANGE),
                "FIELD" => Color(FIELD),
                "POPOVER" => Color(POPOVER),
                "FAINT" => Color(FAINT),
                "ACCENT_SOFT" => Rgba(ACCENT_SOFT),
                "AMBER_SOFT" => Rgba(AMBER_SOFT),
                "RED_SOFT" => Rgba(RED_SOFT),
                "GREEN_SOFT" => Rgba(GREEN_SOFT),
                "LINE_TERMINAL" => Px(LINE_TERMINAL),
                "SPACE_4" => Px(SPACE_4),
                "ICON_SM" => Px(ICON_SM),
                "ICON_LG" => Px(ICON_LG),
                "FIELD_HEIGHT" => Px(FIELD_HEIGHT),
                "NAV_CHILD" => Px(NAV_CHILD),
                "HOVER_BLEED" => Px(HOVER_BLEED),
                "CONTROL_RADIUS" => Px(CONTROL_RADIUS),
                "UI_TEXT" => Px(UI_TEXT),
                "SMALL_TEXT" => Px(SMALL_TEXT),
                "DETAIL_TEXT" => Px(DETAIL_TEXT),
                "PAGE_TITLE_TEXT" => Px(PAGE_TITLE_TEXT),
                "SECTION_HEADING_TEXT" => Px(SECTION_HEADING_TEXT),
                "STAT_VALUE_TEXT" => Px(STAT_VALUE_TEXT),
                "BODY_LINE_HEIGHT" => Px(BODY_LINE_HEIGHT),
                "SETTINGS_ROW_LINE_HEIGHT" => Px(SETTINGS_ROW_LINE_HEIGHT),
                "SPACE_1" => Px(SPACE_1),
                "SPACE_2" => Px(SPACE_2),
                "SPACE_3" => Px(SPACE_3),
                "SECTION_SPACE" => Px(SECTION_SPACE),
                "SETTINGS_CONTENT_PADDING" => Px(SETTINGS_CONTENT_PADDING),
                "INDENT" => Px(INDENT),
                "TREE_INDENT" => Px(TREE_INDENT),
                "ICON" => Px(ICON),
                "CONTROL" => Px(CONTROL),
                "ROW" => Px(ROW),
                "TAB_HEIGHT" => Px(TAB_HEIGHT),
                "TITLE_HEIGHT" => Px(TITLE_HEIGHT),
                "STATUS_HEIGHT" => Px(STATUS_HEIGHT),
                "BADGE_DOT" => Px(BADGE_DOT),
                "PROJECT_WIDTH" => Px(PROJECT_WIDTH),
                "INSPECTOR_WIDTH" => Px(INSPECTOR_WIDTH),
                "BODY_MAX_WIDTH" => Px(BODY_MAX_WIDTH),
                "TOOLTIP_MAX_WIDTH" => Px(TOOLTIP_MAX_WIDTH),
                "SETTINGS_NAV_WIDTH" => Px(SETTINGS_NAV_WIDTH),
                "SETTINGS_SELECT_WIDTH" => Px(SETTINGS_SELECT_WIDTH),
                "SETTINGS_NUMBER_WIDTH" => Px(SETTINGS_NUMBER_WIDTH),
                "SETTINGS_ROW_MIN_HEIGHT" => Px(SETTINGS_ROW_MIN_HEIGHT),
                "ROW_RADIUS" => Px(ROW_RADIUS),
                "SETTINGS_CHIP_RADIUS" => Px(SETTINGS_CHIP_RADIUS),
                "SETTINGS_SCOPE_SEGMENT_RADIUS" => Px(SETTINGS_SCOPE_SEGMENT_RADIUS),
                "SETTINGS_SCOPE_RADIUS" => Px(SETTINGS_SCOPE_RADIUS),
                _ => return None,
            })
        }

        /// The weight constant paired with a text size whose comment gives
        /// one, such as `PAGE_TITLE_TEXT, weight 500`.
        fn rust_weight(size: &str) -> Option<FontWeight> {
            Some(match size {
                "PAGE_TITLE_TEXT" => PAGE_TITLE_WEIGHT,
                "SECTION_HEADING_TEXT" => SECTION_HEADING_WEIGHT,
                "STAT_VALUE_TEXT" => STAT_VALUE_WEIGHT,
                _ => return None,
            })
        }

        fn parse_value(value: &str) -> Option<Value> {
            let value = value.trim();
            if let Some(hex) = value.strip_prefix('#') {
                return (hex.len() == 6)
                    .then(|| u32::from_str_radix(hex, 16).ok().map(Value::Color))
                    .flatten();
            }
            if let Some(px) = value.strip_suffix("px") {
                return px.parse().ok().map(Value::Px);
            }
            let channels = value.strip_prefix("rgba(")?.strip_suffix(')')?;
            let channels: Vec<f32> = channels
                .split(',')
                .map(|channel| channel.trim().parse().ok())
                .collect::<Option<_>>()?;
            let [r, g, b, a] = channels[..] else {
                return None;
            };
            let byte = |channel: f32| channel.round().clamp(0., 255.) as u32;
            Some(Value::Rgba(
                byte(r) << 24 | byte(g) << 16 | byte(b) << 8 | byte(a * 255.),
            ))
        }

        /// One `--name: value; /* comment */` line: the name, the value and
        /// the constants the comment names before its first other word.
        fn declarations(css: &str) -> Vec<(&str, &str, Vec<&str>, &str)> {
            css.lines()
                .filter_map(|line| {
                    let (name, rest) = line.trim().strip_prefix("--")?.split_once(':')?;
                    let (value, comment) = rest.split_once(';')?;
                    let comment = comment
                        .trim()
                        .strip_prefix("/*")
                        .and_then(|comment| comment.strip_suffix("*/"))
                        .unwrap_or("")
                        .trim();
                    let constants = comment
                        .split([',', ':', ' '])
                        .filter(|word| !word.is_empty())
                        .take_while(|word| {
                            word.len() > 1
                                && word.starts_with(|c: char| c.is_ascii_uppercase())
                                && word.chars().all(|c| {
                                    c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'
                                })
                        })
                        .collect();
                    Some((name, value.trim(), constants, comment))
                })
                .collect()
        }

        /// Every difference between `css` and the Rust constants it names.
        fn drift(css: &str) -> Vec<String> {
            let mut errors = Vec::new();
            for (name, value, constants, comment) in declarations(css) {
                for constant in constants {
                    let Some(rust) = rust_value(constant) else {
                        errors.push(format!(
                            "--{name} names {constant}, which this test does not check"
                        ));
                        continue;
                    };
                    match parse_value(value) {
                        Some(css) if css == rust => {}
                        css => errors.push(format!(
                            "--{name} is {value} ({css:?}) but {constant} is {rust:?}"
                        )),
                    }
                    if let Some(weight) = comment
                        .split_once("weight ")
                        .and_then(|(_, weight)| weight.split_whitespace().next())
                    {
                        match rust_weight(constant) {
                            Some(rust) if weight.parse() == Ok(rust.0) => {}
                            rust => errors.push(format!(
                                "--{name} has weight {weight} but {constant} pairs with {rust:?}"
                            )),
                        }
                    }
                }
            }
            errors
        }

        #[test]
        fn tokens_css_matches_the_theme_constants() {
            assert_eq!(drift(TOKENS_CSS), Vec::<String>::new());
            let named: Vec<_> = declarations(TOKENS_CSS)
                .into_iter()
                .flat_map(|(_, _, constants, _)| constants)
                .collect();
            for constant in named.iter().copied() {
                assert!(rust_value(constant).is_some(), "{constant} is unchecked");
            }
            assert!(
                named.len() >= 64,
                "tokens.css names {} constants",
                named.len()
            );
            assert!(named.contains(&"SETTINGS_SCOPE_SEGMENT_RADIUS"));
        }

        #[test]
        fn a_changed_value_or_weight_is_reported() {
            let accent = TOKENS_CSS.replace("#74ade8", "#74ade9");
            assert_eq!(
                drift(&accent),
                ["--accent is #74ade9 (Some(Color(7646697))) but ACCENT is Color(7646696)"]
            );
            let row = TOKENS_CSS.replace("--row: 28px;", "--row: 30px;");
            assert_eq!(
                drift(&row),
                ["--row is 30px (Some(Px(30.0))) but ROW is Px(28.0)"]
            );
            let weight =
                TOKENS_CSS.replace("PAGE_TITLE_TEXT, weight 500", "PAGE_TITLE_TEXT, weight 600");
            assert_eq!(drift(&weight).len(), 1, "{:?}", drift(&weight));
            let unknown = TOKENS_CSS.replace("/* ICON */", "/* ICON_XL */");
            assert_eq!(
                drift(&unknown),
                ["--icon names ICON_XL, which this test does not check"]
            );
        }

        #[test]
        fn redesign_constants_have_the_reference_values() {
            for (tint, color, alpha) in [
                (ACCENT_SOFT, ACCENT, 0.14),
                (AMBER_SOFT, AMBER, 0.12),
                (RED_SOFT, RED, 0.12),
                (GREEN_SOFT, GREEN, 0.12),
            ] {
                assert_eq!(tint >> 8, color, "{tint:08x} tints {color:06x}");
                let painted = gpui_kit::rgba(tint);
                assert!((painted.a - alpha).abs() <= 0.5 / 255., "{tint:08x}");
            }
            assert_eq!((FIELD, POPOVER, FAINT), (0x15181d, 0x1a1d22, 0x6e737b));
            assert_eq!(
                [SPACE_4, ICON_SM, ICON_LG, FIELD_HEIGHT, NAV_CHILD],
                [16., 12., 16., 28., 24.]
            );
            assert_eq!([HOVER_BLEED, LINE_TERMINAL, CONTROL_RADIUS], [8., 16., 6.]);
            assert_eq!(CONTROL_RADIUS, SETTINGS_SCOPE_RADIUS);
            assert_eq!(NAV_CHILD, CONTROL);
        }

        #[test]
        fn values_parse_as_css_writes_them() {
            assert_eq!(parse_value("#0c0f14"), Some(Value::Color(0x0c0f14)));
            assert_eq!(parse_value(" 13px"), Some(Value::Px(13.)));
            assert_eq!(
                parse_value("rgba(116, 173, 232, 0.14)"),
                Some(Value::Rgba(0x74ade824))
            );
            assert_eq!(parse_value("var(--border)"), None);
            let (name, _, constants, _) =
                declarations("  --tab-bar: #202226;  /* TAB_BAR: title bar */")
                    .pop()
                    .unwrap();
            assert_eq!((name, constants), ("tab-bar", vec!["TAB_BAR"]));
            let (_, _, constants, _) = declarations("--x: 1px; /* add: new */").pop().unwrap();
            assert!(constants.is_empty());
        }
    }
}

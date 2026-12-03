use super::button::Pointer;
use super::field::field_paint;
use super::text::diffstat_parts;
use super::*;
use crate::assets::AppAssets;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AppContext as _, AssetSource as _, Context, Entity, IntoElement, ParentElement as _, Render,
    Styled as _, TestAppContext, Window, div, px,
};

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::base::init(cx);
        gpui_cn::init(cx);
        crate::theme::init(cx);
    });
}

/// Hosts one kit element and counts what it reports.
struct Host {
    checked: bool,
    disabled: bool,
    clicks: usize,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(540.))
            .flex()
            .flex_col()
            .child(
                Switch::new("wifi", "Wi-Fi")
                    .checked(self.checked)
                    .disabled(self.disabled)
                    .on_change(cx.listener(|host, checked: &bool, _, cx| {
                        host.checked = *checked;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("save", "Save")
                    .kind(ButtonKind::Primary)
                    .disabled(self.disabled)
                    .on_click(cx.listener(|host, _, _, cx| {
                        host.clicks += 1;
                        cx.notify();
                    })),
            )
            .child(
                SettingRow::new("review", "Review each finished branch")
                    .description("Set for treadle. All projects: on.")
                    .overridden(|_, _, _| {})
                    .control(Switch::new("review-switch", "Review each finished branch")),
            )
            .child(Mark::new("seen-mark", MarkKind::Ready).seen(true))
    }
}

fn host(
    cx: &mut TestAppContext,
    disabled: bool,
) -> (gpui_kit::WindowHandle<gpui_kit::base::Root>, Entity<Host>) {
    init(cx);
    let mut host = None;
    let window = cx.add_window(|window, cx| {
        let view = cx.new(|_| Host {
            checked: false,
            disabled,
            clicks: 0,
        });
        host = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    cx.run_until_parked();
    (window, host.unwrap())
}

#[gpui_kit::test]
fn the_switch_turns_on_and_off_and_reports_each_value(cx: &mut TestAppContext) {
    let (window, host) = host(cx, false);
    for expected in [true, false, true] {
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("wifi").checked(), Some(!expected));
            window.click("wifi", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.read_entity(&host, |host, _| host.checked), expected);
    }
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("wifi").checked(), Some(true));
    })
    .unwrap();
}

#[gpui_kit::test]
fn disabled_controls_ignore_the_pointer(cx: &mut TestAppContext) {
    let (window, host) = host(cx, true);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("wifi").disabled(), Some(true));
        assert_eq!(window.find("save").disabled(), Some(true));
        window.click("wifi", cx);
        window.click("save", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.read_entity(&host, |host, _| {
        assert!(!host.checked);
        assert_eq!(host.clicks, 0);
    });
    // The look: faint text and no hover or press fill.
    for kind in [ButtonKind::Secondary, ButtonKind::Ghost, ButtonKind::Danger] {
        for pointer in [Pointer::Rest, Pointer::Hover, Pointer::Active] {
            let paint = kind.paint(pointer, true);
            assert_eq!(
                (paint.fill, paint.border, paint.text),
                (None, Some(GUIDE), FAINT)
            );
        }
    }
    let primary = ButtonKind::Primary.paint(Pointer::Hover, true);
    assert_eq!((primary.fill, primary.text), (Some(HOVER), FAINT));
    assert_eq!(IconButton::paint(true, Pointer::Hover, true), (None, FAINT));
    let field = field_paint(Shown::Focus, true, false, true);
    assert_eq!((field.fill, field.text, field.ring), (None, FAINT, false));
    assert_eq!(
        switch::colors(true, true, BACKGROUND).0,
        fade(ACCENT, BACKGROUND, 0.4)
    );
    assert_eq!(Stepper::next(0, -1, 0, 10), None);
    assert_eq!(Stepper::next(10, 1, 0, 10), None);
    assert_eq!(Stepper::next(2, 1, 0, 10), Some(3));
}

#[gpui_kit::test]
fn the_enabled_button_reports_a_click(cx: &mut TestAppContext) {
    let (window, host) = host(cx, false);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_ne!(window.find("save").disabled(), Some(true));
        assert!(window.try_find_by_label("Save").is_some());
        window.click("save", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(cx.read_entity(&host, |host, _| host.clicks), 1);
}

#[gpui_kit::test]
fn the_setting_control_column_is_220_wide_and_the_dot_hangs_in_the_gutter(cx: &mut TestAppContext) {
    let (window, _) = host(cx, false);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let row = window.find("setting-review").bounds();
        let control = window.find("setting-control").bounds();
        assert_eq!(control.size.width, px(SETTINGS_SELECT_WIDTH));
        assert_eq!(control.right(), row.right(), "the column is flush right");
        let dot = window.find("override-dot").bounds();
        assert_eq!(dot.size.width, px(BADGE_DOT));
        assert_eq!(dot.origin.x, row.origin.x - px(setting::DOT_HANG));
        assert!(row.size.height >= px(SETTINGS_ROW_MIN_HEIGHT));
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_seen_mark_is_the_same_glyph_at_half_strength(cx: &mut TestAppContext) {
    assert_eq!(MarkKind::opacity(false), 1.);
    assert_eq!(MarkKind::opacity(true), 0.5);
    let (window, _) = host(cx, false);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let mark = window.find("seen-mark");
        assert_eq!(mark.label(), Some("Ready"));
        assert_eq!(mark.description(), Some("a1c181 at 0.5"));
        assert_eq!(mark.bounds().size.width, px(ICON));
    })
    .unwrap();
}

#[test]
fn diffstat_hides_zero_counts() {
    assert_eq!(
        diffstat_parts(128, 14),
        [("+128".to_string(), GREEN), ("\u{2212}14".to_string(), RED)]
    );
    assert_eq!(diffstat_parts(0, 14), [("\u{2212}14".to_string(), RED)]);
    assert_eq!(diffstat_parts(3, 0), [("+3".to_string(), GREEN)]);
    assert!(diffstat_parts(0, 0).is_empty());
}

#[test]
fn ages_show_only_on_needs_you_rows_from_one_minute() {
    assert_eq!(age_label(0, true), None, "never 0m");
    assert_eq!(age_label(12, false), None);
    assert_eq!(age_label(1, true).as_deref(), Some("1m"));
    assert_eq!(age_label(12, true).as_deref(), Some("12m"));
    assert_eq!(age_label(90, true).as_deref(), Some("1h"));
    assert_eq!(age_label(3 * 1440, true).as_deref(), Some("3d"));
}

#[test]
fn states_paint_the_components_css_values() {
    let secondary = |pointer| ButtonKind::Secondary.paint(pointer, false);
    assert_eq!(secondary(Pointer::Rest).fill, None);
    assert_eq!(secondary(Pointer::Hover).fill, Some(HOVER));
    assert_eq!(secondary(Pointer::Active).fill, Some(CHROME));
    assert_eq!(secondary(Pointer::Rest).border, Some(BORDER));
    let primary = ButtonKind::Primary.paint(Pointer::Rest, false);
    assert_eq!((primary.fill, primary.text), (Some(ACCENT), BACKGROUND));
    assert_eq!(ButtonKind::Ghost.paint(Pointer::Rest, false).text, MUTED);
    assert_eq!(ButtonKind::Danger.paint(Pointer::Rest, false).text, RED);
    assert_eq!(
        IconButton::paint(true, Pointer::Rest, false),
        (None, ACCENT)
    );
    assert_eq!(
        IconButton::paint(false, Pointer::Active, false),
        (Some(CHROME), TEXT)
    );
    assert_eq!(switch::colors(false, false, BACKGROUND), (CHROME, MUTED));
    assert_eq!(
        switch::colors(true, false, BACKGROUND),
        (ACCENT, BACKGROUND)
    );
    assert_eq!(switch::thumb_offset(true), 12.);
    let focus = field_paint(Shown::Focus, false, false, false);
    assert_eq!((focus.border, focus.ring), (ACCENT, true));
    assert_eq!(field_paint(Shown::Focus, false, true, false).border, RED);
    assert_eq!(
        field_paint(Shown::Hover, false, false, false).border,
        FIELD_HOVER_BORDER
    );
    assert_eq!(fade(0xffffff, 0x000000, 0.5), 0x808080);
    let colors: Vec<_> = MarkKind::ALL.iter().map(|kind| kind.color()).collect();
    assert_eq!(colors, [AMBER, AMBER, RED, ACCENT, GREEN, FAINT]);
}

#[test]
fn kit_icons_are_embedded_in_the_registered_asset_source() {
    use gpui_kit::assets::IconName;
    let marks = MarkKind::ALL.iter().filter_map(|kind| kind.icon());
    for name in marks.chain([
        IconName::Plus,
        IconName::SlidersHorizontal,
        IconName::PanelLeft,
        IconName::BookOpen,
        IconName::Ellipsis,
        IconName::ChevronsUpDown,
        IconName::ChevronDown,
        IconName::Search,
        IconName::Check,
        IconName::RotateCcw,
        IconName::Folder,
        IconName::FolderOpen,
        IconName::Archive,
        IconName::Power,
    ]) {
        let path = name.path();
        assert!(AppAssets.load(&path).unwrap().is_some(), "missing {path}");
    }
    let svg = std::str::from_utf8(CIRCLE_HALF).unwrap();
    assert!(svg.contains(r#"<path d="M12 3a9 9 0 0 0 0 18z" fill="currentColor""#));
}

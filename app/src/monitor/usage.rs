use super::*;
use crate::daemon::ResourceUsage;

pub(super) fn combined<'a>(
    sources: impl Iterator<Item = (&'a Endpoint, Option<&'a ResourceUsage>)>,
) -> Option<ResourceUsage> {
    let mut servers = std::collections::HashSet::new();
    let mut total = ResourceUsage::default();
    let mut any = false;
    for (endpoint, usage) in sources {
        let usage = usage?;
        any = true;
        if servers.insert(endpoint.machine().url()) {
            total.server_rss_mb += usage.server_rss_mb;
            total.pty_hosts.count += usage.pty_hosts.count;
            total.pty_hosts.rss_mb += usage.pty_hosts.rss_mb;
            total.leftover_hosts.count += usage.leftover_hosts.count;
            total.leftover_hosts.rss_mb += usage.leftover_hosts.rss_mb;
        }
        total.agents_rss_mb += usage.agents_rss_mb;
        total.shells_rss_mb += usage.shells_rss_mb;
        total.checks_rss_mb += usage.checks_rss_mb;
        total.approximate |= usage.approximate;
    }
    total.total_rss_mb = total.server_rss_mb
        + total.pty_hosts.rss_mb
        + total.agents_rss_mb
        + total.shells_rss_mb
        + total.checks_rss_mb
        + total.leftover_hosts.rss_mb;
    any.then_some(total)
}

fn amount(rss: f64, approximate: bool) -> String {
    memory(
        Some(Process {
            rss_mb: rss,
            ..Default::default()
        }),
        approximate,
    )
}

pub(super) fn popover(
    usage: Option<ResourceUsage>,
    open: bool,
    focus: &FocusHandle,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let label = usage
        .map(|usage| format!("{} RSS", amount(usage.total_rss_mb, usage.approximate)))
        .unwrap_or_else(|| "— MB RSS".into());
    let trigger_focus = focus.clone();
    let restore_focus = focus.clone();
    let on_change = std::rc::Rc::new(on_change);
    let activate = on_change.clone();
    gpui_kit::base::Popover::new("sessions-memory-popover")
        .open(open)
        .offset(px(SPACE_1))
        .trigger_with(move |_, _, _| {
            Button::new("sessions-memory")
                .track_focus(&trigger_focus)
                .on_click(move |event, window, cx| {
                    if matches!(event, ClickEvent::Keyboard(_)) {
                        activate(!open, window, cx);
                    }
                })
                .ghost()
                .label(label.clone())
                .accessibility_label(format!("Treadle memory: {label}"))
                .h(px(CONTROL))
                .px(px(SPACE_1))
                .text_size(px(SMALL_TEXT))
                .text_color(rgb(MUTED))
                .focus(|style| style.bg(rgb(PANEL)))
                .into_any_element()
        })
        .on_open_change(move |open, window, cx| {
            if !*open {
                restore_focus.focus(window, cx);
            }
            on_change(*open, window, cx);
        })
        .content(move |_, window, cx| {
            let mut content = div()
                .id("sessions-memory-breakdown")
                .role(Role::Group)
                .aria_label("Treadle memory breakdown")
                .w(px(ROW * 10.))
                .p(px(SPACE_3))
                .bg(rgb(POPOVER))
                .border_1()
                .border_color(rgb(BORDER))
                .rounded(px(ROW_RADIUS))
                .text_size(px(SMALL_TEXT))
                .text_color(rgb(TEXT))
                .flex()
                .flex_col()
                .gap(px(SPACE_2));
            let Some(usage) = usage else {
                return content.child("Memory usage unavailable").into_any_element();
            };
            for (id, label, rss, approximate) in [
                ("usage-server", "Server".into(), usage.server_rss_mb, false),
                (
                    "usage-pty-hosts",
                    format!("PTY hosts · {}", usage.pty_hosts.count),
                    usage.pty_hosts.rss_mb,
                    false,
                ),
                (
                    "usage-agents",
                    "Agents".into(),
                    usage.agents_rss_mb,
                    usage.approximate,
                ),
                (
                    "usage-shells",
                    "Shells and Run".into(),
                    usage.shells_rss_mb,
                    false,
                ),
                ("usage-checks", "Checks".into(), usage.checks_rss_mb, false),
            ] {
                content = content.child(line(id, label, amount(rss, approximate)));
            }
            if usage.leftover_hosts.count > 0 {
                content = content.child(
                    line(
                        "usage-leftover-hosts",
                        format!("Leftover hosts · {}", usage.leftover_hosts.count),
                        amount(usage.leftover_hosts.rss_mb, false),
                    )
                    .child(
                        div()
                            .id("usage-leftover-warning")
                            .role(Role::Image)
                            .aria_label("Left behind by tests or another Treadle home")
                            .text_color(rgb(MUTED))
                            .managed_tooltip(
                                "Left behind by tests or another Treadle home",
                                window,
                                cx,
                            )
                            .child("⚠"),
                    ),
                );
            }
            content.into_any_element()
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::HostUsage;
    use core::prelude::v1::test;

    fn sample() -> ResourceUsage {
        ResourceUsage {
            server_rss_mb: 128.,
            pty_hosts: HostUsage {
                count: 2,
                rss_mb: 64.,
            },
            agents_rss_mb: 400.,
            shells_rss_mb: 100.,
            checks_rss_mb: 50.,
            leftover_hosts: HostUsage {
                count: 1,
                rss_mb: 16.,
            },
            total_rss_mb: 758.,
            approximate: true,
        }
    }

    #[test]
    fn shared_server_resources_count_once_and_project_trees_sum() {
        let a = Endpoint::unix("/tmp/usage-a.sock").project("a");
        let b = a.machine().project("b");
        let c = Endpoint::unix("/tmp/usage-c.sock").project("c");
        let first = sample();
        let second = ResourceUsage {
            agents_rss_mb: 100.,
            shells_rss_mb: 20.,
            checks_rss_mb: 10.,
            approximate: false,
            ..first
        };
        let total = combined([(&a, Some(&first)), (&b, Some(&second))].into_iter()).unwrap();
        assert_eq!(total.total_rss_mb, 888.);
        assert_eq!(total.server_rss_mb, 128.);
        assert_eq!(total.pty_hosts.count, 2);
        assert_eq!(total.leftover_hosts.count, 1);
        assert_eq!(total.agents_rss_mb, 500.);
        assert!(total.approximate);
        let distinct = combined([(&a, Some(&first)), (&c, Some(&first))].into_iter()).unwrap();
        assert_eq!(distinct.total_rss_mb, 1516.);
        assert_eq!(distinct.pty_hosts.count, 4);
        assert_eq!(distinct.leftover_hosts.count, 2);
    }

    #[test]
    fn unavailable_usage_never_becomes_a_partial_or_zero_total() {
        let endpoint = Endpoint::unix("/tmp/usage.sock");
        let sample = sample();
        assert!(combined(std::iter::empty()).is_none());
        assert!(combined([(&endpoint, Some(&sample)), (&endpoint, None)].into_iter()).is_none());
        let zero = ResourceUsage::default();
        let total = combined([(&endpoint, Some(&zero))].into_iter()).unwrap();
        assert_eq!(total.total_rss_mb, 0.);
        assert!(!total.approximate);
    }
}

fn line(id: &'static str, label: String, amount: String) -> impl IntoElement + ParentElement {
    div()
        .id(id)
        .test_support()
        .role(Role::Label)
        .aria_label(format!("{label}: {amount}"))
        .flex()
        .items_center()
        .gap(px(SPACE_1))
        .child(label)
        .child(div().flex_1())
        .child(amount)
}

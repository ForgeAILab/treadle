use super::*;

#[derive(Clone, Copy)]
pub(super) struct Spec {
    pub min: u64,
    pub max: u64,
    pub step: u64,
    pub unit: &'static str,
}

pub(super) fn spec(row: &str) -> Spec {
    let (min, max, step, unit) = match row {
        "archive-limit" => (1, u32::MAX as u64, 1, "MB"),
        "lease-grace" => (0, 3600, 1, "s"),
        "max-workers" => (1, 256, 1, ""),
        "checks-max-parallel" => (1, 256, 1, ""),
        "review-auto-fix-rounds" => (0, 5, 1, ""),
        "worktree-setup-timeout" => (1, 86_400, 1, "s"),
        "merge-check-timeout" => (1, 86_400, 1, "s"),
        "merge-resolve-timeout" => (0, 86_400, 1, "s"),
        "font_size" => (6, 72, 1, "px"),
        "line_height" => (50, 300, 5, "%"),
        "scrollback_lines" => (0, 100_000, 1000, "lines"),
        _ => (0, 525_600, 1, "min"),
    };
    Spec {
        min,
        max,
        step,
        unit,
    }
}

pub(super) fn digits(value: &str) -> String {
    value.chars().filter(char::is_ascii_digit).collect()
}

pub(super) fn commit(text: &str, spec: Spec) -> (u64, Option<String>) {
    let digits = digits(text);
    let value = if digits.is_empty() {
        spec.min
    } else {
        digits.parse::<u64>().unwrap_or(u64::MAX)
    };
    let clamped = value.clamp(spec.min, spec.max);
    let note = (value != clamped || digits.is_empty()).then(|| {
        format!(
            "Set to {clamped}, the {}",
            if value > spec.max {
                "maximum"
            } else {
                "minimum"
            }
        )
    });
    (clamped, note)
}

pub(super) fn field(row: &str, state: &Entity<InputState>, label: &str, disabled: bool) -> Div {
    let spec = spec(row);
    let button = |delta| {
        let suffix = if delta { "Increase" } else { "Decrease" };
        let input = state.clone();
        Button::new(SharedString::from(format!("{row}-{suffix}")))
            .ghost()
            .label(if delta { "+" } else { "−" })
            .w(px(28.))
            .h(px(ROW - 2.))
            .rounded(px(0.))
            .accessibility_label(format!("{suffix} {label}"))
            .disabled(disabled)
            .on_click(move |_, window, cx| {
                input.update(cx, |input, cx| {
                    let (value, _) = commit(&input.value(), spec);
                    let value = if delta {
                        value.saturating_add(spec.step).min(spec.max)
                    } else {
                        value.saturating_sub(spec.step).max(spec.min)
                    };
                    input.set_value(value.to_string(), window, cx);
                    cx.emit(InputEvent::PressEnter {
                        secondary: false,
                        shift: false,
                    });
                })
            })
    };
    let group = div()
        .flex()
        .items_center()
        .h(px(ROW))
        .border_1()
        .border_color(rgb(BORDER))
        .rounded(px(ROW_RADIUS))
        .bg(rgb(BACKGROUND))
        .overflow_hidden()
        .child(button(false))
        .child(
            Input::new(state)
                .h(px(ROW - 2.))
                .w(px(64.))
                .border_0()
                .border_l_1()
                .border_r_1()
                .border_color(rgb(BORDER))
                .rounded(px(0.))
                .bg(gpui_kit::transparent_black())
                .text_center()
                .text_size(px(UI_TEXT))
                .accessibility_label(label.to_owned())
                .disabled(disabled),
        )
        .child(button(true));
    div()
        .flex()
        .items_center()
        .gap(px(SPACE_2))
        .child(group)
        .when(!spec.unit.is_empty(), |control| {
            control.child(metadata(spec.unit).w(px(if spec.unit == "lines" { 32. } else { 24. })))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn numeric_editing_filters_clamps_empty_and_overflow_without_errors() {
        assert_eq!(digits("12x 3.4"), "1234");
        assert_eq!(
            commit("0", spec("max-workers")),
            (1, Some("Set to 1, the minimum".into()))
        );
        assert_eq!(commit("", spec("worktree-setup-timeout")).0, 1);
        assert_eq!(
            commit("999999999999999999999999999999", spec("font_size")).0,
            72
        );
        assert_eq!(commit("100001", spec("scrollback_lines")).0, 100_000);
        assert_eq!(commit("0", spec("Mark stuck after")), (0, None));
    }
}

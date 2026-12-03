use super::*;

impl Settings {
    pub(super) fn monitor_page(&self, _cx: &mut Context<Self>) -> Div {
        let mut page = div()
            .child(self.section("AGENTS"))
            .child(
                div()
                    .when(!self.row_matches("max-workers"), |row| row.hidden())
                    .child(self.setting_row_labelled(
                        "max-workers",
                        "Max running agents",
                        "Includes reviewers. Paused agents, shells and manual sessions don't count.",
                        number::field("max-workers", &self.workers, "Max running agents", self.busy()),
                        Some(&self.workers),
                    )),
            )
            .child(self.section("HIBERNATION"))
            .child(self.setting_row(
                "hibernate-mode",
                "Hibernation mode",
                self.draft.hibernate.description(),
                settings_select("hibernate-mode", &self.hibernate_mode, "Pause", "Hibernation mode", self.busy()),
            ))
            .child(self.section("ACTIVITY"));
        for (label, about, state) in [
            (
                "Mark stuck after",
                "Minutes without progress. Zero disables detection.",
                &self.stuck,
            ),
            (
                "Hibernate finished after",
                "Idle minutes before hibernation. Zero disables the timer.",
                &self.hibernate,
            ),
        ] {
            page = page.child(
                div()
                    .when(!self.row_matches(label), |row| row.hidden())
                    .child(self.setting_row_labelled(
                        label,
                        label,
                        about,
                        number::field(label, state, label, self.busy()),
                        Some(state),
                    )),
            );
        }
        page
    }
}

impl Settings {
    pub(crate) fn rebuild_hibernate(&mut self, cx: &mut Context<Self>) {
        let modes = [
            SelectItem::new("pause".into(), "Pause"),
            SelectItem::new("close".into(), "Close"),
            SelectItem::new("off".into(), "Off"),
        ];
        let selected = self.draft.hibernate.value().to_owned();
        let mode = cx.new(|cx| {
            SelectState::new(modes, cx)
                .with_selected([selected])
                .with_row_height(px(28.))
        });
        cx.subscribe(&mode, |view, _, event, cx| {
            if let SelectEvent::Changed(values) = event {
                view.draft.hibernate = match values.first().map(String::as_str) {
                    Some("close") => Hibernate::Close,
                    Some("off") => Hibernate::Off,
                    _ => Hibernate::Pause,
                };
                view.commit("hibernate-mode", cx);
            }
        })
        .detach();
        self.hibernate_mode = mode;
    }
}

#[cfg(test)]
fn parse_timers(stuck: &str, hibernate: &str) -> Result<(u64, u64), String> {
    Ok((
        parse_timer(stuck).map_err(str::to_owned)?,
        parse_timer(hibernate).map_err(str::to_owned)?,
    ))
}

pub(crate) fn parse_timer(text: &str) -> Result<u64, &'static str> {
    text.trim()
        .parse::<u64>()
        .ok()
        .filter(|value| *value <= u64::MAX / 60_000)
        .ok_or("Enter a whole number of minutes, 0 or more.")
}

pub(crate) fn parse_max_workers(text: &str) -> Result<usize, &'static str> {
    text.trim()
        .parse::<usize>()
        .ok()
        .filter(|value| *value >= 1)
        .ok_or("Enter a whole number, 1 or more.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn max_workers_edits_validate_and_preserve_other_settings() {
        let mut config: Config = serde_json::from_value(serde_json::json!({
            "hibernate_after_min": 15,
            "future_setting": {"enabled": true}
        }))
        .unwrap();
        assert_eq!(config.max_workers, 6);
        for input in ["1", " 8 ", "12"] {
            config.max_workers = super::parse_max_workers(input).unwrap();
            let saved = serde_json::to_value(&config).unwrap();
            assert_eq!(saved["max_workers"], input.trim().parse::<usize>().unwrap());
            assert_eq!(saved["hibernate_after_min"], 15);
            assert_eq!(saved["future_setting"]["enabled"], true);
            assert_eq!(serde_json::from_value::<Config>(saved).unwrap(), config);
        }
        for input in ["", "0", "-1", "1.5", "six", "18446744073709551616"] {
            assert!(super::parse_max_workers(input).is_err());
        }
    }

    #[test]
    fn hibernation_modes_preserve_the_restore_limit_and_hidden_settings() {
        for mode in ["pause", "close", "off"] {
            let mut draft: Config = serde_json::from_value(serde_json::json!({
                "hibernate": mode, "restore_limit": 4, "hibernate_after_min": 12,
                "hibernate_root": true, "orchestrator": "old-profile"
            }))
            .unwrap();
            assert!(!draft.hibernate.description().is_empty());
            assert_eq!(draft.hibernate.value(), mode);
            draft.notify.done = true;
            let saved = serde_json::to_value(draft).unwrap();
            assert_eq!(saved["hibernate"], mode);
            assert_eq!(saved["restore_limit"], 4);
            assert_eq!(saved["hibernate_root"], true);
            assert_eq!(saved["orchestrator"], "old-profile");
        }
        let old: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(old.hibernate, super::Hibernate::Pause);
        assert_eq!(old.restore_limit, 8);
    }

    #[test]
    fn defaults_and_whole_minute_timers_match_the_daemon() {
        let config: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(config.stuck_after_min, 10);
        assert_eq!(config.hibernate_after_min, 60);
        assert!(config.notify.waiting && config.notify.stuck && !config.notify.done);
        assert_eq!(parse_timers("0", "30").unwrap(), (0, 30));
        for value in ["-1", "1.5", "", "18446744073709551615"] {
            assert!(parse_timers(value, "1").is_err());
        }
    }
}

use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Auto,
    Background,
    Foreground,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Rung {
    Ax,
    Process,
    Authenticated,
    Foreground,
}

#[derive(Debug, Serialize)]
pub struct Attempt {
    pub rung: Rung,
    pub delivered: bool,
    pub verified: bool,
    pub verification: Option<&'static str>,
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry: Option<super::error::Retry>,
}
#[derive(Debug)]
pub struct Report {
    pub rung: Rung,
    pub delivered: bool,
    pub verified: bool,
    pub verification: Option<&'static str>,
    pub attempts: Vec<Attempt>,
    pub changes: super::changes::Changes,
}

pub fn run(
    mode: Mode,
    element: bool,
    mut attempt: impl FnMut(Rung) -> Result<Option<&'static str>>,
) -> Report {
    let mut report = Report {
        rung: Rung::Process,
        delivered: false,
        verified: false,
        verification: None,
        attempts: vec![],
        changes: super::changes::Changes::default(),
    };
    for rung in [
        Rung::Ax,
        Rung::Process,
        Rung::Authenticated,
        Rung::Foreground,
    ] {
        if (rung == Rung::Ax && !element)
            || (mode == Mode::Background && rung == Rung::Foreground)
            || (mode == Mode::Foreground && rung != Rung::Foreground)
        {
            continue;
        }
        let (verification, error) = match attempt(rung) {
            Ok(verification) => (verification, None),
            Err(error) => (None, Some(format!("{error:#}"))),
        };
        let delivered = error.is_none();
        report.rung = rung;
        report.delivered |= delivered;
        report.verified = verification.is_some();
        report.verification = verification;
        report.attempts.push(Attempt {
            rung,
            delivered,
            verified: report.verified,
            verification,
            code: (!report.verified).then_some(if delivered {
                "input_unverified"
            } else {
                "delivery_failed"
            }),
            retry: (!report.verified).then_some(super::error::Retry::Unsafe),
            error,
        });
        // Missing readback cannot prove that an input was not applied.
        if report.verified || (mode == Mode::Auto && delivered) {
            break;
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_delivered_type_key_and_click_are_never_replayed_without_readback() {
        use crate::cua::Action;
        use serde_json::json;

        for action in [
            json!({"action": "type", "text": "once"}),
            json!({"action": "key", "combo": "enter"}),
            json!({"action": "click", "x": 1, "y": 1}),
            json!({"action": "click", "x": 1, "y": 1, "double": true}),
        ] {
            for element in [false, true] {
                for delivered_at in [Rung::Ax, Rung::Process, Rung::Authenticated] {
                    if !element && delivered_at == Rung::Ax {
                        continue;
                    }
                    let action: Action = serde_json::from_value(action.clone()).unwrap();
                    let mut delivered = false;
                    let mut deliveries = 0;
                    let report = run(action.mode(), element, |rung| {
                        if rung == delivered_at {
                            delivered = true;
                        }
                        if !delivered {
                            anyhow::bail!("transport failed to deliver");
                        }
                        deliveries += 1;
                        Ok(None)
                    });
                    assert_eq!(deliveries, 1, "{action:?} delivered at {delivered_at:?}");
                    assert_eq!(report.rung, delivered_at);
                    assert!(report.delivered);
                    assert!(!report.verified);
                    assert_eq!(report.verification, None);
                    assert!(report.attempts.last().unwrap().error.is_none());
                    let receipt = serde_json::to_value(report.attempts.last().unwrap()).unwrap();
                    assert_eq!(receipt["delivered"], true);
                    assert_eq!(receipt["verified"], false);
                }
            }
        }
    }

    #[test]
    fn auto_retries_only_failed_deliveries_in_transport_order() {
        let report = run(Mode::Auto, true, |rung| match rung {
            Rung::Ax => anyhow::bail!("unsupported AX action"),
            Rung::Process | Rung::Authenticated => anyhow::bail!("transport unavailable"),
            Rung::Foreground => Ok(Some("ax_value")),
        });
        assert_eq!(
            report.attempts.iter().map(|a| a.rung).collect::<Vec<_>>(),
            [
                Rung::Ax,
                Rung::Process,
                Rung::Authenticated,
                Rung::Foreground
            ]
        );
        assert!(report.verified);
        assert!(report.delivered);
        assert_eq!(report.verification, Some("ax_value"));
        assert!(
            report.attempts[0]
                .error
                .as_ref()
                .unwrap()
                .contains("unsupported")
        );
    }
    #[test]
    fn failed_deliveries_exhaust_auto_without_claiming_delivery() {
        let report = run(Mode::Auto, true, |_| anyhow::bail!("delivery failed"));
        assert_eq!(report.attempts.len(), 4);
        assert!(!report.delivered && !report.verified);
        assert!(
            report
                .attempts
                .iter()
                .all(|a| !a.delivered && a.error.is_some())
        );
    }
    #[test]
    fn background_never_fronts_and_foreground_is_explicit() {
        for (mode, expected) in [
            (Mode::Background, vec![Rung::Process, Rung::Authenticated]),
            (Mode::Foreground, vec![Rung::Foreground]),
        ] {
            let report = run(mode, false, |_| Ok(None));
            assert!(!report.verified);
            assert_eq!(
                report.attempts.iter().map(|a| a.rung).collect::<Vec<_>>(),
                expected
            );
        }
    }
    #[test]
    fn verified_ax_action_stops_before_posting_any_event() {
        let report = run(Mode::Auto, true, |rung| {
            assert_eq!(rung, Rung::Ax);
            Ok(Some("ax_value"))
        });
        assert_eq!(report.attempts.len(), 1);
        assert!(report.verified);
    }
}

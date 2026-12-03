use serde::Deserialize;

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SpecInputState {
    #[default]
    None,
    Waiting {
        name: String,
    },
    Blocked {
        reason: String,
    },
    Ready,
}

impl SpecInputState {
    pub fn unfinished(&self) -> bool {
        matches!(self, Self::Waiting { .. } | Self::Blocked { .. })
    }

    pub fn hint(&self) -> Option<String> {
        use crate::short_text::{Limit, clip};
        match self {
            Self::Waiting { name } => Some(format!("Waiting for {}", clip(name, Limit::Menu))),
            Self::Blocked { reason } => Some(reason.clone()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waiting_hint_names_one_input_and_caps_the_entire_line() {
        let state = SpecInputState::Waiting {
            name: "Core inputs".into(),
        };
        assert_eq!(state.hint().as_deref(), Some("Waiting for Core inputs"));
        let state = SpecInputState::Waiting {
            name: "界".repeat(120),
        };
        let hint = state.hint().unwrap();
        assert!(hint.starts_with("Waiting for "));
        assert!(hint.ends_with('…'));
        assert!(hint.chars().count() <= crate::short_text::Limit::Tooltip.chars());
        assert!(SpecInputState::None.hint().is_none());
        assert!(SpecInputState::Ready.hint().is_none());
    }

    #[test]
    fn blocked_hint_preserves_the_daemon_reason_for_the_shared_error_mark() {
        let state = SpecInputState::Blocked {
            reason: "Core was settled without merging".into(),
        };
        assert_eq!(
            state.hint().as_deref(),
            Some("Core was settled without merging")
        );
    }
}

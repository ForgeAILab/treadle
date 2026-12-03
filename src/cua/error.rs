use serde::Serialize;
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Retry {
    Safe,
    Unsafe,
}

#[derive(Debug)]
pub(super) struct Failure {
    pub code: &'static str,
    pub retry: Retry,
    message: String,
}
impl Failure {
    pub fn safe(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            retry: Retry::Safe,
            message: message.into(),
        }
    }
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Failure {}

pub(crate) fn error_value(error: &anyhow::Error) -> Value {
    let (code, retry) = if let Some(failure) = error.downcast_ref::<Failure>() {
        (failure.code, failure.retry)
    } else if error.downcast_ref::<super::PermissionDenied>().is_some()
        || error.downcast_ref::<super::CaptureNotWorking>().is_some()
    {
        ("permission_required", Retry::Safe)
    } else {
        // A transport error can follow a partial post. Never invite blind replay.
        ("operation_failed", Retry::Unsafe)
    };
    json!({"ok":false,"error":format!("{error:#}"),"code":code,"retry":retry,"changes":super::changes::Changes::default()})
}

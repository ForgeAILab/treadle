#[cfg(target_os = "macos")]
use super::Permissions;
use super::{Action, Window};
use anyhow::Result;
use std::path::Path;
use std::time::Duration;

// AccessKit initially returns a window-only tree while GPUI schedules its first
// accessible frame. Keep the native tree if the app never publishes labels.
fn activated_tree(
    mut read: impl FnMut() -> Result<serde_json::Value>,
    mut remaining: impl FnMut() -> Duration,
    mut wait: impl FnMut(Duration),
) -> Result<serde_json::Value> {
    fn named_descendant(tree: &serde_json::Value) -> bool {
        tree["children"].as_array().is_some_and(|children| {
            children.iter().any(|child| {
                child["label"]
                    .as_str()
                    .is_some_and(|label| !label.is_empty())
                    || named_descendant(child)
            })
        })
    }
    let mut tree = read()?;
    loop {
        let content = tree["children"]
            .as_array()
            .and_then(|children| children.first())
            .filter(|child| child["role"] == "AXGroup")
            .unwrap_or(&tree);
        if named_descendant(content) {
            return Ok(tree);
        }
        let delay = remaining().min(Duration::from_millis(50));
        if delay.is_zero() {
            return Ok(tree);
        }
        wait(delay);
        if remaining().is_zero() {
            return Ok(tree);
        }
        tree = read()?;
    }
}

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::{
    Snapshot, accessibility, ax, capture, input, screen_recording_preflight, snapshot, windows,
};

#[cfg(not(target_os = "macos"))]
pub fn screen_recording_preflight() -> bool {
    false
}
#[cfg(not(target_os = "macos"))]
pub fn accessibility() -> bool {
    false
}
#[cfg(not(target_os = "macos"))]
pub fn windows() -> Result<Vec<Window>> {
    anyhow::bail!("computer use requires macOS")
}
#[cfg(not(target_os = "macos"))]
pub fn capture(_: &Window, _: &Path) -> Result<()> {
    anyhow::bail!("computer use requires macOS")
}

#[cfg(not(target_os = "macos"))]
pub fn ax(_: &Window) -> Result<serde_json::Value> {
    anyhow::bail!("computer use requires macOS")
}
#[cfg(not(target_os = "macos"))]
pub fn input(
    _: &Window,
    _: &Action,
    _: Option<&Snapshot>,
    _: impl FnMut(f64, f64),
) -> Result<super::delivery::Report> {
    anyhow::bail!("computer use requires macOS")
}

#[cfg(not(target_os = "macos"))]
pub struct Snapshot;
#[cfg(not(target_os = "macos"))]
pub fn snapshot(_: &Window) -> Result<(serde_json::Value, Snapshot)> {
    anyhow::bail!("computer use requires macOS")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::Cell;

    #[test]
    fn ax_waits_for_the_first_accessible_frame_and_preserves_roles_labels_and_values() {
        let placeholder = json!({"role":"AXWindow", "label":"Treadle", "children":[
            {"role":"AXGroup", "children":[]},
            {"role":"AXButton", "help":"this button also has an action to zoom the window"}
        ]});
        let populated = json!({"role":"AXWindow", "children":[
            {"role":"AXButton", "label":"Settled, collapsed"},
            {"role":"AXRadioButton", "label":"Agent tab", "value":true},
            {"role":"AXButton", "label":"Settings"},
            {"role":"AXButton", "label":"Review settings"}
        ]});
        let mut reads = [placeholder, populated.clone()].into_iter();
        let mut waits = 0;
        let result = activated_tree(
            || Ok(reads.next().unwrap()),
            || Duration::from_secs(5),
            |_| waits += 1,
        )
        .unwrap();
        assert_eq!(result, populated);
        assert_eq!(waits, 1);
    }

    #[test]
    fn ax_waits_past_half_a_second_for_a_labelled_descendant() {
        let placeholder = json!({"role":"AXWindow", "children":[
            {"role":"AXGroup", "children":[{"role":"AXTextField", "value":"loading", "help":"Wait", "description":"Content"}]},
            {"role":"AXButton", "label":"Close"}
        ]});
        let populated = json!({"role":"AXWindow", "children":[{"role":"AXGroup", "children":[{"role":"AXButton", "label":"Settings"}]}]});
        for ready_after in [Duration::from_millis(750), Duration::from_millis(4950)] {
            let elapsed = Cell::new(Duration::ZERO);
            let result = activated_tree(
                || {
                    Ok(if elapsed.get() < ready_after {
                        placeholder.clone()
                    } else {
                        populated.clone()
                    })
                },
                || Duration::from_secs(5).saturating_sub(elapsed.get()),
                |delay| elapsed.set(elapsed.get() + delay),
            )
            .unwrap();
            assert_eq!(result, populated);
            assert_eq!(elapsed.get(), ready_after);
        }
    }

    #[test]
    fn ax_keeps_unlabeled_apps_bounded_and_does_not_retry_native_errors() {
        let tree = json!({"role":"AXWindow", "children":[{"role":"AXGroup"}]});
        let elapsed = Cell::new(Duration::ZERO);
        assert_eq!(
            activated_tree(
                || Ok(tree.clone()),
                || Duration::from_secs(5).saturating_sub(elapsed.get()),
                |delay| elapsed.set(elapsed.get() + delay),
            )
            .unwrap(),
            tree
        );
        assert_eq!(elapsed.get(), Duration::from_secs(5));
        let mut waits = 0;
        assert!(
            activated_tree(
                || anyhow::bail!("window closed"),
                || Duration::from_secs(5),
                |_| waits += 1,
            )
            .is_err()
        );
        assert_eq!(waits, 0);
    }
}

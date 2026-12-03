use super::Window;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Debug, Default, Serialize)]
pub(super) struct Changes {
    ax: NodeChanges,
    windows: WindowChanges,
}
#[derive(Debug, Default, Serialize)]
struct NodeChanges {
    available: bool,
    added: Vec<Value>,
    removed: Vec<Value>,
    changed: Vec<Value>,
    truncated: bool,
}
#[derive(Debug, Default, Serialize)]
struct WindowChanges {
    available: bool,
    opened: Vec<Value>,
    closed: Vec<Value>,
    truncated: bool,
}

struct Budget {
    items: usize,
    bytes: usize,
}
impl Budget {
    fn push(&mut self, list: &mut Vec<Value>, value: Value) -> bool {
        let bytes = value.to_string().len();
        if self.items >= 32 || self.bytes + bytes > 8192 {
            return false;
        }
        self.items += 1;
        self.bytes += bytes;
        list.push(value);
        true
    }
}
fn short(value: &Value) -> Value {
    match value.as_str() {
        Some(text) if text.chars().count() > 160 => {
            Value::String(text.chars().take(160).chain(['…']).collect())
        }
        _ => value.clone(),
    }
}
pub(super) fn nodes(tree: &Value) -> BTreeMap<usize, Value> {
    fn visit(tree: &Value, nodes: &mut BTreeMap<usize, Value>) {
        if let Some(index) = tree["index"].as_u64() {
            let mut node = serde_json::Map::new();
            for key in [
                "index",
                "role",
                "label",
                "description",
                "help",
                "value",
                "focused",
            ] {
                if let Some(value) = tree.get(key) {
                    if !value.is_null()
                        && value.as_str() != Some("")
                        && !(key == "focused" && value == false)
                    {
                        node.insert(key.into(), value.clone());
                    }
                }
            }
            nodes.insert(index as usize, Value::Object(node));
        }
        if let Some(children) = tree["children"].as_array() {
            for child in children {
                visit(child, nodes);
            }
        }
    }
    let mut result = BTreeMap::new();
    visit(tree, &mut result);
    result
}
fn summary(node: &Value) -> Value {
    Value::Object(
        node.as_object()
            .unwrap()
            .iter()
            .map(|(key, value)| (key.clone(), short(value)))
            .collect(),
    )
}
fn clipped(node: &Value) -> bool {
    node.as_object().is_some_and(|node| {
        node.values().any(|value| {
            value
                .as_str()
                .is_some_and(|text| text.chars().count() > 160)
        })
    })
}
fn content(node: &Value) -> Value {
    let mut node = node.clone();
    node.as_object_mut().unwrap().remove("index");
    node
}
fn truncated(tree: &Value) -> bool {
    tree["truncated"] == true
        || tree["children"]
            .as_array()
            .is_some_and(|children| children.iter().any(truncated))
}
impl Changes {
    // Pairs are native element identities, not traversal positions. Inserting a
    // sibling must not report every following control as replaced.
    pub(super) fn between(
        trees: Option<(&Value, &Value, &[(usize, usize)])>,
        windows: Option<(&[Window], &[Window])>,
    ) -> Self {
        let mut result = Self::default();
        let mut budget = Budget { items: 0, bytes: 0 };
        if let Some((before, after)) = windows {
            result.windows.available = true;
            for (source, other, opened) in [(after, before, true), (before, after, false)] {
                for window in source
                    .iter()
                    .filter(|w| !other.iter().any(|other| other.id == w.id))
                {
                    result.windows.truncated |= window.title.chars().count() > 160;
                    let value = json!({"id":window.id,"pid":window.pid,"title":short(&json!(window.title))});
                    let list = if opened {
                        &mut result.windows.opened
                    } else {
                        &mut result.windows.closed
                    };
                    result.windows.truncated |= !budget.push(list, value);
                }
            }
        }
        if let Some((before, after, pairs)) = trees {
            result.ax.available = true;
            result.ax.truncated = truncated(before) || truncated(after);
            let mut before = nodes(before);
            let mut after = nodes(after);
            for (old, new) in pairs {
                if let (Some(old), Some(new)) = (before.remove(old), after.remove(new)) {
                    if content(&old) != content(&new) {
                        result.ax.truncated |= clipped(&old) || clipped(&new);
                        let value = json!({"before":summary(&old),"after":summary(&new)});
                        result.ax.truncated |= !budget.push(&mut result.ax.changed, value);
                    }
                }
            }
            for node in before.values() {
                result.ax.truncated |= clipped(node);
                result.ax.truncated |= !budget.push(&mut result.ax.removed, summary(node));
            }
            for node in after.values() {
                result.ax.truncated |= clipped(node);
                result.ax.truncated |= !budget.push(&mut result.ax.added, summary(node));
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inserted_siblings_do_not_rename_existing_controls_and_full_values_are_compared() {
        let prefix = "x".repeat(200);
        let before = json!({"index":0,"role":"AXWindow","children":[{"index":1,"role":"AXButton","label":"Keep"},{"index":2,"role":"AXTextField","value":format!("{prefix}old")},{"index":3,"role":"AXButton","label":"Remove"}]});
        let after = json!({"index":0,"role":"AXWindow","children":[{"index":1,"role":"AXButton","label":"Added"},{"index":2,"role":"AXButton","label":"Keep"},{"index":3,"role":"AXTextField","value":format!("{prefix}new")}]});
        let changes = serde_json::to_value(Changes::between(
            Some((&before, &after, &[(0, 0), (1, 2), (2, 3)])),
            None,
        ))
        .unwrap();
        assert_eq!(changes["ax"]["changed"].as_array().unwrap().len(), 1);
        assert_eq!(changes["ax"]["added"][0]["label"], "Added");
        assert_eq!(changes["ax"]["removed"][0]["label"], "Remove");
        assert!(
            changes["ax"]["changed"][0]["after"]["value"]
                .as_str()
                .unwrap()
                .ends_with('…')
        );
        assert_eq!(changes["windows"]["available"], false);
        assert_eq!(changes["ax"]["truncated"], true);
    }
    #[test]
    fn diff_is_bounded_and_distinguishes_missing_readback_from_no_change() {
        let before = json!({"index":0,"role":"AXWindow"});
        let after = json!({"index":0,"role":"AXWindow","children":(1..100).map(|index| json!({"index":index,"role":"AXTextField","label":"l".repeat(500),"value":"v".repeat(500)})).collect::<Vec<_>>()});
        let changes =
            serde_json::to_value(Changes::between(Some((&before, &after, &[(0, 0)])), None))
                .unwrap();
        assert_eq!(changes["ax"]["available"], true);
        assert_eq!(changes["ax"]["truncated"], true);
        assert!(changes.to_string().len() < 9000);
        assert!(changes["ax"]["added"].as_array().unwrap().len() <= 32);
        let unchanged = serde_json::to_value(Changes::between(
            Some((&before, &before, &[(0, 0)])),
            Some((&[], &[])),
        ))
        .unwrap();
        assert_eq!(unchanged["ax"]["available"], true);
        assert_eq!(unchanged["ax"]["truncated"], false);
        assert_eq!(unchanged["windows"]["available"], true);
        assert_eq!(
            serde_json::to_value(Changes::default()).unwrap()["ax"]["available"],
            false
        );
    }
    #[test]
    fn windows_report_only_opened_and_closed_ids() {
        let window = |id, title: &str| Window {
            id,
            pid: 42,
            app: "Fixture".into(),
            title: title.into(),
            x: 0.,
            y: 0.,
            width: 100.,
            height: 100.,
            frontmost: false,
            onscreen: true,
        };
        let before = [window(1, "Workspace"), window(2, "Old sheet")];
        let after = [window(1, "New title"), window(3, "Settings")];
        let changes =
            serde_json::to_value(Changes::between(None, Some((&before, &after)))).unwrap();
        assert_eq!(
            changes["windows"]["opened"],
            json!([{"id":3,"pid":42,"title":"Settings"}])
        );
        assert_eq!(
            changes["windows"]["closed"],
            json!([{"id":2,"pid":42,"title":"Old sheet"}])
        );
        assert_eq!(changes["ax"]["available"], false);
    }
}

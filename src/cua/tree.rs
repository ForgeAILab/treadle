use serde_json::Value;

pub(super) fn view(tree: Value, frames: bool, actionable: bool) -> Value {
    fn visit(mut node: Value, frames: bool, actionable: bool) -> Option<Value> {
        let object = node.as_object_mut()?;
        let children: Vec<_> = object
            .remove("children")
            .and_then(|children| children.as_array().cloned())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|child| visit(child, frames, actionable))
            .collect();
        let control = matches!(
            object.get("role").and_then(Value::as_str),
            Some(
                "AXButton"
                    | "AXCheckBox"
                    | "AXRadioButton"
                    | "AXTextField"
                    | "AXTextArea"
                    | "AXComboBox"
                    | "AXPopUpButton"
                    | "AXMenuButton"
                    | "AXMenuItem"
                    | "AXLink"
                    | "AXSlider"
                    | "AXIncrementor"
                    | "AXScrollArea"
                    | "AXScrollBar"
                    | "AXTab"
                    | "AXDisclosureTriangle"
                    | "AXRow"
                    | "AXCell"
                    | "AXColorWell"
            )
        ) || object.get("focused") == Some(&Value::Bool(true));
        if actionable
            && !control
            && children.is_empty()
            && object.get("truncated") != Some(&Value::Bool(true))
        {
            return None;
        }
        object.retain(|key, value| {
            !value.is_null()
                && value.as_str() != Some("")
                && !(key == "focused" && value == false)
                && (frames || key != "frame")
        });
        if !children.is_empty() {
            object.insert("children".into(), children.into());
        }
        Some(node)
    }
    visit(tree, frames, actionable).unwrap_or_else(|| serde_json::json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn compact_controls_keep_ancestors_full_indexes_and_false_values() {
        let tree = json!({"index":0,"role":"AXWindow","children":[
            {"index":1,"role":"AXStaticText","label":"Heading","focused":false,"children":[]},
            {"index":2,"role":"AXGroup","label":"","children":[
                {"index":3,"role":"AXCheckBox","label":"Enabled","value":false,"focused":false,"frame":{"x":3},"children":[]},
                {"index":4,"role":"AXTextField","value":0,"focused":true}
            ]},
            {"truncated":true}
        ]});
        let result = view(tree.clone(), false, true);
        assert_eq!(result["children"][0]["index"], 2);
        let control = &result["children"][0]["children"][0];
        assert_eq!(
            control,
            &json!({"index":3,"role":"AXCheckBox","label":"Enabled","value":false})
        );
        assert_eq!(result["children"][0]["children"][1]["value"], 0);
        assert_eq!(result["children"][1]["truncated"], true);
        assert_eq!(
            view(tree.clone(), true, false)["children"][1]["children"][0]["frame"],
            json!({"x":3})
        );
        assert_eq!(view(tree, false, false)["children"][0]["label"], "Heading");
    }

    #[test]
    fn ax_cli_flags_match_http_defaults() {
        use clap::Parser;
        #[derive(Parser)]
        struct Args {
            #[command(subcommand)]
            action: crate::cua::Action,
        }
        for (args, frames, actionable) in [
            (vec!["cua", "ax", "--pid", "42"], false, false),
            (
                vec!["cua", "ax", "--pid", "42", "--frames", "--actionable"],
                true,
                true,
            ),
        ] {
            let action = Args::try_parse_from(args).unwrap().action;
            let value = serde_json::to_value(action).unwrap();
            assert_eq!(value["frames"], frames);
            assert_eq!(value["actionable"], actionable);
        }
        let default: crate::cua::Action =
            serde_json::from_value(json!({"action":"ax","pid":42})).unwrap();
        assert!(matches!(
            default,
            crate::cua::Action::Ax {
                frames: false,
                actionable: false,
                ..
            }
        ));
    }
}

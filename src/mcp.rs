//! Newline-delimited JSON-RPC stdio transport. Native work stays in the daemon.
use crate::cua::{self, Action};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

pub async fn serve(task: Option<String>) -> Result<()> {
    let task = cua::task_id(task)?;
    let mut lines = tokio::io::BufReader::new(tokio::io::stdin()).lines();
    let mut stdout = tokio::io::stdout();
    while let Some(line) = lines.next_line().await? {
        let response = match serde_json::from_str::<Value>(&line) {
            Ok(request) => handle(&task, request).await,
            Err(_) => Some(
                json!({"jsonrpc":"2.0", "id":null, "error":{"code":-32700,"message":"Parse error"}}),
            ),
        };
        if let Some(response) = response {
            stdout.write_all(format!("{response}\n").as_bytes()).await?;
            stdout.flush().await?;
        }
    }
    Ok(())
}
async fn handle(task: &str, request: Value) -> Option<Value> {
    let id = request.get("id")?.clone();
    let method = request["method"].as_str().unwrap_or_default();
    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion":"2024-11-05", "capabilities":{"tools":{}},
            "serverInfo":{"name":"treadle", "version":env!("CARGO_PKG_VERSION")},
            "instructions":"Computer use runs in Treadle's daemon. Input is allowed only to processes launched by this task; reads can target other windows. Quit and session shortcuts require force:true, which never bypasses ownership. Prefer ax, then click/type with <snapshot>:<index> from that task's last window snapshot. Bare indexes use the latest snapshot. Failures include code and retry safe/unsafe; unsafe means inspect before retrying. Select a window with ax/screenshot or supply window/pid. Coordinates are logical window points. mode background forbids foreground fallback; auto tries AX, per-process and authenticated events before temporarily activating and restoring the prior app and pointer. Inspect rung, verified, attempts and changes in each receipt. Changes contain capped AX added/removed/changed nodes and same-pid opened/closed windows; check available/truncated, and re-read ax for fresh refs. Close what you launch after capturing."
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools()})),
        "tools/call" => {
            let result = match parse_action(&request["params"]) {
                Ok(action) => cua::request(task, &action).await,
                Err(error) => Ok(cua::error_value(&crate::cua::argument_error(error))),
            };
            Ok(match result {
                Ok(mut value) => {
                    let failed = value.get("ok").and_then(Value::as_bool) == Some(false);
                    let mut content = vec![];
                    if let Some(image) = value.as_object_mut().and_then(|o| o.remove("image")) {
                        content.push(json!({"type":"image", "mimeType":"image/png", "data":image}));
                    }
                    content.push(
                        json!({"type":"text", "text":serde_json::to_string(&value).unwrap()}),
                    );
                    json!({"content":content, "isError":failed})
                }
                Err(error) => {
                    json!({"content":[{"type":"text", "text":cua::error_value(&error).to_string()}], "isError":true})
                }
            })
        }
        _ => Err((-32601, "Method not found")),
    };
    Some(match result {
        Ok(result) => json!({"jsonrpc":"2.0", "id":id, "result":result}),
        Err((code, message)) => {
            json!({"jsonrpc":"2.0", "id":id, "error":{"code":code,"message":message}})
        }
    })
}
fn parse_action(params: &Value) -> Result<Action> {
    let name = params["name"].as_str().unwrap_or_default();
    ensure!(
        tools().iter().any(|t| t["name"] == name),
        "unknown computer-use tool: {name}"
    );
    let mut args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let Some(object) = args.as_object_mut() else {
        bail!("arguments must be an object");
    };
    ensure!(
        !object.contains_key("action"),
        "action is not a tool argument"
    );
    object.insert("action".into(), name.into());
    Ok(serde_json::from_value(args)?)
}
fn tools() -> Vec<Value> {
    let number = json!({"type":"number"});
    let integer = json!({"type":"integer"});
    let string = json!({"type":"string"});
    let boolean = json!({"type":"boolean", "default":false});
    let target = || json!({"window":{"type":"integer","minimum":1}, "pid":{"type":"integer","minimum":1,"maximum":2147483647}});
    let tool = |name: &str,
                description: &str,
                fields: Value,
                required: &[&str],
                with_target: bool| {
        let mut properties = fields.as_object().unwrap().clone();
        if with_target {
            properties.extend(target().as_object().unwrap().clone());
        }
        if matches!(name, "click" | "type" | "key" | "scroll" | "drag") {
            properties.insert(
                "mode".into(),
                json!({"type":"string","enum":["auto","background","foreground"],"default":"auto"}),
            );
        }
        if matches!(name, "click" | "type" | "key" | "scroll") {
            properties.insert("element".into(), json!({"oneOf":[{"type":"integer","minimum":0},{"type":"string","pattern":"^[A-Za-z0-9-]+:[0-9]+$"}],"description":"Prefer <snapshot>:<index> from ax. A bare index uses this task's latest snapshot of the target window."}));
        }
        let mut schema = json!({"type":"object","properties":properties,"required":required,"additionalProperties":false});
        if with_target {
            schema["not"] = json!({"required":["window","pid"]});
        }
        if name == "click" {
            schema["oneOf"] = json!([
                {"required":["x","y"],"not":{"required":["element"]}},
                {"required":["element"],"not":{"anyOf":[{"required":["x"]},{"required":["y"]}]}}
            ]);
        }
        json!({"name":name,"description":description,"inputSchema":schema})
    };
    vec![
        tool(
            "apps",
            "List available app windows without taking focus.",
            json!({}),
            &[],
            false,
        ),
        tool(
            "launch",
            "Launch an executable or .app bundle in the daemon, owned by this task.",
            json!({"path":string,"env":{"type":"array","items":{"type":"string"}},"args":{"type":"array","items":{"type":"string"}}}),
            &["path"],
            false,
        ),
        tool(
            "close",
            "Close what you launch after capturing. Supply pid or all:true; only apps launched by this task can be closed. Sends SIGTERM, then SIGKILL after 3 seconds, and reaps.",
            json!({"pid":{"type":"integer","minimum":1,"maximum":2147483647},"all":boolean}),
            &[],
            false,
        ),
        tool(
            "screenshot",
            "Capture one window to a task PNG and return its image. Selects it for subsequent input. Choose window or pid; neither uses the last target.",
            json!({}),
            &[],
            true,
        ),
        tool(
            "ax",
            "Read and select a compact indexed accessibility snapshot. frames includes window-relative geometry; actionable keeps controls and ancestors with full-tree indexes. Never takes focus.",
            json!({"frames":boolean,"actionable":boolean}),
            &[],
            true,
        ),
        tool(
            "click",
            "Prefer an element index from ax, or supply x and y. Reports delivery rung and verified readback. background never activates the target; auto may use a restoring foreground fallback.",
            json!({"x":number,"y":number,"right":boolean,"double":boolean}),
            &[],
            true,
        ),
        tool(
            "scroll",
            "Scroll at a window-relative point, or act on an indexed element. dx/dy are signed pixel deltas. Reports rung and verified readback.",
            json!({"x":number,"y":number,"dx":integer,"dy":integer}),
            &["x", "y", "dx", "dy"],
            true,
        ),
        tool(
            "drag",
            "Drag between window-relative points using the selected delivery mode. Reports rung and verified readback.",
            json!({"x1":number,"y1":number,"x2":number,"y2":number}),
            &["x1", "y1", "x2", "y2"],
            true,
        ),
        tool(
            "type",
            "Prefer element from ax to replace a text field's AX value without focus. Otherwise type into the target's focused field using key/Unicode events. Leaves the clipboard untouched. Reports rung and verified readback.",
            json!({"text":string}),
            &["text"],
            true,
        ),
        tool(
            "key",
            "Send a shortcut to this task's launched app, for example cmd+, or shift+tab. Quit/session shortcuts require force:true. An indexed element first tries AXConfirm or increment/decrement when applicable. Reports rung and verified readback.",
            json!({"combo":string,"force":boolean}),
            &["combo"],
            true,
        ),
        tool(
            "wait",
            "Wait for text in a pid's accessibility tree, without taking focus.",
            json!({"pid":{"type":"integer","minimum":1,"maximum":2147483647},"text":string,"timeout":{"type":"integer","minimum":1,"maximum":120,"default":30}}),
            &["pid", "text"],
            false,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn handshake_lists_all_tools_and_ignores_notifications() {
        assert!(
            handle(
                "root",
                json!({"jsonrpc":"2.0","method":"notifications/initialized"})
            )
            .await
            .is_none()
        );
        let init = handle("root", json!({"id":1,"method":"initialize"}))
            .await
            .unwrap();
        assert_eq!(init["result"]["capabilities"]["tools"], json!({}));
        assert_eq!(tools().len(), 11);
        assert_eq!(
            handle("root", json!({"id":2,"method":"bad"}))
                .await
                .unwrap()["error"]["code"],
            -32601
        );
    }
    #[tokio::test]
    async fn invalid_element_reference_is_a_structured_safe_error() {
        let reply = handle("root", json!({"id":1,"method":"tools/call","params":{"name":"click","arguments":{"element":"bad:-1"}}})).await.unwrap();
        assert_eq!(reply["result"]["isError"], true);
        let error: Value =
            serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(error["code"], "invalid_arguments");
        assert_eq!(error["retry"], "safe");
    }
    #[test]
    fn arguments_mirror_actions_and_reject_unknown_fields() {
        for (name, args) in [
            ("apps", json!({})),
            ("close", json!({"pid":12})),
            ("close", json!({"all":true})),
            (
                "launch",
                json!({"path":"a b","env":["X=y=z"],"args":["--fixture","/tmp/x"]}),
            ),
            ("screenshot", json!({"window":3})),
            ("ax", json!({"pid":12,"frames":true,"actionable":true})),
            ("click", json!({"x":3,"y":4,"double":true})),
            ("click", json!({"element":7,"mode":"background"})),
            (
                "click",
                json!({"element":"snapshot-123:7","mode":"background"}),
            ),
            (
                "type",
                json!({"element":9,"text":"replacement","mode":"auto"}),
            ),
            ("scroll", json!({"x":3,"y":4,"dx":0,"dy":-3})),
            ("drag", json!({"x1":1,"y1":2,"x2":3,"y2":4})),
            ("type", json!({"text":"こんにちは"})),
            ("key", json!({"combo":"cmd+,"})),
            ("key", json!({"combo":"cmd+opt+esc","force":true})),
            ("wait", json!({"pid":12,"text":"Settings"})),
        ] {
            parse_action(&json!({"name":name,"arguments":args})).unwrap();
        }
        assert!(
            parse_action(&json!({"name":"click","arguments":{"x":3,"y":4,"surprise":true}}))
                .is_err()
        );
        assert!(parse_action(&json!({"name":"nope"})).is_err());
        assert!(parse_action(&json!({"name":"click","arguments":{"element":-1}})).is_err());
        assert!(
            parse_action(&json!({"name":"key","arguments":{"combo":"enter","mode":"invalid"}}))
                .is_err()
        );
    }
    #[test]
    fn published_schemas_offer_element_clicks_and_all_delivery_modes() {
        let ax = tools()
            .into_iter()
            .find(|tool| tool["name"] == "ax")
            .unwrap();
        for flag in ["frames", "actionable"] {
            assert_eq!(ax["inputSchema"]["properties"][flag]["type"], "boolean");
            assert_eq!(ax["inputSchema"]["properties"][flag]["default"], false);
        }
        for tool in tools().iter().filter(|tool| {
            matches!(
                tool["name"].as_str(),
                Some("click" | "type" | "key" | "scroll" | "drag")
            )
        }) {
            assert_eq!(
                tool["inputSchema"]["properties"]["mode"]["enum"],
                json!(["auto", "background", "foreground"])
            );
            if tool["name"] == "click" {
                assert_eq!(tool["inputSchema"]["required"], json!([]));
                assert_eq!(
                    tool["inputSchema"]["oneOf"][1]["required"],
                    json!(["element"])
                );
            }
        }
    }
}

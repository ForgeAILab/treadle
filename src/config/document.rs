use anyhow::Result;
use serde_json::Value;
use std::path::{Path, PathBuf};

struct Member {
    key: String,
    leading: usize,
    key_start: usize,
    value_start: usize,
    end: usize,
}

fn whitespace(bytes: &[u8], at: &mut usize) {
    while bytes.get(*at).is_some_and(u8::is_ascii_whitespace) {
        *at += 1;
    }
}

fn read_value(text: &str, at: &mut usize) -> Result<Value> {
    let mut stream = serde_json::Deserializer::from_str(&text[*at..]).into_iter::<Value>();
    let value = stream
        .next()
        .transpose()?
        .ok_or_else(|| anyhow::anyhow!("missing JSON value"))?;
    *at += stream.byte_offset();
    Ok(value)
}

/// Replaces changed values in the original text; untouched members keep their bytes and order.
pub fn update(text: &str, next: &Value) -> Result<String> {
    let old: Value = serde_json::from_str(text)?;
    if old == *next {
        return Ok(text.to_owned());
    }
    let (Some(old), Some(next)) = (old.as_object(), next.as_object()) else {
        return Ok(serde_json::to_string(next)?);
    };
    let open = text.find('{').unwrap();
    let close = text.rfind('}').unwrap();
    let mut at = open + 1;
    let mut members = Vec::new();
    let mut leading = at;
    loop {
        whitespace(text.as_bytes(), &mut at);
        if text.as_bytes()[at] == b'}' {
            break;
        }
        let key_start = at;
        let key = read_value(text, &mut at)?.as_str().unwrap().to_owned();
        whitespace(text.as_bytes(), &mut at);
        at += 1; // colon, already validated by the full JSON parse
        whitespace(text.as_bytes(), &mut at);
        let value_start = at;
        read_value(text, &mut at)?;
        members.push(Member {
            key,
            leading,
            key_start,
            value_start,
            end: at,
        });
        leading = at;
        whitespace(text.as_bytes(), &mut at);
        if text.as_bytes()[at] == b',' {
            at += 1;
        } else {
            break;
        }
    }
    let mut output = text[..open + 1].to_owned();
    let mut count = 0;
    for member in &members {
        if let Some(value) = next.get(&member.key) {
            let prefix = &text[member.leading..member.key_start];
            output.push_str(&if count == 0 {
                prefix.replacen(',', "", 1)
            } else {
                prefix.to_owned()
            });
            output.push_str(&text[member.key_start..member.value_start]);
            output.push_str(&update(&text[member.value_start..member.end], value)?);
            count += 1;
        }
    }
    let multiline = text.contains('\n');
    let indent = members
        .first()
        .and_then(|m| text[..m.key_start].rsplit('\n').next())
        .filter(|s| s.trim().is_empty())
        .unwrap_or("  ");
    for (key, value) in next.iter().filter(|(key, _)| !old.contains_key(*key)) {
        if count > 0 {
            output.push(',');
        }
        if multiline {
            output.push('\n');
            output.push_str(indent);
        } else if count > 0 {
            output.push(' ');
        }
        output.push_str(&serde_json::to_string(key)?);
        output.push_str(if multiline { ": " } else { ":" });
        output.push_str(&serde_json::to_string(value)?);
        count += 1;
    }
    let tail = members.last().map_or(open + 1, |m| m.end);
    output.push_str(&text[tail..close]);
    output.push_str(&text[close..]);
    anyhow::ensure!(
        serde_json::from_str::<Value>(&output)? == Value::Object(next.clone()),
        "JSON edit did not match the requested values"
    );
    Ok(output)
}

pub fn write(text: &str, path: &Path) -> Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("json.tmp");
    let result = (|| {
        let mut file = std::fs::File::create(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(
                std::fs::metadata(path)
                    .map(|m| m.permissions())
                    .unwrap_or_else(|_| std::fs::Permissions::from_mode(0o600)),
            )?;
        }
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    result
}

pub fn backup(path: &Path, kind: &str) -> Result<PathBuf> {
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let target = path.with_file_name(format!(
        "{}.{kind}-{timestamp}",
        path.file_name().unwrap().to_string_lossy()
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)?;
    file.set_permissions(std::fs::metadata(path)?.permissions())?;
    use std::io::Write;
    file.write_all(&std::fs::read(path)?)?;
    file.sync_all()?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn changes_only_touched_values_in_a_hand_ordered_document() {
        let text = "{\n\t\"z\" : [3, 2, 1],\n\t\"review\" : { \"profile\":\"old\", \"unknown\" : true },\n\t\"a\": 4\n}\n";
        let mut value: Value = serde_json::from_str(text).unwrap();
        value["review"]["profile"] = json!("new");
        assert_eq!(
            update(text, &value).unwrap(),
            text.replace("\"old\"", "\"new\"")
        );
        value.as_object_mut().unwrap().remove("z");
        value["new"] = json!(2);
        let edited = update(text, &value).unwrap();
        assert!(edited.find("review").unwrap() < edited.find("\"a\"").unwrap());
        assert!(edited.contains("\"unknown\" : true"));
        assert_eq!(serde_json::from_str::<Value>(&edited).unwrap(), value);
    }

    #[test]
    fn removes_first_middle_last_all_and_handles_escaped_keys() {
        for text in [
            "{\"a\":1,\"b\":2,\"c\":3}",
            "{\n  \"a\":1,\n  \"b\":2,\n  \"c\":3\n}",
            "{\"q\\\"\":{\"}\\\\\":[]}}",
        ] {
            let original: Value = serde_json::from_str(text).unwrap();
            for key in original.as_object().unwrap().keys() {
                let mut value = original.clone();
                value.as_object_mut().unwrap().remove(key);
                assert_eq!(
                    serde_json::from_str::<Value>(&update(text, &value).unwrap()).unwrap(),
                    value
                );
            }
            assert_eq!(
                serde_json::from_str::<Value>(&update(text, &json!({})).unwrap()).unwrap(),
                json!({})
            );
        }
    }
}

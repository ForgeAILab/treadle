use anyhow::Result;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

pub(super) fn normalize(value: Option<String>) -> Result<Option<String>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let text = value.trim();
    anyhow::ensure!(
        text.chars().count() <= 4_000,
        "review.instructions must be at most 4,000 characters"
    );
    Ok((!text.is_empty()).then(|| text.to_owned()))
}

pub(super) fn deserialize<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<String>, D::Error> {
    normalize(Option::<String>::deserialize(deserializer)?).map_err(serde::de::Error::custom)
}

pub(super) fn normalize_layer(layer: &mut Value) -> Result<()> {
    if let Some(value) = layer
        .get_mut("review")
        .and_then(|review| review.get_mut("instructions"))
    {
        *value = serde_json::to_value(normalize(serde_json::from_value(value.clone())?)?)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{Config, tests::TestDir};
    use serde_json::json;

    #[test]
    fn trims_both_layers_and_treats_blank_or_missing_instructions_as_none() {
        let config = Config::from_layers(
            json!({"review":{"instructions":" \nGlobal rules\n  keep indentation\n"}}),
            json!({"review":{"instructions":"  Project rules \n"}}),
        )
        .unwrap();
        assert_eq!(config.review.instructions.as_deref(), Some("Project rules"));
        assert_eq!(
            config.layers.global["review"]["instructions"],
            "Global rules\n  keep indentation"
        );
        assert_eq!(
            config.layers.project["review"]["instructions"],
            "Project rules"
        );
        for value in [
            json!({}),
            json!({"instructions":null}),
            json!({"instructions":" \n\t"}),
        ] {
            let config: Config = serde_json::from_value(json!({"review":value})).unwrap();
            assert!(config.review.instructions.is_none());
        }
    }

    #[test]
    fn save_limits_characters_in_each_layer_and_preserves_the_file_on_error() {
        let dir = TestDir::new();
        let path = dir.0.join("config.json");
        let text = "界".repeat(4_000);
        Config::write_document_atomic(
            &json!({"review":{"instructions":format!(" \n{text}\n ")}}),
            &path,
        )
        .unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(value["review"]["instructions"], text);
        let too_long = json!({"review":{"instructions":"界".repeat(4_001)}});
        let error = Config::write_document_atomic(&too_long, &path).unwrap_err();
        assert_eq!(
            error.to_string(),
            "review.instructions must be at most 4,000 characters"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), saved);
        for (global, project) in [
            (too_long.clone(), json!({"review":{"instructions":"short"}})),
            (json!({}), too_long.clone()),
        ] {
            assert!(Config::from_layers(global, project).is_err());
        }
        assert!(serde_json::from_value::<Config>(too_long).is_err());
        let mut config = Config::default();
        config.review.instructions = Some("x".repeat(4_001));
        assert!(
            config
                .validate(&Default::default())
                .unwrap_err()
                .to_string()
                .contains("4,000")
        );
        Config::write_document_atomic(&json!({"review":{"instructions":" \n\t"}}), &path).unwrap();
        assert!(
            Config::load_layers(&dir.0.join("missing.json"), &path)
                .unwrap()
                .review
                .instructions
                .is_none()
        );
    }
}

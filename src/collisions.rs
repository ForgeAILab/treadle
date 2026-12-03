use anyhow::{Context, Result};

pub(crate) mod detect;
mod settings;
pub use settings::{Config, Mode};

impl Config {
    pub fn validate(&self) -> Result<()> {
        for pattern in &self.ignore {
            crate::path_ownership::validate(std::slice::from_ref(pattern))
                .with_context(|| format!("Invalid path pattern: {pattern}"))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config as ProjectConfig;
    use serde_json::json;

    #[test]
    fn defaults_show_collisions_and_ignore_lockfiles_and_generated_output() {
        let config = ProjectConfig::from_layers(json!({}), json!({})).unwrap();
        assert_eq!(config.collisions, Config::default());
        for path in [
            "Cargo.lock",
            "app/Cargo.lock",
            "web/package-lock.json",
            "pnpm-lock.yaml",
            "web/yarn.lock",
            "bun.lock",
            "web/bun.lockb",
            "target/debug/build.rs",
            "web/dist/main.js",
            "src/api.generated.rs",
        ] {
            assert!(
                crate::path_ownership::matches(&config.collisions.ignore, path),
                "{path}"
            );
        }
        for path in ["src/config.rs", "app/src/views.rs", "docs/contract.md"] {
            assert!(
                !crate::path_ownership::matches(&config.collisions.ignore, path),
                "{path}"
            );
        }
        assert_eq!(
            serde_json::to_value(config).unwrap()["collisions"]["mode"],
            "show"
        );
    }

    #[test]
    fn modes_and_ignore_arrays_layer_independently_and_round_trip() {
        for (mode, expected) in [("off", Mode::Off), ("show", Mode::Show)] {
            let config = ProjectConfig::from_layers(
                json!({"collisions":{"mode":mode,"ignore":["global/**"]},"max_workers":3}),
                json!({"collisions":{"ignore":[]}}),
            )
            .unwrap();
            assert_eq!(config.collisions.mode, expected);
            assert!(config.collisions.ignore.is_empty());
            assert_eq!(config.max_workers, 3);
            let saved: ProjectConfig =
                serde_json::from_value(serde_json::to_value(&config).unwrap()).unwrap();
            assert_eq!(saved.collisions, config.collisions);
        }
        let config = ProjectConfig::from_layers(
            json!({"collisions":{"mode":"off","ignore":["global/**"]}}),
            json!({"collisions":{"mode":"show"}}),
        )
        .unwrap();
        assert_eq!(config.collisions.mode, Mode::Show);
        assert_eq!(config.collisions.ignore, ["global/**"]);
        let config = ProjectConfig::from_layers(
            json!({"collisions":{"mode":"show","ignore":["global/**"]}}),
            json!({"collisions":{"ignore":["src/generated/**"]}}),
        )
        .unwrap();
        assert_eq!(config.collisions.ignore, ["src/generated/**"]);
    }

    #[test]
    fn invalid_modes_keys_shapes_and_globs_are_rejected() {
        for section in [
            json!({"mode":"auto"}),
            json!({"mode":"tell"}),
            json!({"mode":null}),
            json!({"ignore":null}),
            json!({"ignore":"*.lock"}),
            json!({"ignore":[false]}),
            json!({"sensitivity":"hunk"}),
            json!({"enabled":true}),
        ] {
            assert!(
                ProjectConfig::from_layers(json!({}), json!({"collisions":section})).is_err(),
                "{section}"
            );
        }
        for pattern in ["", "../src/**", "/src/**", "src/[", "src/{a"] {
            let result =
                ProjectConfig::from_layers(json!({}), json!({"collisions":{"ignore":[pattern]}}));
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("Invalid path pattern:"),
                "{pattern}"
            );
        }
    }

    #[test]
    fn project_overrides_cannot_hide_an_invalid_global_collision_layer() {
        for section in [
            json!({"mode":"auto"}),
            json!({"mode":"tell"}),
            json!({"ignore":["../src/**"]}),
            json!(null),
        ] {
            assert!(
                ProjectConfig::from_layers(
                    json!({"collisions":section}),
                    json!({"collisions":{"mode":"show","ignore":[]}}),
                )
                .is_err(),
                "{section}"
            );
        }
    }
}

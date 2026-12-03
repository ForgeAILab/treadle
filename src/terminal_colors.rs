//! Terminal appearance and environment shared by the daemon and the app.

use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::BTreeMap;

pub const DEFAULT_BACKGROUND: u32 = 0x0c0f14;
pub const DEFAULT_FOREGROUND: u32 = 0xdce0e5;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct TerminalSettings {
    #[serde(deserialize_with = "color")]
    pub foreground: u32,
    #[serde(deserialize_with = "color")]
    pub background: u32,
    #[serde(deserialize_with = "color")]
    pub cursor: u32,
    pub ansi: [u32; 16],
    pub term: Cow<'static, str>,
    pub colorterm: Cow<'static, str>,
    pub colorfgbg: Cow<'static, str>,
    pub font_family: Cow<'static, str>,
    pub font_size: u16,
    /// Percentage of the font's natural cell height.
    pub line_height: u16,
    pub scrollback_lines: usize,
    pub cursor_style: CursorStyle,
    pub cursor_blink: Option<bool>,
    pub option_as_meta: bool,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl TerminalSettings {
    pub const DEFAULT: Self = Self {
        foreground: DEFAULT_FOREGROUND,
        background: DEFAULT_BACKGROUND,
        cursor: DEFAULT_FOREGROUND,
        // Ghostty's base16 palette, also used by TerminalColors::default().
        ansi: [
            0x1d1f21, 0xcc6666, 0xb5bd68, 0xf0c674, 0x81a2be, 0xb294bb, 0x8abeb7, 0xc5c8c6,
            0x666666, 0xd54e53, 0xb9ca4a, 0xe7c547, 0x7aa6da, 0xc397d8, 0x70c0b1, 0xeaeaea,
        ],
        term: Cow::Borrowed("xterm-256color"),
        colorterm: Cow::Borrowed("truecolor"),
        colorfgbg: Cow::Borrowed("auto"),
        font_family: Cow::Borrowed("JetBrains Mono"),
        font_size: 13,
        line_height: 100,
        scrollback_lines: 10_000,
        cursor_style: CursorStyle::Auto,
        cursor_blink: None,
        option_as_meta: true,
        extra: BTreeMap::new(),
    };
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CursorStyle {
    #[default]
    Auto,
    Block,
    Bar,
    Underline,
}

fn color<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    let value = match value {
        serde_json::Value::String(text) => text
            .strip_prefix('#')
            .filter(|hex| hex.len() == 6)
            .and_then(|hex| u32::from_str_radix(hex, 16).ok()),
        serde_json::Value::Number(number) => number.as_u64().and_then(|n| u32::try_from(n).ok()),
        _ => None,
    };
    value
        .filter(|n| *n <= 0xffffff)
        .ok_or_else(|| serde::de::Error::custom("use #RRGGBB or a 24-bit RGB number"))
}

pub fn deserialize_or_default<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<TerminalSettings, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value::<TerminalSettings>(value)
        .ok()
        .filter(|settings| settings.validate().is_ok())
        .unwrap_or_default())
}

impl TerminalSettings {
    pub fn validate(&self) -> Result<(), String> {
        if self.ansi.iter().any(|color| *color > 0xffffff)
            || [self.foreground, self.background, self.cursor]
                .iter()
                .any(|color| *color > 0xffffff)
        {
            return Err("Terminal colors must be 24-bit RGB values.".into());
        }
        if self.term.trim().is_empty()
            || self
                .term
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
        {
            return Err("TERM must be a nonempty terminfo name without whitespace.".into());
        }
        if !matches!(self.colorterm.as_ref(), "" | "truecolor" | "24bit")
            || !matches!(
                self.colorfgbg.as_ref(),
                "auto" | "" | "15;0" | "0;15" | "7;0"
            )
        {
            return Err(
                "Use truecolor or off for COLORTERM, and auto or off for COLORFGBG.".into(),
            );
        }
        if self.font_family.trim().is_empty()
            || self.font_family.chars().any(char::is_control)
            || !(6..=72).contains(&self.font_size)
            || !(50..=300).contains(&self.line_height)
            || self.scrollback_lines > 100_000
        {
            return Err(
                "Use a font size of 6–72, line height of 50–300%, and 0–100000 scrollback lines."
                    .into(),
            );
        }
        Ok(())
    }

    pub fn colorfgbg_value(&self) -> Option<&str> {
        match self.colorfgbg.as_ref() {
            "" => None,
            "auto" => {
                let r = (self.background >> 16) & 255;
                let g = (self.background >> 8) & 255;
                let b = self.background & 255;
                Some(if 299 * r + 587 * g + 114 * b >= 128_000 {
                    "0;15"
                } else {
                    "15;0"
                })
            }
            value => Some(value),
        }
    }
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_settings_deserialize_owned_values_and_preserve_missing_defaults() {
        let settings: TerminalSettings = serde_json::from_str(
            r#"{"background":1122867,"term":"vt100","colorterm":"24bit","colorfgbg":"7;0"}"#,
        )
        .unwrap();
        assert_eq!(settings.background, 0x112233);
        assert_eq!(settings.foreground, TerminalSettings::DEFAULT.foreground);
        assert_eq!(settings.term, "vt100");
        assert_eq!(settings.colorterm, "24bit");
        assert_eq!(settings.colorfgbg, "7;0");
        assert_eq!(
            serde_json::from_str::<TerminalSettings>(&serde_json::to_string(&settings).unwrap())
                .unwrap(),
            settings
        );
    }
}

#[cfg(test)]
mod configuration_tests {
    use super::*;

    #[derive(Deserialize)]
    struct Document {
        #[serde(default, deserialize_with = "deserialize_or_default")]
        terminal: TerminalSettings,
    }

    #[test]
    fn broken_sections_fall_back_and_unknown_keys_round_trip() {
        for broken in [
            "null",
            "[]",
            "42",
            r#"{"font_size":0}"#,
            r#"{"background":"bad"}"#,
            r#"{"ansi":[1]}"#,
        ] {
            let document: Document =
                serde_json::from_str(&format!("{{\"terminal\":{broken}}}")).unwrap();
            assert_eq!(document.terminal, TerminalSettings::default());
        }
        let document: Document = serde_json::from_str(
            r##"{"terminal":{"background":"#fafafa","future":{"value":true}}}"##,
        )
        .unwrap();
        assert_eq!(document.terminal.background, 0xfafafa);
        assert_eq!(document.terminal.colorfgbg_value(), Some("0;15"));
        let value = serde_json::to_value(document.terminal).unwrap();
        assert_eq!(value["future"]["value"], true);
        assert_eq!(TerminalSettings::default().colorfgbg_value(), Some("15;0"));
    }
}

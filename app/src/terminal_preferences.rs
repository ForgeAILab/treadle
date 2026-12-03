use crate::terminal_colors::{CursorStyle, TerminalSettings};
use crate::theme::{TERMINAL_PADDING_Y, terminal_colors};
use gpui_cn::terminal::{TerminalAppearance, TerminalConfig, frame::CursorShape};
use gpui_kit::px;

fn directory() -> Option<std::path::PathBuf> {
    std::env::var_os("TREADLE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".treadle"))
        })
}

fn read(path: &std::path::Path) -> Option<TerminalSettings> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Some(TerminalSettings::default());
        }
        Err(_) => return None,
    };
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let object = value.as_object()?;
    let settings = object
        .get("terminal")
        .map(|value| serde_json::from_value::<TerminalSettings>(value.clone()))
        .transpose()
        .ok()?
        .unwrap_or_default();
    settings.validate().ok()?;
    Some(settings)
}

pub fn load() -> TerminalSettings {
    directory()
        .and_then(|directory| {
            read(&directory.join("config.json"))
                .or_else(|| read(&directory.join("config.json.last-good")))
        })
        .unwrap_or_default()
}

pub fn watch() -> gpui_kit::base::async_util::Receiver<TerminalSettings> {
    let (sender, receiver) = gpui_kit::base::async_util::unbounded();
    std::thread::spawn(move || {
        let mut last_good = load();
        loop {
            if let Some(settings) =
                directory().and_then(|directory| read(&directory.join("config.json")))
            {
                last_good = settings;
            }
            if sender.try_send(last_good.clone()).is_err() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    });
    receiver
}

pub fn appearance(settings: &TerminalSettings) -> TerminalAppearance {
    TerminalAppearance::default()
        .with_padding(px(TERMINAL_PADDING_Y))
        .with_padding_balance(true)
        .with_font_family(settings.font_family.to_string())
        .with_font_size(px(f32::from(settings.font_size)))
        .with_cell_height_adjust(f32::from(settings.line_height) / 100. - 1.)
        .with_cursor_shape(match settings.cursor_style {
            CursorStyle::Auto => None,
            CursorStyle::Block => Some(CursorShape::Block),
            CursorStyle::Bar => Some(CursorShape::Bar),
            CursorStyle::Underline => Some(CursorShape::Underline),
        })
        .with_cursor_blink(settings.cursor_blink)
}

pub fn config(settings: &TerminalSettings) -> TerminalConfig {
    TerminalConfig::default()
        .with_colors(terminal_colors(settings))
        .with_appearance(appearance(settings))
}

pub fn option_text(key: &gpui_kit::Keystroke, meta: bool) -> Option<String> {
    (!meta && key.modifiers.alt && !key.modifiers.control && !key.modifiers.platform)
        .then(|| key.key_char.clone())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn appearance_preserves_defaults_and_maps_overrides() {
        let mut settings = TerminalSettings::default();
        let original = appearance(&settings);
        assert_eq!(original.font_size(), Some(px(13.)));
        assert_eq!(original.cell_height_adjust(), 0.);
        assert_eq!(original.cursor_shape(), None);
        assert_eq!(original.cursor_blink(), None);
        settings.font_family = "Menlo".into();
        settings.font_size = 18;
        settings.line_height = 150;
        settings.cursor_style = CursorStyle::Bar;
        settings.cursor_blink = Some(false);
        let configured = appearance(&settings);
        assert_eq!(configured.font_family().unwrap().as_ref(), "Menlo");
        assert_eq!(configured.font_size(), Some(px(18.)));
        assert_eq!(configured.cell_height_adjust(), 0.5);
        assert_eq!(configured.cursor_shape(), Some(CursorShape::Bar));
        assert_eq!(configured.cursor_blink(), Some(false));
    }

    #[test]
    fn option_can_type_native_characters_or_leave_meta_to_the_engine() {
        let mut key = gpui_kit::Keystroke::parse("alt-b").unwrap();
        key.key_char = Some("∫".into());
        assert_eq!(option_text(&key, false), Some("∫".into()));
        assert_eq!(option_text(&key, true), None);
        key.modifiers.platform = true;
        assert_eq!(option_text(&key, false), None);
    }
}

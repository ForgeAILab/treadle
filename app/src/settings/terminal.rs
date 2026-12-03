use super::*;
use crate::terminal_colors::TerminalSettings;

const FIELDS: &[(&str, &str, &str, &str)] = &[
    ("preset", "COLORS", "Theme preset", ""),
    ("background", "COLORS", "Background", ""),
    ("foreground", "COLORS", "Foreground", ""),
    ("cursor", "COLORS", "Cursor color", ""),
    ("palette", "COLORS", "ANSI colors", ""),
    (
        "font_family",
        "FONT",
        "Font family",
        "Monospace fonts only.",
    ),
    (
        "font_size",
        "FONT",
        "Font size",
        "Open terminals resize to fit.",
    ),
    (
        "line_height",
        "FONT",
        "Line height",
        "Percent of the font's natural cell height.",
    ),
    (
        "term",
        "AGENT ENVIRONMENT",
        "Terminal type",
        "The agent's machine needs matching terminfo.",
    ),
    ("colorterm", "AGENT ENVIRONMENT", "24-bit color", ""),
    (
        "colorfgbg",
        "AGENT ENVIRONMENT",
        "Background hint",
        "Auto follows the background color. Off leaves the hint unset.",
    ),
    (
        "scrollback_lines",
        "BEHAVIOR",
        "Scrollback lines",
        "Zero discards earlier output.",
    ),
    ("cursor_style", "BEHAVIOR", "Cursor style", ""),
    ("cursor_blink", "BEHAVIOR", "Cursor blink", ""),
    (
        "option_as_meta",
        "BEHAVIOR",
        "Option as Meta",
        "",
    ),
];
const ANSI: [&str; 16] = [
    "Black",
    "Red",
    "Green",
    "Yellow",
    "Blue",
    "Magenta",
    "Cyan",
    "White",
    "Bright black",
    "Bright red",
    "Bright green",
    "Bright yellow",
    "Bright blue",
    "Bright magenta",
    "Bright cyan",
    "Bright white",
];

pub(super) fn rows() -> Vec<search::Entry> {
    FIELDS
        .iter()
        .map(|(field, section, title, about)| {
            search::Entry::new(
                Page::Terminal,
                section,
                &format!("terminal-{field}"),
                title,
                about,
            )
            .with_keywords(if *field == "colorterm" {
                "COLORTERM truecolor"
            } else {
                field
            })
        })
        .chain(ANSI.iter().enumerate().map(|(index, title)| {
            search::Entry::new(
                Page::Terminal,
                "COLORS",
                &format!("terminal-ansi-{index}"),
                title,
                &format!("ANSI palette color {index}, as #RRGGBB"),
            )
        }))
        .collect()
}

pub(super) fn reset(settings: &mut TerminalSettings, field: &str) -> bool {
    let defaults = TerminalSettings::default();
    if field == "preset" {
        settings.foreground = defaults.foreground;
        settings.background = defaults.background;
        settings.cursor = defaults.cursor;
        settings.ansi = defaults.ansi;
    } else if let Some(index) = field
        .strip_prefix("ansi-")
        .and_then(|n| n.parse::<usize>().ok())
        .filter(|n| *n < 16)
    {
        settings.ansi[index] = defaults.ansi[index];
    } else {
        let mut value = serde_json::to_value(&*settings).unwrap();
        let defaults = serde_json::to_value(defaults).unwrap();
        let Some(default) = defaults.get(field) else {
            return false;
        };
        value[field] = default.clone();
        *settings = serde_json::from_value(value).unwrap();
    }
    true
}

fn color(settings: &TerminalSettings, field: &str) -> Option<u32> {
    match field {
        "background" => Some(settings.background),
        "foreground" => Some(settings.foreground),
        "cursor" => Some(settings.cursor),
        _ => field
            .strip_prefix("ansi-")
            .and_then(|n| n.parse::<usize>().ok())
            .and_then(|n| settings.ansi.get(n).copied()),
    }
}

fn value(settings: &TerminalSettings, field: &str) -> String {
    if let Some(color) = color(settings, field) {
        return format!("#{color:06x}");
    }
    if field == "preset" {
        let mut original = settings.clone();
        reset(&mut original, "preset");
        return if original == *settings {
            "treadle"
        } else {
            "custom"
        }
        .into();
    }
    match serde_json::to_value(settings).unwrap().get(field) {
        Some(serde_json::Value::String(text)) => text.clone(),
        Some(serde_json::Value::Null) => "auto".into(),
        Some(value) => value.to_string(),
        None => String::new(),
    }
}

fn edit(settings: &TerminalSettings, field: &str, text: &str) -> Result<TerminalSettings, String> {
    if field == "preset" {
        let mut settings = settings.clone();
        reset(&mut settings, "preset");
        return Ok(settings);
    }
    let mut document = serde_json::to_value(settings).unwrap();
    if color(settings, field).is_some() {
        let color = text
            .strip_prefix('#')
            .filter(|hex| hex.len() == 6)
            .and_then(|hex| u32::from_str_radix(hex, 16).ok())
            .ok_or("Use a six-digit hex color, such as #0c0f14.")?;
        if let Some(index) = field
            .strip_prefix("ansi-")
            .and_then(|n| n.parse::<usize>().ok())
        {
            document["ansi"][index] = color.into();
        } else {
            document[field] = color.into();
        }
    } else {
        document[field] = match field {
            "font_size" | "line_height" | "scrollback_lines" => {
                number::commit(text, number::spec(field)).0.into()
            }
            "cursor_blink" => match text {
                "auto" => serde_json::Value::Null,
                "true" => true.into(),
                _ => false.into(),
            },
            _ => text.into(),
        };
    }
    let settings: TerminalSettings = serde_json::from_value(document).map_err(|e| e.to_string())?;
    settings.validate()?;
    Ok(settings)
}

fn monospace_fonts(cx: &App) -> Vec<String> {
    let text = cx.text_system();
    text.all_font_names()
        .into_iter()
        .filter(|name| {
            let id = text.resolve_font(&gpui_kit::font(name.clone()));
            let widths: Option<Vec<_>> = ['i', 'W', '0', ' ']
                .into_iter()
                .map(|ch| {
                    text.advance(id, px(13.), ch)
                        .ok()
                        .map(|size| f32::from(size.width))
                })
                .collect();
            widths.is_some_and(|widths| {
                widths[0] > 0. && widths.iter().all(|width| (width - widths[0]).abs() < 0.01)
            })
        })
        .collect()
}

impl Settings {
    pub(super) fn rebuild_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.terminal_inputs.clear();
        for field in FIELDS
            .iter()
            .map(|row| row.0)
            .filter(|field| {
                matches!(
                    *field,
                    "background"
                        | "foreground"
                        | "cursor"
                        | "font_size"
                        | "line_height"
                        | "scrollback_lines"
                        | "term"
                )
            })
            .map(str::to_owned)
            .chain((0..16).map(|index| format!("ansi-{index}")))
        {
            let input = cx.new(|cx| {
                InputState::new(window, cx).default_value(value(&self.draft.terminal, &field))
            });
            let key = field.clone();
            cx.subscribe_in(&input, window, move |view, input, event, window, cx| {
                let row = format!("terminal-{key}");
                match event {
                    InputEvent::PressEnter { .. } | InputEvent::Blur => {
                        let mut text = input.read(cx).value().trim().to_owned();
                        if matches!(
                            key.as_str(),
                            "font_size" | "line_height" | "scrollback_lines"
                        ) {
                            let (value, note) = number::commit(&text, number::spec(&key));
                            text = value.to_string();
                            input.update(cx, |input, cx| input.set_value(text.clone(), window, cx));
                            if let Some(note) = note {
                                view.row_notes.insert(row.clone(), note);
                            }
                        }
                        view.edit_terminal(&key, &text, window, cx);
                    }
                    InputEvent::Change => {
                        if matches!(
                            key.as_str(),
                            "font_size" | "line_height" | "scrollback_lines"
                        ) {
                            let text = input.read(cx).value();
                            let clean = number::digits(&text);
                            if text.as_str() != clean {
                                input.update(cx, |input, cx| input.set_value(clean, window, cx));
                            }
                        }
                        view.row_errors.remove(&row);
                        cx.notify();
                    }
                    _ => {}
                }
            })
            .detach();
            self.terminal_inputs.insert(field, input);
        }
        self.rebuild_terminal_selects(window, cx);
    }

    pub(super) fn rebuild_terminal_selects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.terminal_fonts_loaded && self.page == Page::Terminal {
            self.terminal_fonts = monospace_fonts(cx);
            self.terminal_fonts_loaded = true;
        }
        let mut fonts = self.terminal_fonts.clone();
        if self.all_fonts {
            fonts = cx.text_system().all_font_names();
        }
        for font in [
            TerminalSettings::DEFAULT.font_family.as_ref(),
            self.draft.terminal.font_family.as_ref(),
        ] {
            if !fonts.iter().any(|name| name == font) {
                fonts.push(font.into());
            }
        }
        fonts.sort();
        let options = [
            (
                "preset",
                vec![
                    ("treadle".into(), "Treadle Dark".into()),
                    ("custom".into(), "Custom".into()),
                ],
            ),
            (
                "font_family",
                fonts.into_iter().map(|font| (font.clone(), font)).collect(),
            ),
            (
                "colorfgbg",
                vec![("auto".into(), "Auto".into()), ("".into(), "Off".into())],
            ),
            (
                "cursor_style",
                ["auto", "block", "bar", "underline"]
                    .into_iter()
                    .zip(["Program default", "Block", "Bar", "Underline"])
                    .map(|(v, l)| (v.into(), l.into()))
                    .collect(),
            ),
            (
                "cursor_blink",
                ["auto", "true", "false"]
                    .into_iter()
                    .zip(["Program default", "On", "Off"])
                    .map(|(v, l)| (v.into(), l.into()))
                    .collect(),
            ),
        ];
        for (field, options) in options {
            let selected = value(&self.draft.terminal, field);
            let select = cx.new(|cx| {
                let mut entries: Vec<SelectItem<String>> = options
                    .into_iter()
                    .map(|(v, l)| {
                        let disabled = field == "preset" && v == "custom";
                        SelectItem::new(v, l)
                            .disabled(disabled)
                            .description(if disabled { "Edited colors" } else { "" })
                    })
                    .collect();
                if field == "font_family" {
                    entries.push(SelectItem::new(
                        "__all_fonts".into(),
                        if self.all_fonts {
                            "✓ All fonts"
                        } else {
                            "All fonts"
                        },
                    ));
                }
                if matches!(field, "font_family" | "preset") {
                    crate::picker::Combobox::state(
                        entries,
                        selected,
                        if field == "font_family" {
                            "Search fonts…"
                        } else {
                            "Search presets…"
                        },
                        field == "font_family",
                        window,
                        cx,
                    )
                } else {
                    SelectState::new(entries, cx)
                        .with_selected([selected])
                        .with_row_height(px(28.))
                }
            });
            cx.subscribe_in(&select, window, move |view, _, event, window, cx| {
                if let SelectEvent::Changed(values) = event
                    && let Some(value) = values.first()
                    && (field != "preset" || value != "custom")
                {
                    if field == "font_family" && value == "__all_fonts" {
                        view.all_fonts = !view.all_fonts;
                        view.rebuild_terminal_selects(window, cx);
                        if let Some(select) = view.terminal_selects.get(field) {
                            select.update(cx, |state, cx| state.open(window, cx));
                        }
                        return;
                    }
                    view.edit_terminal(field, value, window, cx);
                }
            })
            .detach();
            self.terminal_selects.insert(field.into(), select);
        }
    }

    fn edit_terminal(
        &mut self,
        field: &str,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let row = format!("terminal-{field}");
        match edit(&self.draft.terminal, field, text) {
            Ok(settings) => {
                let mut config = self.draft.clone();
                config.terminal = settings;
                self.sync_terminal(&config, window, cx);
                self.draft = config;
                self.commit(&row, cx);
            }
            Err(error) => {
                self.row_errors.insert(row, error);
                cx.notify();
            }
        }
    }

    pub(super) fn sync_terminal(
        &mut self,
        config: &Config,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for (field, input) in &self.terminal_inputs {
            if input.read(cx).value().as_str() == value(&self.draft.terminal, field) {
                input.update(cx, |input, cx| {
                    input.set_value(value(&config.terminal, field), window, cx)
                });
            }
        }
        if self.draft.terminal != config.terminal {
            let previous = std::mem::replace(&mut self.draft.terminal, config.terminal.clone());
            self.rebuild_terminal_selects(window, cx);
            self.draft.terminal = previous;
        }
    }

    pub(super) fn terminal_page(&self, cx: &mut Context<Self>) -> Div {
        let mut page = div().flex().flex_col();
        if self.terminal_palette {
            page = page.child(self.section("COLORS"));
            for (index, label) in ANSI.iter().enumerate() {
                let field = format!("ansi-{index}");
                page = page.child(self.terminal_input_row(
                    &field,
                    label,
                    &format!("ANSI color {index}"),
                ));
            }
            return page;
        }
        for section in Page::Terminal.sections() {
            page = page.child(self.section(section));
            if *section == "AGENT ENVIRONMENT" {
                let hint = self.draft.terminal.colorfgbg_value().unwrap_or("unset");
                page = page.child(
                    metadata(format!(
                        "Applies to new agents and shells. Current background hint: {hint}."
                    ))
                    .whitespace_normal()
                    .line_height(px(BODY_LINE_HEIGHT))
                    .when(!self.section_matches(section), |note| note.hidden()),
                );
            }
            for (field, _, label, about) in FIELDS.iter().filter(|row| row.1 == *section) {
                let id = format!("terminal-{field}");
                if *field == "palette" {
                    page = page.child(
                        self.setting_row(
                            &id,
                            label,
                            about,
                            Button::new("terminal-configure-palette")
                                .outline()
                                .label("Configure ›")
                                .size(gpui_cn::ButtonSize::Sm)
                                .h(px(ROW))
                                .accessibility_label("Configure ANSI colors")
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.terminal_palette = true;
                                    cx.notify();
                                })),
                        ),
                    );
                } else if matches!(*field, "colorterm" | "option_as_meta") {
                    let checked = if *field == "colorterm" {
                        !self.draft.terminal.colorterm.is_empty()
                    } else {
                        self.draft.terminal.option_as_meta
                    };
                    let field = field.to_string();
                    page = page.child(
                        self.setting_row(
                            &id,
                            label,
                            about,
                            Switch::new(SharedString::from(id.clone()))
                                .checked(checked)
                                .disabled(self.busy())
                                .accessibility_label(*label)
                                .on_change(cx.listener(move |view, checked, _, cx| {
                                    if field == "colorterm" {
                                        view.draft.terminal.colorterm =
                                            if *checked { "truecolor" } else { "" }.into();
                                    } else {
                                        view.draft.terminal.option_as_meta = *checked;
                                    }
                                    view.commit(&format!("terminal-{field}"), cx);
                                })),
                        ),
                    );
                } else if let Some(select) = self.terminal_selects.get(*field) {
                    page = page.child(self.setting_row(
                        &id,
                        label,
                        about,
                        settings_select(
                            match *field {
                                "preset" => "terminal-preset",
                                "font_family" => "terminal-font_family",
                                "cursor_style" => "terminal-cursor-style",
                                "cursor_blink" => "terminal-cursor-blink",
                                _ => "terminal-colorfgbg",
                            },
                            select,
                            label,
                            *label,
                            self.busy(),
                        ),
                    ));
                } else {
                    page = page.child(self.terminal_input_row(field, label, about));
                }
            }
        }
        page
    }

    fn terminal_input_row(&self, field: &str, label: &str, about: &str) -> Stateful<Div> {
        let id = format!("terminal-{field}");
        let input = &self.terminal_inputs[field];
        let color = color(&self.draft.terminal, field);
        if matches!(field, "font_size" | "line_height" | "scrollback_lines") {
            return self.setting_row_labelled(
                &id,
                label,
                about,
                number::field(field, input, label, self.busy()),
                Some(input),
            );
        }
        let control = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(SPACE_2))
            .when_some(color, |control, color| {
                control.child(
                    div()
                        .size(px(CONTROL))
                        .bg(rgb(color))
                        .border_1()
                        .border_color(rgb(MUTED))
                        .rounded(px(ROW_RADIUS)),
                )
            })
            .child(
                Input::new(input)
                    .accessibility_label(label.to_owned())
                    .disabled(self.busy())
                    .h(px(ROW))
                    .w(px(if field == "term" {
                        SETTINGS_SELECT_WIDTH
                    } else {
                        SETTINGS_NUMBER_WIDTH
                    })),
            );
        self.setting_row_labelled(&id, label, about, control, Some(input))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn colors_and_validation_and_individual_resets_keep_unrelated_settings() {
        let mut settings = TerminalSettings::default();
        settings.extra.insert("future".into(), true.into());
        settings = edit(&settings, "background", "#fafafa").unwrap();
        settings = edit(&settings, "font_size", "18").unwrap();
        settings = edit(&settings, "ansi-3", "#abcdef").unwrap();
        assert!(edit(&settings, "background", "red").is_err());
        assert!(edit(&settings, "term", "bad term").is_err());
        assert_eq!(
            edit(&settings, "scrollback_lines", "100001")
                .unwrap()
                .scrollback_lines,
            100_000
        );
        assert!(reset(&mut settings, "background"));
        assert_eq!(settings.background, TerminalSettings::DEFAULT.background);
        assert_eq!(settings.font_size, 18);
        assert_eq!(settings.ansi[3], 0xabcdef);
        assert!(reset(&mut settings, "ansi-3"));
        assert_eq!(settings.ansi, TerminalSettings::DEFAULT.ansi);
        assert_eq!(settings.extra["future"], true);
    }
}

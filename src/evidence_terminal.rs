use crate::evidence_types::Content;
use anyhow::Result;

pub const MAX_ROWS: usize = 300;
pub const MAX_COLS: u16 = 400;
pub const MAX_BYTES: usize = 256 * 1024;

pub fn terminal(
    terminal: &ghostty_vt::Terminal,
    name: String,
    lines: Option<usize>,
) -> Result<Content> {
    use ghostty_vt::{
        fmt::{Format, Formatter, FormatterOptions},
        selection::Selection,
        terminal::{Point, PointCoordinate},
    };
    let cols = terminal.cols()?.min(MAX_COLS);
    let mut visible = usize::from(terminal.rows()?);
    if lines.is_some() {
        let selection = Selection::new(
            terminal.grid_ref(Point::Active(PointCoordinate { x: 0, y: 0 }))?,
            terminal.grid_ref(Point::Active(PointCoordinate {
                x: terminal.cols()? - 1,
                y: visible as u32 - 1,
            }))?,
            false,
        );
        let mut bytes = Vec::new();
        Formatter::new(
            terminal,
            FormatterOptions::new()
                .with_format(Format::Plain)
                .with_trim(true)
                .with_unwrap(false)
                .with_selection(&selection),
        )?
        .format_to(&mut bytes)?;
        visible = String::from_utf8(bytes)?
            .trim_end_matches('\n')
            .split('\n')
            .count()
            .min(visible)
            .max(1);
    }
    let history = if lines.is_some() {
        terminal.scrollback_rows()?
    } else {
        0
    };
    let total = visible + history;
    let count = lines.unwrap_or(visible).clamp(1, MAX_ROWS).min(total);
    let mut plain = Vec::new();
    let mut vt = Vec::new();
    for row in total - count..total {
        let point = |x| {
            if row < history {
                Point::History(PointCoordinate { x, y: row as u32 })
            } else {
                Point::Active(PointCoordinate {
                    x,
                    y: (row - history) as u32,
                })
            }
        };
        let selection = Selection::new(
            terminal.grid_ref(point(0))?,
            terminal.grid_ref(point(cols - 1))?,
            false,
        );
        let format = |kind| -> Result<String> {
            let trim = matches!(kind, Format::Plain);
            let mut bytes = Vec::new();
            Formatter::new(
                terminal,
                FormatterOptions::new()
                    .with_format(kind)
                    .with_trim(trim)
                    .with_unwrap(false)
                    .with_style(true)
                    .with_selection(&selection),
            )?
            .format_to(&mut bytes)?;
            Ok(String::from_utf8(bytes)?)
        };
        plain.push(format(Format::Plain)?);
        vt.push(format!("\x1b[0m{}\x1b[0m", format(Format::Vt)?));
    }
    let mut prefix = String::new();
    for (i, c) in terminal.color_palette()?.0.iter().enumerate() {
        prefix.push_str(&format!(
            "\x1b]4;{i};#{:02x}{:02x}{:02x}\x1b\\",
            c.r, c.g, c.b
        ));
    }
    for (command, color) in [(10, terminal.fg_color()?), (11, terminal.bg_color()?)] {
        if let Some(c) = color {
            prefix.push_str(&format!(
                "\x1b]{command};#{:02x}{:02x}{:02x}\x1b\\",
                c.r, c.g, c.b
            ));
        }
    }
    while plain.iter().map(String::len).sum::<usize>()
        + vt.iter().map(String::len).sum::<usize>()
        + plain.len() * 3
        + prefix.len()
        > MAX_BYTES
    {
        plain.remove(0);
        vt.remove(0);
    }
    Ok(Content::Terminal {
        terminal: name,
        rows: plain.len() as u16,
        cols,
        vt: format!("{prefix}{}", vt.join("\r\n")),
        plain: plain.join("\n"),
    })
}

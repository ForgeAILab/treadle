use anyhow::{Result, ensure};
use std::io::Write;

pub(super) fn inline(output: &mut impl Write, encoded: &str) -> Result<()> {
    ensure!(
        !encoded.is_empty()
            && encoded
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b)),
        "invalid screenshot image encoding"
    );
    let chunks = encoded.as_bytes().chunks(4096);
    let count = chunks.len();
    let (cols, rows) = crossterm::terminal::size().unwrap_or((80, 24));
    let mut columns = cols.saturating_sub(1).max(1);
    // Constrain only columns so Kitty preserves aspect ratio. IHDR gives an
    // approximate height fit using the terminal's usual 1:2 cell proportions.
    use base64::Engine as _;
    if let Some(header) = encoded
        .get(..32)
        .and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok())
    {
        if header.starts_with(b"\x89PNG\r\n\x1a\n") && header.len() == 24 {
            let width = u32::from_be_bytes(header[16..20].try_into()?);
            let height = u32::from_be_bytes(header[20..24].try_into()?);
            if height > 0 {
                let fitted = u64::from(rows.saturating_sub(4).max(1)) * 2 * u64::from(width)
                    / u64::from(height);
                columns = columns.min(fitted.clamp(1, u64::from(u16::MAX)) as u16);
            }
        }
    }
    for (index, chunk) in chunks.enumerate() {
        let more = u8::from(index + 1 < count);
        if index == 0 {
            write!(output, "\x1b_Ga=T,f=100,t=d,q=2,c={columns},m={more};")?;
        } else {
            write!(output, "\x1b_Gm={more};")?;
        }
        output.write_all(chunk)?;
        output.write_all(b"\x1b\\")?;
    }
    output.write_all(b"\r\n")?;
    output.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn chunks_are_bounded_and_only_the_first_has_transmission_metadata() {
        let encoded = "AAAA".repeat(2200);
        let mut bytes = Vec::new();
        super::inline(&mut bytes, &encoded).unwrap();
        let result = String::from_utf8(bytes).unwrap();
        assert_eq!(result.matches("a=T").count(), 1);
        assert_eq!(result.matches("m=1;").count(), 2);
        assert_eq!(result.matches("m=0;").count(), 1);
        assert!(result.ends_with("\x1b\\\r\n"));
        assert!(super::inline(&mut Vec::new(), "bad\x1bdata").is_err());
    }

    #[test]
    fn inline_png_round_trips_into_the_terminal_image_model() {
        let mut bytes = Vec::new();
        super::inline(&mut bytes, "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==").unwrap();
        let mut terminal = crate::terminal_screen::new(24, 80, 100);
        terminal.resize(80, 24, 8, 16).unwrap();
        for chunk in bytes.chunks(7) {
            terminal.vt_write(chunk);
        }
        let placements = crate::terminal_images::placements(&terminal).unwrap();
        assert_eq!(placements.len(), 1);
        assert_eq!(placements[0].width, 1);
        assert_eq!(placements[0].height, 1);
    }
}

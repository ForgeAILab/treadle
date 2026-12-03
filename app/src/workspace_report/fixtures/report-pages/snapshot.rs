use ghostty_vt::{Terminal, TerminalOptions};
fn main() {
    let path = std::env::args().nth(1).unwrap();
    let text = std::env::args().nth(2).unwrap().replace('\n', "\r\n");
    let (cols, rows) = (100u16, 24u16);
    let mut terminal = Terminal::new(TerminalOptions {
        rows,
        cols,
        max_scrollback: 3 * 1024 * 1024,
    })
    .unwrap();
    terminal.vt_write(text.as_bytes());
    let mut model = Vec::new();
    ghostty_vt::snapshot::encode_to(&terminal, &mut model).unwrap();
    let mut data = b"TREADLE2".to_vec();
    data.extend(cols.to_le_bytes());
    data.extend(rows.to_le_bytes());
    data.extend((text.len() as u32).to_le_bytes());
    data.extend(0u32.to_le_bytes());
    data.extend(text.as_bytes());
    data.extend((model.len() as u32).to_le_bytes());
    data.extend(model);
    data.extend(b"[]");
    let path = std::path::Path::new(&path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, data).unwrap();
}

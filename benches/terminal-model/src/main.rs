use std::hint::black_box;

const BYTES: usize = 50_000_000;
const CHUNK: usize = 16 * 1024;

fn cpu() -> f64 {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    assert_eq!(
        unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut time) },
        0
    );
    time.tv_sec as f64 + time.tv_nsec as f64 / 1e9
}

fn output() -> Vec<u8> {
    let mut bytes = Vec::with_capacity(BYTES);
    let mut i = 0;
    while bytes.len() < BYTES {
        bytes.extend_from_slice(format!(
            "   Compiling crate_{i} v0.1.0\r\n\x1b[1;32m    Finished\x1b[0m target {i} (日本語 / café / 🦀)\r\n\
             src/module.rs:42:7: \x1b[33mwarning\x1b[0m: unused variable\r\n\
             \tlet result = build(input);\r\n\
             \x1b]2;build {i}\x1b\\\r\x1b[2KBuilding [{i}/9000] 62%\r\x1b[2K\
             test suite::{i} ... \x1b[32mok\x1b[0m\r\n"
        ).as_bytes());
        i += 1;
    }
    bytes.truncate(BYTES);
    bytes
}

fn baseline(bytes: &[u8]) -> f64 {
    // The previous daemon parser disabled live scrollback.
    let mut terminal = vt100::Parser::new(40, 120, 0);
    let start = cpu();
    for chunk in bytes.chunks(CHUNK) {
        terminal.process(black_box(chunk));
    }
    let elapsed = cpu() - start;
    black_box(terminal.screen().contents());
    elapsed
}

fn ghostty(bytes: &[u8]) -> f64 {
    // Match the daemon's retained history, rather than disabling it for speed.
    let mut terminal = ghostty_vt::Terminal::new(ghostty_vt::TerminalOptions {
        rows: 40,
        cols: 120,
        max_scrollback: 3 * 1024 * 1024,
    })
    .unwrap();
    terminal.set_scrollback_max_lines(Some(10_000)).unwrap();
    terminal.set_continuation_max_bytes(1024 * 1024).unwrap();
    let start = cpu();
    for chunk in bytes.chunks(CHUNK) {
        terminal.vt_write(black_box(chunk));
        terminal.events().for_each(drop);
    }
    let elapsed = cpu() - start;
    black_box(terminal.cursor_x().unwrap());
    elapsed
}

fn main() {
    let bytes = output();
    let mut old = Vec::new();
    let mut new = Vec::new();
    for round in 0..7 {
        let (v, g) = if round % 2 == 0 {
            let v = baseline(&bytes);
            (v, ghostty(&bytes))
        } else {
            let g = ghostty(&bytes);
            (baseline(&bytes), g)
        };
        println!("round {}: vt100={v:.6}s ghostty={g:.6}s CPU", round + 1);
        old.push(v);
        new.push(g);
    }
    old.sort_by(f64::total_cmp);
    new.sort_by(f64::total_cmp);
    println!(
        "50 MB, 16 KiB writes, 120x40, median of 7: vt100={:.6}s ghostty={:.6}s CPU, {:.2}x faster",
        old[3],
        new[3],
        old[3] / new[3]
    );
    assert!(new[3] <= old[3], "Ghostty parsing regressed against vt100");
}

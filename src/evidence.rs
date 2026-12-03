use anyhow::{Context, Result, ensure};
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[path = "evidence_terminal.rs"]
mod capture;
#[cfg(test)]
use capture::MAX_BYTES;
pub use capture::{MAX_ROWS, terminal};
pub const MAX_CAPTURES: usize = 50;
pub use crate::evidence_types::{Content, Evidence};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Request {
    pub terminal: Option<String>,
    pub image: Option<String>,
    pub label: Option<String>,
    pub lines: Option<usize>,
    pub step: Option<String>,
}

#[derive(clap::Args)]
pub struct Args {
    #[arg(required_unless_present = "image", conflicts_with = "image")]
    terminal: Option<String>,
    /// Attach a PNG from a fixture launch.
    #[arg(long, conflicts_with = "lines")]
    image: Option<PathBuf>,
    #[arg(long)]
    label: Option<String>,
    #[arg(long)]
    task: Option<String>,
    /// Last n rows, including scrollback (at most 300).
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..=300))]
    lines: Option<u16>,
}

pub fn task(flag: Option<String>) -> Result<String> {
    flag.or_else(|| std::env::var("TREADLE_TASK").ok())
        .or_else(|| {
            crate::client::task_dir(&std::env::current_dir().ok()?)
                .and_then(|dot| crate::client::marker(&dot).ok())
                .map(|m| m.task_id)
        })
        .context("pass --task <id> or run inside a task")
}

pub fn terminal_request(value: &str, step: Option<String>) -> Request {
    let (terminal, label) = value
        .split_once('=')
        .map_or((value, None), |(t, l)| (t, Some(l.into())));
    Request {
        terminal: Some(terminal.into()),
        label,
        step,
        ..Default::default()
    }
}

pub fn image_request(path: &Path) -> Result<Request> {
    let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
    validate_png(&bytes)?;
    Ok(Request {
        image: Some(base64::engine::general_purpose::STANDARD.encode(bytes)),
        ..Default::default()
    })
}

fn validate_png(bytes: &[u8]) -> Result<()> {
    ensure!(
        bytes.len() >= 24
            && bytes.starts_with(b"\x89PNG\r\n\x1a\n")
            && bytes[12..16] == *b"IHDR"
            && u32::from_be_bytes(bytes[16..20].try_into()?) > 0
            && u32::from_be_bytes(bytes[20..24].try_into()?) > 0,
        "image must be a PNG with nonzero dimensions"
    );
    Ok(())
}

pub async fn run(args: Args) -> Result<()> {
    let task = task(args.task)?;
    let mut request = if let Some(path) = args.image {
        image_request(&path)?
    } else {
        Request {
            terminal: args.terminal,
            ..Default::default()
        }
    };
    request.label = args.label;
    request.lines = args.lines.map(usize::from);
    let capture: Evidence = crate::client::Client::discover()?
        .post(
            &format!("/api/tasks/{task}/evidence"),
            serde_json::to_value(request)?,
        )
        .await?;
    println!("{}", capture.id);
    Ok(())
}

pub async fn print(client: &crate::client::Client, task: &str) -> Result<()> {
    use std::io::IsTerminal;
    let entries: Vec<Evidence> = client.get(&format!("/api/tasks/{task}/evidence")).await?;
    // OSC palette/default-colour changes affect the caller's whole terminal.
    let osc = regex::Regex::new(r"\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)")?;
    for capture in entries {
        println!(
            "\n{} · {} · step {} · {}",
            capture.id,
            capture.label.as_deref().unwrap_or("Evidence"),
            capture.step.as_deref().unwrap_or("none"),
            capture.at
        );
        match capture.content {
            Content::Terminal { vt, plain, .. } => {
                if std::io::stdout().is_terminal() {
                    println!("{}\x1b[0m", osc.replace_all(&vt, ""));
                } else {
                    println!("{plain}");
                }
            }
            Content::Image { path } => println!("{}", path.display()),
        }
    }
    Ok(())
}

fn directory(dot: &Path, task: &str) -> Result<PathBuf> {
    ensure!(
        !task.is_empty()
            && task
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c)),
        "invalid evidence task id"
    );
    Ok(dot.join("evidence").join(task))
}

pub fn list(dot: &Path, task: &str) -> Result<Vec<Evidence>> {
    let file = directory(dot, task)?.join("index.json");
    match std::fs::read(file) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.into()),
    }
}

pub fn store(dot: &Path, mut evidence: Evidence, image: Option<&[u8]>) -> Result<Evidence> {
    let dir = directory(dot, &evidence.task)?;
    std::fs::create_dir_all(&dir)?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(".lock"))?;
    lock.lock()?;
    let mut entries = list(dot, &evidence.task)?;
    if let Some(bytes) = image {
        validate_png(bytes)?;
        let path = dir.join(format!("{}.png", evidence.id));
        std::fs::write(&path, bytes)?;
        evidence.content = Content::Image { path };
    }
    entries.push(evidence.clone());
    let removed: Vec<_> = entries
        .drain(..entries.len().saturating_sub(MAX_CAPTURES))
        .collect();
    let temp = dir.join("index.tmp");
    std::fs::write(&temp, serde_json::to_vec(&entries)?)?;
    std::fs::rename(temp, dir.join("index.json"))?;
    for entry in removed {
        if let Content::Image { path } = entry.content {
            let _ = std::fs::remove_file(path);
        }
    }
    Ok(evidence)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_are_copied_and_oldest_files_are_removed() {
        let dir = std::env::temp_dir().join(format!(
            "treadle-image-evidence-{}",
            crate::sessions::uuid().unwrap()
        ));
        let png = include_bytes!("../app/assets/icon/treadle-256.png");
        assert!(validate_png(b"\x89PNG\r\n\x1a\ntruncated").is_err());
        for n in 0..51 {
            store(
                &dir,
                Evidence {
                    id: n.to_string(),
                    task: "t1".into(),
                    step: None,
                    label: None,
                    at: n,
                    content: Content::Image {
                        path: PathBuf::new(),
                    },
                },
                Some(png),
            )
            .unwrap();
        }
        assert!(!dir.join("evidence/t1/0.png").exists());
        let entries = list(&dir, "t1").unwrap();
        let Content::Image { path } = &entries[0].content else {
            panic!()
        };
        assert_eq!(std::fs::read(path).unwrap(), png);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn capture_preserves_styles_and_selects_the_history_tail() {
        let mut term = crate::terminal_screen::new(2, 20, 100);
        term.vt_write(b"old\r\n\x1b[1;31mred\x1b[0m\r\n\x1b[7minverse\x1b[0m");
        let Content::Terminal {
            plain,
            vt,
            rows,
            cols,
            ..
        } = terminal(&term, "t1".into(), Some(3)).unwrap()
        else {
            panic!()
        };
        assert_eq!(plain, "old\nred\ninverse");
        assert_eq!((rows, cols), (3, 20));
        assert!(vt.contains('\x1b'));
        let mut restored = crate::terminal_screen::new(rows, cols, 0);
        restored.vt_write(vt.as_bytes());
        assert_eq!(crate::terminal_screen::text(&restored), plain);
        let Content::Terminal { plain, .. } = terminal(&term, "t1".into(), None).unwrap() else {
            panic!()
        };
        assert_eq!(plain, "red\ninverse");
    }

    #[test]
    fn byte_limit_drops_old_rows_with_dense_styles() {
        let mut term = crate::terminal_screen::new(100, 400, 0);
        for row in 0..100 {
            let mut bytes = format!("\x1b[{};1H", row + 1);
            for col in 0..400 {
                bytes.push_str(&format!(
                    "\x1b[38;2;{};{};{}mX",
                    row,
                    col % 256,
                    (row + col) % 256
                ));
            }
            term.vt_write(bytes.as_bytes());
        }
        let Content::Terminal {
            rows, vt, plain, ..
        } = terminal(&term, "t1".into(), None).unwrap()
        else {
            panic!()
        };
        assert!(rows > 0 && rows < 100);
        assert!(vt.len() + plain.len() <= MAX_BYTES);
    }

    #[test]
    fn geometry_and_byte_limits_are_bounded() {
        let mut term = crate::terminal_screen::new(310, 410, 0);
        for row in 0..310 {
            term.vt_write(format!("\x1b[{};1H{}", row + 1, "x".repeat(410)).as_bytes());
        }
        let Content::Terminal {
            rows,
            cols,
            vt,
            plain,
            ..
        } = terminal(&term, "t1".into(), Some(500)).unwrap()
        else {
            panic!()
        };
        assert!(rows <= 300);
        assert_eq!(cols, 400);
        assert!(plain.lines().all(|line| line.len() <= 400));
        assert!(vt.len() + plain.len() <= MAX_BYTES);
    }

    #[test]
    fn storage_keeps_fifty_in_order_and_rejects_path_traversal() {
        let dir = std::env::temp_dir().join(format!(
            "treadle-evidence-{}",
            crate::sessions::uuid().unwrap()
        ));
        for n in 0..52 {
            store(
                &dir,
                Evidence {
                    id: n.to_string(),
                    task: "t1".into(),
                    step: Some("2".into()),
                    label: Some("check".into()),
                    at: n,
                    content: Content::Terminal {
                        terminal: "t1".into(),
                        rows: 1,
                        cols: 10,
                        vt: "ok".into(),
                        plain: "ok".into(),
                    },
                },
                None,
            )
            .unwrap();
        }
        let entries = list(&dir, "t1").unwrap();
        assert_eq!(entries.len(), 50);
        assert_eq!(entries[0].id, "2");
        assert_eq!(entries[49].step.as_deref(), Some("2"));
        assert!(list(&dir, "../escape").is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

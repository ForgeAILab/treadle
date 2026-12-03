mod cli;
pub mod model;
pub mod recall;
mod storage;
pub use cli::{Command, run};
pub use storage::Store;

pub fn tracking(common: &std::path::Path, enabled: bool) -> anyhow::Result<()> {
    let info = common.join("info");
    std::fs::create_dir_all(&info)?;
    let path = info.join("exclude");
    let current = std::fs::read_to_string(&path).unwrap_or_default();
    let mut out = String::new();
    let mut managed = false;
    for line in current.lines() {
        if line == "# treadle memory start" {
            managed = true;
            continue;
        }
        if line == "# treadle memory end" {
            managed = false;
            continue;
        }
        if !managed && line.trim() != ".treadle/" {
            out.push_str(line);
            out.push('\n');
        }
    }
    out.push_str("# treadle memory start\n.treadle/\n");
    if enabled {
        out.push_str(
            "!.treadle/\n.treadle/*\n!.treadle/memory/\n.treadle/memory/*\n!.treadle/memory/*.md\n",
        );
    }
    out.push_str("# treadle memory end\n");
    if out != current {
        std::fs::write(path, out)?;
    }
    Ok(())
}

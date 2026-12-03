use super::runtime;
use anyhow::{Context, Result, ensure};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::PathBuf;

pub const SHELL_DISK_BYTES: u64 = 100 * 1024 * 1024;
const HEADER: u64 = 24;
const MAX_RAW: u64 = 128 * 1024 * 1024;

/// An append-only sequence of independent zstd records. The index stays on disk;
/// trimming copies compressed records and never expands the whole shell history.
pub struct Disk {
    path: PathBuf,
    bytes: u64,
    lines: usize,
    cap: u64,
}

impl Disk {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            bytes: 0,
            lines: 0,
            cap: SHELL_DISK_BYTES,
        }
    }
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
    pub fn lines(&self) -> usize {
        self.lines
    }

    fn open(&self) -> Result<File> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&self.path)?;
        ensure!(
            file.metadata()?.uid() == unsafe { libc::geteuid() }
                && file.metadata()?.mode() & 0o077 == 0,
            "shell history is not owned and private"
        );
        Ok(file)
    }

    pub fn append(&mut self, vt: &[u8], text: &str, lines: usize) -> Result<()> {
        let mut raw = Vec::with_capacity(16 + vt.len() + text.len());
        raw.extend_from_slice(&(vt.len() as u64).to_be_bytes());
        raw.extend_from_slice(&(text.len() as u64).to_be_bytes());
        raw.extend_from_slice(vt);
        raw.extend_from_slice(text.as_bytes());
        ensure!(
            raw.len() as u64 <= MAX_RAW,
            "shell history record too large"
        );
        let compressed = zstd::stream::encode_all(&raw[..], 3)?;
        let length = HEADER + compressed.len() as u64;
        if length > self.cap {
            return Err(anyhow::anyhow!(
                "compressed shell history record exceeds its disk cap"
            ));
        }
        let mut header = Vec::with_capacity(HEADER as usize);
        for n in [compressed.len() as u64, raw.len() as u64, lines as u64] {
            header.extend_from_slice(&n.to_be_bytes());
        }
        let mut removed_lines = 0;
        let mut cut = 0;
        if self.bytes + length > self.cap {
            let mut old = self.open()?;
            while self.bytes - cut + length > self.cap {
                let record =
                    record_header(&mut old)?.context("short shell history while trimming")?;
                cut += HEADER + record.0;
                removed_lines += record.2;
                old.seek(SeekFrom::Start(cut))?;
            }
            runtime::private_write(
                self.path.parent().context("history directory")?,
                self.path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .context("history name")?,
                |file| {
                    std::io::copy(&mut old, file)?;
                    file.write_all(&header)?;
                    file.write_all(&compressed)?;
                    Ok(())
                },
            )?;
        } else {
            let mut file = OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(&self.path)?;
            ensure!(
                file.metadata()?.uid() == unsafe { libc::geteuid() }
                    && file.metadata()?.mode() & 0o077 == 0
                    && file.metadata()?.len() == self.bytes,
                "shell history file changed"
            );
            file.write_all(&header)?;
            file.write_all(&compressed)?;
        }
        self.bytes = self.bytes - cut + length;
        self.lines = self.lines - removed_lines + lines;
        Ok(())
    }

    pub fn text(&self, before: usize, count: usize) -> Result<Vec<String>> {
        if self.bytes == 0 || count == 0 {
            return Ok(Vec::new());
        }
        read_text(self.open()?, self.lines, before, count)
    }

    pub fn saved_text(path: PathBuf, before: usize, count: usize) -> Result<Vec<String>> {
        let mut disk = Self::new(path);
        if !disk.path.exists() {
            return Ok(Vec::new());
        }
        let mut file = disk.open()?;
        disk.bytes = file.metadata()?.len();
        ensure!(
            disk.bytes <= SHELL_DISK_BYTES,
            "shell history exceeds disk cap"
        );
        let mut offset = 0;
        while let Some((compressed, _, lines)) = record_header(&mut file)? {
            offset += HEADER + compressed;
            ensure!(offset <= disk.bytes, "truncated shell history record");
            disk.lines = disk
                .lines
                .checked_add(lines)
                .context("shell history line overflow")?;
            file.seek(SeekFrom::Start(offset))?;
        }
        disk.text(before, count)
    }
}

fn record_header(file: &mut File) -> Result<Option<(u64, u64, usize)>> {
    let mut header = [0; HEADER as usize];
    let read = file.read(&mut header[..1])?;
    if read == 0 {
        return Ok(None);
    }
    file.read_exact(&mut header[1..])?;
    let number = |offset| u64::from_be_bytes(header[offset..offset + 8].try_into().unwrap());
    let (compressed, raw, lines) = (number(0), number(8), number(16));
    ensure!(
        compressed > 0 && compressed <= SHELL_DISK_BYTES && raw >= 16 && raw <= MAX_RAW,
        "invalid shell history record lengths"
    );
    Ok(Some((compressed, raw, usize::try_from(lines)?)))
}

fn read_text(mut file: File, total: usize, before: usize, count: usize) -> Result<Vec<String>> {
    let end = total.saturating_sub(before);
    let start = end.saturating_sub(count);
    let mut position = 0;
    let mut result = Vec::new();
    while position < end {
        let Some((compressed, raw, lines)) = record_header(&mut file)? else {
            break;
        };
        if position + lines <= start {
            file.seek(SeekFrom::Current(compressed as i64))?;
        } else {
            let mut decoder = zstd::stream::read::Decoder::new((&mut file).take(compressed))?;
            let mut bytes = Vec::new();
            (&mut decoder).take(raw + 1).read_to_end(&mut bytes)?;
            ensure!(
                bytes.len() as u64 == raw,
                "shell history expanded length mismatch"
            );
            let vt = u64::from_be_bytes(bytes[..8].try_into().unwrap()) as usize;
            let text = u64::from_be_bytes(bytes[8..16].try_into().unwrap()) as usize;
            ensure!(
                16usize.checked_add(vt).and_then(|n| n.checked_add(text)) == Some(bytes.len()),
                "invalid shell history payload"
            );
            let text = std::str::from_utf8(&bytes[16 + vt..])?;
            ensure!(
                text.lines().count() == lines,
                "shell history line count mismatch"
            );
            result.extend(
                text.lines()
                    .skip(start.saturating_sub(position))
                    .take((end - position).min(lines) - start.saturating_sub(position))
                    .map(|s| s.trim_end().to_owned()),
            );
        }
        position += lines;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compressed_history_caps_oldest_records_and_pages_without_an_in_memory_index() {
        let directory =
            PathBuf::from("/tmp").join(format!("thd-{}", runtime::new_id().unwrap().as_str()));
        runtime::private_directory(&directory).unwrap();
        let path = directory.join("history.zst");
        let mut disk = Disk::new(path.clone());
        disk.cap = 1024;
        for n in 0..100 {
            disk.append(
                format!("\x1b[31mrow-{n}\x1b[0m").as_bytes(),
                &format!("row-{n}"),
                1,
            )
            .unwrap();
        }
        assert!(disk.bytes() <= 1024);
        assert_eq!(std::fs::metadata(&path).unwrap().len(), disk.bytes());
        assert_eq!(disk.text(0, 3).unwrap(), ["row-97", "row-98", "row-99"]);
        assert_eq!(disk.text(3, 2).unwrap(), ["row-95", "row-96"]);
        assert!(!disk.text(0, 1000).unwrap().contains(&"row-0".into()));
        assert_eq!(Disk::saved_text(path, 3, 2).unwrap(), ["row-95", "row-96"]);
        std::fs::remove_dir_all(directory).unwrap();
    }
}

use std::{
    fs,
    io::{self, Read},
    path::Path,
    time::SystemTime,
};

pub const MAX_TEXT_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum Content {
    Text(String),
    Image,
    Unavailable(&'static str),
    Missing(&'static str),
}

pub fn from_bytes(path: &Path, bytes: Vec<u8>) -> Content {
    if crate::image_viewer::format(path).is_some() {
        return Content::Image;
    }
    if bytes.len() as u64 > MAX_TEXT_BYTES {
        return Content::Unavailable("File exceeds 2 MB");
    }
    if bytes.contains(&0) {
        return Content::Unavailable("Binary file");
    }
    String::from_utf8(bytes)
        .map(Content::Text)
        .unwrap_or(Content::Unavailable("Binary file"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub size: u64,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
}

pub fn stamp(path: &Path) -> io::Result<Stamp> {
    let metadata = fs::metadata(path)?;
    if !metadata.is_file() {
        return Err(io::Error::other("Not a regular file"));
    }
    Ok(Stamp {
        size: metadata.len(),
        modified: metadata.modified().ok(),
        created: metadata.created().ok(),
    })
}

pub fn load(path: &Path) -> io::Result<(Stamp, Content)> {
    let metadata = stamp(path)?;
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp"
    ) {
        return Ok((metadata, Content::Image));
    }
    if metadata.size > MAX_TEXT_BYTES {
        return Ok((metadata, Content::Unavailable("File exceeds 2 MB")));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_TEXT_BYTES + 1)
        .read_to_end(&mut bytes)?;
    let content = if bytes.len() as u64 > MAX_TEXT_BYTES {
        Content::Unavailable("File exceeds 2 MB")
    } else if bytes.contains(&0) {
        Content::Unavailable("Binary file")
    } else {
        match String::from_utf8(bytes) {
            Ok(text) => Content::Text(text),
            Err(_) => Content::Unavailable("Binary file"),
        }
    };
    Ok((metadata, content))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn classifies_text_binary_images_and_large_files_without_reading_large_contents() {
        let root = std::env::temp_dir().join(format!("treadle-file-data-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        for (name, bytes, expected) in [
            (
                "source.rs",
                b"fn main() {}".as_slice(),
                Content::Text("fn main() {}".into()),
            ),
            (
                "zero",
                b"a\0b".as_slice(),
                Content::Unavailable("Binary file"),
            ),
            (
                "invalid",
                b"\xff".as_slice(),
                Content::Unavailable("Binary file"),
            ),
            ("photo.png", b"\x89PNG".as_slice(), Content::Image),
            ("drawing.svg", b"<svg/>".as_slice(), Content::Image),
        ] {
            let path = root.join(name);
            fs::write(&path, bytes).unwrap();
            assert_eq!(load(&path).unwrap().1, expected);
        }
        let path = root.join("large.txt");
        fs::File::create(&path)
            .unwrap()
            .set_len(MAX_TEXT_BYTES + 1)
            .unwrap();
        assert_eq!(
            load(&path).unwrap().1,
            Content::Unavailable("File exceeds 2 MB")
        );
        let before = stamp(&path).unwrap();
        fs::write(&path, "updated").unwrap();
        assert_ne!(before, stamp(&path).unwrap());
        fs::remove_dir_all(root).unwrap();
    }
}

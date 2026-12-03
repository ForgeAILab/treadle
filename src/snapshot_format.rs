//! The terminal snapshot envelope shared by the daemon and cold preview reader.

use anyhow::{Result, ensure};

// Format 0 is ghostty-vt 0.8.0. Bump only when the native model format changes:
// older PTY hosts reject nonzero tags in the TREADLE2 header.
pub const MODEL_FORMAT: u32 = 0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub cols: u16,
    pub rows: u16,
    pub screen: Vec<u8>,
    pub model: Option<Vec<u8>>,
    pub model_error: Option<String>,
    pub history: Vec<String>,
}

impl Snapshot {
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() >= 24 && &bytes[..8] == b"TREADLE2",
            "invalid terminal snapshot"
        );
        let cols = u16::from_le_bytes(bytes[8..10].try_into()?);
        let rows = u16::from_le_bytes(bytes[10..12].try_into()?);
        let screen = u32::from_le_bytes(bytes[12..16].try_into()?) as usize;
        let model_format = u32::from_le_bytes(bytes[16..20].try_into()?);
        ensure!(
            cols > 0
                && rows > 0
                && cols <= 4096
                && rows <= 4096
                && screen <= 4 * 1024 * 1024
                && bytes.len() >= 24 + screen,
            "invalid terminal snapshot lengths"
        );
        let native = &bytes[20 + screen..];
        let length = u32::from_le_bytes(native[..4].try_into()?) as usize;
        ensure!(
            length > 0 && length <= 64 * 1024 * 1024 && native.len() >= 4 + length,
            "invalid native snapshot length"
        );
        let history = &native[4 + length..];
        ensure!(history.len() <= 4 * 1024 * 1024, "invalid history length");
        let model = &native[4..4 + length];
        let model_error = if model_format != MODEL_FORMAT {
            Some(format!(
                "native model format {model_format} differs from supported format {MODEL_FORMAT}"
            ))
        } else {
            ghostty_vt::snapshot::Decoder::from_slice(model)
                .decode()
                .err()
                .map(|error| format!("native model decode failed: {error}"))
        };
        Ok(Self {
            cols,
            rows,
            screen: bytes[20..20 + screen].to_vec(),
            model: model_error.is_none().then(|| model.to_vec()),
            model_error,
            history: serde_json::from_slice(history)?,
        })
    }
}

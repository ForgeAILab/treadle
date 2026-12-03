use super::wire::*;
use serde::{Serialize, de::DeserializeOwned};
use std::io;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const CONTROL: u8 = 1;
const INPUT: u8 = 2;
const OUTPUT: u8 = 3;
const CHECKPOINT: u8 = 4;

fn invalid(error: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

struct BoundedJson {
    bytes: Vec<u8>,
    limit: usize,
}

impl io::Write for BoundedJson {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit.saturating_sub(self.bytes.len()) {
            return Err(invalid("host protocol JSON exceeds frame limit"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn json(value: &impl Serialize, limit: usize) -> io::Result<Vec<u8>> {
    let mut writer = BoundedJson {
        bytes: Vec::new(),
        limit,
    };
    serde_json::to_writer(&mut writer, value).map_err(invalid)?;
    Ok(writer.bytes)
}

fn byte_frame(tag: u8, header: &impl Serialize, bytes: &[u8]) -> io::Result<Vec<u8>> {
    let header = json(header, MAX_BYTE_HEADER_BYTES)?;
    let length = 1usize
        .checked_add(4)
        .and_then(|n| n.checked_add(header.len()))
        .and_then(|n| n.checked_add(bytes.len()))
        .filter(|&n| n <= MAX_FRAME_BYTES)
        .ok_or_else(|| invalid("host byte frame exceeds limit"))?;
    let mut result = Vec::with_capacity(length + 4);
    result.extend_from_slice(&(length as u32).to_be_bytes());
    result.push(tag);
    result.extend_from_slice(&(header.len() as u32).to_be_bytes());
    result.extend(header);
    result.extend_from_slice(bytes);
    Ok(result)
}

pub fn encode(frame: &Frame) -> io::Result<Vec<u8>> {
    match frame {
        Frame::Control(control) => {
            control.validate().map_err(invalid)?;
            let data = json(control, MAX_FRAME_BYTES - 1)?;
            let mut result = Vec::with_capacity(data.len() + 5);
            result.extend_from_slice(&((data.len() + 1) as u32).to_be_bytes());
            result.push(CONTROL);
            result.extend(data);
            Ok(result)
        }
        Frame::Input(header, bytes) => byte_frame(INPUT, header, bytes),
        Frame::Output(header, bytes) => byte_frame(OUTPUT, header, bytes),
        Frame::Checkpoint(header, bytes) => byte_frame(CHECKPOINT, header, bytes),
    }
}

fn decode_bytes<T: DeserializeOwned>(data: &[u8]) -> io::Result<(T, Vec<u8>)> {
    let prefix = data
        .get(..4)
        .ok_or_else(|| invalid("missing host byte header length"))?;
    let length = u32::from_be_bytes(prefix.try_into().unwrap()) as usize;
    if length == 0 || length > MAX_BYTE_HEADER_BYTES {
        return Err(invalid("invalid host byte header length"));
    }
    let end = 4 + length;
    let header = data
        .get(4..end)
        .ok_or_else(|| invalid("truncated host byte header"))?;
    Ok((
        serde_json::from_slice(header).map_err(invalid)?,
        data[end..].to_vec(),
    ))
}

pub async fn read<R: AsyncRead + Unpin>(reader: &mut R) -> io::Result<Option<Frame>> {
    let mut prefix = [0; 4];
    if reader.read(&mut prefix[..1]).await? == 0 {
        return Ok(None);
    }
    reader.read_exact(&mut prefix[1..]).await?;
    let length = u32::from_be_bytes(prefix) as usize;
    if length == 0 || length > MAX_FRAME_BYTES {
        return Err(invalid("invalid host frame length"));
    }
    let mut payload = vec![0; length];
    reader.read_exact(&mut payload).await?;
    let data = &payload[1..];
    let frame = match payload[0] {
        CONTROL => {
            let control: Control = serde_json::from_slice(data).map_err(invalid)?;
            control.validate().map_err(invalid)?;
            Frame::Control(control)
        }
        INPUT => {
            let (header, bytes) = decode_bytes(data)?;
            Frame::Input(header, bytes)
        }
        OUTPUT => {
            let (header, bytes) = decode_bytes(data)?;
            Frame::Output(header, bytes)
        }
        CHECKPOINT => {
            let (header, bytes) = decode_bytes(data)?;
            Frame::Checkpoint(header, bytes)
        }
        _ => return Err(invalid("unknown host frame kind")),
    };
    Ok(Some(frame))
}

pub async fn write<W: AsyncWrite + Unpin>(writer: &mut W, frame: &Frame) -> io::Result<()> {
    let bytes = encode(frame)?;
    writer.write_all(&bytes).await?;
    writer.flush().await
}

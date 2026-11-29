#![allow(dead_code)] // removed once the device layer consumes the codec (Task 7)

pub mod axe3;
pub mod block_params;
pub mod body;
pub mod preset;
pub mod sysex;

/// Failure decoding bytes received from the device (shared by preset and body decoders).
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum DecodeError {
    #[error("no preset-dump header (0x77) frame")]
    NoHeader,
    #[error("no chunk (0x78) frames between header and footer")]
    NoChunks,
    #[error("dump ended before its footer (0x79) frame")]
    NoFooter,
    #[error("unexpected frame length {0}")]
    BadLength(usize),
    #[error("unexpected model byte {0:#04x}")]
    WrongModel(u8),
    #[error("malformed frame (envelope, checksum or function byte)")]
    BadFrame,
    #[error("huffman: {0}")]
    Huffman(String),
}

/// Little-endian u16 at byte offset `o`; 0 when out of range (bodies are untrusted).
pub(crate) fn u16_at(d: &[u8], o: usize) -> u16 {
    match (d.get(o), d.get(o + 1)) {
        (Some(&a), Some(&b)) => u16::from_le_bytes([a, b]),
        _ => 0,
    }
}

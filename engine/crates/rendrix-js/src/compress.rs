//! Compression and decompression helpers backing `CompressionStream`, `DecompressionStream`,
//! and `rendrix.fs` gzip/deflate utilities. Uses `flate2` (already in `Cargo.lock`).

use crate::engine_trait::Val;
use crate::host::{base64_decode, base64_encode};
use flate2::read::{DeflateDecoder, DeflateEncoder, GzDecoder, GzEncoder, ZlibDecoder, ZlibEncoder};
use flate2::Compression;
use std::io::Read;

/// Maximum decompressed output size to guard against zip/gzip bombs.
pub const MAX_DECOMPRESSED_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompressionFormat {
    Gzip,
    Deflate,
    DeflateRaw,
}

impl CompressionFormat {
    pub fn parse(name: &str) -> Result<Self, String> {
        match name.trim().to_ascii_lowercase().as_str() {
            "gzip" => Ok(Self::Gzip),
            "deflate" => Ok(Self::Deflate),
            "deflate-raw" => Ok(Self::DeflateRaw),
            other => Err(format!("TypeError: unsupported compression format '{other}'")),
        }
    }
}

pub fn compress_bytes(fmt: CompressionFormat, input: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    match fmt {
        CompressionFormat::Gzip => GzEncoder::new(input, Compression::default()).read_to_end(&mut out),
        CompressionFormat::Deflate => ZlibEncoder::new(input, Compression::default()).read_to_end(&mut out),
        CompressionFormat::DeflateRaw => DeflateEncoder::new(input, Compression::default()).read_to_end(&mut out),
    }
    .map_err(|e| format!("OperationError: compression failed: {e}"))?;
    Ok(out)
}

pub fn decompress_bytes(fmt: CompressionFormat, input: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    let max = limit.min(MAX_DECOMPRESSED_BYTES);
    let mut out = Vec::new();
    let cap = max as u64 + 1;
    match fmt {
        CompressionFormat::Gzip => GzDecoder::new(input).take(cap).read_to_end(&mut out),
        CompressionFormat::Deflate => ZlibDecoder::new(input).take(cap).read_to_end(&mut out),
        CompressionFormat::DeflateRaw => DeflateDecoder::new(input).take(cap).read_to_end(&mut out),
    }
    .map_err(|e| format!("TypeError: decompression failed: {e}"))?;
    if out.len() > max {
        return Err(format!("RangeError: decompressed payload exceeds limit ({max} bytes)"));
    }
    Ok(out)
}

pub fn compress_op(op: &str, args: &[Val]) -> Option<Result<Val, String>> {
    let fmt_str = args.first().and_then(|v| v.as_str()).unwrap_or("");
    let b64 = args.get(1).and_then(|v| v.as_str()).unwrap_or("");
    match op {
        "compress_encode" => Some((|| {
            let fmt = CompressionFormat::parse(fmt_str)?;
            let data = base64_decode(b64).ok_or_else(|| "EncodingError: invalid base64 payload".to_string())?;
            Ok(Val::Str(base64_encode(&compress_bytes(fmt, &data)?)))
        })()),
        "compress_decode" => Some((|| {
            let fmt = CompressionFormat::parse(fmt_str)?;
            let data = base64_decode(b64).ok_or_else(|| "EncodingError: invalid base64 payload".to_string())?;
            Ok(Val::Str(base64_encode(&decompress_bytes(fmt, &data, MAX_DECOMPRESSED_BYTES)?)))
        })()),
        "compress_crc32" => Some((|| {
            let data = base64_decode(fmt_str).ok_or_else(|| "EncodingError: invalid base64 payload".to_string())?;
            Ok(Val::Num(crc32fast::hash(&data) as f64))
        })()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_all_formats() {
        let payload = b"rendrix streams compression test payload ".repeat(100);
        for fmt in [CompressionFormat::Gzip, CompressionFormat::Deflate, CompressionFormat::DeflateRaw] {
            let encoded = compress_bytes(fmt, &payload).unwrap();
            assert!(encoded.len() < payload.len());
            let decoded = decompress_bytes(fmt, &encoded, MAX_DECOMPRESSED_BYTES).unwrap();
            assert_eq!(decoded, payload);
        }
    }

    #[test]
    fn rejects_decompression_bomb_over_limit() {
        let payload = vec![b'A'; 4096];
        let encoded = compress_bytes(CompressionFormat::Gzip, &payload).unwrap();
        assert!(decompress_bytes(CompressionFormat::Gzip, &encoded, 1024).is_err());
    }
}

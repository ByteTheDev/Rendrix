//! Webfont container decoding for `@font-face`.
//!
//! `fontdb` consumes raw SFNT (TTF/OTF/TTC) bytes, so WOFF/WOFF2 files are unpacked back into an
//! SFNT here and everything downstream — family lookup, shaping, measurement, the paragraph cache —
//! stays identical. [`decode`] is a four-byte signature check for any other font data, so the
//! common TTF/OTF path pays nothing but the branch and gets its `Vec` back untouched.

/// Decode a font file's container format into SFNT bytes.
///
/// Returns the input unchanged unless it is a WOFF or WOFF2 container, and also unchanged when a
/// container turns out to be unreadable (the font database then simply ignores it, as it would a
/// corrupt TTF).
pub fn decode(data: Vec<u8>) -> Vec<u8> {
    if data.starts_with(b"wOF2") {
        match woff2(&data) {
            Some(sfnt) => sfnt,
            None => data,
        }
    } else if data.starts_with(b"wOFF") {
        match woff1(&data) {
            Some(sfnt) => sfnt,
            None => data,
        }
    } else {
        data
    }
}

fn woff2(data: &[u8]) -> Option<Vec<u8>> {
    let mut buf = data;
    let sfnt = woff2::decode::convert_woff2_to_ttf(&mut buf).ok()?;
    is_sfnt(&sfnt).then_some(sfnt)
}

/// WOFF 1.0 (`wOFF`): an SFNT whose tables are individually zlib-compressed and stored in a
/// directory; unpacking is a header parse, one inflate per compressed table and a checksum fixup.
fn woff1(data: &[u8]) -> Option<Vec<u8>> {
    const HEADER: usize = 44;
    const ENTRY: usize = 20;
    let word = |at: usize| data.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    let half = |at: usize| data.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
    let flavor = word(4)?;
    let num_tables = half(12)? as usize;
    if num_tables == 0 || num_tables > 4096 {
        return None;
    }
    let dir_end = HEADER.checked_add(num_tables.checked_mul(ENTRY)?)?;
    if data.len() < dir_end {
        return None;
    }

    let mut tables: Vec<([u8; 4], u32, Vec<u8>)> = Vec::with_capacity(num_tables);
    for i in 0..num_tables {
        let at = HEADER + i * ENTRY;
        let tag: [u8; 4] = data.get(at..at + 4)?.try_into().ok()?;
        let offset = word(at + 4)? as usize;
        let comp_len = word(at + 8)? as usize;
        let orig_len = word(at + 12)? as usize;
        let checksum = word(at + 16)?;
        let raw = data.get(offset..offset.checked_add(comp_len)?)?;
        let bytes = if comp_len == orig_len {
            raw.to_vec()
        } else {
            miniz_oxide::inflate::decompress_to_vec_zlib(raw).ok()?
        };
        if bytes.len() != orig_len {
            return None;
        }
        tables.push((tag, checksum, bytes));
    }
    tables.sort_by(|a, b| a.0.cmp(&b.0));

    let mut sfnt = Vec::with_capacity(directory_size(&tables));
    let search = search_range(num_tables);
    sfnt.extend_from_slice(&flavor.to_be_bytes());
    sfnt.extend_from_slice(&(num_tables as u16).to_be_bytes());
    sfnt.extend_from_slice(&search.0.to_be_bytes());
    sfnt.extend_from_slice(&search.1.to_be_bytes());
    sfnt.extend_from_slice(&search.2.to_be_bytes());
    let mut offset = 12 + 16 * num_tables;
    for (tag, checksum, bytes) in &tables {
        sfnt.extend_from_slice(tag);
        sfnt.extend_from_slice(&checksum.to_be_bytes());
        sfnt.extend_from_slice(&(offset as u32).to_be_bytes());
        sfnt.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
        offset += (bytes.len() + 3) & !3;
    }
    for (_, _, bytes) in &tables {
        sfnt.extend_from_slice(bytes);
        sfnt.resize((sfnt.len() + 3) & !3, 0);
    }
    fix_head_adjustment(&mut sfnt, &tables);
    Some(sfnt)
}

fn directory_size(tables: &[([u8; 4], u32, Vec<u8>)]) -> usize {
    let body: usize = tables.iter().map(|(_, _, b)| (b.len() + 3) & !3).sum();
    12 + 16 * tables.len() + body
}

/// The WOFF directory's `offset` is relative to the file, and the `origChecksum` it carries is the
/// table checksum of the unpacked table, so only `head.checkSumAdjustment` (a whole-file checksum)
/// has to be recomputed after the tables are laid out in a new order.
fn fix_head_adjustment(sfnt: &mut [u8], tables: &[([u8; 4], u32, Vec<u8>)]) {
    let Some(index) = tables.iter().position(|(tag, _, _)| tag == b"head") else { return };
    let mut offset = 12 + 16 * tables.len();
    for (_, _, bytes) in &tables[..index] {
        offset += (bytes.len() + 3) & !3;
    }
    if sfnt.get(offset..offset + 12).is_none() {
        return;
    }
    sfnt[offset + 8..offset + 12].fill(0);
    let checksum = table_checksum(sfnt);
    sfnt[offset + 8..offset + 12].copy_from_slice(&(0xB1B0_AFBAu32.wrapping_sub(checksum)).to_be_bytes());
}

fn table_checksum(data: &[u8]) -> u32 {
    data.chunks(4).fold(0u32, |sum, chunk| {
        let mut word = [0u8; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        sum.wrapping_add(u32::from_be_bytes(word))
    })
}

fn search_range(num_tables: usize) -> (u16, u16, u16) {
    let mut entry_selector = 0u16;
    while (2usize << entry_selector) <= num_tables {
        entry_selector += 1;
    }
    let search = (1usize << entry_selector) * 16;
    (search as u16, entry_selector, (num_tables as u16) * 16 - search as u16)
}

fn is_sfnt(data: &[u8]) -> bool {
    matches!(data.get(..4), Some(b"\x00\x01\x00\x00" | b"OTTO" | b"true" | b"ttcf"))
}

#[cfg(test)]
mod tests {
    use super::decode;
    use crate::text::TextSystem;
    use rendrix_css::ComputedStyle;
    use rendrix_layout::{InlineContent, InlineRun};
    use std::sync::Arc;

    const TTF: &[u8] = include_bytes!("../tests/fixtures/fixture.ttf");
    const WOFF2: &[u8] = include_bytes!("../tests/fixtures/fixture.woff2");
    const WOFF: &[u8] = include_bytes!("../tests/fixtures/fixture.woff");

    #[test]
    fn non_container_bytes_are_passed_through_without_copying() {
        for data in [TTF, b"OTTO-not-really-a-font".as_slice(), b""] {
            let input = data.to_vec();
            let ptr = input.as_ptr();
            let out = decode(input);
            assert_eq!(out.as_ptr(), ptr, "a plain font buffer must not be copied or reallocated");
            assert_eq!(out, data);
        }
    }

    #[test]
    fn woff2_unpacks_to_the_same_sfnt() {
        let out = decode(WOFF2.to_vec());
        assert_ne!(out.as_ptr(), WOFF2.as_ptr());
        assert_eq!(&out[..4], b"\x00\x01\x00\x00", "WOFF2 unpacks to a bare TrueType sfnt");
        assert_eq!(out, TTF, "decoded WOFF2 carries the identical table bytes");
    }

    #[test]
    fn woff_unpacks_to_the_same_sfnt() {
        let out = decode(WOFF.to_vec());
        assert_ne!(out.as_ptr(), WOFF.as_ptr());
        assert_eq!(&out[..4], b"\x00\x01\x00\x00", "WOFF unpacks to a bare TrueType sfnt");
        assert_eq!(out, TTF, "decoded WOFF carries the identical table bytes");
    }

    #[test]
    fn truncated_container_falls_back_to_the_input() {
        for (bytes, magic) in [(WOFF2, b"wOF2"), (WOFF, b"wOFF")] {
            let truncated = bytes[..bytes.len() / 2].to_vec();
            let out = decode(truncated.clone());
            assert_eq!(&out[..4], magic, "an unreadable container is handed on unchanged, not dropped");
            assert_eq!(out, truncated);
        }
        // Compressed payload corrupted after the header: same fallback, no panic.
        let mut broken = WOFF2.to_vec();
        let at = broken.len() - 16;
        broken[at..].fill(0xA5);
        assert_eq!(decode(broken.clone()), broken);
    }

    fn fixture_system(container: &[u8]) -> TextSystem {
        let mut t = TextSystem::new();
        t.load_font(container.to_vec());
        let installed = t
            .fonts()
            .db()
            .faces()
            .flat_map(|f| f.families.iter().map(|(n, _)| n.clone()))
            .collect::<Vec<_>>();
        assert!(installed.iter().any(|n| n == "Rendrix Woff Fixture"), "the fixture face was registered: {installed:?}");
        t
    }

    fn paragraph_signature(t: &mut TextSystem, text: &str) -> String {
        let mut style = ComputedStyle::default();
        style.font_size = 16.0;
        style.font_family = Arc::from(vec!["Rendrix Woff Fixture".to_string()]);
        let style = Arc::new(style);
        let content = InlineContent::new(vec![InlineRun { text: text.into(), style: style.clone(), node: 1, is_break: false }], style);
        let p = t.paragraph(&content, Some(140.0));
        let mut s = format!("{}x{} lines={} | ", p.width.to_bits(), p.height.to_bits(), p.line_count);
        for g in &p.glyphs {
            s.push_str(&format!("{}/{}/{}/{};", g.glyph.x.to_bits(), g.glyph.w.to_bits(), g.glyph.start, g.glyph.end));
        }
        s
    }

    #[test]
    fn decoded_woff_faces_measure_like_the_ttf() {
        let text = "The quick brown fox jumps over the lazy dog";
        let reference = paragraph_signature(&mut fixture_system(TTF), text);
        let woff2 = paragraph_signature(&mut fixture_system(WOFF2), text);
        let woff = paragraph_signature(&mut fixture_system(WOFF), text);
        assert_eq!(woff2, reference, "WOFF2-decoded face must shape and wrap identically");
        assert_eq!(woff, reference, "WOFF-decoded face must shape and wrap identically");
    }
}

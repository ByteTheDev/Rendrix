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

mod woff2;

fn woff2(data: &[u8]) -> Option<Vec<u8>> {
    let sfnt = woff2::decode(data)?;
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
    // The container marks the font as losslessly transformed in `head.flags`; that bit describes
    // the packaging, so drop it before the table is written back out.
    for (tag, _, bytes) in &mut tables {
        if tag == b"head" {
            clear_lossless_flag(bytes);
        }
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

/// Clear `head.flags` bit 11, which an encoder sets to mark the font as "losslessly transformed"
/// by the container. It describes the packaging, not the font, so a decoded face reports the same
/// flags as the SFNT it came from.
fn clear_lossless_flag(head: &mut [u8]) {
    if let Some(flags) = head.get_mut(16..18) {
        let cleared = u16::from_be_bytes([flags[0], flags[1]]) & !0x0800;
        flags.copy_from_slice(&cleared.to_be_bytes());
    }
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

    /// A glyph as the rasteriser sees it: contour end points plus (x, y, on-curve) points, or the
    /// verbatim component records of a composite. Fonts with equal glyph data draw equal shapes
    /// whatever byte encoding the tables use, which is the right oracle for a re-encoding
    /// transform (WOFF2 stores glyphs as triplets, so the original flag bytes are not recoverable).
    #[derive(Debug, PartialEq)]
    enum Glyph {
        Empty,
        Simple { contours: Vec<u16>, points: Vec<(i32, i32, bool)>, instructions: Vec<u8> },
        Composite { bbox: [i16; 4], components: Vec<u8> },
    }

    fn table<'a>(sfnt: &'a [u8], tag: &[u8; 4]) -> Option<&'a [u8]> {
        let num = u16::from_be_bytes([sfnt[4], sfnt[5]]) as usize;
        (0..num).find_map(|i| {
            let at = 12 + 16 * i;
            let entry = sfnt.get(at..at + 16)?;
            if &entry[..4] != tag {
                return None;
            }
            let offset = u32::from_be_bytes(entry[8..12].try_into().unwrap()) as usize;
            let len = u32::from_be_bytes(entry[12..16].try_into().unwrap()) as usize;
            sfnt.get(offset..offset + len)
        })
    }

    fn glyphs(sfnt: &[u8]) -> Vec<Glyph> {
        let head = table(sfnt, b"head").expect("head table");
        let long_loca = u16::from_be_bytes([head[50], head[51]]) == 1;
        let loca = table(sfnt, b"loca").expect("loca table");
        let glyf = table(sfnt, b"glyf").expect("glyf table");
        let offsets: Vec<usize> = loca
            .chunks(if long_loca { 4 } else { 2 })
            .map(|c| {
                if long_loca {
                    u32::from_be_bytes(c.try_into().unwrap()) as usize
                } else {
                    2 * u16::from_be_bytes(c.try_into().unwrap()) as usize
                }
            })
            .collect();
        offsets.windows(2).map(|w| glyph(&glyf[w[0]..w[1]])).collect()
    }

    fn glyph(data: &[u8]) -> Glyph {
        if data.is_empty() {
            return Glyph::Empty;
        }
        let i16_at = |at: usize| i16::from_be_bytes([data[at], data[at + 1]]);
        let contours = i16_at(0);
        if contours < 0 {
            let mut at = 10;
            let mut components = Vec::new();
            loop {
                let flags = u16::from_be_bytes([data[at], data[at + 1]]);
                at += 2;
                let mut len = 4;
                if flags & 0x0001 != 0 {
                    len += 2;
                }
                if flags & 0x0008 != 0 {
                    len += 2;
                } else if flags & 0x0040 != 0 {
                    len += 4;
                } else if flags & 0x0080 != 0 {
                    len += 8;
                }
                components.extend_from_slice(&data[at..at + len]);
                at += len;
                if flags & 0x0020 == 0 {
                    break;
                }
            }
            return Glyph::Composite { bbox: [i16_at(2), i16_at(4), i16_at(6), i16_at(8)], components };
        }
        let contours = contours as usize;
        let mut at = 10;
        let ends: Vec<u16> = (0..contours)
            .map(|_| {
                let v = u16::from_be_bytes([data[at], data[at + 1]]);
                at += 2;
                v
            })
            .collect();
        let instruction_len = u16::from_be_bytes([data[at], data[at + 1]]) as usize;
        at += 2;
        let instructions = data[at..at + instruction_len].to_vec();
        at += instruction_len;
        let points_n = ends.last().map_or(0, |e| *e as usize + 1);
        let mut flags = Vec::with_capacity(points_n);
        while flags.len() < points_n {
            let f = data[at];
            at += 1;
            flags.push(f);
            if f & 0x08 != 0 {
                let repeat = data[at];
                at += 1;
                for _ in 0..repeat {
                    flags.push(f);
                }
            }
        }
        let mut points = Vec::with_capacity(points_n);
        let mut x = 0i32;
        for &f in &flags {
            let dx = if f & 0x02 != 0 {
                let v = data[at] as i32;
                at += 1;
                if f & 0x10 != 0 { v } else { -v }
            } else if f & 0x10 != 0 {
                0
            } else {
                let v = i16::from_be_bytes([data[at], data[at + 1]]) as i32;
                at += 2;
                v
            };
            x += dx;
            points.push((x, 0, f & 0x01 != 0));
        }
        let mut y = 0i32;
        for (point, &f) in points.iter_mut().zip(&flags) {
            let dy = if f & 0x04 != 0 {
                let v = data[at] as i32;
                at += 1;
                if f & 0x20 != 0 { v } else { -v }
            } else if f & 0x20 != 0 {
                0
            } else {
                let v = i16::from_be_bytes([data[at], data[at + 1]]) as i32;
                at += 2;
                v
            };
            y += dy;
            point.1 = y;
        }
        Glyph::Simple { contours: ends, points, instructions }
    }

    /// Every table the container may not re-encode must survive byte-for-byte, and every glyph must
    /// come out with the identical outline, instructions and composite records.
    fn assert_same_font(decoded: &[u8], original: &[u8]) {
        assert_eq!(&decoded[..4], &original[..4], "same sfnt flavour");
        for tag in [b"cmap", b"head", b"hhea", b"hmtx", b"maxp", b"name", b"OS/2", b"post", b"GSUB", b"GPOS", b"GDEF"] {
            let Some(expected) = table(original, tag) else { continue };
            let got = table(decoded, tag).unwrap_or_else(|| panic!("{} table missing", String::from_utf8_lossy(tag)));
            if tag == b"head" {
                // `checkSumAdjustment` is a whole-file checksum, so it legitimately changes.
                assert_eq!(got[..8], expected[..8], "head up to the checksum adjustment");
                assert_eq!(got[12..], expected[12..], "head after the checksum adjustment");
            } else {
                assert_eq!(got, expected, "{} table", String::from_utf8_lossy(tag));
            }
        }
        let expected = glyphs(original);
        let got = glyphs(decoded);
        assert_eq!(got.len(), expected.len(), "same glyph count");
        for (i, (a, b)) in got.iter().zip(&expected).enumerate() {
            assert_eq!(a, b, "glyph {i}");
        }
    }

    #[test]
    fn woff2_unpacks_to_the_same_font() {
        let out = decode(WOFF2.to_vec());
        assert_ne!(out.as_ptr(), WOFF2.as_ptr());
        assert_eq!(&out[..4], b"\x00\x01\x00\x00", "WOFF2 unpacks to a bare TrueType sfnt");
        assert_same_font(&out, TTF);
    }

    #[test]
    fn woff_unpacks_to_the_same_font() {
        let out = decode(WOFF.to_vec());
        assert_ne!(out.as_ptr(), WOFF.as_ptr());
        assert_eq!(&out[..4], b"\x00\x01\x00\x00", "WOFF unpacks to a bare TrueType sfnt");
        assert_same_font(&out, TTF);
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


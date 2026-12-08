//! WOFF2 (`wOF2`) unpacking: the Brotli-compressed table stream and the `glyf`/`loca` transform,
//! turned back into the bare SFNT bytes `fontdb` already loads.
//!
//! Layout and transform follow the WOFF2 Recommendation (§3 header, §4 table directory, §5 the
//! `glyf` transform). Two details are worth knowing while reading this:
//!
//! * The transformed `glyf` table is the only part with real logic: glyph points arrive as
//!   triplets in one coordinates stream and have to be re-encoded as TrueType flags plus delta
//!   arrays, with `loca` rebuilt from the glyph lengths that produces.
//! * The overlap-simple bitmap's length is not stated in the transform header. Encoders disagree
//!   on its padding (fontTools writes `ceil(glyphs/8)` bytes, the reference C++ encoder
//!   `ceil(glyphs/32)*4`), so the bitmap takes whatever is left after the declared streams. Both
//!   layouts decode and neither can shift the streams before it.

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Cursor { data, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }

    fn u8(&mut self) -> Option<u8> {
        let b = *self.data.get(self.pos)?;
        self.pos += 1;
        Some(b)
    }

    fn u16(&mut self) -> Option<u16> {
        let b = self.data.get(self.pos..self.pos + 2)?;
        self.pos += 2;
        Some(u16::from_be_bytes([b[0], b[1]]))
    }

    fn i16(&mut self) -> Option<i16> {
        self.u16().map(|v| v as i16)
    }

    fn u32(&mut self) -> Option<u32> {
        let b = self.data.get(self.pos..self.pos + 4)?;
        self.pos += 4;
        Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let out = self.data.get(self.pos..self.pos.checked_add(len)?)?;
        self.pos += len;
        Some(out)
    }

    /// `UIntBase128`, §4.
    fn base128(&mut self) -> Option<usize> {
        let mut value: usize = 0;
        for _ in 0..5 {
            let byte = self.u8()?;
            // A leading 0 byte is not allowed and five bytes must fit in 32 bits.
            if value == 0 && byte == 0x80 {
                return None;
            }
            value = value.checked_mul(128)?.checked_add((byte & 0x7f) as usize)?;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }

    /// `255UInt16`, §4.1.
    fn u255(&mut self) -> Option<u16> {
        match self.u8()? {
            253 => self.u16(),
            254 => Some(self.u8()? as u16 + 506),
            255 => Some(self.u8()? as u16 + 253),
            v => Some(v as u16),
        }
    }
}

struct Entry {
    tag: [u8; 4],
    stored_len: usize,
    transformed: bool,
}

/// The 63 tags a directory flags byte can name without carrying the tag itself.
const KNOWN_TAGS: [&[u8; 4]; 63] = [
    b"cmap", b"head", b"hhea", b"hmtx", b"maxp", b"name", b"OS/2", b"post", b"cvt ", b"fpgm", b"glyf", b"loca", b"prep", b"CFF ", b"VORG",
    b"EBDT", b"EBLC", b"gasp", b"hdmx", b"kern", b"LTSH", b"PCLT", b"VDMX", b"vhea", b"vmtx", b"BASE", b"GDEF", b"GPOS", b"GSUB", b"EBSC",
    b"JSTF", b"MATH", b"CBDT", b"CBLC", b"COLR", b"CPAL", b"SVG ", b"sbix", b"acnt", b"avar", b"bdat", b"bloc", b"bsln", b"cvar", b"fdsc",
    b"feat", b"fmtx", b"fvar", b"gvar", b"hsty", b"just", b"lcar", b"mort", b"morx", b"opbd", b"prop", b"trak", b"Zapf", b"Silf", b"Glat",
    b"Gloc", b"Feat", b"Sill",
];

pub fn decode(data: &[u8]) -> Option<Vec<u8>> {
    let mut c = Cursor::new(data);
    if c.take(4)? != b"wOF2" {
        return None;
    }
    let flavor = c.take(4)?.try_into().ok()?;
    let length = c.u32()? as usize;
    let num_tables = c.u16()? as usize;
    let reserved = c.u16()?;
    let total_sfnt_size = c.u32()? as usize;
    let total_compressed_size = c.u32()? as usize;
    // Version, metadata and private blocks do not affect the SFNT; skip them.
    c.take(4 + 4 + 4 + 4 + 4 + 4)?;
    if length != data.len() || reserved != 0 || num_tables == 0 || !matches!(&flavor, b"\x00\x01\x00\x00" | b"OTTO" | b"true") {
        return None;
    }

    let mut entries = Vec::with_capacity(num_tables);
    for _ in 0..num_tables {
        let flags = c.u8()?;
        let index = (flags & 0x3f) as usize;
        let tag = if index == 63 {
            let tag: [u8; 4] = c.take(4)?.try_into().ok()?;
            tag
        } else {
            **KNOWN_TAGS.get(index)?
        };
        let version = flags >> 6;
        let orig_len = c.base128()?;
        // Only `glyf`/`loca` may be transformed, and for them version 0 means "transformed"
        // while version 3 means "stored as-is". Every other table is always untransformed.
        let transformed = tag == *b"glyf" || tag == *b"loca";
        let stored_len = if transformed {
            match version {
                0 => c.base128()?,
                3 => orig_len,
                _ => return None,
            }
        } else {
            if version != 0 {
                return None;
            }
            orig_len
        };
        entries.push(Entry { tag, stored_len, transformed: transformed && version == 0 });
    }

    let expected: usize = entries.iter().map(|e| e.stored_len).sum();
    let stream = brotli(c.take(total_compressed_size)?, expected)?;

    let mut tables: Vec<Option<Vec<u8>>> = vec![None; entries.len()];
    let mut loca_format = None;
    if let Some(glyf) = entries.iter().position(|e| e.tag == *b"glyf" && e.transformed) {
        let at: usize = entries[..glyf].iter().map(|e| e.stored_len).sum();
        let (glyf_bytes, loca_bytes, format) = reconstruct_glyf(&stream[at..at + entries[glyf].stored_len])?;
        if let Some(loca) = entries.iter().position(|e| e.tag == *b"loca") {
            tables[loca] = Some(loca_bytes);
        }
        tables[glyf] = Some(glyf_bytes);
        loca_format = Some(format);
    }

    let mut offset = 0;
    for (i, entry) in entries.iter().enumerate() {
        if tables[i].is_none() {
            if entry.transformed {
                return None;
            }
            tables[i] = Some(stream[offset..offset + entry.stored_len].to_vec());
        }
        offset += entry.stored_len;
    }
    let mut tables: Vec<([u8; 4], Vec<u8>)> = entries.iter().zip(tables).map(|(e, d)| (e.tag, d.unwrap_or_default())).collect();
    if let Some((_, head)) = tables.iter_mut().find(|(tag, _)| tag == b"head") {
        // The transform picks the `loca` format, so `head` has to agree with it.
        if let (Some(format), true) = (loca_format, head.len() >= 52) {
            head[50..52].copy_from_slice(&format.to_be_bytes());
        }
        crate::webfont::clear_lossless_flag(head);
    }
    tables.sort_by(|a, b| a.0.cmp(&b.0));
    build_sfnt(flavor, tables, total_sfnt_size)
}

/// Brotli-decompress the table stream, which must come out at exactly the size the directory
/// promised (a larger or shorter stream means a corrupt or lying file).
fn brotli(stream: &[u8], expected: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(expected);
    let mut input = stream;
    brotli_decompressor::BrotliDecompress(&mut input, &mut out).ok()?;
    (out.len() == expected).then_some(out)
}

/// Assemble an SFNT: sorted directory, table checksums and `head.checkSumAdjustment`.
fn build_sfnt(flavor: [u8; 4], tables: Vec<([u8; 4], Vec<u8>)>, total_size: usize) -> Option<Vec<u8>> {
    let num = tables.len();
    if num > u16::MAX as usize {
        return None;
    }
    let mut out = Vec::with_capacity(total_size.max(12 + 16 * num));
    let mut entry_selector = 0u16;
    while (2usize << entry_selector) <= num {
        entry_selector += 1;
    }
    let search = (1usize << entry_selector) * 16;
    out.extend_from_slice(&flavor);
    out.extend_from_slice(&(num as u16).to_be_bytes());
    out.extend_from_slice(&(search as u16).to_be_bytes());
    out.extend_from_slice(&entry_selector.to_be_bytes());
    out.extend_from_slice(&((num * 16) as u16).wrapping_sub(search as u16).to_be_bytes());

    let mut offset = 12 + 16 * num;
    for (tag, data) in &tables {
        out.extend_from_slice(tag);
        out.extend_from_slice(&checksum(data).to_be_bytes());
        out.extend_from_slice(&(offset as u32).to_be_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        offset += (data.len() + 3) & !3;
    }
    let mut head_at = None;
    for (tag, data) in &tables {
        if tag == b"head" {
            head_at = Some(out.len());
        }
        out.extend_from_slice(data);
        out.resize((out.len() + 3) & !3, 0);
    }
    let head_at = head_at?;
    out[head_at + 8..head_at + 12].fill(0);
    let adjustment = 0xB1B0_AFBAu32.wrapping_sub(checksum(&out));
    out[head_at + 8..head_at + 12].copy_from_slice(&adjustment.to_be_bytes());
    Some(out)
}

fn checksum(data: &[u8]) -> u32 {
    data.chunks(4).fold(0u32, |sum, chunk| {
        let mut word = [0u8; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        sum.wrapping_add(u32::from_be_bytes(word))
    })
}

/// Rebuild `glyf` and `loca` from the WOFF2 transform (§5.1).
fn reconstruct_glyf(data: &[u8]) -> Option<(Vec<u8>, Vec<u8>, u16)> {
    let mut c = Cursor::new(data);
    let version = c.u16()?;
    let flags = c.u16()?;
    let num_glyphs = c.u16()? as usize;
    let index_format = c.u16()?;
    if version != 0 || index_format > 1 || num_glyphs == 0 {
        return None;
    }
    let mut sizes = [0usize; 7];
    for size in &mut sizes {
        *size = c.u32()? as usize;
    }
    let bitmap = 4 * num_glyphs.div_ceil(32);
    let [n_contour_len, n_points_len, flag_len, glyph_len, composite_len, bbox_len, instruction_len] = sizes;
    let mut n_contour = Cursor::new(c.take(n_contour_len)?);
    let mut n_points = Cursor::new(c.take(n_points_len)?);
    let mut glyph_flags = Cursor::new(c.take(flag_len)?);
    let mut glyph_data = Cursor::new(c.take(glyph_len)?);
    let mut composite = Cursor::new(c.take(composite_len)?);
    let bbox_bitmap = c.take(bitmap)?;
    let mut bbox = Cursor::new(c.take(bbox_len.checked_sub(bitmap)?)?);
    let mut instructions = Cursor::new(c.take(instruction_len)?);
    let overlap = if flags & 1 != 0 { c.take(c.remaining())? } else { &[][..] };

    let mut glyf = Vec::new();
    let mut offsets = Vec::with_capacity(num_glyphs + 1);
    for glyph in 0..num_glyphs {
        let contours = n_contour.i16()? as i32;
        offsets.push(glyf.len());
        let record = glyf.len();
        if contours > 0 {
            simple_glyph(
                contours as usize,
                bit(bbox_bitmap, glyph),
                bit(overlap, glyph),
                &mut n_points,
                &mut glyph_flags,
                &mut glyph_data,
                &mut bbox,
                &mut instructions,
                &mut glyf,
            )?;
        } else if contours == -1 {
            composite_glyph(bit(bbox_bitmap, glyph), &mut composite, &mut glyph_data, &mut bbox, &mut instructions, &mut glyf)?;
        } else if contours != 0 {
            return None;
        }
        if glyf.len() != record {
            // Glyph records are padded to word boundaries so a 16-bit `loca` can halve offsets.
            glyf.resize((glyf.len() + 3) & !3, 0);
        }
    }
    offsets.push(glyf.len());

    let mut loca = Vec::with_capacity((num_glyphs + 1) * if index_format == 0 { 2 } else { 4 });
    for offset in offsets {
        if index_format == 0 {
            if offset % 2 != 0 || offset / 2 > u16::MAX as usize {
                return None;
            }
            loca.extend_from_slice(&((offset / 2) as u16).to_be_bytes());
        } else {
            loca.extend_from_slice(&(offset as u32).to_be_bytes());
        }
    }
    Some((glyf, loca, index_format))
}

#[allow(clippy::too_many_arguments)]
fn simple_glyph(
    contours: usize,
    has_bbox: bool,
    overlap: bool,
    n_points: &mut Cursor,
    glyph_flags: &mut Cursor,
    glyph_data: &mut Cursor,
    bbox: &mut Cursor,
    instructions: &mut Cursor,
    out: &mut Vec<u8>,
) -> Option<()> {
    let mut end_points = Vec::with_capacity(contours);
    let mut total = 0usize;
    for _ in 0..contours {
        total = total.checked_add(n_points.u255()? as usize)?;
        end_points.push(u16::try_from(total.checked_sub(1)?).ok()?);
    }

    let mut points = Vec::with_capacity(total);
    let (mut x, mut y) = (0i32, 0i32);
    let (mut x_min, mut y_min, mut x_max, mut y_max) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for _ in 0..total {
        let flag = glyph_flags.u8()?;
        let (dx, dy) = triplet(flag & 0x7f, glyph_data)?;
        x = x.checked_add(dx)?;
        y = y.checked_add(dy)?;
        x_min = x_min.min(x);
        y_min = y_min.min(y);
        x_max = x_max.max(x);
        y_max = y_max.max(y);
        points.push((x, y, flag & 0x80 == 0));
    }
    let instruction_len = glyph_data.u255()?;
    let instructions = instructions.take(instruction_len as usize)?;

    if has_bbox {
        x_min = bbox.i16()? as i32;
        y_min = bbox.i16()? as i32;
        x_max = bbox.i16()? as i32;
        y_max = bbox.i16()? as i32;
    }
    for v in [x_min, y_min, x_max, y_max] {
        i16::try_from(v).ok()?;
    }

    out.extend_from_slice(&(contours as i16).to_be_bytes());
    for v in [x_min, y_min, x_max, y_max] {
        out.extend_from_slice(&(v as i16).to_be_bytes());
    }
    for end in end_points {
        out.extend_from_slice(&end.to_be_bytes());
    }
    out.extend_from_slice(&instruction_len.to_be_bytes());
    out.extend_from_slice(instructions);
    encode_points(&points, overlap, out)
}

/// Re-encode points as TrueType flags + x/y deltas, with the flag repeat compression every
/// encoder uses (a run of identical flags becomes one flag byte plus a count).
fn encode_points(points: &[(i32, i32, bool)], overlap: bool, out: &mut Vec<u8>) -> Option<()> {
    const ON_CURVE: u8 = 1 << 0;
    const X_SHORT: u8 = 1 << 1;
    const Y_SHORT: u8 = 1 << 2;
    const REPEAT: u8 = 1 << 3;
    const X_SAME: u8 = 1 << 4;
    const Y_SAME: u8 = 1 << 5;
    const OVERLAP_SIMPLE: u8 = 1 << 6;

    let mut flags: Vec<u8> = Vec::new();
    let (mut xs, mut ys) = (Vec::new(), Vec::new());
    let (mut last_x, mut last_y) = (0i32, 0i32);
    let mut last_flag = None;
    let mut repeats = 0u8;
    for (i, &(x, y, on_curve)) in points.iter().enumerate() {
        let dx = x - last_x;
        let dy = y - last_y;
        let mut flag = if on_curve { ON_CURVE } else { 0 };
        if overlap && i == 0 {
            flag |= OVERLAP_SIMPLE;
        }
        match dx {
            0 => flag |= X_SAME,
            -255..=255 => {
                flag |= X_SHORT;
                if dx > 0 {
                    flag |= X_SAME;
                }
                xs.push(dx.unsigned_abs() as u8);
            }
            _ => xs.extend_from_slice(&(dx as i16).to_be_bytes()),
        }
        match dy {
            0 => flag |= Y_SAME,
            -255..=255 => {
                flag |= Y_SHORT;
                if dy > 0 {
                    flag |= Y_SAME;
                }
                ys.push(dy.unsigned_abs() as u8);
            }
            _ => ys.extend_from_slice(&(dy as i16).to_be_bytes()),
        }
        if last_flag == Some(flag) && repeats != u8::MAX {
            *flags.last_mut()? |= REPEAT;
            repeats += 1;
        } else {
            if repeats != 0 {
                flags.push(repeats);
            }
            flags.push(flag);
            repeats = 0;
        }
        last_flag = Some(flag);
        last_x = x;
        last_y = y;
    }
    if repeats != 0 {
        flags.push(repeats);
    }
    out.extend_from_slice(&flags);
    out.extend_from_slice(&xs);
    out.extend_from_slice(&ys);
    Some(())
}

fn composite_glyph(has_bbox: bool, composite: &mut Cursor, glyph_data: &mut Cursor, bbox: &mut Cursor, instructions: &mut Cursor, out: &mut Vec<u8>) -> Option<()> {
    if !has_bbox {
        return None;
    }
    out.extend_from_slice(&(-1i16).to_be_bytes());
    for _ in 0..4 {
        out.extend_from_slice(&bbox.i16()?.to_be_bytes());
    }
    let mut have_instructions = false;
    loop {
        let flags = composite.u16()?;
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
        out.extend_from_slice(&flags.to_be_bytes());
        out.extend_from_slice(composite.take(len)?);
        have_instructions |= flags & 0x0100 != 0;
        if flags & 0x0020 == 0 {
            break;
        }
    }
    if have_instructions {
        let len = glyph_data.u255()?;
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(instructions.take(len as usize)?);
    }
    Some(())
}

/// Decode one point delta from the triplet-encoded coordinates stream.
fn triplet(flag: u8, data: &mut Cursor) -> Option<(i32, i32)> {
    let bytes = if flag < 84 {
        1
    } else if flag < 120 {
        2
    } else if flag < 124 {
        3
    } else {
        4
    };
    let raw = data.take(bytes)?;
    let signed = |negative: bool, magnitude: i32| if negative { -magnitude } else { magnitude };
    let (dx, dy) = match flag {
        0..=9 => (0, signed(flag & 1 == 0, (((flag & 14) as i32) << 7) + raw[0] as i32)),
        10..=19 => (signed(flag & 1 == 0, (((flag - 10) & 14) as i32) << 7 | raw[0] as i32), 0),
        20..=83 => {
            let b0 = (flag - 20) as i32;
            let b1 = raw[0] as i32;
            (signed(flag & 1 == 0, 1 + (b0 & 0x30) + (b1 >> 4)), signed(flag & 2 == 0, 1 + ((b0 & 0x0c) << 2) + (b1 & 0x0f)))
        }
        84..=119 => {
            let b0 = (flag - 84) as i32;
            (signed(flag & 1 == 0, 1 + ((b0 / 12) << 8) + raw[0] as i32), signed(flag & 2 == 0, 1 + (((b0 % 12) >> 2) << 8) + raw[1] as i32))
        }
        120..=123 => {
            let b2 = raw[1] as i32;
            (signed(flag & 1 == 0, ((raw[0] as i32) << 4) + (b2 >> 4)), signed(flag & 2 == 0, ((b2 & 0x0f) << 8) + raw[2] as i32))
        }
        _ => (
            signed(flag & 1 == 0, ((raw[0] as i32) << 8) + raw[1] as i32),
            signed(flag & 2 == 0, ((raw[2] as i32) << 8) + raw[3] as i32),
        ),
    };
    Some((dx, dy))
}

fn bit(bitmap: &[u8], index: usize) -> bool {
    bitmap.get(index / 8).is_some_and(|b| b & (0x80 >> (index % 8)) != 0)
}

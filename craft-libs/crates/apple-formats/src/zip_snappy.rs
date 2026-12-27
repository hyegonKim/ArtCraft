//! Bounded pure-Rust PKZIP reader/writer (stored + RFC 1951 DEFLATE decompression),
//! Apple iWork `.iwa` Snappy stream framing & LZ77 decompressor/encoder, and Protobuf wire helpers.

use std::collections::BTreeMap;

const MAX_ZIP_ENTRIES: usize = 2048;
const MAX_ENTRY_BYTES: usize = 32 * 1024 * 1024;
const MAX_TOTAL_BYTES: usize = 128 * 1024 * 1024;

/// Computes standard IEEE 802.3 CRC-32 used by PKZIP archives.
pub fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

/// Writes a deterministic PKZIP archive (method 0 stored entries with exact CRC-32) readable by
/// macOS Finder, iWork, Pixelmator Pro, Logic Pro, Python `zipfile`, and `unzip`.
pub fn write_zip_entries(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();

    for &(name, data) in entries {
        let local_offset = out.len() as u32;
        let crc = crc32_ieee(data);
        let size = data.len() as u32;
        let name_bytes = name.as_bytes();
        let name_len = name_bytes.len() as u16;

        // Local file header (`PK\x03\x04`)
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed (2.0)
        out.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 flag
        out.extend_from_slice(&0u16.to_le_bytes()); // method = 0 (stored)
        out.extend_from_slice(&0u16.to_le_bytes()); // mtime
        out.extend_from_slice(&0x5996u16.to_le_bytes()); // mdate
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        // Central directory header (`PK\x01\x02`)
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 flag
        central.extend_from_slice(&0u16.to_le_bytes()); // method = 0
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0x5996u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&name_len.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra
        central.extend_from_slice(&0u16.to_le_bytes()); // comment
        central.extend_from_slice(&0u16.to_le_bytes()); // disk
        central.extend_from_slice(&0u16.to_le_bytes()); // int attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // ext attrs
        central.extend_from_slice(&local_offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }

    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    let count = entries.len() as u16;
    out.extend_from_slice(&central);

    // End of central directory (`PK\x05\x06`)
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

/// Reads a PKZIP archive (both method 0 Stored and method 8 RFC 1951 Deflate) within strict memory budgets.
pub fn read_zip_entries(bytes: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, String> {
    if bytes.len() < 22 || !bytes.starts_with(b"PK") {
        return Err("not a PKZIP archive".into());
    }
    // Locate EOCD (`PK\x05\x06`) scanning backward from end (max 64 KiB comment)
    let min_eocd = bytes.len().saturating_sub(65_557);
    let mut eocd_pos = None;
    let mut i = bytes.len().saturating_sub(22);
    loop {
        if bytes.get(i..i + 4) == Some(&[0x50, 0x4b, 0x05, 0x06]) {
            eocd_pos = Some(i);
            break;
        }
        if i <= min_eocd {
            break;
        }
        i -= 1;
    }
    let eocd = eocd_pos.ok_or("missing ZIP End-of-Central-Directory record")?;
    let total_entries = u16_le(bytes, eocd + 10)? as usize;
    if total_entries > MAX_ZIP_ENTRIES {
        return Err(format!("ZIP entry count {total_entries} exceeds {MAX_ZIP_ENTRIES}"));
    }
    let cd_offset = u32_le(bytes, eocd + 16)? as usize;

    let mut cur = cd_offset;
    let mut total_unpacked = 0usize;
    let mut out = BTreeMap::new();

    for _ in 0..total_entries {
        if bytes.get(cur..cur + 4) != Some(&[0x50, 0x4b, 0x01, 0x02]) {
            break;
        }
        let method = u16_le(bytes, cur + 10)?;
        let comp_size = u32_le(bytes, cur + 20)? as usize;
        let uncomp_size = u32_le(bytes, cur + 24)? as usize;
        let name_len = u16_le(bytes, cur + 28)? as usize;
        let extra_len = u16_le(bytes, cur + 30)? as usize;
        let comment_len = u16_le(bytes, cur + 32)? as usize;
        let local_off = u32_le(bytes, cur + 42)? as usize;

        let name_slice = bytes
            .get(cur + 46..cur + 46 + name_len)
            .ok_or("truncated central directory filename")?;
        let name = String::from_utf8_lossy(name_slice).into_owned();
        cur += 46 + name_len + extra_len + comment_len;

        if name.ends_with('/') || uncomp_size > MAX_ENTRY_BYTES {
            continue;
        }
        if bytes.get(local_off..local_off + 4) != Some(&[0x50, 0x4b, 0x03, 0x04]) {
            return Err(format!("invalid local header for `{name}`"));
        }
        let l_name = u16_le(bytes, local_off + 26)? as usize;
        let l_extra = u16_le(bytes, local_off + 28)? as usize;
        let data_start = local_off + 30 + l_name + l_extra;
        let comp_data = bytes
            .get(data_start..data_start.saturating_add(comp_size))
            .ok_or_else(|| format!("truncated entry payload for `{name}`"))?;

        let data = match method {
            0 => comp_data.to_vec(),
            8 => inflate_rfc1951(comp_data, uncomp_size.min(MAX_ENTRY_BYTES))?,
            other => return Err(format!("unsupported ZIP compression method {other} in `{name}`")),
        };
        total_unpacked = total_unpacked.saturating_add(data.len());
        if total_unpacked > MAX_TOTAL_BYTES {
            return Err("ZIP archive total unpacked budget exceeded".into());
        }
        out.insert(name, data);
    }
    Ok(out)
}

fn u16_le(b: &[u8], off: usize) -> Result<u16, String> {
    let s = b.get(off..off + 2).ok_or("truncated ZIP u16")?;
    Ok(u16::from_le_bytes([s[0], s[1]]))
}

fn u32_le(b: &[u8], off: usize) -> Result<u32, String> {
    let s = b.get(off..off + 4).ok_or("truncated ZIP u32")?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

// ============================================================================
// Pure Safe-Rust RFC 1951 DEFLATE Decompressor (Fixed & Dynamic Huffman + Stored)
// ============================================================================

struct BitReader<'a> {
    data: &'a [u8],
    byte_pos: usize,
    bit_pos: u8,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, byte_pos: 0, bit_pos: 0 }
    }

    fn read_bits(&mut self, count: u8) -> Result<u32, String> {
        let mut val = 0u32;
        for shift in 0..count {
            let b = *self.data.get(self.byte_pos).ok_or("unexpected EOF in DEFLATE bitstream")?;
            let bit = (b >> self.bit_pos) & 1;
            val |= u32::from(bit) << shift;
            self.bit_pos += 1;
            if self.bit_pos == 8 {
                self.bit_pos = 0;
                self.byte_pos += 1;
            }
        }
        Ok(val)
    }

    fn align_byte(&mut self) {
        if self.bit_pos != 0 {
            self.bit_pos = 0;
            self.byte_pos += 1;
        }
    }
}

struct HuffTable {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl HuffTable {
    fn build(lengths: &[u8]) -> Result<Self, String> {
        let mut counts = [0u16; 16];
        for &len in lengths {
            if len as usize >= 16 {
                return Err("invalid DEFLATE Huffman code length".into());
            }
            if len > 0 {
                counts[len as usize] += 1;
            }
        }
        let mut offsets = [0u16; 16];
        let mut total = 0u16;
        for bits in 1..16 {
            offsets[bits] = total;
            total = total.saturating_add(counts[bits]);
        }
        let mut symbols = vec![0u16; total as usize];
        for (sym, &len) in lengths.iter().enumerate() {
            if len > 0 {
                let slot = offsets[len as usize] as usize;
                if let Some(cell) = symbols.get_mut(slot) {
                    *cell = sym as u16;
                }
                offsets[len as usize] += 1;
            }
        }
        Ok(Self { counts, symbols })
    }

    fn decode(&self, br: &mut BitReader<'_>) -> Result<u16, String> {
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0usize;
        for len in 1..16 {
            code |= br.read_bits(1)? as i32;
            let count = i32::from(self.counts[len]);
            if code - count < first {
                let idx = index + (code - first) as usize;
                return self
                    .symbols
                    .get(idx)
                    .copied()
                    .ok_or_else(|| "invalid Huffman symbol index".to_string());
            }
            index += count as usize;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err("invalid Huffman code in DEFLATE stream".into())
    }
}

fn inflate_rfc1951(input: &[u8], expected_hint: usize) -> Result<Vec<u8>, String> {
    const LEN_BASE: [u16; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const LEN_EXTRA: [u8; 29] = [
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
    ];
    const DIST_BASE: [u16; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
        2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
    ];
    const DIST_EXTRA: [u8; 30] = [
        0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
        13, 13,
    ];
    const CL_ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];

    let mut br = BitReader::new(input);
    let mut out = Vec::with_capacity(expected_hint.min(1024 * 1024));

    loop {
        let bfinal = br.read_bits(1)?;
        let btype = br.read_bits(2)?;
        match btype {
            0 => {
                br.align_byte();
                let len = u16_le(br.data, br.byte_pos)? as usize;
                let nlen = u16_le(br.data, br.byte_pos + 2)?;
                if (len as u16) != !nlen {
                    return Err("corrupt stored DEFLATE block length".into());
                }
                br.byte_pos += 4;
                let slice = br
                    .data
                    .get(br.byte_pos..br.byte_pos + len)
                    .ok_or("truncated stored DEFLATE block")?;
                if out.len().saturating_add(len) > MAX_ENTRY_BYTES {
                    return Err("DEFLATE output exceeds entry budget".into());
                }
                out.extend_from_slice(slice);
                br.byte_pos += len;
            }
            1 | 2 => {
                let (lit_table, dist_table) = if btype == 1 {
                    let mut ll = vec![8u8; 288];
                    for v in &mut ll[144..256] {
                        *v = 9;
                    }
                    for v in &mut ll[256..280] {
                        *v = 7;
                    }
                    let dl = vec![5u8; 32];
                    (HuffTable::build(&ll)?, HuffTable::build(&dl)?)
                } else {
                    let hlit = br.read_bits(5)? as usize + 257;
                    let hdist = br.read_bits(5)? as usize + 1;
                    let hclen = br.read_bits(4)? as usize + 4;
                    let mut cl_lens = [0u8; 19];
                    for &ord in CL_ORDER.iter().take(hclen) {
                        cl_lens[ord] = br.read_bits(3)? as u8;
                    }
                    let cl_table = HuffTable::build(&cl_lens)?;
                    let mut lengths = Vec::with_capacity(hlit + hdist);
                    while lengths.len() < hlit + hdist {
                        let sym = cl_table.decode(&mut br)?;
                        match sym {
                            0..=15 => lengths.push(sym as u8),
                            16 => {
                                let prev = *lengths.last().ok_or("repeat without previous code")?;
                                let rep = br.read_bits(2)? as usize + 3;
                                lengths.extend(std::iter::repeat_n(prev, rep));
                            }
                            17 => {
                                let rep = br.read_bits(3)? as usize + 3;
                                lengths.extend(std::iter::repeat_n(0, rep));
                            }
                            18 => {
                                let rep = br.read_bits(7)? as usize + 11;
                                lengths.extend(std::iter::repeat_n(0, rep));
                            }
                            _ => return Err("invalid code-length symbol".into()),
                        }
                    }
                    if lengths.len() < hlit + hdist {
                        return Err("truncated dynamic Huffman table".into());
                    }
                    (
                        HuffTable::build(&lengths[..hlit])?,
                        HuffTable::build(&lengths[hlit..hlit + hdist])?,
                    )
                };

                loop {
                    let sym = lit_table.decode(&mut br)?;
                    if sym < 256 {
                        if out.len() >= MAX_ENTRY_BYTES {
                            return Err("DEFLATE output exceeds entry budget".into());
                        }
                        out.push(sym as u8);
                    } else if sym == 256 {
                        break;
                    } else {
                        let l_idx = (sym as usize).saturating_sub(257);
                        if l_idx >= LEN_BASE.len() {
                            return Err("invalid DEFLATE length symbol".into());
                        }
                        let length = usize::from(LEN_BASE[l_idx])
                            + br.read_bits(LEN_EXTRA[l_idx])? as usize;
                        let d_sym = dist_table.decode(&mut br)? as usize;
                        if d_sym >= DIST_BASE.len() {
                            return Err("invalid DEFLATE distance symbol".into());
                        }
                        let dist =
                            usize::from(DIST_BASE[d_sym]) + br.read_bits(DIST_EXTRA[d_sym])? as usize;
                        if dist == 0 || dist > out.len() {
                            return Err("DEFLATE back-reference distance out of bounds".into());
                        }
                        if out.len().saturating_add(length) > MAX_ENTRY_BYTES {
                            return Err("DEFLATE output exceeds entry budget".into());
                        }
                        for _ in 0..length {
                            let b = out[out.len() - dist];
                            out.push(b);
                        }
                    }
                }
            }
            _ => return Err("invalid DEFLATE block type 3".into()),
        }
        if bfinal != 0 {
            break;
        }
    }
    Ok(out)
}

// ============================================================================
// Apple iWork `.iwa` Snappy Stream Decompressor & Encoder + Protobuf Wire Helpers
// ============================================================================

/// Decompresses an Apple iWork 16 `.iwa` stream (Apple's Snappy framing without CRC:
/// 1-byte chunk type `0x00` compressed / `0x01` uncompressed / `0xff` stream identifier
/// followed by 24-bit little-endian chunk byte length).
pub fn decompress_iwa_snappy(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 4 <= bytes.len() {
        let chunk_type = bytes[pos];
        let chunk_len =
            usize::from(bytes[pos + 1]) | (usize::from(bytes[pos + 2]) << 8) | (usize::from(bytes[pos + 3]) << 16);
        pos += 4;
        let chunk = bytes
            .get(pos..pos.saturating_add(chunk_len))
            .ok_or("truncated .iwa Snappy frame chunk")?;
        pos += chunk_len;

        match chunk_type {
            0xff => {
                // Standard Snappy stream identifier ("sNaPpY") — skip metadata chunk
            }
            0x01 => {
                // Uncompressed chunk (Note: standard Snappy framing prepends 4-byte CRC if `"sNaPpY"` was seen,
                // Apple iWork `.iwa` uses `0x00` without CRC; handle raw `0x01` cleanly)
                if out.len().saturating_add(chunk.len()) > MAX_ENTRY_BYTES {
                    return Err(".iwa unpacked size exceeds budget".into());
                }
                out.extend_from_slice(chunk);
            }
            0x00 => {
                let block = snappy_decompress_raw(chunk)?;
                if out.len().saturating_add(block.len()) > MAX_ENTRY_BYTES {
                    return Err(".iwa unpacked size exceeds budget".into());
                }
                out.extend_from_slice(&block);
            }
            _ => {}
        }
    }
    Ok(out)
}

/// Decompresses a single raw Snappy LZ77 block (`varint` uncompressed length + literal/copy tags).
pub fn snappy_decompress_raw(src: &[u8]) -> Result<Vec<u8>, String> {
    let (uncomp_len, mut pos) = read_varint(src).ok_or("missing Snappy varint length")?;
    let cap = usize::try_from(uncomp_len)
        .ok()
        .filter(|&n| n <= MAX_ENTRY_BYTES)
        .ok_or("Snappy block uncompressed size exceeds budget")?;
    let mut out = Vec::with_capacity(cap.min(262_144));

    while pos < src.len() {
        let tag = src[pos];
        pos += 1;
        match tag & 0x03 {
            0x00 => {
                // Literal
                let code = (tag >> 2) as usize;
                let lit_len = if code < 60 {
                    code + 1
                } else {
                    let extra_bytes = code - 59;
                    let s = src
                        .get(pos..pos + extra_bytes)
                        .ok_or("truncated Snappy literal length")?;
                    pos += extra_bytes;
                    let mut n = 0usize;
                    for (idx, &b) in s.iter().enumerate() {
                        n |= usize::from(b) << (idx * 8);
                    }
                    n + 1
                };
                let lit = src
                    .get(pos..pos.saturating_add(lit_len))
                    .ok_or("truncated Snappy literal payload")?;
                if out.len().saturating_add(lit_len) > cap {
                    return Err("Snappy literal overflows declared block size".into());
                }
                out.extend_from_slice(lit);
                pos += lit_len;
            }
            0x01 => {
                // Copy with 1-byte offset (`len = 4..11`, `offset = 0..2047`)
                let length = usize::from((tag >> 2) & 0x07) + 4;
                let b1 = usize::from(*src.get(pos).ok_or("truncated Snappy copy-1")?);
                pos += 1;
                let offset = ((usize::from(tag) & 0xe0) << 3) | b1;
                snappy_copy(&mut out, offset, length, cap)?;
            }
            0x02 => {
                // Copy with 2-byte little-endian offset (`len = 1..64`)
                let length = usize::from(tag >> 2) + 1;
                let offset = usize::from(u16_le(src, pos)?);
                pos += 2;
                snappy_copy(&mut out, offset, length, cap)?;
            }
            _ => {
                // Copy with 4-byte little-endian offset (`len = 1..64`)
                let length = usize::from(tag >> 2) + 1;
                let offset = u32_le(src, pos)? as usize;
                pos += 4;
                snappy_copy(&mut out, offset, length, cap)?;
            }
        }
    }
    Ok(out)
}

fn snappy_copy(out: &mut Vec<u8>, offset: usize, length: usize, cap: usize) -> Result<(), String> {
    if offset == 0 || offset > out.len() {
        return Err("Snappy copy offset out of bounds".into());
    }
    if out.len().saturating_add(length) > cap {
        return Err("Snappy copy overflows declared block size".into());
    }
    for _ in 0..length {
        let b = out[out.len() - offset];
        out.push(b);
    }
    Ok(())
}

/// Encodes `payload` into a valid Apple iWork `.iwa` Snappy-framed chunk (`0x00` + 24-bit length +
/// Snappy literal block, 64 KiB max per frame just like Apple's `IWAArchiver`).
pub fn encode_iwa_snappy(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for block in payload.chunks(60_000) {
        let mut raw = Vec::with_capacity(block.len() + 16);
        write_varint(&mut raw, block.len() as u64);
        let lit_len = block.len();
        if lit_len <= 60 {
            raw.push(((lit_len - 1) as u8) << 2);
        } else if lit_len <= 256 {
            raw.push(60 << 2);
            raw.push((lit_len - 1) as u8);
        } else {
            raw.push(61 << 2);
            raw.extend_from_slice(&((lit_len - 1) as u16).to_le_bytes());
        }
        raw.extend_from_slice(block);

        let clen = raw.len();
        out.push(0x00);
        out.push((clen & 0xff) as u8);
        out.push(((clen >> 8) & 0xff) as u8);
        out.push(((clen >> 16) & 0xff) as u8);
        out.extend_from_slice(&raw);
    }
    out
}

pub fn read_varint(bytes: &[u8]) -> Option<(u64, usize)> {
    let mut acc = 0u64;
    let mut shift = 0u32;
    for (idx, &b) in bytes.iter().take(10).enumerate() {
        acc |= u64::from(b & 0x7f) << shift;
        if (b & 0x80) == 0 {
            return Some((acc, idx + 1));
        }
        shift += 7;
    }
    None
}

pub fn write_varint(buf: &mut Vec<u8>, mut val: u64) {
    while val >= 0x80 {
        buf.push(((val as u8) & 0x7f) | 0x80);
        val >>= 7;
    }
    buf.push(val as u8);
}

/// Encodes a Protobuf wire-type-2 length-delimited string field `(field_num << 3) | 2`.
pub fn write_proto_string(buf: &mut Vec<u8>, field_num: u32, text: &str) {
    write_varint(buf, u64::from((field_num << 3) | 2));
    write_varint(buf, text.len() as u64);
    buf.extend_from_slice(text.as_bytes());
}

/// Encodes a Protobuf wire-type-0 varint field `(field_num << 3) | 0`.
pub fn write_proto_varint(buf: &mut Vec<u8>, field_num: u32, val: u64) {
    write_varint(buf, u64::from(field_num << 3));
    write_varint(buf, val);
}

/// Walks an unpacked `.iwa` (`ArchiveInfo` + `Payload` Protobuf framing) buffer and extracts all
/// human-readable UTF-8 text runs (paragraphs, slide titles, speaker notes, sheet & table cells).
pub fn extract_iwa_protobuf_strings(unpacked_iwa: &[u8]) -> Vec<String> {
    let mut found = Vec::new();
    let mut pos = 0usize;
    while pos < unpacked_iwa.len() {
        let Some((hdr_len, n1)) = read_varint(&unpacked_iwa[pos..]) else {
            break;
        };
        let hdr_len = hdr_len as usize;
        let hdr_start = pos + n1;
        let Some(hdr_bytes) = unpacked_iwa.get(hdr_start..hdr_start.saturating_add(hdr_len)) else {
            // Fallback: scan whole buffer as direct Protobuf message
            scan_proto_message_strings(unpacked_iwa, 0, &mut found);
            break;
        };
        // Find `MessageInfo.length` (field 2 -> field 3 varint) or scan submessages
        let payload_len = extract_archive_info_payload_len(hdr_bytes);
        let payload_start = hdr_start + hdr_len;
        if let Some(plen) = payload_len {
            if let Some(pbytes) = unpacked_iwa.get(payload_start..payload_start.saturating_add(plen))
            {
                scan_proto_message_strings(pbytes, 0, &mut found);
                pos = payload_start + plen;
                continue;
            }
        }
        scan_proto_message_strings(&unpacked_iwa[pos..], 0, &mut found);
        break;
    }
    found
}

fn extract_archive_info_payload_len(hdr_bytes: &[u8]) -> Option<usize> {
    let mut cur = 0usize;
    let mut total_payload = 0usize;
    let mut saw_msg_info = false;
    while cur < hdr_bytes.len() {
        let (tag, n1) = read_varint(&hdr_bytes[cur..])?;
        cur += n1;
        let field = tag >> 3;
        let wire = tag & 0x07;
        match wire {
            0 => {
                let (_, n2) = read_varint(hdr_bytes.get(cur..)?)?;
                cur += n2;
            }
            2 => {
                let (len, n2) = read_varint(hdr_bytes.get(cur..)?)?;
                cur += n2;
                let sub = hdr_bytes.get(cur..cur + len as usize)?;
                cur += len as usize;
                if field == 2 {
                    if let Some(mlen) = extract_message_info_len(sub) {
                        total_payload = total_payload.saturating_add(mlen);
                        saw_msg_info = true;
                    }
                }
            }
            5 => cur += 4,
            1 => cur += 8,
            _ => return None,
        }
    }
    saw_msg_info.then_some(total_payload)
}

fn extract_message_info_len(sub: &[u8]) -> Option<usize> {
    let mut cur = 0usize;
    while cur < sub.len() {
        let (tag, n1) = read_varint(&sub[cur..])?;
        cur += n1;
        let field = tag >> 3;
        let wire = tag & 0x07;
        match wire {
            0 => {
                let (val, n2) = read_varint(sub.get(cur..)?)?;
                cur += n2;
                if field == 3 {
                    return usize::try_from(val).ok();
                }
            }
            2 => {
                let (len, n2) = read_varint(sub.get(cur..)?)?;
                cur += n2 + (len as usize);
            }
            5 => cur += 4,
            1 => cur += 8,
            _ => return None,
        }
    }
    None
}

fn scan_proto_message_strings(bytes: &[u8], depth: usize, out: &mut Vec<String>) {
    if depth > 6 || out.len() >= 2048 {
        return;
    }
    let mut cur = 0usize;
    while cur < bytes.len() {
        let Some((tag, n1)) = read_varint(&bytes[cur..]) else {
            break;
        };
        cur += n1;
        match tag & 0x07 {
            0 => {
                let Some((_, n2)) = read_varint(bytes.get(cur..).unwrap_or(&[])) else {
                    break;
                };
                cur += n2;
            }
            1 => {
                if cur + 8 > bytes.len() {
                    break;
                }
                cur += 8;
            }
            5 => {
                if cur + 4 > bytes.len() {
                    break;
                }
                cur += 4;
            }
            2 => {
                let Some((len, n2)) = read_varint(bytes.get(cur..).unwrap_or(&[])) else {
                    break;
                };
                cur += n2;
                let len = len as usize;
                let Some(slice) = bytes.get(cur..cur.saturating_add(len)) else {
                    break;
                };
                cur += len;
                if is_clean_human_utf8(slice) {
                    if let Ok(s) = std::str::from_utf8(slice) {
                        let trimmed = s.trim();
                        if !trimmed.is_empty() {
                            out.push(trimmed.to_string());
                        }
                    }
                } else if len >= 2 {
                    scan_proto_message_strings(slice, depth + 1, out);
                }
            }
            _ => break,
        }
    }
}

fn is_clean_human_utf8(slice: &[u8]) -> bool {
    if slice.is_empty() || slice.len() > 65_536 {
        return false;
    }
    let Ok(s) = std::str::from_utf8(slice) else {
        return false;
    };
    s.chars()
        .all(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
        && s.chars().any(|c| c.is_alphanumeric())
}

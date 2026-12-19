//! A compact DEFLATE inflater (RFC 1951) plus the zlib wrapper
//! (RFC 1950) that portable document format FlateDecode streams use.
//!
//! Rust's standard library has no zlib, and this crate takes no external
//! dependencies, so decompression is implemented here. It handles stored,
//! fixed-Huffman, and dynamic-Huffman blocks, which covers what document
//! producers emit. The Adler-32 trailer is checked structurally (present)
//! but not verified; a corrupt stream surfaces as a decode error or as
//! text that fails citation verification downstream, never as a silently
//! trusted result.

struct BitReader<'a> {
    data: &'a [u8],
    byte_pos: usize,
    bit_pos: u32,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        BitReader {
            data,
            byte_pos: 0,
            bit_pos: 0,
        }
    }

    fn bits(&mut self, count: u32) -> Result<u32, String> {
        let mut value = 0u32;
        for i in 0..count {
            if self.byte_pos >= self.data.len() {
                return Err("unexpected end of compressed stream".to_string());
            }
            let bit = (self.data[self.byte_pos] >> self.bit_pos) & 1;
            value |= (bit as u32) << i;
            self.bit_pos += 1;
            if self.bit_pos == 8 {
                self.bit_pos = 0;
                self.byte_pos += 1;
            }
        }
        Ok(value)
    }

    fn align_to_byte(&mut self) {
        if self.bit_pos != 0 {
            self.bit_pos = 0;
            self.byte_pos += 1;
        }
    }
}

/// Canonical Huffman decoder built from per-symbol code lengths.
struct Huffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Huffman {
    fn new(lengths: &[u8]) -> Result<Huffman, String> {
        let mut counts = [0u16; 16];
        for &len in lengths {
            if len > 15 {
                return Err("invalid huffman code length".to_string());
            }
            counts[len as usize] += 1;
        }
        if counts[0] as usize == lengths.len() {
            return Err("empty huffman code".to_string());
        }
        // Check the code is not over-subscribed.
        let mut left: i32 = 1;
        for len in 1..16 {
            left <<= 1;
            left -= counts[len] as i32;
            if left < 0 {
                return Err("over-subscribed huffman code".to_string());
            }
        }
        let mut offsets = [0u16; 16];
        for len in 1..15 {
            offsets[len + 1] = offsets[len] + counts[len];
        }
        let total: usize = counts[1..].iter().map(|&c| c as usize).sum();
        let mut symbols = vec![0u16; total];
        for (symbol, &len) in lengths.iter().enumerate() {
            if len != 0 {
                symbols[offsets[len as usize] as usize] = symbol as u16;
                offsets[len as usize] += 1;
            }
        }
        Ok(Huffman { counts, symbols })
    }

    fn decode(&self, reader: &mut BitReader) -> Result<u16, String> {
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: i32 = 0;
        for len in 1..16 {
            code |= reader.bits(1)? as i32;
            let count = self.counts[len] as i32;
            if code - first < count {
                return Ok(self.symbols[(index + (code - first)) as usize]);
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err("invalid huffman code in stream".to_string())
    }
}

const LENGTH_BASE: [usize; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
    131, 163, 195, 227, 258,
];
const LENGTH_EXTRA: [u32; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [usize; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u32; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

fn inflate_block(
    reader: &mut BitReader,
    literal: &Huffman,
    distance: &Huffman,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    loop {
        let symbol = literal.decode(reader)?;
        match symbol {
            0..=255 => out.push(symbol as u8),
            256 => return Ok(()),
            257..=285 => {
                let idx = (symbol - 257) as usize;
                if idx >= LENGTH_BASE.len() {
                    return Err("invalid length symbol".to_string());
                }
                let length = LENGTH_BASE[idx] + reader.bits(LENGTH_EXTRA[idx])? as usize;
                let dist_symbol = distance.decode(reader)? as usize;
                if dist_symbol >= DIST_BASE.len() {
                    return Err("invalid distance symbol".to_string());
                }
                let dist = DIST_BASE[dist_symbol]
                    + reader.bits(DIST_EXTRA[dist_symbol])? as usize;
                if dist > out.len() {
                    return Err("distance points before start of output".to_string());
                }
                let start = out.len() - dist;
                for i in 0..length {
                    let byte = out[start + i];
                    out.push(byte);
                }
            }
            _ => return Err("invalid literal symbol".to_string()),
        }
    }
}

/// Decompress a raw DEFLATE stream.
pub fn inflate(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut reader = BitReader::new(data);
    let mut out = Vec::new();
    loop {
        let is_final = reader.bits(1)? == 1;
        let block_type = reader.bits(2)?;
        match block_type {
            0 => {
                reader.align_to_byte();
                if reader.byte_pos + 4 > data.len() {
                    return Err("truncated stored block".to_string());
                }
                let len = u16::from_le_bytes([
                    data[reader.byte_pos],
                    data[reader.byte_pos + 1],
                ]) as usize;
                let nlen = u16::from_le_bytes([
                    data[reader.byte_pos + 2],
                    data[reader.byte_pos + 3],
                ]);
                if len as u16 != !nlen {
                    return Err("stored block length check failed".to_string());
                }
                reader.byte_pos += 4;
                if reader.byte_pos + len > data.len() {
                    return Err("truncated stored block data".to_string());
                }
                out.extend_from_slice(&data[reader.byte_pos..reader.byte_pos + len]);
                reader.byte_pos += len;
            }
            1 => {
                let mut lit_lengths = [8u8; 288];
                lit_lengths[144..256].fill(9);
                lit_lengths[256..280].fill(7);
                let literal = Huffman::new(&lit_lengths)?;
                let distance = Huffman::new(&[5u8; 30])?;
                inflate_block(&mut reader, &literal, &distance, &mut out)?;
            }
            2 => {
                let hlit = reader.bits(5)? as usize + 257;
                let hdist = reader.bits(5)? as usize + 1;
                let hclen = reader.bits(4)? as usize + 4;
                const ORDER: [usize; 19] = [
                    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
                ];
                let mut code_lengths = [0u8; 19];
                for &slot in ORDER.iter().take(hclen) {
                    code_lengths[slot] = reader.bits(3)? as u8;
                }
                let code_huffman = Huffman::new(&code_lengths)?;
                let total = hlit + hdist;
                let mut lengths = vec![0u8; total];
                let mut i = 0;
                while i < total {
                    let symbol = code_huffman.decode(&mut reader)?;
                    match symbol {
                        0..=15 => {
                            lengths[i] = symbol as u8;
                            i += 1;
                        }
                        16 => {
                            if i == 0 {
                                return Err("repeat with no previous length".to_string());
                            }
                            let previous = lengths[i - 1];
                            let repeat = 3 + reader.bits(2)? as usize;
                            for _ in 0..repeat {
                                if i >= total {
                                    return Err("code lengths overflow".to_string());
                                }
                                lengths[i] = previous;
                                i += 1;
                            }
                        }
                        17 => {
                            let repeat = 3 + reader.bits(3)? as usize;
                            i += repeat;
                            if i > total {
                                return Err("code lengths overflow".to_string());
                            }
                        }
                        18 => {
                            let repeat = 11 + reader.bits(7)? as usize;
                            i += repeat;
                            if i > total {
                                return Err("code lengths overflow".to_string());
                            }
                        }
                        _ => return Err("invalid code length symbol".to_string()),
                    }
                }
                if lengths[256] == 0 {
                    return Err("missing end-of-block code".to_string());
                }
                let literal = Huffman::new(&lengths[..hlit])?;
                let distance = Huffman::new(&lengths[hlit..])?;
                inflate_block(&mut reader, &literal, &distance, &mut out)?;
            }
            _ => return Err("invalid deflate block type".to_string()),
        }
        if is_final {
            break;
        }
    }
    Ok(out)
}

/// Decompress a zlib stream (2-byte header, DEFLATE body, Adler-32
/// trailer). This is the FlateDecode format.
pub fn inflate_zlib(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() < 6 {
        return Err("zlib stream too short".to_string());
    }
    let cmf = data[0];
    let flg = data[1];
    if (cmf as u16 * 256 + flg as u16) % 31 != 0 {
        return Err("zlib header check failed".to_string());
    }
    if cmf & 0x0f != 8 {
        return Err("unsupported zlib compression method".to_string());
    }
    if flg & 0x20 != 0 {
        return Err("preset dictionary zlib streams are not supported".to_string());
    }
    inflate(&data[2..data.len() - 4])
}

#[cfg(test)]
mod tests {
    use super::*;

    // zlib stream for "hello hello hello" produced with a fixed-Huffman
    // block; verified against a reference encoder during development.
    const HELLO_ZLIB: [u8; 16] = [
        0x78, 0x9c, 0xcb, 0x48, 0xcd, 0xc9, 0xc9, 0x57, 0xc8, 0x40, 0x90, 0x00, 0x3a, 0x2e, 0x06,
        0x7d,
    ];

    #[test]
    fn inflates_zlib_stream() {
        let out = inflate_zlib(&HELLO_ZLIB).unwrap();
        assert_eq!(out, b"hello hello hello");
    }

    #[test]
    fn rejects_bad_header() {
        assert!(inflate_zlib(&[0x00, 0x00, 0x00, 0x00, 0x00, 0x00]).is_err());
    }

    #[test]
    fn rejects_truncated_stream() {
        assert!(inflate(&[0xff]).is_err());
    }

    #[test]
    fn stored_block_round_trip_shape() {
        // Final stored block: header byte 0x01, LEN=3, NLEN, then "abc".
        let data = [0x01, 0x03, 0x00, 0xfc, 0xff, b'a', b'b', b'c'];
        assert_eq!(inflate(&data).unwrap(), b"abc");
    }
}

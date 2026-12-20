//! Panasonic RW2 pixel data (the 12-bit format with 14 pixels in 16 bytes).
//!
//! `rawler` 0.8.0 decodes this format too, but where a packet wraps around inside its 16 KB block it takes one
//! byte from the following block. That damages some 3000 pixels per photo, visible as blue or black dots.
//! The pixels are therefore decoded again here; the result is used only if it agrees with `rawler` elsewhere.

use rayon::prelude::*;

const BLOCK: usize = 0x4000;
/// Where the data of a block starts; the part before it belongs to the block's end.
const START: usize = 0x1ff8;
const PIXELS: usize = 14;
const BYTES: usize = 16;
/// Largest share of pixels that may differ from `rawler`'s result.
const MAX_DIFFERENT: f64 = 0.002;

fn u16_at(b: &[u8], o: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?) as usize)
}
fn u32_at(b: &[u8], o: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?) as usize)
}

/// Start of the pixel data (tag 0x118) if this is an RW2 file.
fn data_offset(file: &[u8]) -> Option<usize> {
    if file.get(..4)? != b"IIU\0" {
        return None;
    }
    let ifd = u32_at(file, 4)?;
    (0..u16_at(file, ifd)?)
        .map(|i| ifd + 2 + 12 * i)
        .find(|&e| u16_at(file, e) == Some(0x118))
        .and_then(|e| u32_at(file, e + 8))
}

/// The 14 pixels of one packet. Its bits are read from the highest to the lowest.
fn unpack(packet: u128) -> [u16; PIXELS] {
    let mut left = 128u32;
    let mut bits = |n: u32| {
        left -= n;
        (packet >> left) as i32 & ((1 << n) - 1)
    };
    let mut out = [0u16; PIXELS];
    // Two interleaved colours, each coded as differences to its previous pixel.
    let (mut pred, mut started) = ([0i32; 2], [false; 2]);
    let mut shift = 0;
    for (i, o) in out.iter_mut().enumerate() {
        let c = i % 2;
        if i % 3 == 2 {
            shift = 4 >> (3 - bits(2));
        }
        if started[c] {
            let d = bits(8);
            if d != 0 {
                pred[c] -= 0x80 << shift;
                if pred[c] < 0 || shift == 4 {
                    pred[c] &= (1 << shift) - 1;
                }
                pred[c] += d << shift;
            }
        } else {
            let high = bits(8);
            started[c] = high != 0;
            if started[c] || i > 11 {
                pred[c] = high << 4 | bits(4);
            }
        }
        *o = pred[c] as u16;
    }
    out
}

/// Decodes the pixels of `file` again. `None` when the file is in another format or the result does not
/// match `check`, the pixels `rawler` found.
pub fn decode(file: &[u8], width: usize, check: &[u16]) -> Option<Vec<u16>> {
    if width == 0 || !width.is_multiple_of(PIXELS) || !check.len().is_multiple_of(width) {
        return None;
    }
    let data = file.get(data_offset(file)?..)?;
    let per_block = BLOCK / BYTES;
    let mut out = vec![0u16; check.len()];
    out.par_chunks_mut(PIXELS).enumerate().for_each(|(k, px)| {
        let block = k / per_block * BLOCK;
        let first = k % per_block * BYTES + START;
        let bytes: [u8; BYTES] =
            std::array::from_fn(|i| *data.get(block + (first + i) % BLOCK).unwrap_or(&0));
        px.copy_from_slice(&unpack(u128::from_le_bytes(bytes)));
    });
    let different = out.par_iter().zip(check).filter(|(a, b)| a != b).count();
    (different as f64 <= check.len() as f64 * MAX_DIFFERENT).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Packs 14 values without loss of the top 8 bits (shift 4 everywhere).
    fn pack(v: [u16; PIXELS]) -> u128 {
        let (mut p, mut left) = (0u128, 128);
        let mut put = |x: u16, n: u32| {
            left -= n;
            p |= (x as u128) << left;
        };
        for (i, &x) in v.iter().enumerate() {
            if i % 3 == 2 {
                put(3, 2);
            }
            put(x >> 4, 8);
            if i < 2 {
                put(x & 15, 4);
            }
        }
        p
    }

    /// A small file: RW2 header, one tag, then whole blocks.
    fn file(packets: &[u128]) -> Vec<u8> {
        let mut f = b"IIU\0\x08\0\0\0\x01\0\x18\x01\x04\0\x01\0\0\0\x20\0\0\0".to_vec();
        f.resize(0x20, 0);
        let blocks = packets.len().div_ceil(BLOCK / BYTES);
        let mut data = vec![0u8; blocks * BLOCK];
        for (k, p) in packets.iter().enumerate() {
            let (b, g) = (k / (BLOCK / BYTES), k % (BLOCK / BYTES));
            for (i, v) in p.to_le_bytes().into_iter().enumerate() {
                data[b * BLOCK + (g * BYTES + START + i) % BLOCK] = v;
            }
        }
        f.extend(data);
        f
    }

    #[test]
    fn every_packet_survives_the_block_wrap() {
        let want: Vec<[u16; PIXELS]> = (0..2048u16)
            .map(|k| std::array::from_fn(|i| 0x100 + (k.wrapping_mul(31) + i as u16 * 16) % 0xe00))
            // Later pixels of a colour keep the low 4 bits of its first one.
            .map(|v: [u16; PIXELS]| std::array::from_fn(|i| v[i] & !15 | v[i % 2] & 15))
            .collect();
        let f = file(&want.iter().map(|&v| pack(v)).collect::<Vec<_>>());
        let flat: Vec<u16> = want.concat();
        assert_eq!(decode(&f, 28, &flat), Some(flat.clone()));
        // A few damaged pixels in the comparison are tolerated and corrected, many are not.
        let mut check = flat.clone();
        check[5000..5020].fill(3840);
        assert_eq!(decode(&f, 28, &check), Some(flat.clone()));
        check[..4000].fill(0);
        assert_eq!(decode(&f, 28, &check), None);
    }

    #[test]
    fn other_files_are_left_alone() {
        assert_eq!(decode(b"II*\0\x08\0\0\0", 14, &[0; 14]), None);
        assert_eq!(decode(&[], 14, &[0; 14]), None);
    }
}

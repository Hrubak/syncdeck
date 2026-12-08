//! QuickXorHash: the content hash SharePoint / OneDrive for Business keeps for every file
//! (`file.hashes.quickXorHash`, base64 of 20 bytes). Port of Microsoft's reference
//! implementation: each byte is XORed into a 160-bit register at bit offset (position * 11)
//! mod 160, wrapping around; the file length (little-endian u64) is XORed into the last 8 bytes.

use base64::Engine as _;

const WIDTH: usize = 160;
const SHIFT: usize = 11;
const CELLS: usize = (WIDTH - 1) / 64 + 1;

#[derive(Clone)]
pub struct QuickXor {
    data: [u64; CELLS],
    shift_so_far: usize,
    length: u64,
}

impl Default for QuickXor {
    fn default() -> Self {
        Self::new()
    }
}

impl QuickXor {
    pub fn new() -> Self {
        QuickXor { data: [0; CELLS], shift_so_far: 0, length: 0 }
    }

    pub fn update(&mut self, bytes: &[u8]) {
        let cb = bytes.len();
        let mut idx = self.shift_so_far / 64;
        let mut off = self.shift_so_far % 64;
        for i in 0..cb.min(WIDTH) {
            let is_last = idx == CELLS - 1;
            let bits = if is_last { WIDTH % 64 } else { 64 };
            if off <= bits - 8 {
                let mut j = i;
                while j < cb {
                    self.data[idx] ^= (bytes[j] as u64) << off;
                    j += WIDTH;
                }
            } else {
                // The byte straddles two cells (or wraps from the last cell to the first).
                let idx2 = if is_last { 0 } else { idx + 1 };
                let low = bits - off;
                let mut x: u8 = 0;
                let mut j = i;
                while j < cb {
                    x ^= bytes[j];
                    j += WIDTH;
                }
                self.data[idx] ^= (x as u64) << off;
                self.data[idx2] ^= (x as u64) >> low;
            }
            off += SHIFT;
            while off >= bits {
                idx = if is_last { 0 } else { idx + 1 };
                off -= bits;
            }
        }
        self.shift_so_far = (self.shift_so_far + SHIFT * (cb % WIDTH)) % WIDTH;
        self.length += cb as u64;
    }

    /// Bytes hashed so far.
    pub fn length(&self) -> u64 {
        self.length
    }

    pub fn finish(&self) -> [u8; WIDTH / 8] {
        let mut out = [0u8; WIDTH / 8];
        for i in 0..CELLS - 1 {
            out[i * 8..i * 8 + 8].copy_from_slice(&self.data[i].to_le_bytes());
        }
        let last = (CELLS - 1) * 8;
        out[last..].copy_from_slice(&self.data[CELLS - 1].to_le_bytes()[..WIDTH / 8 - last]);
        for (i, b) in self.length.to_le_bytes().iter().enumerate() {
            out[WIDTH / 8 - 8 + i] ^= b;
        }
        out
    }

    pub fn base64(&self) -> String {
        base64::engine::general_purpose::STANDARD.encode(self.finish())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Straight from the definition: a 160-bit cyclic register, one bit at a time.
    fn naive(data: &[u8]) -> [u8; 20] {
        let mut bits = [false; WIDTH];
        for (p, &b) in data.iter().enumerate() {
            let s = (p * SHIFT) % WIDTH;
            for k in 0..8 {
                if b >> k & 1 == 1 {
                    let at = (s + k) % WIDTH;
                    bits[at] = !bits[at];
                }
            }
        }
        let mut out = [0u8; 20];
        for (k, &on) in bits.iter().enumerate() {
            if on {
                out[k / 8] |= 1 << (k % 8);
            }
        }
        for (i, b) in (data.len() as u64).to_le_bytes().iter().enumerate() {
            out[12 + i] ^= b;
        }
        out
    }

    fn pseudo(n: usize) -> Vec<u8> {
        let mut x: u32 = 0x9e37_79b9;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect()
    }

    #[test]
    fn empty_is_all_zero() {
        assert_eq!(QuickXor::new().base64(), "AAAAAAAAAAAAAAAAAAAAAAAAAAA=");
    }

    #[test]
    fn matches_the_definition() {
        for n in [1, 2, 7, 19, 20, 21, 159, 160, 161, 319, 320, 1000, 4099] {
            let d = pseudo(n);
            let mut h = QuickXor::new();
            h.update(&d);
            assert_eq!(h.finish(), naive(&d), "length {n}");
        }
    }

    #[test]
    fn chunking_does_not_change_the_hash() {
        let d = pseudo(1_000_003);
        let mut one = QuickXor::new();
        one.update(&d);
        for chunk in [1usize, 7, 160, 161, 65_536, 1 << 20] {
            let mut h = QuickXor::new();
            for c in d.chunks(chunk) {
                h.update(c);
            }
            assert_eq!(h.base64(), one.base64(), "chunk {chunk}");
        }
    }
}

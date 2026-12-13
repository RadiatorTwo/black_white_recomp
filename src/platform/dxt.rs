//! S3TC block compression (DXT1-5), the FOURCC surfaces Black & White makes for its compressed
//! textures and then blits into ones of a plain format: decompressed here to ARGB8888.

pub const DXT1: u32 = u32::from_le_bytes(*b"DXT1");
pub const DXT2: u32 = u32::from_le_bytes(*b"DXT2");
pub const DXT3: u32 = u32::from_le_bytes(*b"DXT3");
pub const DXT4: u32 = u32::from_le_bytes(*b"DXT4");
pub const DXT5: u32 = u32::from_le_bytes(*b"DXT5");

/// Whether `fourcc` is one of the DXT formats.
pub fn is_dxt(fourcc: u32) -> bool {
    matches!(fourcc, DXT1 | DXT2 | DXT3 | DXT4 | DXT5)
}

/// Bytes of one 4x4 block.
pub fn block_bytes(fourcc: u32) -> u32 {
    if fourcc == DXT1 { 8 } else { 16 }
}

/// 565 as 8-bit r, g, b.
fn rgb565(c: u16) -> [u32; 3] {
    let (r, g, b) = ((c >> 11) as u32 & 31, (c >> 5) as u32 & 63, c as u32 & 31);
    [r << 3 | r >> 2, g << 2 | g >> 4, b << 3 | b >> 2]
}

fn le16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}

/// The 16 colours (ARGB, alpha 255 or, for DXT1's three-colour blocks, 0 for index 3) of a
/// colour block.
fn colors(b: &[u8], dxt1: bool) -> [u32; 16] {
    let (c0, c1) = (le16(b, 0), le16(b, 2));
    let (p, q) = (rgb565(c0), rgb565(c1));
    let mix = |a: u32, b: u32, wa: u32, wb: u32| (a * wa + b * wb) / (wa + wb);
    let four = !dxt1 || c0 > c1;
    let pal: [Option<[u32; 3]>; 4] = [
        Some(p),
        Some(q),
        Some(if four { [0, 1, 2].map(|k| mix(p[k], q[k], 2, 1)) } else { [0, 1, 2].map(|k| mix(p[k], q[k], 1, 1)) }),
        if four { Some([0, 1, 2].map(|k| mix(p[k], q[k], 1, 2))) } else { None },
    ];
    let idx = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
    std::array::from_fn(|i| match pal[(idx >> (2 * i) & 3) as usize] {
        Some([r, g, b]) => 0xff00_0000 | r << 16 | g << 8 | b,
        None => 0,
    })
}

/// The 16 alpha values of a DXT4/5 alpha block.
fn interpolated_alpha(b: &[u8]) -> [u32; 16] {
    let (a0, a1) = (b[0] as u32, b[1] as u32);
    let pal: [u32; 8] = std::array::from_fn(|i| match i {
        0 => a0,
        1 => a1,
        _ if a0 > a1 => ((8 - i as u32) * a0 + (i as u32 - 1) * a1) / 7,
        6 => 0,
        7 => 255,
        _ => ((6 - i as u32) * a0 + (i as u32 - 1) * a1) / 5,
    });
    let bits = (0..6).fold(0u64, |v, k| v | (b[2 + k] as u64) << (8 * k));
    std::array::from_fn(|i| pal[(bits >> (3 * i) & 7) as usize])
}

/// `w` x `h` ARGB8888 pixels, row by row, of the blocks in `data` (rows of blocks, each row
/// `pitch` bytes).
pub fn decode(fourcc: u32, data: &[u8], pitch: usize, w: u32, h: u32) -> Vec<u32> {
    let (w, h) = (w as usize, h as usize);
    let bb = block_bytes(fourcc) as usize;
    let mut out = vec![0; w * h];
    for by in 0..h.div_ceil(4) {
        for bx in 0..w.div_ceil(4) {
            let o = by * pitch + bx * bb;
            let Some(b) = data.get(o..o + bb) else { continue };
            let px: [u32; 16] = match fourcc {
                DXT1 => colors(b, true),
                DXT2 | DXT3 => {
                    let c = colors(&b[8..], false);
                    let a = u64::from_le_bytes(b[..8].try_into().unwrap());
                    std::array::from_fn(|i| c[i] & 0xff_ffff | ((a >> (4 * i) & 15) as u32 * 17) << 24)
                }
                _ => {
                    let c = colors(&b[8..], false);
                    let a = interpolated_alpha(b);
                    std::array::from_fn(|i| c[i] & 0xff_ffff | a[i] << 24)
                }
            };
            for (i, &v) in px.iter().enumerate() {
                let (x, y) = (bx * 4 + i % 4, by * 4 + i / 4);
                if x < w && y < h {
                    out[y * w + x] = v;
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dxt1_four_colours() {
        // red and blue, indices 0, 1, 2, 3 in the first row, the rest 0
        let b = [0x00, 0xf8, 0x1f, 0x00, 0b11_10_01_00, 0, 0, 0];
        let px = decode(DXT1, &b, 8, 4, 4);
        assert_eq!(&px[..4], &[0xffff0000, 0xff0000ff, 0xffaa0055, 0xff5500aa]);
        assert_eq!(px[4], 0xffff0000);
    }

    #[test]
    fn dxt1_transparent() {
        // c0 <= c1: three colours and transparent black
        let b = [0x1f, 0x00, 0x00, 0xf8, 0b11_10_01_00, 0, 0, 0];
        let px = decode(DXT1, &b, 8, 4, 4);
        assert_eq!(px[2], 0xff7f007f);
        assert_eq!(px[3], 0);
    }

    #[test]
    fn dxt3_alpha() {
        let mut b = [0u8; 16];
        b[0] = 0xf0; // pixel 0 alpha 0, pixel 1 alpha 15
        b[8..12].copy_from_slice(&[0xff, 0xff, 0xff, 0xff]); // white
        let px = decode(DXT3, &b, 16, 4, 4);
        assert_eq!(px[0], 0x00ffffff);
        assert_eq!(px[1], 0xffffffff);
    }

    #[test]
    fn dxt5_alpha() {
        let mut b = [0u8; 16];
        b[0] = 255;
        b[1] = 0;
        b[2] = 0b001_000; // pixel 0: index 0 (255), pixel 1: index 1 (0)
        let px = decode(DXT5, &b, 16, 4, 4);
        assert_eq!(px[0] >> 24, 255);
        assert_eq!(px[1] >> 24, 0);
    }
}

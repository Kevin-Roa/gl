/// 4x4 ordered-dither matrix, values 0..16.
pub const BAYER: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];

/// Threshold for pixel (x, y), in 0..16.
#[inline]
pub fn threshold(x: usize, y: usize) -> u8 {
    BAYER[(y & 3) * 4 + (x & 3)]
}

/// Quantize a 0..=1 intensity to level 0..=4 with ordered dithering.
#[inline]
pub fn quantize(val: f32, x: usize, y: usize) -> u8 {
    let lv = (val * 4.0 + threshold(x, y) as f32 / 16.0).floor();
    lv.clamp(0.0, 4.0) as u8
}

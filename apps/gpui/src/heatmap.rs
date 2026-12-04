//! Waterfall / strip images: dB rows from a ring buffer mapped through a 256-entry palette
//! (`sa_shaders::palette_rgba`) into a BGRA buffer, the pixel order GPUI's `RenderImage` wants.

use crate::ring::RingBuffer;

pub type Palette = [u8; sa_shaders::PALETTE_LEN * 4];

/// Load a theme palette by name, falling back to `tron-ice`.
pub fn palette(name: &str) -> Palette {
    sa_shaders::palette_rgba(name)
        .or_else(|| sa_shaders::palette_rgba("tron-ice"))
        .expect("tron-ice palette exists")
}

/// Palette index for `db` in `range` (NaN maps to the floor).
#[inline]
pub fn palette_index(db: f32, (lo, hi): (f32, f32)) -> usize {
    let span = (hi - lo).max(1e-3);
    let t = ((db - lo) / span).clamp(0.0, 1.0);
    let t = if t.is_nan() { 0.0 } else { t };
    (t * (sa_shaders::PALETTE_LEN - 1) as f32).round() as usize
}

#[inline]
fn put_bgra(out: &mut [u8; 4], pal: &Palette, idx: usize) {
    let p = &pal[idx * 4..idx * 4 + 4];
    out[0] = p[2];
    out[1] = p[1];
    out[2] = p[0];
    out[3] = 255;
}

/// Resample a dB row to `width` columns: max-hold when shrinking, nearest when growing.
pub fn resample_row(db: &[f32], width: usize) -> Vec<f32> {
    if width == 0 || db.is_empty() {
        return vec![f32::NAN; width];
    }
    if db.len() == width {
        return db.to_vec();
    }
    if db.len() > width {
        return sa_dsp::decimate_max(db, width);
    }
    (0..width)
        .map(|x| db[(x * db.len() / width).min(db.len() - 1)])
        .collect()
}

/// Waterfall: newest row at the top (y = 0), one image row per history row. Rows not yet
/// filled are painted with palette entry 0. Every row must already be `width` wide.
pub fn build_waterfall_bgra(
    rows: &RingBuffer<Vec<f32>>,
    width: usize,
    height: usize,
    pal: &Palette,
    range: (f32, f32),
) -> Vec<u8> {
    let mut out = vec![0u8; width * height * 4];
    for px in out.as_chunks_mut::<4>().0 {
        put_bgra(px, pal, 0);
    }
    for (y, row) in rows.iter_newest().take(height).enumerate() {
        let line = &mut out[y * width * 4..(y + 1) * width * 4];
        for (x, px) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let v = row.get(x).copied().unwrap_or(f32::NAN);
            put_bgra(px, pal, palette_index(v, range));
        }
    }
    out
}

/// Strip plot: x = time (oldest left, newest at the right edge), y = band (lowest band at
/// the bottom). `columns` is the image width (history length).
pub fn build_strip_bgra(
    cols: &RingBuffer<Vec<f32>>,
    bands: usize,
    columns: usize,
    pal: &Palette,
    range: (f32, f32),
) -> Vec<u8> {
    let mut out = vec![0u8; bands * columns * 4];
    for px in out.as_chunks_mut::<4>().0 {
        put_bgra(px, pal, 0);
    }
    let n = cols.len().min(columns);
    let x0 = columns - n;
    for (i, col) in cols.iter().skip(cols.len() - n).enumerate() {
        let x = x0 + i;
        for b in 0..bands {
            let y = bands - 1 - b;
            let v = col.get(b).copied().unwrap_or(f32::NAN);
            let px = &mut out.as_chunks_mut::<4>().0[y * columns + x];
            put_bgra(px, pal, palette_index(v, range));
        }
    }
    out
}

/// Convert tightly packed RGBA to BGRA in place.
pub fn rgba_to_bgra(buf: &mut [u8]) {
    for px in buf.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pal() -> Palette {
        palette("tron-ice")
    }

    fn rgb_at(img: &[u8], w: usize, x: usize, y: usize) -> [u8; 3] {
        let o = (y * w + x) * 4;
        [img[o + 2], img[o + 1], img[o]]
    }

    #[test]
    fn g01_waterfall_newest_row_on_top_and_bgra() {
        let p = pal();
        let mut rows = RingBuffer::new(4);
        rows.push(vec![-100.0, -100.0]); // oldest
        rows.push(vec![0.0, -50.0]); // newest
        let img = build_waterfall_bgra(&rows, 2, 4, &p, (-100.0, 0.0));
        assert_eq!(img.len(), 2 * 4 * 4);
        let top = [p[255 * 4], p[255 * 4 + 1], p[255 * 4 + 2]];
        assert_eq!(
            rgb_at(&img, 2, 0, 0),
            top,
            "newest row, 0 dB -> palette top"
        );
        let mid = palette_index(-50.0, (-100.0, 0.0));
        assert_eq!(
            rgb_at(&img, 2, 1, 0),
            [p[mid * 4], p[mid * 4 + 1], p[mid * 4 + 2]]
        );
        let floor = [p[0], p[1], p[2]];
        assert_eq!(rgb_at(&img, 2, 0, 1), floor, "older row below");
        assert_eq!(rgb_at(&img, 2, 1, 3), floor, "unfilled rows are floor");
        assert!(img.as_chunks::<4>().0.iter().all(|px| px[3] == 255));
    }

    #[test]
    fn g01_waterfall_handles_nan_short_rows_and_clamps() {
        let p = pal();
        let mut rows = RingBuffer::new(2);
        rows.push(vec![f32::NAN, 50.0]);
        rows.push(vec![-500.0]); // short row
        let img = build_waterfall_bgra(&rows, 2, 2, &p, (-100.0, 0.0));
        let floor = [p[0], p[1], p[2]];
        let top = [p[1020], p[1021], p[1022]];
        assert_eq!(rgb_at(&img, 2, 0, 0), floor);
        assert_eq!(rgb_at(&img, 2, 1, 0), floor, "missing column");
        assert_eq!(rgb_at(&img, 2, 0, 1), floor, "NaN");
        assert_eq!(rgb_at(&img, 2, 1, 1), top, "clamped high");
    }

    #[test]
    fn g01_strip_newest_column_right_low_band_bottom() {
        let p = pal();
        let mut cols = RingBuffer::new(8);
        cols.push(vec![0.0, -100.0, -100.0]);
        let img = build_strip_bgra(&cols, 3, 4, &p, (-100.0, 0.0));
        let top = [p[1020], p[1021], p[1022]];
        let floor = [p[0], p[1], p[2]];
        assert_eq!(
            rgb_at(&img, 4, 3, 2),
            top,
            "band 0 at the bottom, newest at right"
        );
        assert_eq!(rgb_at(&img, 4, 3, 0), floor);
        assert_eq!(rgb_at(&img, 4, 0, 2), floor, "older columns empty");
    }

    #[test]
    fn g01_resample_and_swizzle() {
        assert_eq!(resample_row(&[1.0, 5.0, 2.0, 3.0], 2), vec![5.0, 3.0]);
        assert_eq!(resample_row(&[1.0, 2.0], 4), vec![1.0, 1.0, 2.0, 2.0]);
        assert_eq!(resample_row(&[1.0], 1), vec![1.0]);
        assert!(resample_row(&[], 2).iter().all(|v| v.is_nan()));
        let mut px = [1, 2, 3, 4, 5, 6, 7, 8];
        rgba_to_bgra(&mut px);
        assert_eq!(px, [3, 2, 1, 4, 7, 6, 5, 8]);
        assert_eq!(palette_index(-100.0, (-100.0, 0.0)), 0);
        assert_eq!(palette_index(0.0, (-100.0, 0.0)), 255);
        assert_eq!(palette_index(f32::NAN, (-100.0, 0.0)), 0);
        assert_eq!(palette_index(f32::INFINITY, (-100.0, 0.0)), 255);
    }

    #[test]
    fn g01_unknown_palette_falls_back() {
        assert_eq!(palette("no-such-palette"), palette("tron-ice"));
        assert_ne!(palette("tron-ember"), palette("tron-ice"));
    }
}

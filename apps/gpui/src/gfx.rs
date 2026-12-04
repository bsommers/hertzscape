//! BGRA buffers → GPUI images.

use std::sync::Arc;

use gpui::RenderImage;
use smallvec::SmallVec;

/// Wrap a tightly packed BGRA buffer as a GPUI image. `None` if the size does not match.
pub fn render_image(w: u32, h: u32, bgra: Vec<u8>) -> Option<Arc<RenderImage>> {
    if w == 0 || h == 0 || bgra.len() != (w as usize) * (h as usize) * 4 {
        return None;
    }
    let buf = image::RgbaImage::from_raw(w, h, bgra)?;
    let frame = image::Frame::new(buf);
    Some(Arc::new(RenderImage::new(SmallVec::from_elem(frame, 1))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn g01_render_image_wraps_bgra() {
        let img = render_image(2, 1, vec![1, 2, 3, 255, 4, 5, 6, 255]).unwrap();
        assert_eq!(img.as_bytes(0).unwrap(), &[1, 2, 3, 255, 4, 5, 6, 255]);
        assert_eq!(img.frame_count(), 1);
        assert!(render_image(2, 2, vec![0; 8]).is_none());
        assert!(render_image(0, 2, vec![]).is_none());
    }
}

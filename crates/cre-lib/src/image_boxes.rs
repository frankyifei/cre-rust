//! Visible device-pixel area of images the renderer paints itself.

/// Visible device-pixel area of the images the renderer paints itself.
///
/// `paint_page` reports how much of the page an image covers, and KOReader uses
/// that to dither image pages and to request a full refresh. A placeholder is
/// not in the scene, so its area has to be added back.
pub(crate) fn placed_image_area(
    images: &[cre_paint::PlacedImage],
    width: u32,
    height: u32,
) -> usize {
    let mut area = 0.0f64;
    for image in images {
        let left = f64::from(image.x).max(0.0);
        let top = f64::from(image.y).max(0.0);
        let right = (f64::from(image.x) + f64::from(image.width)).min(f64::from(width));
        let bottom = (f64::from(image.y) + f64::from(image.height)).min(f64::from(height));
        if right > left && bottom > top {
            area += (right - left) * (bottom - top);
        }
    }
    area.ceil() as usize
}

//! Coverage-mask helpers shared by scene rasterisation and image fills.

use std::sync::Arc;

use kurbo::{Affine, BezPath, PathEl, Shape};
use peniko::Fill;
use tiny_skia::{FillRule, IntRect, Mask, PathBuilder, Rect as SkRect, Transform};

use super::AnyFill;
pub(crate) fn shape_mask(
    path: &BezPath,
    transform: Affine,
    fill: Fill,
    width: u32,
    height: u32,
) -> Option<Mask> {
    shape_mask_with_aa(path, transform, fill, width, height, true)
}

pub(crate) fn shape_mask_with_aa(
    path: &BezPath,
    transform: Affine,
    fill: Fill,
    width: u32,
    height: u32,
    anti_alias: bool,
) -> Option<Mask> {
    // A plain axis-aligned rectangle covering the whole page clips nothing.
    // Skipping it avoids allocating a full-page coverage mask for the very
    // common "clip an overflow box that happens to fill the page" case.
    if is_full_page_rect(path, width, height) {
        return None;
    }
    let sk_path = to_skia_path(path, transform)?;
    let mut mask = Mask::new(width, height)?;
    let rule = match fill {
        AnyFill::NonZero => FillRule::Winding,
        AnyFill::EvenOdd => FillRule::EvenOdd,
    };
    mask.fill_path(&sk_path, rule, anti_alias, Transform::identity());
    Some(mask)
}

fn is_full_page_rect(path: &BezPath, width: u32, height: u32) -> bool {
    let bbox = path.bounding_box();
    let (x0, y0, x1, y1) = (bbox.x0, bbox.y0, bbox.x1, bbox.y1);
    if x0 > 0.0 || y0 > 0.0 || x1 < width as f64 || y1 < height as f64 {
        return false;
    }
    let corner = |x: f64, y: f64| {
        ((x - x0).abs() < 0.01 || (x - x1).abs() < 0.01)
            && ((y - y0).abs() < 0.01 || (y - y1).abs() < 0.01)
    };
    let mut vertices = 0;
    let mut seen = [false; 4];
    let mut area: f64 = 0.0;
    let mut first: Option<kurbo::Point> = None;
    let mut previous: Option<kurbo::Point> = None;
    for el in path.elements() {
        match el {
            kurbo::PathEl::MoveTo(p) | kurbo::PathEl::LineTo(p) => {
                if !corner(p.x, p.y) {
                    return false;
                }
                vertices += 1;
                let bits = [
                    (p.x - x0).abs() < 0.01,
                    (p.x - x1).abs() < 0.01,
                    (p.y - y0).abs() < 0.01,
                    (p.y - y1).abs() < 0.01,
                ];
                if bits[0] && bits[2] {
                    seen[0] = true;
                }
                if bits[1] && bits[2] {
                    seen[1] = true;
                }
                if bits[1] && bits[3] {
                    seen[2] = true;
                }
                if bits[0] && bits[3] {
                    seen[3] = true;
                }
                first.get_or_insert(*p);
                if let Some(prev) = previous {
                    area += prev.x * p.y - p.x * prev.y;
                }
                previous = Some(*p);
            }
            kurbo::PathEl::ClosePath => {
                if let (Some(start), Some(prev)) = (first, previous) {
                    area += prev.x * start.y - start.x * prev.y;
                }
            }
            _ => return false,
        }
    }
    // Requiring all four corners plus the full rectangle area rules out
    // triangles and self-intersecting polygons whose bounding box happens to
    // fill the page.
    let page_area = (x1 - x0) * (y1 - y0);
    vertices >= 4
        && seen.iter().all(|flag| *flag)
        && (area.abs() - page_area).abs() <= page_area * 0.01 + 1.0
}

/// Copies `rect` out of a page-sized mask, so a tile has the parent clip in
/// its own coordinates.
pub(crate) fn crop_mask(mask: &Mask, rect: IntRect) -> Option<Arc<Mask>> {
    let mut out = Mask::new(rect.width(), rect.height())?;
    let source = mask.data();
    let source_width = mask.width() as usize;
    let width = rect.width() as usize;
    let x = rect.x() as usize;
    let y = rect.y() as usize;
    let destination = out.data_mut();
    for row in 0..rect.height() as usize {
        let start = (y + row) * source_width + x;
        destination[row * width..(row + 1) * width].copy_from_slice(&source[start..start + width]);
    }
    Some(Arc::new(out))
}

pub(crate) fn intersect_optional(current: Option<&Mask>, new: Option<Mask>) -> Option<Mask> {
    match (current, new) {
        (None, new) => new,
        (Some(current), None) => Some(current.clone()),
        (Some(current), Some(mut new)) => {
            for (dst, src) in new.data_mut().iter_mut().zip(current.data()) {
                *dst = ((u16::from(*dst) * u16::from(*src)) / 255) as u8;
            }
            Some(new)
        }
    }
}

pub(crate) fn full_page_path(width: u32, height: u32) -> Option<tiny_skia::Path> {
    let mut builder = PathBuilder::new();
    builder.push_rect(SkRect::from_ltrb(0.0, 0.0, width as f32, height as f32)?);
    builder.finish()
}

pub(crate) fn to_skia_path(shape: &BezPath, transform: Affine) -> Option<tiny_skia::Path> {
    let mut builder = PathBuilder::new();
    for el in shape.elements() {
        let el = apply_el(*el, transform);
        match el {
            PathEl::MoveTo(p) => builder.move_to(p.x as f32, p.y as f32),
            PathEl::LineTo(p) => builder.line_to(p.x as f32, p.y as f32),
            PathEl::QuadTo(p1, p2) => {
                builder.quad_to(p1.x as f32, p1.y as f32, p2.x as f32, p2.y as f32)
            }
            PathEl::CurveTo(p1, p2, p3) => builder.cubic_to(
                p1.x as f32,
                p1.y as f32,
                p2.x as f32,
                p2.y as f32,
                p3.x as f32,
                p3.y as f32,
            ),
            PathEl::ClosePath => builder.close(),
        }
    }
    builder.finish()
}

fn apply_el(el: PathEl, transform: Affine) -> PathEl {
    match el {
        PathEl::MoveTo(p) => PathEl::MoveTo(transform * p),
        PathEl::LineTo(p) => PathEl::LineTo(transform * p),
        PathEl::QuadTo(p1, p2) => PathEl::QuadTo(transform * p1, transform * p2),
        PathEl::CurveTo(p1, p2, p3) => {
            PathEl::CurveTo(transform * p1, transform * p2, transform * p3)
        }
        PathEl::ClosePath => PathEl::ClosePath,
    }
}

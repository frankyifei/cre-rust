//! Filter execution, layer masks and blur helpers for the rasteriser.

use anyrender::MaskMode;
use anyrender::filters::{
    EdgeMode, Filter, FilterEffect, FilterGraphNode, FilterInput, FilterSource,
    component_transfer::TransferFunction,
    composite::{ArithmeticCompositeOperator, CompositeOperator},
    morphology::MorphologyOperator,
};
use kurbo::{Affine, BezPath, Shape};
use peniko::{Color, Fill as AnyFill, Mix};
use tiny_skia::{
    BlendMode as SkBlendMode, FilterQuality, IntRect, Mask, Pixmap, PixmapPaint, Transform,
};

use crate::{draw_fill, shape_mask};

/// What part of the page a filtered layer can affect.
pub(super) enum FilterRegion {
    /// The layer's clip does not intersect the page: nothing it draws can be
    /// seen, so neither the bitmap nor the filter is needed.
    OffPage,
    /// The part of the page the filter can reach.
    Rect(IntRect),
    /// The whole page (no saving to be had).
    Page,
}

/// Device-space rect a filtered layer can affect: its clip grown by the
/// filter's reach, clipped to the page.
pub(super) fn filter_region(
    clip: &BezPath,
    transform: Affine,
    filter: &Filter,
    width: u32,
    height: u32,
) -> FilterRegion {
    let bounds = clip.bounding_box();
    if !(bounds.width() > 0.0 && bounds.height() > 0.0) {
        return FilterRegion::OffPage;
    }
    let mut x0 = f64::INFINITY;
    let mut y0 = f64::INFINITY;
    let mut x1 = f64::NEG_INFINITY;
    let mut y1 = f64::NEG_INFINITY;
    for (x, y) in [
        (bounds.x0, bounds.y0),
        (bounds.x1, bounds.y0),
        (bounds.x1, bounds.y1),
        (bounds.x0, bounds.y1),
    ] {
        let point = transform * kurbo::Point::new(x, y);
        x0 = x0.min(point.x);
        y0 = y0.min(point.y);
        x1 = x1.max(point.x);
        y1 = y1.max(point.y);
    }
    let reach = filter_reach(filter);
    // One extra pixel absorbs the anti-aliased edge of the clip path.
    let left = (x0 - reach).floor() as i32 - 1;
    let top = (y0 - reach).floor() as i32 - 1;
    let right = (x1 + reach).ceil() as i32 + 1;
    let bottom = (y1 + reach).ceil() as i32 + 1;
    // A chunk's scene holds every line, and a page only shows its own window:
    // most text-shadow layers are entirely off-page and need no work at all.
    if right <= 0 || bottom <= 0 || left >= width as i32 || top >= height as i32 {
        return FilterRegion::OffPage;
    }
    let left = left.clamp(0, width as i32);
    let top = top.clamp(0, height as i32);
    let right = right.clamp(0, width as i32);
    let bottom = bottom.clamp(0, height as i32);
    let area = i64::from(right - left) * i64::from(bottom - top);
    let page = i64::from(width) * i64::from(height);
    // A region covering the page would only add bookkeeping.
    if area >= page * 9 / 10 {
        return FilterRegion::Page;
    }
    match IntRect::from_ltrb(left, top, right, bottom) {
        Some(rect) => FilterRegion::Rect(rect),
        None => FilterRegion::OffPage,
    }
}

/// How far a filter can spread beyond the content it filters, in device pixels.
fn filter_reach(filter: &Filter) -> f64 {
    let mut reach = 2.0f64;
    for node in filter.nodes() {
        match &node.effect {
            FilterEffect::GaussianBlur(blur) => {
                reach = reach
                    .max(3.0 * f64::from(blur.std_deviation_x.max(blur.std_deviation_y)) + 2.0);
            }
            FilterEffect::DropShadow(shadow) => {
                let offset = f64::from(shadow.dx.abs().max(shadow.dy.abs()));
                reach = reach.max(
                    3.0 * f64::from(shadow.std_deviation_x.max(shadow.std_deviation_y))
                        + offset
                        + 2.0,
                );
            }
            _ => {}
        }
    }
    reach
}

pub(super) fn blur_mask(mask: &mut Mask, std_dev: f32) {
    let radius = blur_radius(std_dev);
    if radius == 0 {
        return;
    }
    let width = mask.width() as usize;
    let height = mask.height() as usize;
    let data = mask.data_mut();
    box_blur(data, width, height, 1, radius);
}

fn blur_pixmap_xy(pixmap: &mut Pixmap, std_dev_x: f32, std_dev_y: f32, edge_mode: EdgeMode) {
    let radius_x = blur_radius(std_dev_x);
    let radius_y = blur_radius(std_dev_y);
    if radius_x == 0 && radius_y == 0 {
        return;
    }
    let width = pixmap.width() as usize;
    let height = pixmap.height() as usize;
    let len = pixmap.data().len();
    let mut scratch = vec![0u8; len];
    for _ in 0..3 {
        if radius_x > 0 {
            if edge_mode == EdgeMode::None {
                blur_axis_rgba(pixmap.data(), &mut scratch, width, height, radius_x, true);
            } else {
                blur_axis_edge(
                    pixmap.data(),
                    &mut scratch,
                    width,
                    height,
                    4,
                    radius_x,
                    true,
                    edge_mode,
                );
            }
        } else {
            scratch.copy_from_slice(pixmap.data());
        }
        if radius_y > 0 {
            if edge_mode == EdgeMode::None {
                blur_axis_rgba(&scratch, pixmap.data_mut(), width, height, radius_y, false);
            } else {
                blur_axis_edge(
                    &scratch,
                    pixmap.data_mut(),
                    width,
                    height,
                    4,
                    radius_y,
                    false,
                    edge_mode,
                );
            }
        } else {
            pixmap.data_mut().copy_from_slice(&scratch);
        }
    }
}

pub(super) fn blur_radius(std_dev: f32) -> usize {
    if !std_dev.is_finite() || std_dev <= 0.0 {
        return 0;
    }
    // Three box passes approximate a Gaussian. A box of width w has variance
    // (w^2 - 1) / 12, so three passes give sigma^2 = (w^2 - 1) / 4, i.e.
    // w = sqrt(4 * sigma^2 + 1). Round to the nearest odd width so the kernel
    // stays symmetric, and never round down to "no blur" for small radii.
    let width = (4.0 * std_dev * std_dev + 1.0).sqrt().round().max(3.0);
    let width = if (width as usize).is_multiple_of(2) {
        width + 1.0
    } else {
        width
    };
    ((width as usize - 1) / 2).max(1)
}

/// Three box-blur passes approximate a Gaussian. Channels are either 1
/// (mask) or 4 (premultiplied RGBA).
fn box_blur(data: &mut [u8], width: usize, height: usize, channels: usize, radius: usize) {
    if width == 0 || height == 0 || radius == 0 {
        return;
    }
    let mut scratch = vec![0u8; data.len()];
    for _ in 0..3 {
        blur_axis(data, &mut scratch, width, height, channels, radius, true);
        blur_axis(&scratch, data, width, height, channels, radius, false);
    }
}

#[allow(clippy::too_many_arguments)]
fn blur_axis(
    src: &[u8],
    dst: &mut [u8],
    width: usize,
    height: usize,
    channels: usize,
    radius: usize,
    horizontal: bool,
) {
    if channels == 4 {
        // Premultiplied RGBA: walk whole pixels. Looping channel-by-channel
        // touches each pixel four times with a stride of four bytes, which is
        // what made a text shadow's per-line blur cost milliseconds.
        blur_axis_rgba(src, dst, width, height, radius, horizontal);
        return;
    }
    let (lines, len) = if horizontal {
        (height, width)
    } else {
        (width, height)
    };
    let stride = width * channels;
    for line in 0..lines {
        for channel in 0..channels {
            let mut sum = 0u32;
            let index = |pos: usize| {
                if horizontal {
                    line * stride + pos * channels + channel
                } else {
                    pos * stride + line * channels + channel
                }
            };
            for pos in 0..=radius.min(len.saturating_sub(1)) {
                sum += u32::from(src[index(pos)]);
            }
            let window = (radius * 2 + 1) as u32;
            for pos in 0..len {
                dst[index(pos)] = (sum / window) as u8;
                if pos + radius + 1 < len {
                    sum += u32::from(src[index(pos + radius + 1)]);
                }
                if pos >= radius {
                    sum = sum.saturating_sub(u32::from(src[index(pos - radius)]));
                }
            }
        }
    }
}

fn blur_axis_rgba(
    src: &[u8],
    dst: &mut [u8],
    width: usize,
    height: usize,
    radius: usize,
    horizontal: bool,
) {
    if width == 0 || height == 0 {
        return;
    }
    let (lines, len) = if horizontal {
        (height, width)
    } else {
        (width, height)
    };
    let stride = width * 4;
    let window = (radius * 2 + 1) as u32;
    for line in 0..lines {
        let base = if horizontal { line * stride } else { line * 4 };
        let step = if horizontal { 4 } else { stride };
        let pixel = |pos: usize| base + pos * step;
        let mut sum = [0u32; 4];
        for pos in 0..=radius.min(len.saturating_sub(1)) {
            let at = pixel(pos);
            for channel in 0..4 {
                sum[channel] += u32::from(src[at + channel]);
            }
        }
        for pos in 0..len {
            let at = pixel(pos);
            for channel in 0..4 {
                dst[at + channel] = (sum[channel] / window) as u8;
            }
            if pos + radius + 1 < len {
                let next = pixel(pos + radius + 1);
                for channel in 0..4 {
                    sum[channel] += u32::from(src[next + channel]);
                }
            }
            if pos >= radius {
                let old = pixel(pos - radius);
                for channel in 0..4 {
                    sum[channel] = sum[channel].saturating_sub(u32::from(src[old + channel]));
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn blur_axis_edge(
    src: &[u8],
    dst: &mut [u8],
    width: usize,
    height: usize,
    channels: usize,
    radius: usize,
    horizontal: bool,
    edge_mode: EdgeMode,
) {
    if width == 0 || height == 0 || radius == 0 {
        return;
    }
    let (lines, len) = if horizontal {
        (height, width)
    } else {
        (width, height)
    };
    let radius = radius as isize;
    let window = (radius * 2 + 1) as u32;
    let edge_index = |pos: isize| -> Option<usize> {
        let len_i = len as isize;
        match edge_mode {
            EdgeMode::None => (pos >= 0 && pos < len_i).then_some(pos as usize),
            EdgeMode::Duplicate => Some(pos.clamp(0, len_i - 1) as usize),
            EdgeMode::Wrap => Some(pos.rem_euclid(len_i) as usize),
            EdgeMode::Mirror => {
                let period = len_i * 2;
                let p = pos.rem_euclid(period);
                Some(if p >= len_i {
                    (period - 1 - p) as usize
                } else {
                    p as usize
                })
            }
        }
    };
    let stride = width * channels;
    for line in 0..lines {
        for channel in 0..channels {
            let at = |pos: isize| -> u32 {
                let Some(index) = edge_index(pos) else {
                    return 0;
                };
                let offset = if horizontal {
                    line * stride + index * channels + channel
                } else {
                    index * stride + line * channels + channel
                };
                u32::from(src[offset])
            };
            let mut sum: u32 = (-radius..=radius).map(at).sum();
            for pos in 0..len {
                let offset = if horizontal {
                    line * stride + pos * channels + channel
                } else {
                    pos * stride + line * channels + channel
                };
                dst[offset] = (sum / window) as u8;
                if pos + 1 < len {
                    sum = sum
                        .saturating_sub(at(pos as isize - radius))
                        .saturating_add(at(pos as isize + radius + 1));
                }
            }
        }
    }
}

/// Multiplies the parent layer's existing pixels by a mask layer's content,
/// matching anyrender's `PushMaskLayer` contract: `Alpha` uses the mask's
/// coverage, `Luminance` its luminance times its alpha. The mask layer was
/// drawn inside the mask clip, so its pixels are transparent outside it and
/// the parent is cleared there. `clip` restricts the change to the enclosing
/// layer's clip.
pub(super) fn apply_mask_layer(
    parent: &mut Pixmap,
    mask: &Pixmap,
    mode: MaskMode,
    clip: Option<&Mask>,
) {
    let (width, height) = (parent.width(), parent.height());
    if mask.width() != width || mask.height() != height {
        return;
    }
    let pixels = (width as usize) * (height as usize);
    let clip_data = clip
        .filter(|clip| clip.width() == width && clip.height() == height)
        .map(Mask::data);
    let mask_data = mask.data();
    let parent_data = parent.data_mut();
    for index in 0..pixels {
        let mask_offset = index * 4;
        let mask_alpha = u32::from(mask_data[mask_offset + 3]);
        let mut factor = match mode {
            MaskMode::Alpha => mask_alpha,
            MaskMode::Luminance => {
                if mask_alpha == 0 {
                    0
                } else {
                    // Mask pixels are premultiplied; recover the straight
                    // channels before weighting them by Rec. 709 luminance.
                    let channel = |offset: usize| {
                        (u32::from(mask_data[mask_offset + offset]) * 255 / mask_alpha).min(255)
                    };
                    let luminance =
                        (channel(0) * 2126 + channel(1) * 7152 + channel(2) * 722 + 5000) / 10000;
                    (luminance * mask_alpha + 127) / 255
                }
            }
        };
        if let Some(clip_data) = clip_data {
            factor = (factor * u32::from(clip_data[index]) + 127) / 255;
        }
        if factor == 255 {
            continue;
        }
        let offset = index * 4;
        if factor == 0 {
            parent_data[offset..offset + 4].fill(0);
            continue;
        }
        for value in &mut parent_data[offset..offset + 4] {
            *value = ((u32::from(*value) * factor + 127) / 255) as u8;
        }
    }
}

fn mix_to_skia(mix: Mix) -> SkBlendMode {
    match mix {
        Mix::Normal => SkBlendMode::SourceOver,
        Mix::Multiply => SkBlendMode::Multiply,
        Mix::Screen => SkBlendMode::Screen,
        Mix::Overlay => SkBlendMode::Overlay,
        Mix::Darken => SkBlendMode::Darken,
        Mix::Lighten => SkBlendMode::Lighten,
        Mix::ColorDodge => SkBlendMode::ColorDodge,
        Mix::ColorBurn => SkBlendMode::ColorBurn,
        Mix::HardLight => SkBlendMode::HardLight,
        Mix::SoftLight => SkBlendMode::SoftLight,
        Mix::Difference => SkBlendMode::Difference,
        Mix::Exclusion => SkBlendMode::Exclusion,
        Mix::Hue => SkBlendMode::Hue,
        Mix::Saturation => SkBlendMode::Saturation,
        Mix::Color => SkBlendMode::Color,
        Mix::Luminosity => SkBlendMode::Luminosity,
    }
}

fn empty_pixmap(width: u32, height: u32) -> Pixmap {
    Pixmap::new(width, height).expect("non-zero filter bitmap")
}

fn filter_scale(transform: Affine) -> f32 {
    let [a, b, c, d, _, _] = transform.as_coeffs();
    let sx = (a * a + b * b).sqrt();
    let sy = (c * c + d * d).sqrt();
    if sx.is_finite() && sy.is_finite() && sx > 0.0 && sy > 0.0 {
        ((sx * sy).sqrt()) as f32
    } else {
        1.0
    }
}

fn filter_offset(transform: Affine, dx: f64, dy: f64) -> (f32, f32) {
    let [a, b, c, d, _, _] = transform.as_coeffs();
    ((a * dx + c * dy) as f32, (b * dx + d * dy) as f32)
}

fn resolve_filter_input(
    input: Option<&FilterInput>,
    node_index: usize,
    nodes: &[FilterGraphNode],
    source: &Pixmap,
    transform: Affine,
    results: &mut [Option<Pixmap>],
    active: &mut [bool],
) -> Pixmap {
    match input {
        Some(FilterInput::Source(source_kind)) => match source_kind {
            FilterSource::SourceGraphic => source.clone(),
            FilterSource::SourceAlpha => {
                let mut out = source.clone();
                for pixel in out.data_mut().as_chunks_mut::<4>().0 {
                    pixel[0] = 0;
                    pixel[1] = 0;
                    pixel[2] = 0;
                }
                out
            }
            FilterSource::BackgroundImage
            | FilterSource::BackgroundAlpha
            | FilterSource::FillPaint
            | FilterSource::StrokePaint => empty_pixmap(source.width(), source.height()),
        },
        Some(FilterInput::Result(id)) => {
            eval_filter_node(id.0 as usize, nodes, source, transform, results, active)
        }
        None => {
            if node_index == 0 {
                source.clone()
            } else {
                eval_filter_node(node_index - 1, nodes, source, transform, results, active)
            }
        }
    }
}

fn filter_needs_secondary(effect: &FilterEffect) -> bool {
    matches!(
        effect,
        FilterEffect::Blend(_) | FilterEffect::Composite(_) | FilterEffect::DisplacementMap(_)
    )
}

fn eval_filter_node(
    index: usize,
    nodes: &[FilterGraphNode],
    source: &Pixmap,
    transform: Affine,
    results: &mut [Option<Pixmap>],
    active: &mut [bool],
) -> Pixmap {
    if let Some(result) = results.get(index).and_then(Option::as_ref) {
        return result.clone();
    }
    let Some(node) = nodes.get(index) else {
        return empty_pixmap(source.width(), source.height());
    };
    if active.get(index).copied().unwrap_or(false) {
        return empty_pixmap(source.width(), source.height());
    }
    if let Some(slot) = active.get_mut(index) {
        *slot = true;
    }
    let input1 = resolve_filter_input(
        node.inputs.primary.as_ref(),
        index,
        nodes,
        source,
        transform,
        results,
        active,
    );
    let input2 = if filter_needs_secondary(&node.effect) {
        Some(resolve_filter_input(
            node.inputs.secondary.as_ref(),
            index,
            nodes,
            source,
            transform,
            results,
            active,
        ))
    } else {
        None
    };
    let scale = filter_scale(transform);
    let mut out = match &node.effect {
        FilterEffect::Flood(color) => {
            let mut out = empty_pixmap(source.width(), source.height());
            let path = node.subregion.to_path(0.1);
            let rgba = color.to_rgba8();
            draw_fill(
                &mut out,
                &path,
                transform,
                Color::from_rgba8(rgba.r, rgba.g, rgba.b, rgba.a),
                AnyFill::NonZero,
                None,
                true,
            );
            out
        }
        FilterEffect::GaussianBlur(blur) => {
            let mut out = input1;
            blur_pixmap_xy(
                &mut out,
                blur.std_deviation_x.max(0.0) * scale,
                blur.std_deviation_y.max(0.0) * scale,
                blur.edge_mode,
            );
            out
        }
        FilterEffect::DropShadow(shadow) => drop_shadow_pixmap(&input1, shadow, transform, scale),
        FilterEffect::ColorMatrix(matrix) => {
            let mut out = input1;
            apply_color_matrix(&mut out, &matrix.0);
            out
        }
        FilterEffect::ComponentTransfer(transfer) => {
            let mut out = input1;
            apply_component_transfer(&mut out, transfer);
            out
        }
        FilterEffect::Offset(offset) => {
            let (dx, dy) = filter_offset(transform, offset.x, offset.y);
            offset_pixmap(&input1, dx, dy)
        }
        FilterEffect::Blend(mode) => {
            let mut out = input2.unwrap_or_else(|| input1.clone());
            out.draw_pixmap(
                0,
                0,
                input1.as_ref(),
                &PixmapPaint {
                    opacity: 1.0,
                    blend_mode: mix_to_skia(*mode),
                    quality: FilterQuality::Nearest,
                },
                Transform::identity(),
                None,
            );
            out
        }
        FilterEffect::Composite(operator) => {
            let other = input2.unwrap_or_else(|| input1.clone());
            composite_pixmaps(&input1, &other, *operator)
        }
        FilterEffect::Morphology(morphology) => {
            let mut out = input1;
            apply_morphology(&mut out, morphology, transform);
            out
        }
        FilterEffect::Tile => input1,
        // Unsupported primitives pass their primary input through so the rest
        // of a filter graph still paints rather than turning transparent.
        _ => input1,
    };
    clip_pixmap_to_subregion(&mut out, node, transform);
    if let Some(slot) = active.get_mut(index) {
        *slot = false;
    }
    if let Some(slot) = results.get_mut(index) {
        *slot = Some(out.clone());
    }
    out
}

fn clip_pixmap_to_subregion(pixmap: &mut Pixmap, node: &FilterGraphNode, transform: Affine) {
    let subregion = node.subregion;
    if !(subregion.width() > 0.0 && subregion.height() > 0.0) {
        pixmap.data_mut().fill(0);
        return;
    }
    let path = subregion.to_path(0.1);
    let Some(mask) = shape_mask(
        &path,
        transform,
        AnyFill::NonZero,
        pixmap.width(),
        pixmap.height(),
    ) else {
        return;
    };
    for (pixel, coverage) in pixmap
        .data_mut()
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(mask.data())
    {
        let coverage = u32::from(*coverage);
        if coverage == 255 {
            continue;
        }
        if coverage == 0 {
            pixel.fill(0);
            continue;
        }
        for channel in pixel.iter_mut() {
            *channel = ((u32::from(*channel) * coverage + 127) / 255) as u8;
        }
    }
}

pub(super) fn apply_filter(pixmap: &mut Pixmap, filter: &Filter, transform: Affine) {
    let nodes = filter.nodes();
    let output = usize::from(filter.output().0);
    if output >= nodes.len() {
        return;
    }
    let source = pixmap.clone();
    let mut results: Vec<Option<Pixmap>> = vec![None; nodes.len()];
    let mut active = vec![false; nodes.len()];
    let result = eval_filter_node(output, nodes, &source, transform, &mut results, &mut active);
    *pixmap = result;
}

fn drop_shadow_pixmap(
    input: &Pixmap,
    shadow: &anyrender::filters::shadow::DropShadow,
    transform: Affine,
    scale: f32,
) -> Pixmap {
    let (width, height) = (input.width(), input.height());
    let mut shadow_pixmap = empty_pixmap(width, height);
    let rgba = shadow.color.to_rgba8();
    for (dst, src) in shadow_pixmap
        .data_mut()
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(input.data().as_chunks::<4>().0)
    {
        let alpha = (u16::from(src[3]) * u16::from(rgba.a) / 255) as u8;
        dst[0] = (u16::from(rgba.r) * u16::from(alpha) / 255) as u8;
        dst[1] = (u16::from(rgba.g) * u16::from(alpha) / 255) as u8;
        dst[2] = (u16::from(rgba.b) * u16::from(alpha) / 255) as u8;
        dst[3] = alpha;
    }
    blur_pixmap_xy(
        &mut shadow_pixmap,
        shadow.std_deviation_x.max(0.0) * scale,
        shadow.std_deviation_y.max(0.0) * scale,
        shadow.edge_mode,
    );
    let (dx, dy) = filter_offset(transform, f64::from(shadow.dx), f64::from(shadow.dy));
    let mut out = offset_pixmap(&shadow_pixmap, dx, dy);
    out.draw_pixmap(
        0,
        0,
        input.as_ref(),
        &PixmapPaint {
            opacity: 1.0,
            blend_mode: SkBlendMode::SourceOver,
            quality: FilterQuality::Nearest,
        },
        Transform::identity(),
        None,
    );
    out
}

fn offset_pixmap(pixmap: &Pixmap, dx: f32, dy: f32) -> Pixmap {
    let (width, height) = (pixmap.width(), pixmap.height());
    let mut out = empty_pixmap(width, height);
    if dx.fract() == 0.0 && dy.fract() == 0.0 {
        out.draw_pixmap(
            dx as i32,
            dy as i32,
            pixmap.as_ref(),
            &PixmapPaint {
                opacity: 1.0,
                blend_mode: SkBlendMode::Source,
                quality: FilterQuality::Nearest,
            },
            Transform::identity(),
            None,
        );
        return out;
    }
    let src = pixmap.data().as_chunks::<4>().0;
    let dst = out.data_mut().as_chunks_mut::<4>().0;
    for y in 0..height as i32 {
        for x in 0..width as i32 {
            let sx = x as f32 - dx;
            let sy = y as f32 - dy;
            let x0 = sx.floor() as i32;
            let y0 = sy.floor() as i32;
            let tx = sx - x0 as f32;
            let ty = sy - y0 as f32;
            let mut accum = [0.0f32; 4];
            for (ox, oy, weight) in [
                (x0, y0, (1.0 - tx) * (1.0 - ty)),
                (x0 + 1, y0, tx * (1.0 - ty)),
                (x0, y0 + 1, (1.0 - tx) * ty),
                (x0 + 1, y0 + 1, tx * ty),
            ] {
                if ox < 0 || oy < 0 || ox >= width as i32 || oy >= height as i32 {
                    continue;
                }
                let pixel = src[(oy as u32 * width + ox as u32) as usize];
                for (channel, value) in accum.iter_mut().enumerate() {
                    *value += f32::from(pixel[channel]) * weight;
                }
            }
            let index = (y as u32 * width + x as u32) as usize;
            for channel in 0..4 {
                dst[index][channel] = accum[channel].round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

fn composite_pixmaps(source: &Pixmap, dest: &Pixmap, operator: CompositeOperator) -> Pixmap {
    let (width, height) = (source.width(), source.height());
    let mut out = empty_pixmap(width, height);
    let src = source.data().as_chunks::<4>().0;
    let dst = dest.data().as_chunks::<4>().0;
    for ((dst_pixel, s), d) in out
        .data_mut()
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(src)
        .zip(dst)
    {
        let s_f = [
            f32::from(s[0]) / 255.0,
            f32::from(s[1]) / 255.0,
            f32::from(s[2]) / 255.0,
            f32::from(s[3]) / 255.0,
        ];
        let d_f = [
            f32::from(d[0]) / 255.0,
            f32::from(d[1]) / 255.0,
            f32::from(d[2]) / 255.0,
            f32::from(d[3]) / 255.0,
        ];
        let (sa, da) = (s_f[3], d_f[3]);
        let mut result = [0.0f32; 4];
        match operator {
            CompositeOperator::Over => {
                for c in 0..4 {
                    result[c] = s_f[c] + d_f[c] * (1.0 - sa);
                }
            }
            CompositeOperator::In => {
                for c in 0..4 {
                    result[c] = s_f[c] * da;
                }
            }
            CompositeOperator::Out => {
                for c in 0..4 {
                    result[c] = s_f[c] * (1.0 - da);
                }
            }
            CompositeOperator::Atop => {
                for c in 0..4 {
                    result[c] = s_f[c] * da + d_f[c] * (1.0 - sa);
                }
            }
            CompositeOperator::Xor => {
                for c in 0..4 {
                    result[c] = s_f[c] * (1.0 - da) + d_f[c] * (1.0 - sa);
                }
            }
            CompositeOperator::Lighter => {
                for c in 0..4 {
                    result[c] = s_f[c] + d_f[c];
                }
            }
            CompositeOperator::Arithmetic(ArithmeticCompositeOperator { k1, k2, k3, k4 }) => {
                for c in 0..4 {
                    result[c] = k1 * s_f[c] * d_f[c] + k2 * s_f[c] + k3 * d_f[c] + k4;
                }
            }
        }
        for (channel, value) in result.iter().enumerate() {
            dst_pixel[channel] = (value * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

fn apply_component_transfer(
    pixmap: &mut Pixmap,
    transfer: &anyrender::filters::component_transfer::ComponentTransferFilter,
) {
    let apply = |value: f32, function: &TransferFunction| -> f32 {
        let value = value.clamp(0.0, 1.0);
        match function {
            TransferFunction::Identity => value,
            TransferFunction::Table(table) => {
                if table.is_empty() {
                    value
                } else if table.len() == 1 {
                    table[0]
                } else {
                    let pos = value * (table.len() - 1) as f32;
                    let index = pos.floor() as usize;
                    let frac = pos - index as f32;
                    let next = (index + 1).min(table.len() - 1);
                    table[index] * (1.0 - frac) + table[next] * frac
                }
            }
            TransferFunction::Discrete(table) => {
                if table.is_empty() {
                    value
                } else {
                    let index =
                        ((value * table.len() as f32).floor() as usize).min(table.len() - 1);
                    table[index]
                }
            }
            TransferFunction::Linear(linear) => linear.slope * value + linear.intercept,
            TransferFunction::Gamma(gamma) => {
                gamma.amplitude * value.max(0.0).powf(gamma.exponent) + gamma.offset
            }
        }
    };
    for pixel in pixmap.data_mut().as_chunks_mut::<4>().0 {
        let alpha = f32::from(pixel[3]) / 255.0;
        let straight = if alpha > 0.0 {
            [
                f32::from(pixel[0]) / 255.0 / alpha,
                f32::from(pixel[1]) / 255.0 / alpha,
                f32::from(pixel[2]) / 255.0 / alpha,
            ]
        } else {
            [0.0; 3]
        };
        let r = apply(straight[0], &transfer.red_function).clamp(0.0, 1.0);
        let g = apply(straight[1], &transfer.green_function).clamp(0.0, 1.0);
        let b = apply(straight[2], &transfer.blue_function).clamp(0.0, 1.0);
        let a = apply(alpha, &transfer.alpha_function).clamp(0.0, 1.0);
        pixel[0] = (r * a * 255.0).round() as u8;
        pixel[1] = (g * a * 255.0).round() as u8;
        pixel[2] = (b * a * 255.0).round() as u8;
        pixel[3] = (a * 255.0).round() as u8;
    }
}

fn apply_morphology(
    pixmap: &mut Pixmap,
    morphology: &anyrender::filters::morphology::MorphologyFilter,
    transform: Affine,
) {
    let scale = filter_scale(transform);
    let rx = (morphology.radius_x.max(0.0) * scale).round() as usize;
    let ry = (morphology.radius_y.max(0.0) * scale).round() as usize;
    if rx == 0 && ry == 0 {
        return;
    }
    let width = pixmap.width() as usize;
    let height = pixmap.height() as usize;
    let dilate = matches!(morphology.operator, MorphologyOperator::Dilate);
    let source = pixmap.data().to_vec();
    let mut horizontal = vec![0u8; source.len()];
    let channels = 4usize;
    for y in 0..height {
        for x in 0..width {
            for channel in 0..channels {
                let mut value = if dilate { 0u8 } else { 255u8 };
                for offset in -(rx as isize)..=(rx as isize) {
                    let sx = x as isize + offset;
                    let sample = if sx >= 0 && sx < width as isize {
                        source[(y * width + sx as usize) * channels + channel]
                    } else {
                        0
                    };
                    if dilate {
                        value = value.max(sample);
                    } else {
                        value = value.min(sample);
                    }
                }
                horizontal[(y * width + x) * channels + channel] = value;
            }
        }
    }
    let dst = pixmap.data_mut();
    for y in 0..height {
        for x in 0..width {
            for channel in 0..channels {
                let mut value = if dilate { 0u8 } else { 255u8 };
                for offset in -(ry as isize)..=(ry as isize) {
                    let sy = y as isize + offset;
                    let sample = if sy >= 0 && sy < height as isize {
                        horizontal[(sy as usize * width + x) * channels + channel]
                    } else {
                        0
                    };
                    if dilate {
                        value = value.max(sample);
                    } else {
                        value = value.min(sample);
                    }
                }
                dst[(y * width + x) * channels + channel] = value;
            }
        }
    }
}

fn apply_color_matrix(pixmap: &mut Pixmap, matrix: &[f32; 20]) {
    for pixel in pixmap.data_mut().as_chunks_mut::<4>().0 {
        let a = f32::from(pixel[3]) / 255.0;
        if a <= 0.0 {
            continue;
        }
        let r = f32::from(pixel[0]) / (255.0 * a);
        let g = f32::from(pixel[1]) / (255.0 * a);
        let b = f32::from(pixel[2]) / (255.0 * a);
        let apply = |offset: usize| {
            (matrix[offset] * r
                + matrix[offset + 1] * g
                + matrix[offset + 2] * b
                + matrix[offset + 3] * a
                + matrix[offset + 4])
                .clamp(0.0, 1.0)
        };
        let nr = apply(0);
        let ng = apply(5);
        let nb = apply(10);
        let na = apply(15);
        pixel[0] = (nr * na * 255.0).round() as u8;
        pixel[1] = (ng * na * 255.0).round() as u8;
        pixel[2] = (nb * na * 255.0).round() as u8;
        pixel[3] = (na * 255.0).round() as u8;
    }
}

#[cfg(test)]
mod region_tests {
    use super::*;
    use anyrender::filters::{Filter, FilterEffect};
    use kurbo::Rect;

    fn blur() -> Filter {
        Filter::single(FilterEffect::blur(1.0), Rect::new(-10.0, -10.0, 10.0, 10.0))
    }

    /// A text-shadow-sized layer gets a region as small as the clip.
    #[test]
    fn a_small_layer_gets_a_small_region() {
        let clip = Rect::new(10.0, 10.0, 60.0, 40.0).to_path(0.1);
        let region = filter_region(&clip, Affine::IDENTITY, &blur(), 200, 200);
        match region {
            FilterRegion::Rect(rect) => {
                assert!(
                    rect.width() < 70 && rect.height() < 70,
                    "region is not small: {rect:?}"
                );
            }
            _ => panic!("expected a small region"),
        }
    }

    /// A layer wholly outside the page is skipped instead of blurred.
    #[test]
    fn a_layer_outside_the_page_is_off_page() {
        let below = Rect::new(10.0, 300.0, 60.0, 330.0).to_path(0.1);
        assert!(matches!(
            filter_region(&below, Affine::IDENTITY, &blur(), 200, 200),
            FilterRegion::OffPage
        ));
        let above = Rect::new(10.0, -80.0, 60.0, -60.0).to_path(0.1);
        assert!(matches!(
            filter_region(&above, Affine::IDENTITY, &blur(), 200, 200),
            FilterRegion::OffPage
        ));
        // The same layer on page 2 of its chunk is on-page again.
        let shifted = filter_region(&below, Affine::translate((0.0, -250.0)), &blur(), 200, 200);
        assert!(matches!(shifted, FilterRegion::Rect(_)));
    }

    /// A page-sized layer keeps the whole page (no bookkeeping win).
    #[test]
    fn a_full_page_layer_keeps_the_page() {
        let clip = Rect::new(0.0, 0.0, 200.0, 200.0).to_path(0.1);
        assert!(matches!(
            filter_region(&clip, Affine::IDENTITY, &blur(), 200, 200),
            FilterRegion::Page
        ));
    }
}

#[cfg(test)]
mod filter_graph_tests {
    use super::*;
    use anyrender::filters::{
        Filter, FilterEffect, FilterInput, FilterInputs, FilterSource, blur::GaussianBlurFilter,
        composite::CompositeOperator,
    };
    use kurbo::Rect;

    fn pixmap_with_left_stripe() -> Pixmap {
        let mut pixmap = empty_pixmap(16, 16);
        for y in 4..12 {
            let pixel = &mut pixmap.data_mut()[(y * 16) * 4..(y * 16 + 1) * 4];
            pixel.copy_from_slice(&[255, 0, 0, 255]);
        }
        pixmap
    }

    fn alpha_at(pixmap: &Pixmap, x: u32, y: u32) -> u8 {
        pixmap.data()[((y * 16 + x) * 4 + 3) as usize]
    }

    fn blur_filter(std_x: f32, std_y: f32, edge_mode: EdgeMode) -> Filter {
        Filter::single(
            FilterEffect::GaussianBlur(GaussianBlurFilter {
                std_deviation_x: std_x,
                std_deviation_y: std_y,
                edge_mode,
            }),
            Rect::new(0.0, 0.0, 16.0, 16.0),
        )
    }

    #[test]
    fn blur_edge_modes_extend_the_edges() {
        let run = |edge_mode| {
            let mut pixmap = pixmap_with_left_stripe();
            apply_filter(
                &mut pixmap,
                &blur_filter(2.0, 0.0, edge_mode),
                Affine::IDENTITY,
            );
            (alpha_at(&pixmap, 0, 8), alpha_at(&pixmap, 15, 8))
        };
        let (none_left, none_right) = run(EdgeMode::None);
        let (duplicate_left, _) = run(EdgeMode::Duplicate);
        let (_, wrap_right) = run(EdgeMode::Wrap);
        let (mirror_left, _) = run(EdgeMode::Mirror);
        assert!(
            duplicate_left > none_left,
            "duplicate should keep the edge opaque: {duplicate_left} vs {none_left}"
        );
        assert!(
            wrap_right > none_right + 10,
            "wrap should bleed the stripe to the opposite edge: {wrap_right} vs {none_right}"
        );
        assert!(
            mirror_left > none_left,
            "mirror should keep the edge brighter than transparent: {mirror_left} vs {none_left}"
        );
    }

    #[test]
    fn blur_is_anisotropic() {
        let mut pixmap = empty_pixmap(17, 17);
        let index = (8 * 17 + 8) * 4;
        pixmap.data_mut()[index..index + 4].copy_from_slice(&[255, 0, 0, 255]);
        let mut pixmap2 = pixmap.clone();
        apply_filter(
            &mut pixmap,
            &blur_filter(3.0, 0.0, EdgeMode::None),
            Affine::IDENTITY,
        );
        let alpha = |x: u32, y: u32| pixmap.data()[((y * 17 + x) * 4 + 3) as usize];
        assert!(alpha(5, 8) > 0, "horizontal blur should spread left");
        assert_eq!(
            alpha(8, 5),
            0,
            "zero vertical sigma must not spread vertically"
        );

        apply_filter(
            &mut pixmap2,
            &blur_filter(0.0, 3.0, EdgeMode::None),
            Affine::IDENTITY,
        );
        let alpha2 = |x: u32, y: u32| pixmap2.data()[((y * 17 + x) * 4 + 3) as usize];
        assert!(alpha2(8, 5) > 0, "vertical blur should spread up");
        assert_eq!(
            alpha2(5, 8),
            0,
            "zero horizontal sigma must not spread horizontally"
        );
    }

    #[test]
    fn multi_node_filter_graph_resolves_inputs_and_output() {
        let mut source = empty_pixmap(10, 10);
        for y in 0..4 {
            for x in 0..4 {
                let index = (y * 10 + x) * 4;
                source.data_mut()[index..index + 4].copy_from_slice(&[255, 0, 0, 255]);
            }
        }
        let region = Rect::new(0.0, 0.0, 10.0, 10.0);
        let mut filter = Filter::new(region);
        // Unused branch: inverting the source.
        let _unused = filter.add(
            FilterEffect::ColorMatrix(
                anyrender::filters::color_transformation::ColorMatrix::invert(1.0),
            ),
            FilterInputs::single(FilterInput::Source(FilterSource::SourceGraphic)),
        );
        let flood = filter.add(
            FilterEffect::Flood(peniko::Color::from_rgba8(0, 0, 255, 255)),
            FilterInputs::NONE,
        );
        let output = filter.add(
            FilterEffect::Composite(CompositeOperator::Over),
            FilterInputs::dual(
                FilterInput::Source(FilterSource::SourceGraphic),
                FilterInput::Result(flood),
            ),
        );
        assert_eq!(filter.output(), output);

        let mut pixmap = source;
        apply_filter(&mut pixmap, &filter, Affine::IDENTITY);
        let at = |x: u32, y: u32| {
            let index = ((y * 10 + x) * 4) as usize;
            let data = pixmap.data();
            [
                data[index],
                data[index + 1],
                data[index + 2],
                data[index + 3],
            ]
        };
        assert_eq!(at(2, 2), [255, 0, 0, 255], "source graphic stays on top");
        assert_eq!(at(8, 8), [0, 0, 255, 255], "flood fills the uncovered area");
    }

    #[test]
    fn component_transfer_applies_per_channel_functions() {
        let mut pixmap = empty_pixmap(4, 4);
        for pixel in pixmap.data_mut().as_chunks_mut::<4>().0 {
            pixel.copy_from_slice(&[128, 64, 0, 255]);
        }
        let transfer = anyrender::filters::component_transfer::ComponentTransferFilter {
            red_function: TransferFunction::Identity,
            green_function: TransferFunction::Linear(
                anyrender::filters::component_transfer::LinearTransferFunction {
                    slope: 2.0,
                    intercept: 0.0,
                },
            ),
            blue_function: TransferFunction::Table([0.0, 1.0].into_iter().collect()),
            alpha_function: TransferFunction::Identity,
        };
        let filter = Filter::single(
            FilterEffect::ComponentTransfer(transfer),
            Rect::new(0.0, 0.0, 4.0, 4.0),
        );
        apply_filter(&mut pixmap, &filter, Affine::IDENTITY);
        let pixel = &pixmap.data()[0..4];
        assert_eq!(pixel[0], 128);
        assert_eq!(pixel[1], 128, "green slope 2 doubles 64");
        assert_eq!(pixel[3], 255);
    }
}

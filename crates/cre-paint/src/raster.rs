//! Rasterisation of an `anyrender` scene with tiny-skia.
//!
//! `blitz-paint` records a display list that uses clip layers, compositing
//! layers, filters and box shadows.  This module keeps those semantics on top
//! of tiny-skia: a clip-mask stack, an offscreen-layer stack, box-shadow
//! blurring, dashed/gradient strokes and sampler-aware image fills.

use std::sync::Arc;

use anyrender::filters::{
    EdgeMode, Filter, FilterEffect, FilterGraphNode, FilterInput, FilterSource,
    component_transfer::TransferFunction,
    composite::{ArithmeticCompositeOperator, CompositeOperator},
    morphology::MorphologyOperator,
};
use anyrender::recording::{
    BoxShadowCommand, ClipCommand, LayerCommand, MaskLayerCommand, RenderCommand,
};
use anyrender::{BoxShadowGeometry, MaskMode, Paint};
use kurbo::{Affine, BezPath, Shape};
use peniko::{BlendMode, Color, Compose, Mix};
use tiny_skia::{
    BlendMode as SkBlendMode, FillRule, FilterQuality, IntRect, Mask, Pixmap, PixmapPaint,
    Transform,
};

use super::{
    AnyFill, GlyphHinting, GlyphOptions, ImageCache, Scene, covers_page, crop_mask, draw_fill,
    draw_fill_shader, draw_glyphs, draw_glyphs_with_brush, draw_image_fill, draw_stroke,
    full_page_path, gradient_shader, image_draw_stats, intersect_optional, shape_mask, skia_paint,
    solid_color,
};

struct LayerFrame {
    old_clip: Option<Arc<Mask>>,
    full: Option<FullLayer>,
}

struct FullLayer {
    pixmap: Pixmap,
    clip: Option<Arc<Mask>>,
    alpha: f32,
    blend: SkBlendMode,
    filter: Option<Arc<Filter>>,
    backdrop_filter: Option<Arc<Filter>>,
    /// Where the filter can reach; `Rect` means the layer renders into a tile
    /// of that size, `OffPage` that it was not even allocated.
    region: FilterRegion,
    /// Set when the layer renders into a tile: the page geometry to restore on
    /// pop. `None` means the layer is page-sized.
    tile: Option<TileRestore>,
    /// Set for a mask layer: on pop, the layer's content is applied as a mask
    /// to the enclosing layer instead of being painted over it.
    mask_mode: Option<MaskMode>,
    /// Maps filter user space (where filter regions/subregions live) to the
    /// layer pixmap's device pixels.
    filter_transform: Affine,
}

/// Page geometry saved while a filtered layer renders into a tile.
struct TileRestore {
    width: u32,
    height: u32,
    page_transform: Affine,
    local_top: f32,
    local_bottom: f32,
}

pub(crate) struct Rasterizer<'a> {
    width: u32,
    height: u32,
    page_transform: Affine,
    local_top: f32,
    local_bottom: f32,
    /// Gamma-mapped coverage for every byte, built once per page instead of
    /// once per glyph run (a page has one run per line, plus one per shadow
    /// layer, and the table costs 256 `powf`s).
    coverage_lut: [u8; 256],
    base: Pixmap,
    /// Colour the base pixmap was filled with, so a full-page background fill
    /// of the same colour can be skipped (it repaints what is already there).
    base_color: [u8; 4],
    clip: Option<Arc<Mask>>,
    layers: Vec<LayerFrame>,
    faces: std::collections::HashMap<usize, skrifa::FontRef<'a>>,
    glyph_cache: &'a mut super::PaintCache,
    image_cache: ImageCache,
    /// Rasterized pattern tiles, by pattern id and pixel size.
    pattern_cache: std::collections::HashMap<(u64, u32, u32), Arc<Vec<u8>>>,
    /// The reader's glyph hinting mode for this render.
    hinting: GlyphHinting,
}

impl<'a> Rasterizer<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        scene: &'a Scene,
        width: u32,
        height: u32,
        page_transform: Affine,
        local_top: f32,
        local_bottom: f32,
        font_gamma: f32,
        hinting: GlyphHinting,
        background: u32,
        initial_clip: Option<Mask>,
        glyph_cache: &'a mut super::PaintCache,
    ) -> (Self, usize, usize) {
        let mut base = glyph_cache.take_scratch(width, height);
        let base_color = [
            ((background >> 16) & 0xff) as u8,
            ((background >> 8) & 0xff) as u8,
            (background & 0xff) as u8,
            0xff,
        ];
        base.fill(tiny_skia::Color::from_rgba8(
            base_color[0],
            base_color[1],
            base_color[2],
            base_color[3],
        ));
        Self::with_base(
            scene,
            width,
            height,
            page_transform,
            local_top,
            local_bottom,
            font_gamma,
            hinting,
            base,
            base_color,
            initial_clip,
            glyph_cache,
        )
    }

    /// A rasterizer for a pattern tile: the base pixmap starts transparent so
    /// only what the pattern scene paints becomes part of the tile.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_transparent(
        scene: &'a Scene,
        width: u32,
        height: u32,
        page_transform: Affine,
        local_top: f32,
        local_bottom: f32,
        font_gamma: f32,
        hinting: GlyphHinting,
        initial_clip: Option<Mask>,
        glyph_cache: &'a mut super::PaintCache,
    ) -> (Self, usize, usize) {
        let base = Pixmap::new(width, height).expect("non-zero tile bitmap");
        Self::with_base(
            scene,
            width,
            height,
            page_transform,
            local_top,
            local_bottom,
            font_gamma,
            hinting,
            base,
            [0, 0, 0, 0],
            initial_clip,
            glyph_cache,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn with_base(
        scene: &'a Scene,
        width: u32,
        height: u32,
        page_transform: Affine,
        local_top: f32,
        local_bottom: f32,
        font_gamma: f32,
        hinting: GlyphHinting,
        base: Pixmap,
        base_color: [u8; 4],
        initial_clip: Option<Mask>,
        glyph_cache: &'a mut super::PaintCache,
    ) -> (Self, usize, usize) {
        let (image_count, image_surface) = image_draw_stats(
            scene,
            width,
            height,
            page_transform,
            local_top,
            local_bottom,
        );
        (
            Self {
                width,
                height,
                page_transform,
                local_top,
                local_bottom,
                coverage_lut: super::glyph_coverage_lut(font_gamma),
                base,
                base_color,
                clip: initial_clip.map(Arc::new),
                layers: Vec::new(),
                faces: std::collections::HashMap::new(),
                glyph_cache,
                image_cache: ImageCache::default(),
                pattern_cache: std::collections::HashMap::new(),
                hinting,
            },
            image_count,
            image_surface,
        )
    }

    /// Rasterizes one pattern tile at the size it is drawn at with `transform`
    /// (the device transform of the shape plus the brush transform) and
    /// returns an image brush repeating it, together with the brush transform
    /// that maps tile pixels back into the shape's user space.
    fn pattern_brush(
        &mut self,
        pattern: &anyrender::Pattern,
        transform: Affine,
        brush_transform: Option<Affine>,
    ) -> Option<(peniko::ImageBrush, Affine)> {
        let tile = pattern.tile();
        let brush_transform = brush_transform.unwrap_or(Affine::IDENTITY);
        let (width, height) = anyrender::pattern_raster_size(tile, transform * brush_transform)?;
        let scale = Affine::scale_non_uniform(
            f64::from(width) / tile.width(),
            f64::from(height) / tile.height(),
        );
        let pixel_transform = Affine::translate(tile.origin().to_vec2()) * scale.inverse();
        let key = (pattern.id(), width, height);
        let pixels = match self.pattern_cache.get(&key) {
            Some(pixels) => pixels.clone(),
            None => {
                let tile_transform = scale * Affine::translate(-tile.origin().to_vec2());
                let mut cache = super::PaintCache::new();
                let (rasterizer, _, _) = Rasterizer::new_transparent(
                    pattern.scene(),
                    width,
                    height,
                    tile_transform,
                    0.0,
                    height as f32,
                    1.0,
                    self.hinting,
                    None,
                    &mut cache,
                );
                let pixmap = rasterizer.run(pattern.scene());
                let pixels = Arc::new(pixmap.data().to_vec());
                self.pattern_cache.insert(key, pixels.clone());
                pixels
            }
        };
        let image = peniko::ImageData {
            data: peniko::Blob::new(pixels),
            format: peniko::ImageFormat::Rgba8,
            alpha_type: peniko::ImageAlphaType::AlphaPremultiplied,
            width,
            height,
        };
        let brush = peniko::ImageBrush {
            image,
            sampler: peniko::ImageSampler {
                x_extend: peniko::Extend::Repeat,
                y_extend: peniko::Extend::Repeat,
                quality: peniko::ImageQuality::Medium,
                alpha: 1.0,
            },
        };
        Some((brush, brush_transform * pixel_transform))
    }

    pub(crate) fn run(mut self, scene: &'a Scene) -> Pixmap {
        for command in &scene.commands {
            match command {
                RenderCommand::Fill(cmd) => self.fill(cmd),
                RenderCommand::Stroke(cmd) => self.stroke(cmd),
                RenderCommand::GlyphRun(cmd) => self.glyph_run(cmd),
                RenderCommand::PushLayer(cmd) => self.push_layer(cmd),
                RenderCommand::PushClipLayer(cmd) => self.push_clip(cmd),
                RenderCommand::PushMaskLayer(cmd) => self.push_mask_layer(cmd),
                RenderCommand::PopLayer => self.pop_layer(),
                RenderCommand::BoxShadow(cmd) => self.box_shadow(cmd),
            }
        }
        while !self.layers.is_empty() {
            self.pop_layer();
        }
        self.base
    }

    fn fill(&mut self, cmd: &anyrender::recording::FillCommand) {
        let transform = self.page_transform * cmd.transform;
        if let Paint::Solid(color) = &cmd.brush {
            let rgba = color.to_rgba8().to_u8_array();
            // A fully transparent fill paints nothing (the paint tree emits one
            // for the root block), but tiny-skia still walks every scanline —
            // and that rect spans the whole chunk.
            if rgba[3] == 0 {
                return;
            }
            if rgba == self.base_color
                && self.layers.is_empty()
                && covers_page(&cmd.shape, transform, self.width, self.height)
            {
                // A page background equal to the base colour: already there.
                return;
            }
        }
        if let Paint::Pattern(pattern) = &cmd.brush {
            let converted = self.pattern_brush(pattern, transform, cmd.brush_transform);
            let clip = self.clip.as_deref();
            let pixmap = pixmap_mut(&mut self.base, &mut self.layers);
            if let Some((brush, adjusted)) = converted {
                draw_image_fill(
                    pixmap,
                    &brush,
                    &cmd.shape,
                    cmd.fill,
                    transform,
                    Some(adjusted),
                    clip,
                    &mut self.image_cache,
                    cmd.anti_aliasing.is_enabled(),
                );
            }
            return;
        }
        let clip = self.clip.as_deref();
        let pixmap = pixmap_mut(&mut self.base, &mut self.layers);
        let anti_alias = cmd.anti_aliasing.is_enabled();
        match &cmd.brush {
            Paint::Solid(color) => {
                draw_fill(
                    pixmap, &cmd.shape, transform, *color, cmd.fill, clip, anti_alias,
                );
            }
            Paint::Gradient(gradient) => {
                let brush_transform = cmd.brush_transform.unwrap_or(Affine::IDENTITY);
                if let Some(shader) = gradient_shader(gradient, transform * brush_transform) {
                    draw_fill_shader(
                        pixmap, &cmd.shape, transform, shader, cmd.fill, clip, anti_alias,
                    );
                }
            }
            Paint::Image(image) => {
                draw_image_fill(
                    pixmap,
                    image,
                    &cmd.shape,
                    cmd.fill,
                    transform,
                    cmd.brush_transform,
                    clip,
                    &mut self.image_cache,
                    anti_alias,
                );
            }
            _ => {}
        }
    }

    fn stroke(&mut self, cmd: &anyrender::recording::StrokeCommand) {
        let transform = self.page_transform * cmd.transform;
        if let Paint::Pattern(pattern) = &cmd.brush {
            let converted = self.pattern_brush(pattern, transform, cmd.brush_transform);
            let clip = self.clip.as_deref();
            let pixmap = pixmap_mut(&mut self.base, &mut self.layers);
            if let Some((brush, adjusted)) = converted {
                let paint = Paint::Image(brush);
                draw_stroke(
                    pixmap,
                    &cmd.shape,
                    transform,
                    &paint,
                    Some(adjusted),
                    &cmd.style,
                    clip,
                    cmd.anti_aliasing.is_enabled(),
                );
            }
            return;
        }
        let clip = self.clip.as_deref();
        let pixmap = pixmap_mut(&mut self.base, &mut self.layers);
        draw_stroke(
            pixmap,
            &cmd.shape,
            transform,
            &cmd.brush,
            cmd.brush_transform,
            &cmd.style,
            clip,
            cmd.anti_aliasing.is_enabled(),
        );
    }

    fn glyph_run(&mut self, cmd: &'a anyrender::recording::GlyphRunCommand) {
        let transform = self.page_transform * cmd.transform;
        let local_top = self.local_top;
        let local_bottom = self.local_bottom;
        if let Paint::Pattern(pattern) = &cmd.brush {
            let converted = self.pattern_brush(pattern, transform, None);
            let coverage_lut = &self.coverage_lut;
            let clip = self.clip.as_deref();
            let pixmap = pixmap_mut(&mut self.base, &mut self.layers);
            if let Some((brush, adjusted)) = converted {
                let paint = Paint::Image(brush);
                let options = GlyphOptions {
                    style: &cmd.style,
                    embolden: cmd.embolden,
                    pixel_snap: cmd.pixel_snap,
                    hinting: self.hinting,
                    anti_alias: cmd.anti_aliasing.is_enabled(),
                };
                draw_glyphs_with_brush(
                    pixmap,
                    &cmd.font_data,
                    cmd.font_size,
                    &cmd.glyphs,
                    &cmd.normalized_coords,
                    transform,
                    cmd.glyph_transform,
                    &paint,
                    Some(adjusted),
                    cmd.brush_alpha,
                    local_top,
                    local_bottom,
                    clip,
                    coverage_lut,
                    &mut self.faces,
                    self.glyph_cache,
                    &options,
                );
            }
            return;
        }
        let options = GlyphOptions {
            style: &cmd.style,
            embolden: cmd.embolden,
            pixel_snap: cmd.pixel_snap,
            hinting: self.hinting,
            anti_alias: cmd.anti_aliasing.is_enabled(),
        };
        let coverage_lut = &self.coverage_lut;
        let clip = self.clip.as_deref();
        let pixmap = pixmap_mut(&mut self.base, &mut self.layers);
        if let Some(color) = solid_color(&cmd.brush) {
            draw_glyphs(
                pixmap,
                &cmd.font_data,
                cmd.font_size,
                &cmd.glyphs,
                &cmd.normalized_coords,
                transform,
                cmd.glyph_transform,
                color,
                cmd.brush_alpha,
                local_top,
                local_bottom,
                clip,
                coverage_lut,
                &mut self.faces,
                self.glyph_cache,
                &options,
            );
            return;
        }
        draw_glyphs_with_brush(
            pixmap,
            &cmd.font_data,
            cmd.font_size,
            &cmd.glyphs,
            &cmd.normalized_coords,
            transform,
            cmd.glyph_transform,
            &cmd.brush,
            None,
            cmd.brush_alpha,
            local_top,
            local_bottom,
            clip,
            coverage_lut,
            &mut self.faces,
            self.glyph_cache,
            &options,
        );
    }

    /// `mask-image`, CSS masks and SVG clip masks: the content drawn until the
    /// pop becomes the mask for the content drawn before it in the enclosing
    /// layer. Everything outside the mask's clip counts as fully masked.
    ///
    /// A mask layer is recorded like an ordinary layer, with `mask_mode` set:
    /// on pop, its content multiplies the parent's existing pixels instead of
    /// being composited over them. The mask content is clipped to the mask
    /// shape while it is drawn, so the layer is transparent outside it.
    fn push_mask_layer(&mut self, cmd: &MaskLayerCommand) {
        let old = self.clip.take();
        let transform = self.page_transform * cmd.transform;
        let shape = shape_mask(&cmd.clip, transform, cmd.fill, self.width, self.height);
        let clip = push_clip_mask(old.clone(), shape);
        self.clip = clip.clone();
        let pixmap = Pixmap::new(self.width, self.height).expect("non-zero layer bitmap");
        self.layers.push(LayerFrame {
            old_clip: old,
            full: Some(FullLayer {
                pixmap,
                clip,
                alpha: 1.0,
                blend: SkBlendMode::SourceOver,
                filter: None,
                backdrop_filter: None,
                region: FilterRegion::Page,
                tile: None,
                mask_mode: Some(cmd.mode),
                filter_transform: transform,
            }),
        });
    }

    fn push_clip(&mut self, cmd: &ClipCommand) {
        let old = self.clip.take();
        let transform = self.page_transform * cmd.transform;
        let mask = shape_mask(&cmd.clip, transform, cmd.fill, self.width, self.height);
        self.clip = push_clip_mask(old.clone(), mask);
        self.layers.push(LayerFrame {
            old_clip: old,
            full: None,
        });
    }

    fn push_layer(&mut self, cmd: &LayerCommand) {
        let old = self.clip.take();
        let transform = self.page_transform * cmd.transform;
        // A filtered layer only affects the pixels under its clip grown by the
        // filter's reach. Text shadows are per line and would otherwise blur (and
        // composite) a whole page per line - seconds on a shadowed page.
        let region = match cmd.filter.as_deref() {
            // `CRE_FULL_PAGE_FILTER=1` restores filtering the whole page, for
            // comparing a page that looks wrong against the slow path.
            Some(filter)
                if cmd.backdrop_filter.is_none()
                    && std::env::var_os("CRE_FULL_PAGE_FILTER").is_none() =>
            {
                filter_region(&cmd.clip, transform, filter, self.width, self.height)
            }
            _ => FilterRegion::Page,
        };
        if matches!(region, FilterRegion::OffPage) {
            // Nothing this layer paints can reach the page (the chunk scene
            // holds every line, and most shadowed lines are off this page).
            // Keep the clip so the drawing is discarded, but skip the bitmap
            // and the filter.
            let mask = shape_mask(&cmd.clip, transform, cmd.fill, self.width, self.height);
            self.clip = push_clip_mask(old.clone(), mask);
            self.layers.push(LayerFrame {
                old_clip: old,
                full: None,
            });
            return;
        }
        if let FilterRegion::Rect(tile) = region {
            // Filtered layer that only covers part of the page: render it into
            // a tile of that size (a page-sized pixmap and clip mask per line
            // dominated the cost), then composite it at its origin.
            //
            // TODO(upstream): Blitz paints a text shadow as one filtered layer
            // per *line* - `draw_line_text_shadows` batches the runs of one
            // line that share a shadow list, not the whole block, so a page of
            // poetry is one layer per line. Batching per element would make
            // this a layer or two per page; until then each layer is kept cheap
            // here (tile-sized, off-page ones skipped).
            let parent_clip = old.as_deref().and_then(|mask| crop_mask(mask, tile));
            let tile_restore = TileRestore {
                width: self.width,
                height: self.height,
                page_transform: self.page_transform,
                local_top: self.local_top,
                local_bottom: self.local_bottom,
            };
            self.width = tile.width();
            self.height = tile.height();
            self.page_transform = Affine::translate((-f64::from(tile.x()), -f64::from(tile.y())))
                * self.page_transform;
            self.local_top -= tile.y() as f32;
            self.local_bottom -= tile.y() as f32;
            let transform = self.page_transform * cmd.transform;
            let mask = shape_mask(&cmd.clip, transform, cmd.fill, self.width, self.height);
            self.clip = push_clip_mask(parent_clip, mask);
            let pixmap = Pixmap::new(self.width, self.height).expect("non-zero layer bitmap");
            self.layers.push(LayerFrame {
                old_clip: old,
                full: Some(FullLayer {
                    pixmap,
                    clip: self.clip.clone(),
                    alpha: cmd.alpha.clamp(0.0, 1.0),
                    blend: map_blend(cmd.blend),
                    filter: cmd.filter.clone(),
                    backdrop_filter: None,
                    region,
                    tile: Some(tile_restore),
                    mask_mode: None,
                    filter_transform: transform,
                }),
            });
            return;
        }
        let mask = shape_mask(&cmd.clip, transform, cmd.fill, self.width, self.height);
        let clip = push_clip_mask(old.clone(), mask);
        self.clip = clip.clone();
        let pixmap = Pixmap::new(self.width, self.height).expect("non-zero layer bitmap");
        self.layers.push(LayerFrame {
            old_clip: old,
            full: Some(FullLayer {
                pixmap,
                clip,
                alpha: cmd.alpha.clamp(0.0, 1.0),
                blend: map_blend(cmd.blend),
                filter: cmd.filter.clone(),
                backdrop_filter: cmd.backdrop_filter.clone(),
                region: FilterRegion::Page,
                tile: None,
                mask_mode: None,
                filter_transform: transform,
            }),
        });
    }

    fn pop_layer(&mut self) {
        let Some(frame) = self.layers.pop() else {
            return;
        };
        let old_clip = frame.old_clip;
        let Some(mut full) = frame.full else {
            self.clip = old_clip;
            return;
        };
        if let Some(mode) = full.mask_mode {
            self.clip = old_clip;
            let clip = self.clip.as_deref();
            let parent = pixmap_mut(&mut self.base, &mut self.layers);
            apply_mask_layer(parent, &full.pixmap, mode, clip);
            return;
        }
        if let Some(tile_restore) = full.tile.take() {
            // Tile-sized filtered layer: filter the tile and composite it at
            // the origin `filter_region` chose.
            if let Some(filter) = &full.filter {
                apply_filter(&mut full.pixmap, filter, full.filter_transform);
            }
            let FilterRegion::Rect(tile) = full.region else {
                return;
            };
            self.clip = old_clip;
            self.width = tile_restore.width;
            self.height = tile_restore.height;
            self.page_transform = tile_restore.page_transform;
            self.local_top = tile_restore.local_top;
            self.local_bottom = tile_restore.local_bottom;
            let parent_clip = self.clip.as_deref();
            let parent = pixmap_mut(&mut self.base, &mut self.layers);
            parent.draw_pixmap(
                tile.x(),
                tile.y(),
                full.pixmap.as_ref(),
                &PixmapPaint {
                    opacity: full.alpha,
                    blend_mode: full.blend,
                    quality: FilterQuality::Nearest,
                },
                Transform::identity(),
                parent_clip,
            );
            return;
        }
        if let Some(filter) = &full.filter {
            apply_filter(&mut full.pixmap, filter, full.filter_transform);
        }
        self.clip = old_clip;
        let parent_clip = self.clip.as_deref();
        let (width, height) = (self.width, self.height);
        let parent = pixmap_mut(&mut self.base, &mut self.layers);
        if let Some(backdrop) = &full.backdrop_filter {
            let mut filtered = Pixmap::new(width, height).expect("backdrop bitmap");
            filtered.draw_pixmap(
                0,
                0,
                parent.as_ref(),
                &PixmapPaint {
                    opacity: 1.0,
                    blend_mode: SkBlendMode::SourceOver,
                    quality: FilterQuality::Nearest,
                },
                Transform::identity(),
                None,
            );
            apply_filter(&mut filtered, backdrop, full.filter_transform);
            parent.draw_pixmap(
                0,
                0,
                filtered.as_ref(),
                &PixmapPaint {
                    opacity: 1.0,
                    blend_mode: SkBlendMode::Source,
                    quality: FilterQuality::Nearest,
                },
                Transform::identity(),
                full.clip.as_deref(),
            );
        }
        parent.draw_pixmap(
            0,
            0,
            full.pixmap.as_ref(),
            &PixmapPaint {
                opacity: full.alpha,
                blend_mode: full.blend,
                quality: FilterQuality::Nearest,
            },
            Transform::identity(),
            parent_clip,
        );
    }

    fn box_shadow(&mut self, cmd: &BoxShadowCommand) {
        // anyrender's own geometry: it applies CSS `spread` to the box and to
        // each corner's radius, moves the result by `offset`, and computes the
        // area the shadow may paint into (`Outset` is cut out of the box,
        // `Inset` stays inside it).
        let geometry = BoxShadowGeometry::new(
            &cmd.box_shape,
            cmd.offset,
            cmd.spread,
            cmd.std_dev,
            cmd.kind,
        );
        let transform = self.page_transform * cmd.transform;
        let (width, height) = (self.width, self.height);
        let area = geometry
            .needs_clip()
            .then(|| shape_mask(&geometry.area, transform, AnyFill::NonZero, width, height))
            .flatten();

        if cmd.std_dev <= 0.5 {
            let clip = push_clip_mask(self.clip.clone(), area);
            let pixmap = pixmap_mut(&mut self.base, &mut self.layers);
            draw_fill(
                pixmap,
                &geometry.unblurred_path(),
                transform,
                cmd.color,
                AnyFill::NonZero,
                clip.as_deref(),
                true,
            );
            return;
        }

        // The shape to blur: the shadow box, or for an inset shadow the box
        // around it with the hole cut out, so the blur starts at its edge.
        let path = if geometry.is_inset() {
            let outer = geometry
                .box_shape
                .bounding_box()
                .union(geometry.shadow.bounding_box())
                .inflate(3.0 * geometry.std_dev + 1.0, 3.0 * geometry.std_dev + 1.0);
            let mut path = outer.to_path(0.1);
            path.extend(geometry.shadow.to_path(0.1).reverse_subpaths());
            path
        } else {
            geometry.shadow.to_path(0.1)
        };
        let Some(sk_path) = crate::masks::to_skia_path(&path, transform) else {
            return;
        };
        let Some(region) = shadow_region(&path, transform, cmd.std_dev as f32, width, height)
        else {
            return;
        };
        if region.x() == 0
            && region.y() == 0
            && region.width() == width
            && region.height() == height
        {
            let Some(mut mask) = Mask::new(width, height) else {
                return;
            };
            mask.fill_path(&sk_path, FillRule::Winding, true, Transform::identity());
            blur_mask(&mut mask, cmd.std_dev as f32);
            let clip = push_clip_mask(self.clip.clone(), area);
            let mask = intersect_optional(clip.as_deref(), Some(mask));
            let Some(page) = full_page_path(width, height) else {
                return;
            };
            let paint = skia_paint(cmd.color);
            let pixmap = pixmap_mut(&mut self.base, &mut self.layers);
            pixmap.fill_path(
                &page,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                mask.as_ref(),
            );
            return;
        }

        // A shadow that only covers part of the page: blur just its region.
        // A page-sized mask plus its blur passes is what dominated the cost
        // of a small shadow on a full page.
        let Some(mut mask) = Mask::new(region.width(), region.height()) else {
            return;
        };
        mask.fill_path(
            &sk_path,
            FillRule::Winding,
            true,
            Transform::from_translate(-(region.x() as f32), -(region.y() as f32)),
        );
        blur_mask(&mut mask, cmd.std_dev as f32);
        let clip = push_clip_mask(self.clip.clone(), area);
        let parent_clip = clip.as_deref();
        let Some(tile_rect) = full_page_path(region.width(), region.height()) else {
            return;
        };
        let Some(mut tile) = Pixmap::new(region.width(), region.height()) else {
            return;
        };
        tile.fill_path(
            &tile_rect,
            &skia_paint(cmd.color),
            FillRule::Winding,
            Transform::identity(),
            Some(&mask),
        );
        let pixmap = pixmap_mut(&mut self.base, &mut self.layers);
        pixmap.draw_pixmap(
            region.x(),
            region.y(),
            tile.as_ref(),
            &PixmapPaint {
                opacity: 1.0,
                blend_mode: SkBlendMode::SourceOver,
                quality: FilterQuality::Nearest,
            },
            Transform::identity(),
            parent_clip,
        );
    }
}

fn pixmap_mut<'a>(base: &'a mut Pixmap, layers: &'a mut [LayerFrame]) -> &'a mut Pixmap {
    for frame in layers.iter_mut().rev() {
        if let Some(full) = frame.full.as_mut() {
            return &mut full.pixmap;
        }
    }
    base
}

/// True when the path is a closed polygon whose vertices are all corners of a
/// rectangle that covers the whole page. Straight-line-only is required so a
/// curve cannot bulge outside the bounding box.
fn push_clip_mask(current: Option<Arc<Mask>>, new: Option<Mask>) -> Option<Arc<Mask>> {
    match (current, new) {
        (Some(current), Some(mut new)) => {
            for (dst, src) in new.data_mut().iter_mut().zip(current.data()) {
                *dst = ((u16::from(*dst) * u16::from(*src)) / 255) as u8;
            }
            Some(Arc::new(new))
        }
        (Some(current), None) => Some(current),
        (None, Some(new)) => Some(Arc::new(new)),
        (None, None) => None,
    }
}

/// Device rectangle a blurred shadow can reach, clipped to the page.
///
/// The path is in page coordinates; `transform` maps it to device space. The
/// padding covers the blur's reach (three box passes of `radius` each) plus a
/// pixel of slack for the path rasteriser.
fn shadow_region(
    path: &BezPath,
    transform: Affine,
    std_dev: f32,
    width: u32,
    height: u32,
) -> Option<IntRect> {
    let bounds = path.bounding_box();
    let corners = [
        transform * kurbo::Point::new(bounds.x0, bounds.y0),
        transform * kurbo::Point::new(bounds.x1, bounds.y0),
        transform * kurbo::Point::new(bounds.x0, bounds.y1),
        transform * kurbo::Point::new(bounds.x1, bounds.y1),
    ];
    let (mut x0, mut y0) = (f64::INFINITY, f64::INFINITY);
    let (mut x1, mut y1) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for corner in corners {
        x0 = x0.min(corner.x);
        y0 = y0.min(corner.y);
        x1 = x1.max(corner.x);
        y1 = y1.max(corner.y);
    }
    let pad = 3.0 * f64::from(blur_radius(std_dev) as u32) + 2.0;
    let left = (x0 - pad).floor().clamp(0.0, width as f64) as i32;
    let top = (y0 - pad).floor().clamp(0.0, height as f64) as i32;
    let right = (x1 + pad).ceil().clamp(0.0, width as f64) as i32;
    let bottom = (y1 + pad).ceil().clamp(0.0, height as f64) as i32;
    if left >= right || top >= bottom {
        return None;
    }
    IntRect::from_ltrb(left, top, right, bottom)
}

fn map_blend(blend: BlendMode) -> SkBlendMode {
    if blend.compose == Compose::Plus {
        return SkBlendMode::Plus;
    }
    match blend.mix {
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

/// What part of the page a filtered layer can affect.
enum FilterRegion {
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
fn filter_region(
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

fn blur_mask(mask: &mut Mask, std_dev: f32) {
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

fn blur_radius(std_dev: f32) -> usize {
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
fn apply_mask_layer(parent: &mut Pixmap, mask: &Pixmap, mode: MaskMode, clip: Option<&Mask>) {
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

fn apply_filter(pixmap: &mut Pixmap, filter: &Filter, transform: Affine) {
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

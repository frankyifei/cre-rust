//! Drawing pages.
//!
//! A page render turns the page's chunk into a live DOM, paints the visible
//! slice into a bitmap and caches the last few pages so a scroll does not
//! repaint. Everything here is about the pixels: the page *numbers* live in
//! `page_table.rs`, the page *text* in `text.rs`.

use super::xpointer;
use crate::reading::xpointer::rendered_text_nodes;
use crate::*;
use anyhow::bail;

impl Document {
    pub fn render_page_with_stats(
        &mut self,
        page: usize,
    ) -> Result<(Arc<PageBitmap>, usize, usize)> {
        self.render_page_with_stats_inner(page)
    }

    fn render_page_with_stats_inner(
        &mut self,
        page: usize,
    ) -> Result<(Arc<PageBitmap>, usize, usize)> {
        // Page numbers may have moved while the background worker laid the
        // rest of the book out; install what is ready before using them.
        self.drain_background_layouts();
        let profile = std::env::var_os("CRE_RENDER_PROFILE").is_some();
        let call_started = std::time::Instant::now();
        // A chunk that has not been laid out since the last settings change only
        // has provisional pages; lay it out before trusting its geometry.
        let page = self.ensure_page_layout(page)?;
        let Some(index) = page.checked_sub(1) else {
            bail!("page numbers are 1-based");
        };
        let Some(snapshot) = self.page_table.page_at(index) else {
            bail!("page {page} is outside 1..={}", self.page_count());
        };
        let chunk_index = snapshot.chunk();
        let (paint_top, paint_bottom) = snapshot.window().local_paint();
        let geometry = self.view_geometry();

        if let Some(cached) = self.cached_page_image(page) {
            self.ensure_chunk(chunk_index)?;
            return Ok((
                cached.bitmap.clone(),
                cached.image_count,
                cached.image_surface,
            ));
        }

        let (bitmap, image_count, image_surface) = {
            self.ensure_chunk(chunk_index)?;
            let mut active = self.active.borrow_mut();
            let active = active
                .as_mut()
                .context("active document chunk is missing")?;
            let viewport_scale = self.viewport_scale;
            let fixed_layout = self.fixed_layouts.get(chunk_index).and_then(|fixed| *fixed);
            let mut scene = Scene::default();
            let mut placed: Vec<cre_paint::PlacedImage> = Vec::new();
            if let Some(fixed) = fixed_layout {
                ActiveEngine::scroll(&mut active.doc, 0.0);
                let (fit, offset_x, offset_y) = geometry.fixed_page_transform(fixed);
                let scale = viewport_scale * fit;
                let mut request = PaintRequest {
                    scale: scale as f64,
                    width: self.width,
                    height: self.height,
                    offset_x: (offset_x * viewport_scale).round().max(0.0) as u32,
                    offset_y: (offset_y * viewport_scale).round().max(0.0) as u32,
                    image_nodes: &active.image_nodes,
                    image_page_bottom: f32::MAX,
                    image_scale: viewport_scale * fit,
                    image_offset_x: offset_x * viewport_scale,
                    image_offset_y: offset_y * viewport_scale,
                    images: &self.images,
                    resources: &self.resources,
                    base_url: &self.base_url,
                    placed: &mut placed,
                };
                ActiveEngine::paint(&mut active.doc, &mut request, &mut scene);
                let (paint_left, paint_top, paint_right, paint_bottom) =
                    geometry.fixed_page_rect(fixed);
                let (image_arc, paint_count, paint_surface) = paint_page(
                    &scene,
                    self.width,
                    self.height,
                    0.0,
                    paint_left,
                    paint_right,
                    paint_top,
                    paint_bottom,
                    self.background_color,
                    self.font_gamma,
                    &placed,
                );
                (
                    image_arc,
                    paint_count + placed.len(),
                    paint_surface + placed_image_area(&placed, self.width, self.height),
                )
            } else {
                let record_started = std::time::Instant::now();
                ActiveEngine::scroll(&mut active.doc, f64::from(snapshot.window().origin));
                let mut request = PaintRequest {
                    scale: viewport_scale as f64,
                    width: self.width,
                    height: self.height,
                    offset_x: 0,
                    offset_y: 0,
                    image_nodes: &active.image_nodes,
                    image_page_bottom: paint_bottom,
                    image_scale: viewport_scale,
                    image_offset_x: 0.0,
                    image_offset_y: 0.0,
                    images: &self.images,
                    resources: &self.resources,
                    base_url: &self.base_url,
                    placed: &mut placed,
                };
                ActiveEngine::paint(&mut active.doc, &mut request, &mut scene);
                if std::env::var_os("CRE_RENDER_PROFILE").is_some() {
                    eprintln!(
                        "render profile page {page}: record={:.2}ms commands={}",
                        record_started.elapsed().as_secs_f64() * 1000.0,
                        scene.commands.len()
                    );
                }
                let local_top = paint_top * viewport_scale;
                let local_bottom = paint_bottom * viewport_scale;
                let paint_started = std::time::Instant::now();
                let (image_arc, paint_count, paint_surface) = paint_page_cached(
                    &scene,
                    self.width,
                    self.height,
                    0.0,
                    0.0,
                    self.width as f32,
                    local_top,
                    local_bottom,
                    self.background_color,
                    self.font_gamma,
                    &placed,
                    &mut self.paint_cache.borrow_mut(),
                );
                let image_count = paint_count + placed.len();
                let image_surface =
                    paint_surface + placed_image_area(&placed, self.width, self.height);
                if std::env::var_os("CRE_RENDER_PROFILE").is_some() {
                    eprintln!(
                        "render profile page {page}: paint={:.2}ms",
                        paint_started.elapsed().as_secs_f64() * 1000.0
                    );
                }
                (image_arc, image_count, image_surface)
            }
        };
        let image = PageImage {
            bitmap: bitmap.clone(),
            image_count,
            image_surface,
        };
        let out = (bitmap.clone(), image_count, image_surface);
        self.cache_page_image(page, image);
        if profile {
            eprintln!(
                "  render total page {page}: {:.2}ms rss={}kB",
                call_started.elapsed().as_secs_f64() * 1000.0,
                resident_bytes().unwrap_or(0) / 1024
            );
        }
        Ok(out)
    }

    pub fn render_page_color_with_stats(
        &mut self,
        page: usize,
    ) -> Result<(Arc<ColorPageBitmap>, usize, usize)> {
        let page = self.ensure_page_layout(page)?;
        let Some(index) = page.checked_sub(1) else {
            bail!("page numbers are 1-based");
        };
        let Some(snapshot) = self.page_table.page_at(index) else {
            bail!("page {page} is outside 1..={}", self.page_count());
        };
        let chunk_index = snapshot.chunk();
        let (paint_top, paint_bottom) = snapshot.window().local_paint();

        self.ensure_chunk(chunk_index)?;
        let mut active = self.active.borrow_mut();
        let active = active
            .as_mut()
            .context("active document chunk is missing")?;
        let viewport_scale = self.viewport_scale;
        let fixed_layout = self.fixed_layouts.get(chunk_index).and_then(|fixed| *fixed);
        let mut scene = Scene::default();
        let mut placed: Vec<cre_paint::PlacedImage> = Vec::new();
        let geometry = self.view_geometry();
        let (paint_left, paint_right, local_top, local_bottom) = if let Some(fixed) = fixed_layout {
            ActiveEngine::scroll(&mut active.doc, 0.0);
            let (fit, offset_x, offset_y) = geometry.fixed_page_transform(fixed);
            let scale = viewport_scale * fit;
            let mut request = PaintRequest {
                scale: scale as f64,
                width: self.width,
                height: self.height,
                offset_x: (offset_x * viewport_scale).round().max(0.0) as u32,
                offset_y: (offset_y * viewport_scale).round().max(0.0) as u32,
                image_nodes: &active.image_nodes,
                image_page_bottom: f32::MAX,
                image_scale: viewport_scale * fit,
                image_offset_x: offset_x * viewport_scale,
                image_offset_y: offset_y * viewport_scale,
                images: &self.images,
                resources: &self.resources,
                base_url: &self.base_url,
                placed: &mut placed,
            };
            ActiveEngine::paint(&mut active.doc, &mut request, &mut scene);
            let (left, top, right, bottom) = geometry.fixed_page_rect(fixed);
            (left, right, top, bottom)
        } else {
            ActiveEngine::scroll(&mut active.doc, f64::from(snapshot.window().origin));
            let mut request = PaintRequest {
                scale: viewport_scale as f64,
                width: self.width,
                height: self.height,
                offset_x: 0,
                offset_y: 0,
                image_nodes: &active.image_nodes,
                image_page_bottom: paint_bottom,
                image_scale: viewport_scale,
                image_offset_x: 0.0,
                image_offset_y: 0.0,
                images: &self.images,
                resources: &self.resources,
                base_url: &self.base_url,
                placed: &mut placed,
            };
            ActiveEngine::paint(&mut active.doc, &mut request, &mut scene);
            (
                0.0,
                self.width as f32,
                paint_top * viewport_scale,
                paint_bottom * viewport_scale,
            )
        };
        let (bitmap, image_count, image_surface) = paint_page_rgba(
            &scene,
            self.width,
            self.height,
            0.0,
            paint_left,
            paint_right,
            local_top,
            local_bottom,
            self.background_color,
            self.font_gamma,
            &placed,
        );
        Ok((
            bitmap,
            image_count + placed.len(),
            image_surface + placed_image_area(&placed, self.width, self.height),
        ))
    }

    pub fn render_current_page_color_with_stats(
        &mut self,
    ) -> Result<(Arc<ColorPageBitmap>, usize, usize)> {
        self.render_page_color_with_stats(self.current_page)
    }

    pub fn set_font_gamma(&mut self, gamma: f32) {
        let gamma = if gamma.is_finite() {
            gamma.clamp(0.1, 15.0)
        } else {
            1.0
        };
        if gamma != self.font_gamma {
            self.font_gamma = gamma;
            self.clear_page_image_cache();
        }
    }

    pub fn render_page(&mut self, page: usize) -> Result<PageBitmap> {
        let (bitmap, _, _) = self.render_page_with_stats(page)?;
        Ok(bitmap.as_ref().clone())
    }

    pub fn render_current_page(&mut self) -> Result<PageBitmap> {
        self.render_page(self.current_page)
    }

    pub fn render_current_page_with_stats(&mut self) -> Result<(Arc<PageBitmap>, usize, usize)> {
        self.render_page_with_stats(self.current_page)
    }

    /// A gray page bitmap kept in scroll's own small cache.
    fn scroll_page_gray(&mut self, page: usize) -> Result<PageImage> {
        let cached = self
            .scroll_gray_pages
            .borrow()
            .iter()
            .rev()
            .find(|entry| entry.page == page)
            .cloned();
        if let Some(cached) = cached {
            return Ok(PageImage {
                bitmap: cached.bitmap,
                image_count: cached.image_count,
                image_surface: cached.image_surface,
            });
        }
        let (bitmap, image_count, image_surface) = self.render_page_with_stats(page)?;
        {
            let mut cache = self.scroll_gray_pages.borrow_mut();
            if cache.len() >= 4 {
                cache.remove(0);
            }
            cache.push(ScrollPage {
                page,
                bitmap: bitmap.clone(),
                image_count,
                image_surface,
            });
        }
        Ok(PageImage {
            bitmap,
            image_count,
            image_surface,
        })
    }

    /// A color page bitmap kept in scroll's own small cache.
    fn scroll_page_color(&mut self, page: usize) -> Result<(Arc<ColorPageBitmap>, usize, usize)> {
        let cached = self
            .scroll_color_pages
            .borrow()
            .iter()
            .rev()
            .find(|entry| entry.page == page)
            .cloned();
        if let Some(cached) = cached {
            return Ok((cached.bitmap, cached.image_count, cached.image_surface));
        }
        let (bitmap, image_count, image_surface) = self.render_page_color_with_stats(page)?;
        {
            let mut cache = self.scroll_color_pages.borrow_mut();
            if cache.len() >= 4 {
                cache.remove(0);
            }
            cache.push(ScrollPage {
                page,
                bitmap: bitmap.clone(),
                image_count,
                image_surface,
            });
        }
        Ok((bitmap, image_count, image_surface))
    }

    /// Composite the current scroll viewport from page bitmaps.
    ///
    /// Page bands tile the document y axis across chunk boundaries, so this
    /// never needs to stitch two chunks in one scene: each page is rendered by
    /// the engine normally, and the rows are copied in document order.
    pub fn render_viewport_with_stats(&mut self) -> Result<(Arc<PageBitmap>, usize, usize)> {
        let top = self.viewport_top();
        if let Some(view) = self.scroll_view_gray.borrow().as_ref()
            && view.top == top
        {
            return Ok((view.bitmap.clone(), view.image_count, view.image_surface));
        }
        let (bitmap, image_count, image_surface) = self.render_viewport_gray(top)?;
        *self.scroll_view_gray.borrow_mut() = Some(ScrollView {
            top,
            bitmap: bitmap.clone(),
            image_count,
            image_surface,
        });
        Ok((bitmap, image_count, image_surface))
    }

    /// Color version of [`Self::render_viewport_with_stats`].
    pub fn render_viewport_color_with_stats(
        &mut self,
    ) -> Result<(Arc<ColorPageBitmap>, usize, usize)> {
        let top = self.viewport_top();
        if let Some(view) = self.scroll_view_color.borrow().as_ref()
            && view.top == top
        {
            return Ok((view.bitmap.clone(), view.image_count, view.image_surface));
        }
        let (bitmap, image_count, image_surface) = self.render_viewport_color(top)?;
        *self.scroll_view_color.borrow_mut() = Some(ScrollView {
            top,
            bitmap: bitmap.clone(),
            image_count,
            image_surface,
        });
        Ok((bitmap, image_count, image_surface))
    }

    fn render_viewport_gray(&mut self, top: i64) -> Result<(Arc<PageBitmap>, usize, usize)> {
        let background = gray_background(self.background_color);
        let mut out = PageBitmap::new(self.width, self.height, background);
        let mut page = self.page_at_doc_y(top);
        let fixed_page = self.page_is_fixed(page);
        let top = if fixed_page {
            self.page_start_y(page)
        } else {
            top
        };
        if fixed_page {
            let image = self.scroll_page_gray(page)?;
            let rows = self.height.min(image.bitmap.height);
            copy_gray_rows(&image.bitmap, 0, &mut out, 0, rows);
            return Ok((Arc::new(out), image.image_count, image.image_surface));
        }
        let mut out_y = 0u32;
        let mut image_count = 0usize;
        let mut image_surface = 0usize;
        while out_y < self.height && page <= self.page_count() {
            let band_start = top + i64::from(out_y);
            let (start, end) = self.page_band(page);
            if end <= band_start {
                page += 1;
                continue;
            }
            let visible_start = band_start.max(start);
            let rows = (end - visible_start).max(0) as u32;
            let rows = rows.min(self.height - out_y);
            if rows == 0 {
                page += 1;
                continue;
            }
            let src_start = (visible_start - start).max(0) as u32;
            let image = self.scroll_page_gray(page)?;
            let copy = rows.min(image.bitmap.height.saturating_sub(src_start));
            if copy > 0 {
                copy_gray_rows(&image.bitmap, src_start, &mut out, out_y, copy);
                out_y += copy;
                image_count += image.image_count;
                image_surface += image.image_surface;
            }
            page += 1;
        }
        Ok((Arc::new(out), image_count, image_surface))
    }

    fn render_viewport_color(&mut self, top: i64) -> Result<(Arc<ColorPageBitmap>, usize, usize)> {
        let mut out = ColorPageBitmap::new(self.width, self.height, self.background_color);
        let mut page = self.page_at_doc_y(top);
        let fixed_page = self.page_is_fixed(page);
        let top = if fixed_page {
            self.page_start_y(page)
        } else {
            top
        };
        if fixed_page {
            let (bitmap, count, surface) = self.scroll_page_color(page)?;
            let rows = self.height.min(bitmap.height);
            copy_color_rows(&bitmap, 0, &mut out, 0, rows);
            return Ok((Arc::new(out), count, surface));
        }
        let mut out_y = 0u32;
        let mut image_count = 0usize;
        let mut image_surface = 0usize;
        while out_y < self.height && page <= self.page_count() {
            let band_start = top + i64::from(out_y);
            let (start, end) = self.page_band(page);
            if end <= band_start {
                page += 1;
                continue;
            }
            let visible_start = band_start.max(start);
            let rows = (end - visible_start).max(0) as u32;
            let rows = rows.min(self.height - out_y);
            if rows == 0 {
                page += 1;
                continue;
            }
            let src_start = (visible_start - start).max(0) as u32;
            let (bitmap, count, surface) = self.scroll_page_color(page)?;
            let copy = rows.min(bitmap.height.saturating_sub(src_start));
            if copy > 0 {
                copy_color_rows(&bitmap, src_start, &mut out, out_y, copy);
                out_y += copy;
                image_count += count;
                image_surface += surface;
            }
            page += 1;
        }
        Ok((Arc::new(out), image_count, image_surface))
    }

    fn cached_page_image(&self, page: usize) -> Option<PageImage> {
        let image = self.page_image_cache.borrow().get(&page).cloned()?;
        self.touch_page_image_cache(page);
        Some(image)
    }

    fn touch_page_image_cache(&self, page: usize) {
        let mut order = self.page_cache_order.borrow_mut();
        order.retain(|cached| *cached != page);
        order.push(page);
    }

    fn cache_page_image(&self, page: usize, image: PageImage) {
        self.touch_page_image_cache(page);
        let mut cache = self.page_image_cache.borrow_mut();
        loop {
            let evicted = {
                let mut order = self.page_cache_order.borrow_mut();
                if order.len() <= self.memory.page_image_cache_capacity() {
                    break;
                }
                order.remove(0)
            };
            cache.remove(&evicted);
        }
        cache.insert(page, image);
    }

    fn ensure_chunk(&self, index: usize) -> Result<()> {
        if self
            .active
            .borrow()
            .as_ref()
            .is_some_and(|active| active.index == index)
        {
            return Ok(());
        }
        let stored = self
            .sources
            .get(index)
            .context("document chunk is missing")?;
        let html = stored.text()?;
        // Free the current chunk before building the next one: both being
        // resident at once doubles the layout peak, which matters on a device
        // where a single layout is already tens of megabytes. The cached page
        // bitmaps belong to the old chunk too, so drop them as well.
        drop(self.active.borrow_mut().take());
        self.clear_page_image_cache();
        *self.page_boxes_cache.borrow_mut() = None;
        trim_memory();
        let params = self.layout_params();
        let geometry = params.geometry();
        let options = params.options_for_index(index, &self.fixed_layouts);
        let margins = params.margins_for_index(index, &self.fixed_layouts);
        let request = LayoutRequest {
            html: &html,
            base_url: &self.base_url,
            width: options.width,
            height: options.height,
            page_margin: options.page_margin,
            font_size: options.font_size,
            viewport_scale: options.viewport_scale,
            embedded_styles_enabled: options.embedded_styles_enabled,
            stylesheet: options.stylesheet.as_deref(),
            margins: MarginRequest {
                left: margins.left,
                top: margins.top,
                right: margins.right,
                bottom: margins.bottom,
                explicit: margins.is_explicit(),
            },
            fonts: &self.font_blobs,
            net: self.net.clone(),
        };
        let doc = ActiveEngine::create(&request, &self.font_context);
        let mut lines = collect_lines(&doc);
        let math_boxes = collect_math_boxes(&doc);
        extend_lines_for_math(&mut lines, &math_boxes);
        let forced_breaks = crate::pagination::page_breaks::collect_forced_breaks(&doc);
        let mut boxes = collect_content_boxes(&doc);
        for (top, bottom, display) in &math_boxes {
            if *display {
                boxes.push(ContentBox {
                    top: *top,
                    bottom: *bottom,
                });
            }
        }
        boxes.sort_by(|left, right| left.top.total_cmp(&right.top));
        let fixed_layout = self.fixed_layouts.get(index).and_then(|fixed| *fixed);
        let (_page_height_css_u32, page_height_css, page_margin_css) =
            if let Some(fixed) = fixed_layout {
                let height = geometry.fixed_size(fixed).1.max(1.0);
                (height as u32, height, 0.0)
            } else {
                page_geometry(
                    self.width,
                    self.height,
                    self.viewport_scale,
                    self.page_margin,
                )
            };
        // The single fixed-layout page ends where the old per-chunk clip
        // bottom did: the page height minus the chunk's bottom margin (zero
        // for a pre-paginated page, but stated rather than assumed).
        let page_margin_css_bottom = page_geometry(
            self.width,
            self.height,
            self.viewport_scale,
            params.margins_for_index(index, &self.fixed_layouts).bottom,
        )
        .2;
        let page_starts = if fixed_layout.is_some() {
            vec![PageWindow::single_page(
                page_height_css,
                page_margin_css_bottom,
            )]
        } else {
            paginate(
                &lines,
                &boxes,
                &forced_breaks,
                page_height_css,
                page_margin_css,
                page_margin_css,
            )
        };
        let mut image_nodes = Vec::new();
        collect_image_nodes(&doc, &mut image_nodes);
        *self.active.borrow_mut() = Some(ActiveChunk {
            index,
            image_nodes,
            rendered_text_nodes: rendered_text_nodes(&doc, &lines),
            doc,
            lines,
            page_starts,
            layout_maps: xpointer::TextMapCache::default(),
        });
        trim_memory();
        Ok(())
    }

    pub(crate) fn with_active_chunk<T>(
        &self,
        index: usize,
        f: impl FnOnce(&mut ActiveChunk) -> Result<T>,
    ) -> Result<T> {
        self.ensure_chunk(index)?;
        let mut active = self.active.borrow_mut();
        let active = active
            .as_mut()
            .context("active document chunk is missing")?;
        f(active)
    }
}

pub(crate) fn render_length_to_i64(value: f32) -> i64 {
    if !value.is_finite() {
        return 0;
    }
    let bounded = value.max(0.0).round();
    bounded as i64
}

pub(crate) fn render_length_to_u64(value: f32) -> u64 {
    if !value.is_finite() {
        return 0;
    }
    let bounded = value.max(0.0).round();
    bounded as u64
}

fn gray_background(color: u32) -> u8 {
    let r = (color >> 16) & 0xff;
    let g = (color >> 8) & 0xff;
    let b = color & 0xff;
    ((r * 299 + g * 587 + b * 114) / 1000) as u8
}

fn copy_gray_rows(src: &PageBitmap, src_y: u32, dst: &mut PageBitmap, dst_y: u32, rows: u32) {
    let width = src.width.min(dst.width);
    for row in 0..rows {
        let src_off = ((src_y + row) * src.width) as usize;
        let dst_off = ((dst_y + row) * dst.width) as usize;
        dst.data[dst_off..dst_off + width as usize]
            .copy_from_slice(&src.data[src_off..src_off + width as usize]);
    }
}

fn copy_color_rows(
    src: &ColorPageBitmap,
    src_y: u32,
    dst: &mut ColorPageBitmap,
    dst_y: u32,
    rows: u32,
) {
    let width = src.width.min(dst.width) * 4;
    for row in 0..rows {
        let src_off = ((src_y + row) * src.width * 4) as usize;
        let dst_off = ((dst_y + row) * dst.width * 4) as usize;
        dst.data[dst_off..dst_off + width as usize]
            .copy_from_slice(&src.data[src_off..src_off + width as usize]);
    }
}

//! Document layout_pass.

use super::*;
use crate::reading::xpointer;
use crate::reading::xpointer::rendered_text_nodes;

impl Document {
    /// Forget the cached page bitmaps. Layout installs new pages, so the old
    /// images cannot be reused; the orchestration calls this when it replaces
    /// the active chunk.
    pub(crate) fn clear_page_image_cache(&self) {
        self.page_image_cache.borrow_mut().clear();
        self.page_cache_order.borrow_mut().clear();
        self.clear_scroll_view_cache();
    }

    /// Forget the page bitmaps and composites kept for scroll view.
    pub(crate) fn clear_scroll_view_cache(&self) {
        self.scroll_gray_pages.borrow_mut().clear();
        self.scroll_color_pages.borrow_mut().clear();
        *self.scroll_view_gray.borrow_mut() = None;
        *self.scroll_view_color.borrow_mut() = None;
    }

    /// Installs an already parsed chunk as the active one, skipping the second
    /// parse `ensure_chunk` would do.
    pub(crate) fn install_active(
        &self,
        index: usize,
        doc: EngineDoc,
        lines: Vec<LineBox>,
        page_starts: Vec<PageWindow>,
    ) {
        let rendered_text_nodes = rendered_text_nodes(&doc, &lines);
        let mut image_nodes = Vec::new();
        collect_image_nodes(&doc, &mut image_nodes);
        *self.active.borrow_mut() = Some(ActiveChunk {
            index,
            image_nodes,
            rendered_text_nodes,
            doc,
            lines,
            page_starts,
            layout_maps: crate::reading::xpointer::TextMapCache::default(),
        });
    }

    pub(crate) fn apply_options(&mut self, options: &DocumentOptions) {
        self.width = options.width;
        self.height = options.height;
        self.layout_height = options.layout_height;
        // Follow the options of the chunk being laid out: a fixed-layout chunk
        // zeroes its page margin, and the page transform reads this value.
        self.page_margin = options.page_margin;
        self.font_css_size = options.font_size;
        // A served stylesheet resolves its absolute `font-size` keywords
        // against this, so a font change must reach the net provider before the
        // chunk is laid out again.
        self.css_font_size.store(
            options.font_size.to_bits(),
            std::sync::atomic::Ordering::Relaxed,
        );
        if self.font_family != options.font_family {
            self.font_family = options.font_family.clone();
            self.rebuild_font_context();
        }
        self.stylesheet = options.stylesheet.clone();
        self.embedded_styles_enabled = options.embedded_styles_enabled;
        self.viewport_scale = options.viewport_scale;
    }

    /// Lays out one chunk with the current settings.
    ///
    /// The built DOM is returned too: the caller that is about to draw from this
    /// chunk installs it as the active chunk, instead of parsing the HTML a
    /// second time.
    pub(crate) fn layout_chunk(
        &self,
        chunk_index: usize,
    ) -> Result<(ChunkLayout, EngineDoc, Vec<LineBox>, Vec<PageWindow>)> {
        let decompress_started = std::time::Instant::now();
        let html = self
            .sources
            .get(chunk_index)
            .context("document chunk is missing")?
            .text()?;
        if std::env::var_os("CRE_LAYOUT_PROFILE").is_some() {
            eprintln!(
                "profile chunk {chunk_index} decompress: {:.2}ms ({}kB)",
                decompress_started.elapsed().as_secs_f64() * 1000.0,
                html.len() / 1024
            );
        }
        let geometry = self.view_geometry();
        let fixed_height = self
            .fixed_layouts
            .get(chunk_index)
            .and_then(|fixed| *fixed)
            .map(|fixed| geometry.fixed_size(fixed).1);
        layout_chunk_html(
            &html,
            chunk_index,
            &self.base_url,
            self.net.clone(),
            self.font_context.clone(),
            &self.font_blobs,
            &self
                .layout_params()
                .options_for_index(chunk_index, &self.fixed_layouts),
            self.margins,
            fixed_height,
            &self.resources,
            self.embedded_fonts_flag
                .load(std::sync::atomic::Ordering::Relaxed),
        )
    }

    pub(crate) fn ensure_chunk(&self, index: usize) -> Result<()> {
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

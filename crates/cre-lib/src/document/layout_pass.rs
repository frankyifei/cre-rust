//! Document layout_pass.

use super::*;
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
}

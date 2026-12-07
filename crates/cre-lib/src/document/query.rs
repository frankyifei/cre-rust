//! Read-only queries over laid-out pages, text, resources and metadata.
//!
//! The methods here answer questions about a document without starting a
//! layout pass. They share `Document` with the lifecycle code in `mod.rs` but
//! have no reason to live in the crate facade.

use super::*;

impl Document {
    /// Rebuilds the flattened page list, TOC page numbers and page map from the
    /// per-chunk layouts.
    pub(crate) fn rebuild_view(&mut self) {
        let index = self.page_table.rebuild(&self.sources, self.height as f32);
        self.xpointer_pages = index.xpointers;
        self.href_pages = index.anchors;
        self.spine_to_chunk = index.spine_to_chunk;
        self.spine_real_index = index.spine_real_index;
        // First page of the chunk each spine resource lives in. Only used for
        // navigation targets whose chunk has no layout yet (lazy open).
        let href_first_page = index.first_page_by_href;
        let max_flow = index.max_flow;

        let toc = self
            .raw_toc
            .iter()
            .map(|item| {
                let page = page_for_href(&self.href_pages, &item.href)
                    .ok()
                    .or_else(|| provisional_page_for_href(&href_first_page, &item.href));
                let xpointer = page.and_then(|page| self.page_xpointer(page));
                TocEntry {
                    title: item.title.clone(),
                    href: item.href.clone(),
                    depth: item.depth,
                    page,
                    xpointer,
                }
            })
            .collect();
        self.toc = toc;

        let mut page_map: Vec<PageMapEntry> = self
            .raw_page_map_items
            .iter()
            .filter_map(|item| {
                let page = page_for_href(&self.href_pages, &item.href)
                    .ok()
                    .or_else(|| provisional_page_for_href(&href_first_page, &item.href))?;
                let xpointer = self.page_xpointer(page);
                let doc_y = self
                    .page_table
                    .page_at(page.saturating_sub(1))
                    .map(|snapshot| snapshot.doc_top().max(0.0).round() as i64)
                    .unwrap_or(page.saturating_sub(1) as i64 * self.height as i64);
                Some(PageMapEntry {
                    page,
                    xpointer,
                    doc_y,
                    label: item.label.clone(),
                })
            })
            .collect();
        page_map.sort_by_key(|entry| (entry.doc_y, entry.page));
        self.page_map = page_map;

        if max_flow > 0 {
            self.has_non_linear_flows = true;
        }
    }

    /// True when these settings can be applied without regenerating the chunk
    /// HTML, i.e. [`Self::relayout`] can do the work.
    ///
    /// Every format qualifies: the layout settings a chunk needs (font size,
    /// page margin) are tokens filled in when the chunk is laid out, see
    /// `cre-css`. The page *size* is different: image normalisation and the
    /// page-size CSS are baked into the chunk HTML, so it needs a reopen.
    pub fn can_relayout_with(&self, options: &DocumentOptions) -> bool {
        self.phase.started()
            && !self.sources.is_empty()
            && !self.page_table.is_empty()
            && options.width == self.width
            && options.height == self.height
    }

    /// Number of layouts installed by the background worker.
    pub fn background_installs(&self) -> i64 {
        self.background_installs
    }

    /// Whether the background worker still has chunks to lay out.
    pub fn has_background_layout(&self) -> bool {
        matches!(self.phase, LayoutPhase::Completing(_))
    }

    /// Stops the background worker, if any (a new settings change or a close).
    pub(crate) fn stop_background_layout(&mut self) {
        self.phase.stop();
    }

    /// Remaps the page indices that move when chunk `chunk` is laid out again and
    /// its page count changes from `old_count` to `new_count`.
    pub(crate) fn rebase_pages(&mut self, chunk: usize, old_count: usize, new_count: usize) {
        let Some(head) = self.page_table.chunk_first_page(chunk) else {
            return;
        };
        let page = self.current_page;
        if page >= head + old_count {
            let delta = new_count as i64 - old_count as i64;
            self.current_page = (page as i64 + delta).max(1) as usize;
        } else if page >= head {
            let local = page - head;
            self.current_page = head + local.min(new_count.saturating_sub(1));
        }
    }

    /// The chunk and local page the reader is on, which is what survives page
    /// numbers moving under it (installing a chunk before the current one shifts
    /// every number after it).
    pub(crate) fn current_anchor(&self) -> Option<(usize, usize)> {
        let page = self
            .page_table
            .page_at(self.current_page.saturating_sub(1))?;
        let first = self.page_table.first_page(page.chunk());
        Some((page.chunk(), self.current_page.saturating_sub(first)))
    }

    /// Puts the reader back on the `(chunk, local page)` from
    /// [`Self::current_anchor`], wherever that chunk starts now.
    pub(crate) fn restore_anchor(&mut self, anchor: (usize, usize)) {
        let (chunk, local) = anchor;
        let first = self.page_table.first_page(chunk);
        let count = self.page_table.pages_in_chunk(chunk).max(1);
        self.current_page = first + local.min(count.saturating_sub(1));
    }

    /// Snapshot of the book metadata. Returned by value so callers cannot
    /// hold a borrow into `Document` across rendering or relayout.
    pub fn metadata(&self) -> DocumentMetadata {
        self.metadata.clone()
    }

    /// Family names the book declares with `@font-face`, in declaration order.
    ///
    /// The fonts are fetched and registered by Blitz while a chunk is parsed;
    /// this is what the reader lists (and what decides whether its "embedded
    /// fonts" setting is offered at all).
    pub fn embedded_font_list(&self) -> &[String] {
        &self.embedded_fonts
    }

    /// Whether the book's own fonts are used (`crengine.doc.embedded.fonts`).
    ///
    /// Turning them off drops the `@font-face` rules — from a chunk's HTML and
    /// from the stylesheets the network provider serves — so a `font-family`
    /// that no longer resolves falls back to the reader's font. Call
    /// [`Self::relayout`] afterwards to apply it to chunks already laid out.
    pub fn set_embedded_fonts(&mut self, enabled: bool) {
        if enabled == self.embedded_fonts_enabled() {
            return;
        }
        self.embedded_fonts_flag
            .store(enabled, std::sync::atomic::Ordering::SeqCst);
        // Dropping the rules keeps the *next* layout from fetching the fonts,
        // but Blitz registers an `@font-face` font in the document's font
        // context, and that registration outlives the chunk it came from. A
        // fresh context makes the fonts already registered unavailable, which is
        // what crengine's "do not use the document's fonts" does (a `font-family`
        // that resolves to nothing falls back to the reader's font).
        //
        // TODO(upstream): `blitz-dom` has no way to disable or unregister the
        // fonts of a document, so this relies on the context being rebuilt.
        // Drop the rebuild once the font registry can be told to forget a
        // document's faces.
        self.rebuild_font_context();
    }

    pub fn embedded_fonts_enabled(&self) -> bool {
        self.embedded_fonts_flag
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn page_count(&self) -> usize {
        self.page_table.page_count().max(1)
    }

    /// What the document keeps resident, for diagnostics (`perf_probe`).
    ///
    /// The active chunk's DOM/layout is not counted here: it belongs to Blitz
    /// and Parley, and is measured from the process RSS instead.
    pub fn memory_breakdown(&self) -> MemoryBreakdown {
        let mut breakdown = MemoryBreakdown {
            chunk_count: self.sources.len(),
            page_count: self.page_table.page_count(),
            font_bytes: self
                .font_blobs
                .iter()
                .map(|blob| blob.as_ref().as_ref().len())
                .sum(),
            glyph_cache_bytes: self.paint_cache.borrow().cached_bytes(),
            ..MemoryBreakdown::default()
        };
        for source in self.sources.iter() {
            breakdown.source_bytes += source.text_len;
            breakdown.compressed_source_bytes += source.compressed.len();
        }
        for layout in self.page_table.layouts() {
            breakdown.laid_out_chunks += 1;
            breakdown.line_entries += layout.lines.len();
            breakdown.anchor_entries += layout.href_pages.len();
            breakdown.page_meta_bytes += layout.pages.len() * std::mem::size_of::<LocalPage>();
            for xpointer in &layout.xpointers {
                breakdown.xpointer_bytes += xpointer.as_ref().map(String::len).unwrap_or(0);
            }
        }
        for image in self.page_image_cache.borrow().values() {
            breakdown.page_bitmap_bytes +=
                image.bitmap.width as usize * image.bitmap.height as usize;
        }
        breakdown.placeheld_images = self.images.placeheld_count();
        breakdown.svg_cache_bytes = self.images.cached_bytes();
        breakdown.page_map_source_bytes = self.page_map_source.len();
        breakdown.resource_cache_bytes = self.resources.cache_bytes();
        breakdown.pinned_bytes = self.resources.pinned_bytes();
        if let Some(active) = self.active.borrow().as_ref() {
            breakdown.active_line_boxes = active.lines.len();
            breakdown.active_text_nodes = active.rendered_text_nodes.len();
        }
        breakdown
    }

    pub fn page_width(&self) -> u32 {
        self.width
    }

    pub fn set_background_color(&mut self, background_color: u32) {
        let color = background_color & 0xFF_FFFF;
        if self.background_color != color {
            self.clear_page_image_cache();
        }
        self.background_color = color;
    }

    pub fn page_height(&self) -> u32 {
        self.height
    }

    pub fn page_margin_y(&self) -> i64 {
        self.page_margin.round() as i64
    }

    pub fn has_document_page_map(&self) -> bool {
        !self.page_map.is_empty()
    }

    pub fn document_page_map_source(&self) -> &str {
        &self.page_map_source
    }

    /// Snapshot of the book-provided page map.
    pub fn document_page_map(&self) -> Vec<PageMapEntry> {
        self.page_map.clone()
    }

    pub fn full_height(&self) -> u64 {
        let mut max_bottom: f32 = 0.0;
        for snapshot in self.page_table.pages_iter() {
            max_bottom = max_bottom.max(snapshot.doc_top() + snapshot.render_height());
        }
        let calculated = render_length_to_u64(max_bottom);
        let fallback = u64::from(self.height);
        if calculated > fallback {
            calculated
        } else {
            fallback
        }
    }

    pub fn page_start_y(&self, page: usize) -> i64 {
        let index = page.saturating_sub(1);
        self.page_table
            .page_at(index)
            .map(|snapshot| render_length_to_i64(snapshot.doc_top()))
            .unwrap_or(0)
    }

    pub fn page_start_y_or_invalid(&self, page: usize) -> i64 {
        let Some(index) = page.checked_sub(1) else {
            return -1;
        };
        self.page_table
            .page_at(index)
            .map(|snapshot| render_length_to_i64(snapshot.doc_top()))
            .unwrap_or(-1)
    }

    pub fn page_render_height(&self, page: usize) -> i64 {
        let index = page.saturating_sub(1);
        self.page_table
            .page_at(index)
            .map(|snapshot| render_length_to_i64(snapshot.render_height()))
            .unwrap_or(i64::from(self.height))
    }

    pub fn current_page(&self) -> usize {
        self.current_page
    }

    /// Snapshot of the table of contents.
    pub fn toc(&self) -> Vec<TocEntry> {
        self.toc.clone()
    }

    /// The book's cover, read through the resource table on demand.
    ///
    /// Only the key is kept: a cover is a few megabytes, and every format used
    /// to copy it at open time just to hand it to the reader once.
    pub fn cover_image(&self) -> Option<Vec<u8>> {
        let key = self.cover_image.as_deref()?;
        self.resources.get(key).map(|bytes| (*bytes).to_vec())
    }

    pub fn has_non_linear_flows(&self) -> bool {
        self.has_non_linear_flows
    }

    pub fn page_flow(&self, page: usize) -> i64 {
        let Some(index) = page.checked_sub(1) else {
            return 0;
        };
        self.page_table
            .page_at(index)
            .map(|snapshot| snapshot.page_flow())
            .unwrap_or(0)
    }

    pub fn resource(&self, path: &str) -> Option<Vec<u8>> {
        let (key, _) = href_key(path);
        let key = key.strip_prefix("binary/").unwrap_or(&key);
        self.resources.get(key).map(|data| (*data).clone())
    }

    pub fn image_data_at(&self, position: PagePosition) -> Result<Option<Vec<u8>>> {
        // Text wins when an image rectangle overlaps a rendered line. A
        // floating/oversized image can otherwise cover text on this page (or a
        // neighbouring page's rectangle can overlap it), and KOReader checks
        // images before asking for the word: long-press then opens the image
        // viewer instead of selecting the text.
        if self
            .page_text_boxes(position.page)
            .ok()
            .is_some_and(|boxes| {
                boxes.iter().any(|line| {
                    !line.text.trim().is_empty() && line.contains(position.x, position.y)
                })
            })
        {
            return Ok(None);
        }
        let Some(index) = position.page.checked_sub(1) else {
            bail!("page numbers are 1-based");
        };
        let snapshot = self
            .page_table
            .page_at(index)
            .context("page snapshot is missing")?;
        let chunk_index = snapshot.chunk();
        let page_top = snapshot.window().origin;
        // The image's document rectangle can extend past this page. Only the
        // part that is actually painted here may answer a tap; otherwise a
        // blank strip at the bottom of page N opens the image that starts on
        // page N+1 (KOReader asks for images before words).
        let page_bottom = (snapshot.window().paint_bottom - page_top).max(0.0);

        self.with_active_chunk(chunk_index, |active| {
            let fixed_layout = self.fixed_layouts.get(chunk_index).and_then(|fixed| *fixed);
            // `get_client_bounding_rect` subtracts the document's current
            // viewport scroll. `render_page` leaves it at this page's top, but
            // image hit-testing may also run before the first render, so make
            // the page origin explicit and treat the returned rects as
            // page-local. Subtracting `page_top` again shifted images by one
            // page and made long-press return the next page's image.
            active.doc.set_viewport_scroll(Point {
                x: 0.0,
                y: f64::from(if fixed_layout.is_some() {
                    0.0
                } else {
                    page_top
                }),
            });
            // `position` is in rendered (device) pixels, like `TextBox`; the
            // document's layout rectangles are CSS pixels. Without dividing by
            // the viewport scale, a HiDPI view compares device coordinates to
            // CSS rectangles: images from the next page appear to cover text on
            // this page, so long-press opens an image instead of selecting.
            let scale = self.viewport_scale.max(0.1);
            let geometry = self.view_geometry();
            let (position_x, position_y) = if let Some(fixed) = fixed_layout {
                let (fit, offset_x, offset_y) = geometry.fixed_page_transform(fixed);
                (
                    (position.x / scale - offset_x) / fit,
                    (position.y / scale - offset_y) / fit,
                )
            } else {
                (position.x / scale, position.y / scale)
            };
            let keys = find_image_keys_at(
                &active.doc,
                &active.image_nodes,
                page_bottom,
                position_x,
                position_y,
                &self.base_url,
            );
            // A page-fit plate is a generated transparent SVG that stands in
            // for a picture the renderer paints itself, so long-press has to
            // open the picture: handing the wrapper over opened a blank page.
            Ok(keys.into_iter().find_map(|key| {
                let source = self
                    .images
                    .page_fit_image(&key)
                    .map(|fit| fit.source)
                    .unwrap_or(key);
                self.resources.get(&source).map(|data| (*data).to_vec())
            }))
        })
    }

    pub fn html_from_xpointer(&self, xpointer: &str) -> Result<Option<String>> {
        let position = parse_text_position(xpointer)?;
        let chunk_index = self.chunk_for_spine(position.spine_index)?;
        self.with_active_chunk(chunk_index, |active| {
            let node = crate::reading::xpointer::resolve_element_position(&active.doc, &position)?;
            Ok(Some(active.doc.node(node).outer_html()))
        })
    }

    pub fn html_between_xpointers(&self, start: &str, end: &str) -> Result<Option<String>> {
        let start_position = parse_text_position(start)?;
        let end_position = parse_text_position(end)?;
        if start_position.spine_index != end_position.spine_index {
            return Ok(None);
        }
        let chunk_index = self.chunk_for_spine(start_position.spine_index)?;
        self.with_active_chunk(chunk_index, |active| {
            let root = active.doc.root_element();
            let start_id =
                crate::reading::xpointer::resolve_element_position(&active.doc, &start_position)?;
            let end_id =
                crate::reading::xpointer::resolve_element_position(&active.doc, &end_position)?;
            let ancestor = crate::reading::text::common_ancestor(
                root,
                start_id.into_engine(),
                end_id.into_engine(),
            )
            .map(NodeKey::from_engine)
            .unwrap_or(start_id);
            Ok(Some(active.doc.node(ancestor).outer_html()))
        })
    }

    /// The EPUB spine index behind a spine slot. Equal unless the spine item
    /// was split into parts; used where a real spine index is required (CFI).
    pub fn real_spine_index(&self, spine_slot: u32) -> u32 {
        self.spine_real_index
            .get(&spine_slot)
            .copied()
            .unwrap_or(spine_slot)
    }

    pub(crate) fn chunk_for_spine(&self, spine_index: u32) -> Result<usize> {
        self.spine_to_chunk
            .get(&spine_index)
            .copied()
            .or_else(|| {
                crate::reading::text::sorted_spine_chunks(&self.spine_to_chunk)
                    .into_iter()
                    .filter(|(index, _)| *index <= spine_index)
                    .max_by_key(|(index, _)| *index)
                    .map(|(_, chunk)| chunk)
            })
            .context("XPointer spine fragment is outside the rendered document")
    }
}

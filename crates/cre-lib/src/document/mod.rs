//! Opening, configuring and laying out a `Document`.
//!
//! `Document` itself stays in the crate root; this module owns every stage of
//! its lifecycle: opening a container, streaming its chunks, applying the
//! reader's settings, running the layout passes and installing their pages.
//! `layout.rs` holds only the geometry and settings snapshot the passes consume.

use crate::layout::{ChunkLayoutContext, LayoutParams, ViewGeometry};
use crate::*;
use cre_book::images::fit_cover_images;

mod layout_pass;
mod lifecycle;
mod open;
mod query;

/// Trims freed heap pages back to the OS, but only once the resident set has
/// grown by `TRIM_GROWTH_BYTES` since the last trim.
///
/// `malloc_trim` walks the heap and madvises every free span; on a 70-chunk
/// book that cost ~3 ms per chunk, and the trim between two chunks is mostly
/// pointless because the next chunk reallocates the same pages. The guard keeps
/// the slack bounded by one chunk's working set plus `TRIM_GROWTH_BYTES`
/// instead of trimming unconditionally, and peak memory is unaffected.
struct TrimGuard {
    last_rss: Option<u64>,
}

impl TrimGuard {
    /// Slack allowed to build up between trims.
    const TRIM_GROWTH_BYTES: u64 = 8 * 1024 * 1024;

    fn new() -> Self {
        Self {
            last_rss: resident_bytes(),
        }
    }

    fn maybe_trim(&mut self) {
        let Some(rss) = resident_bytes() else {
            // No resident size to compare against: keep the old behaviour.
            trim_memory();
            return;
        };
        let grew = match self.last_rss {
            Some(last) => rss.saturating_sub(last) >= Self::TRIM_GROWTH_BYTES,
            None => true,
        };
        if grew {
            trim_memory();
            self.last_rss = resident_bytes();
        }
    }
}

struct ChunkLayoutPass {
    context: ChunkLayoutContext,
    /// Keeps concurrent layouts inside the memory the chunk planner assumed.
    gate: LayoutMemoryGate,
    trim: std::sync::Mutex<TrimGuard>,
}

impl ChunkLayoutPass {
    fn new(context: ChunkLayoutContext) -> Self {
        Self {
            gate: LayoutMemoryGate::new(context.memory.layout_gate_limit()),
            trim: std::sync::Mutex::new(TrimGuard::new()),
            context,
        }
    }

    /// Lays one chunk out and keeps its DOM, for a caller about to draw from it.
    fn layout(
        &self,
        index: usize,
    ) -> Result<(ChunkLayout, HtmlDocument, Vec<LineBox>, Vec<PageWindow>)> {
        layout_chunk_html(
            &self.context.sources[index].text()?,
            index,
            &self.context.base_url,
            self.context.net.clone(),
            self.context.font_context.clone(),
            &self.context.font_blobs,
            &self.context.options[index],
            self.context.margins[index],
            self.context.fixed_heights[index],
            &self.context.resources,
            self.context.embedded_fonts,
        )
    }

    /// Lays one chunk out for the page list and keeps nothing else.
    ///
    /// This is the shape every pass uses: wait for memory, lay out, keep the
    /// page metadata, release the DOM and line boxes, trim what they left.
    fn layout_pages(&self, index: usize) -> Result<ChunkLayout> {
        let mut trim = self
            .trim
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.layout_pages_trimmed(index, &mut trim)
    }

    /// [`Self::layout_pages`] with the caller's own trim guard.
    ///
    /// The parallel pass gives every worker a guard, as it always has: the guard
    /// measures growth against its own last trim, so one guard per worker trims
    /// more often than a shared one and keeps the open-time peak measurably
    /// lower (about 7 MB on a four-worker pass). The single-threaded passes have
    /// nothing to share, so they use the one inside the pass.
    fn layout_pages_trimmed(&self, index: usize, trim: &mut TrimGuard) -> Result<ChunkLayout> {
        self.gate.enter();
        let laid_out = self.layout(index);
        self.gate.leave();
        let (layout, doc, lines, page_starts) = laid_out?;
        // The DOM belongs to the pass; only the page metadata has to survive.
        drop(doc);
        drop(lines);
        drop(page_starts);
        trim.maybe_trim();
        Ok(layout)
    }
}

/// Coordination of the parallel open-time pass: the chunk list is pulled from a
/// shared cursor, so the opening chunk can be laid out by the main thread while
/// the workers take the rest.
struct ChunkLayoutWork<'a> {
    pass: &'a ChunkLayoutPass,
    results: &'a std::sync::Mutex<Vec<Option<ChunkLayout>>>,
    failure: &'a std::sync::Mutex<Option<anyhow::Error>>,
    stop: &'a std::sync::atomic::AtomicBool,
    next: &'a std::sync::atomic::AtomicUsize,
    probe_index: usize,
    count: usize,
}

impl ChunkLayoutWork<'_> {
    fn run(&self) {
        // One guard per worker, so the trims are as frequent as they were
        // before the passes shared their per-chunk work.
        let mut trim = TrimGuard::new();
        loop {
            if self.stop.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            let index = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if index >= self.count {
                break;
            }
            if index == self.probe_index {
                continue;
            }
            match self.pass.layout_pages_trimmed(index, &mut trim) {
                Ok(layout) => self.results.lock().unwrap()[index] = Some(layout),
                Err(error) => {
                    *self.failure.lock().unwrap() = Some(error);
                    self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
                    break;
                }
            }
        }
    }
}

/// Keeps the parallel layout pass inside the memory the chunk planner assumed.
///
/// One chunk's layout is planned to fit in the available budget, so running
/// several at once could reach a multiple of it: image-heavy chunks in
/// particular decode tens of megabytes while they lay out. A worker waits
/// before starting a chunk while the resident set is above half of the memory
/// the planner saw, and trims the freed arenas so the pass can resume. The
/// thread that lays out the opening chunk never waits, so the pass always makes
/// progress.
struct LayoutMemoryGate {
    limit: Option<u64>,
    active: std::sync::atomic::AtomicUsize,
}

impl LayoutMemoryGate {
    fn new(limit: Option<u64>) -> Self {
        Self {
            limit,
            active: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// Waits until this worker may start a chunk, then counts it as active.
    fn enter(&self) {
        let Some(limit) = self.limit else {
            self.active
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return;
        };
        let started = std::time::Instant::now();
        loop {
            // Whoever is already laying a chunk out may be holding the memory
            // that pushes the set over the limit, so one layout is always
            // allowed through; otherwise a pass could stall for good.
            let busy = self.active.load(std::sync::atomic::Ordering::Relaxed) > 0;
            let over = resident_bytes().is_some_and(|rss| rss > limit);
            if !over || !busy || started.elapsed() > std::time::Duration::from_millis(500) {
                self.active
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                return;
            }
            trim_memory();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    fn leave(&self) {
        self.active
            .fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// How many chunk layouts to run at once during the open-time pass.
///
/// The count comes from [`cre_book::memory::MemoryPolicy`]: one chunk costs
/// about one chunk-DOM per HTML byte, the pass holds that many at once, and the
/// table caps the count. `CRE_LAYOUT_WORKERS` overrides it for experiments.
fn layout_worker_count(
    memory: &cre_book::memory::MemoryPolicy,
    remaining: usize,
    largest_html: usize,
    rss_before: Option<u64>,
    rss_after: Option<u64>,
) -> usize {
    if let Ok(value) = std::env::var("CRE_LAYOUT_WORKERS")
        && let Ok(workers) = value.trim().parse::<usize>()
        && workers > 0
    {
        return workers.min(remaining.max(1));
    }
    memory.layout_workers(remaining, largest_html, rss_before, rss_after)
}

/// Lays out one chunk's HTML with the given settings.
///
/// Free-standing so the open-time pass can run several chunks at once: the
/// per-chunk work is independent, and only the parsed DOM is not `Send`, so the
/// parallel caller uses the returned layout and lets the worker drop the DOM.
#[allow(clippy::too_many_arguments)]
fn layout_chunk_html(
    html: &str,
    chunk_index: usize,
    base_url: &str,
    net: Arc<dyn NetProvider>,
    font_context: Arc<FontContext>,
    font_blobs: &[FontBlob],
    options: &DocumentOptions,
    margins: PageMargins,
    fixed_height: Option<f32>,
    resources: &ResourceSource,
    embedded_fonts: bool,
) -> Result<(ChunkLayout, HtmlDocument, Vec<LineBox>, Vec<PageWindow>)> {
    // A book's own `@font-face` fonts are fetched by Blitz while it parses the
    // chunk; dropping the rules is therefore the way to ignore them, and a
    // `font-family` that no longer resolves falls back to the next one in the
    // list (the reader's font).
    let html = if embedded_fonts {
        std::borrow::Cow::Borrowed(html)
    } else {
        cre_book::strip_font_faces(html)
    };
    let html = html.as_ref();
    // A caller that never configured page margins keeps the uniform
    // `page_margin` of the options in use for this chunk (a fixed-layout chunk
    // zeroes it), and a pre-paginated page gets no margin at all: it is scaled
    // to the viewport instead.
    let margins = if fixed_height.is_some() {
        PageMargins::uniform(0.0)
    } else if margins.is_explicit() {
        margins
    } else {
        PageMargins::uniform(options.page_margin)
    };
    {
        let mut timer = StageTimer::new();
        timer.reset();
        let fixed_layout = fixed_height.map(|_| true);
        // Images inside an inline `<svg>` are addressed relative to the
        // document; usvg only reads `data:` URIs, so inline them for the parse
        // (and only for the parse: the stored chunk HTML keeps the short href).
        // Every format goes through here, so a KF8 cover wrapped in `<svg>`
        // keeps its picture too.
        let inlined = |key: &str| -> Option<Arc<Vec<u8>>> { resources.get(key) };
        // A section that holds nothing but a picture is a plate page: scale it
        // to the page. MOBI/KF8 are one document with `<section
        // class="cre-spine">` parts, so it has to be done here, per section.
        //
        // EPUB keeps its own version (`cre_epub::enable_page_fit`) for two
        // reasons: it rewrites the spine document at its single decode point,
        // before chunking, so the chunk budgets already account for it, and it
        // points the `<img>` at a generated SVG *resource*. The SVG below is inlined instead, which
        // base64-copies the picture into the chunk HTML — fine for one cover,
        // wasteful for a book of plates. Run before the inliner so the
        // `<image>` this generates is inlined too.
        let fitted = (!resources.is_archive()).then(|| {
            let width = options.width as f32 - margins.left - margins.right;
            let height = options.height as f32 - margins.top - margins.bottom;
            fit_cover_images(html, width, height)
        });
        let html = fitted.as_deref().unwrap_or(html);
        let inlined = cre_book::images::inline_svg_images_to_data_uris(html, &inlined);
        let html = inlined.as_deref().unwrap_or(html);
        // Inline SVG needs the document's CSS and a pattern-capable rasterizer;
        // see `prepare_inline_svgs`. Text-only chunks skip the work entirely.
        let prepared_svg = contains_ignore_ascii_case(html, "<svg").then(|| {
            let css = document_css_for_svg(html, resources);
            prepare_inline_svgs(html, &css, options.width, font_blobs)
        });
        let html = prepared_svg.as_deref().unwrap_or(html);
        let math_font = contains_ignore_ascii_case(html, "<math")
            .then(|| {
                cre_mathml::MathFont::from_font_datas(
                    font_blobs.iter().map(|blob| blob.as_ref().as_ref()),
                )
            })
            .flatten();
        let request = LayoutRequest {
            html,
            base_url,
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
            math_font,
            net,
            font_context,
        };
        let doc = ActiveEngine::create(&request);
        timer.mark("parse");
        let mut lines = collect_lines(&doc);
        timer.mark("lines");
        let math_boxes = collect_math_boxes(&doc);
        extend_lines_for_math(&mut lines, &math_boxes);
        timer.mark("math");
        let mut line_indices: HashMap<NodeKey, Vec<usize>> = HashMap::new();
        for (local_line, line) in lines.iter().enumerate() {
            line_indices
                .entry(line.node_id)
                .or_default()
                .push(local_line);
        }
        let mut max_flow = 0i64;
        let mut line_flows = lines.iter().map(|_| 0i64).collect::<Vec<i64>>();
        collect_line_flows(doc.root(), 0, &mut max_flow, &line_indices, &mut line_flows);
        let line_has_text: Vec<bool> = lines.iter().map(|line| line_has_text(&doc, line)).collect();
        timer.mark("flows");
        let forced_breaks = crate::pagination::page_breaks::collect_forced_breaks(&doc);
        let mut boxes = collect_content_boxes(&doc);
        timer.mark("boxes");
        for (top, bottom, display) in &math_boxes {
            if *display {
                boxes.push(ContentBox {
                    top: *top,
                    bottom: *bottom,
                });
            }
        }
        boxes.sort_by(|left, right| left.top.total_cmp(&right.top));
        let (_page_height_css_u32, page_height_css, page_margin_css) =
            if let Some(height) = fixed_height {
                let height = height.max(1.0);
                (height as u32, height, 0.0)
            } else {
                css_page_geometry(
                    options.width,
                    options.height,
                    options.viewport_scale,
                    options.page_margin,
                )
            };
        let (_, _, page_margin_css_bottom) = css_page_geometry(
            options.width,
            options.height,
            options.viewport_scale,
            margins.bottom,
        );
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
                page_margin_css_bottom,
            )
        };
        timer.mark("paginate");
        // Every line's place in the book: the block that holds it and the byte
        // offset of its first character inside that block's text. Block ids
        // increase with document order, so `(block, offset)` orders positions the
        // way the document does — which `TextPosition` cannot. Recording it is
        // just the line's own fields, so it is cheap.
        let mut line_positions: Vec<LineEntry> = Vec::with_capacity(lines.len());
        let mut page = 0usize;
        for line in lines.iter() {
            while page + 1 < page_starts.len() && !page_starts[page].owns_top(line.top) {
                page += 1;
            }
            // The key is the line's block and its own byte offset in that
            // block's layout text. Both sides of the page lookup use
            // `LayoutTextMap`, so they agree for every block (floats,
            // collapsed whitespace, text-transform included).
            line_positions.push(LineEntry {
                block: line.node_id,
                offset: line.text_start.min(u32::MAX as usize) as u32,
                page,
            });
        }
        line_positions.sort_by(|left, right| {
            left.block
                .cmp(&right.block)
                .then(left.offset.cmp(&right.offset))
                .then(left.page.cmp(&right.page))
        });
        line_positions
            .dedup_by(|left, right| left.block == right.block && left.offset == right.offset);
        // Page starts are the first line position of each page, taken from the
        // same table the page lookup uses, so a page start and the words on that
        // page cannot disagree. Only one XPointer per page is built.
        let mut local_xpointer_pages: HashMap<String, usize> = HashMap::new();
        let mut page_positions: Vec<Option<String>> = vec![None; page_starts.len()];
        // A page can start on a zero-length line box (the gap between two
        // paragraphs). Such a line has no text position: asking for one landed
        // on the start of the paragraph's text node, so the page's XPointer
        // resolved to the *previous* page. Anchor page starts on the page's
        // first line that carries text instead; pages with none (a picture
        // page) keep the element fallback below.
        let text_line_starts: std::collections::HashSet<(NodeKey, usize)> = lines
            .iter()
            .filter(|line| line.text_end > line.text_start)
            .map(|line| (line.node_id, line.text_start))
            .collect();
        // One map per block instead of one per entry: the entries are sorted
        // by block, so each block's map is built once and reused.
        let text_maps = crate::reading::xpointer::TextMapCache::default();
        for entry in line_positions.iter() {
            let Some(slot) = page_positions.get_mut(entry.page) else {
                continue;
            };
            if slot.is_some() || !text_line_starts.contains(&(entry.block, entry.offset as usize)) {
                continue;
            }
            *slot = crate::reading::xpointer::position_for_layout_offset(
                &doc,
                &text_maps,
                entry.block,
                entry.offset as usize,
            )
            .map(|position| position.to_xpointer());
        }
        // A page that holds only images can have no line with a text offset.
        // Use the same fallback the on-demand lookup uses, and store it in the
        // page table, so `xpointer_from_page` and `page_from_xpointer` agree.
        for (index, slot) in page_positions.iter_mut().enumerate() {
            if slot.is_none()
                && let Ok(xpointer) = crate::reading::xpointer::xpointer_from_page(
                    &doc,
                    &lines,
                    &page_starts,
                    index + 1,
                )
            {
                *slot = Some(xpointer);
            }
        }
        timer.mark("linepos");
        let xpointers = page_positions;
        for (index, xpointer) in xpointers.iter().enumerate() {
            if let Some(xpointer) = xpointer {
                local_xpointer_pages.insert(xpointer.clone(), index + 1);
            }
        }
        let mut href_pages = HashMap::new();
        for (key, node_id) in collect_anchor_maps(&doc) {
            // A file-level target is a spine document. Its forced page break is
            // applied at the first line that carries text, not at the section
            // top, so use the first page start at or after the section top.
            // Fragment targets keep the page that contains the node.
            let local_page = if key.1.is_none() {
                page_for_spine_node(&doc, node_id, &lines, &boxes, &page_starts)
            } else {
                page_for_node(&doc, node_id, &page_starts).ok()
            };
            if let Some(local_page) = local_page {
                href_pages.entry(key).or_insert(local_page - 1);
            }
        }
        timer.mark("hrefs");
        let mut pages = Vec::with_capacity(page_starts.len());
        let mut previous_page_flow = 0;
        for window in page_starts.iter() {
            let page_flow = first_non_blank_line_flow(
                &lines,
                &line_has_text,
                window,
                line_flows.as_slice(),
                previous_page_flow,
            );
            previous_page_flow = page_flow;
            let render_height = (window.local_paint().1.max(0.0) * options.viewport_scale).max(0.0);
            pages.push(LocalPage {
                window: *window,
                render_height,
                page_flow,
            });
        }
        let layout = ChunkLayout {
            pages,
            lines: line_positions,
            xpointers,
            href_pages,
            line_count: lines.len(),
            max_flow,
        };
        timer.mark("tail");
        timer.report(chunk_index);
        Ok((layout, doc, lines, page_starts))
    }
}

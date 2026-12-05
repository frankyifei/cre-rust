//! View geometry and the settings snapshot a layout pass consumes.
//!
//! The reader-facing orchestration (open, relayout, background passes) and the
//! HTML-to-page worker live in `document.rs`; this module holds the resolved
//! view geometry, per-chunk options and the owned context passed to each pass.

use std::sync::Arc;

use blitz_traits::net::NetProvider;
use parley::FontContext;

use cre_book::ResourceSource;

use crate::{
    ChunkSource, DocumentOptions, FixedLayout, MemoryPolicy, PageMargins,
    support::font_support::FontBlob,
};

/// One layout pass over the book's chunks: the inputs every chunk layout
/// needs, plus the two memory safeguards.
///
/// Every pass - the parallel open, a single-threaded open, the background
/// worker, and the synchronous whole-book completion - goes through here, so the
/// safeguards cannot drift apart between them. A pass must drop a chunk's DOM
/// and line boxes as soon as the page metadata is extracted, and trim the
/// arenas they leave behind; the background pass once did neither, which is the
/// pass that runs longest on a device.
/// The viewport geometry a layout pass and the renderer read.
///
/// A plain value: fixed-layout fitting and page margins are pure functions of
/// the reader viewport, so neither the pass nor the renderer needs to reach
/// back into `Document` for them.
#[derive(Clone, Copy)]
pub(crate) struct ViewGeometry {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) layout_height: u32,
    pub(crate) page_margin: f32,
    pub(crate) margins: PageMargins,
    pub(crate) viewport_scale: f32,
}

impl ViewGeometry {
    pub(crate) fn new(
        width: u32,
        height: u32,
        layout_height: u32,
        page_margin: f32,
        margins: PageMargins,
        viewport_scale: f32,
    ) -> Self {
        Self {
            width,
            height,
            layout_height,
            page_margin,
            margins,
            viewport_scale,
        }
    }

    fn reader_css_size(&self) -> (f32, f32) {
        let scale = self.viewport_scale.max(0.1);
        (self.width as f32 / scale, self.height as f32 / scale)
    }

    pub(crate) fn fixed_size(&self, fixed: FixedLayout) -> (f32, f32) {
        let (reader_width, reader_height) = self.reader_css_size();
        fixed.size(reader_width, reader_height)
    }

    /// CSS scale and center offsets for a pre-paginated page inside the reader
    /// viewport. Offsets are in CSS pixels.
    pub(crate) fn fixed_page_transform(&self, fixed: FixedLayout) -> (f32, f32, f32) {
        let scale = self.viewport_scale.max(0.1);
        let (reader_width, reader_height) = self.reader_css_size();
        let (page_width, page_height) = self.fixed_size(fixed);
        // A device-sized ICB is the whole reader viewport; page margins would
        // leave a blank border, so they are not applied here.
        let margin = if fixed == FixedLayout::Device {
            0.0
        } else {
            (self.page_margin / scale).max(0.0)
        };
        let available_width = (reader_width - margin * 2.0).max(1.0);
        let available_height = (reader_height - margin * 2.0).max(1.0);
        let fit = (available_width / page_width)
            .min(available_height / page_height)
            .max(0.01);
        let offset_x = (reader_width - page_width * fit) / 2.0;
        let offset_y = (reader_height - page_height * fit) / 2.0;
        (fit, offset_x, offset_y)
    }

    /// The FXL page box in device pixels: `(left, top, right, bottom)`.
    ///
    /// Blitz does not clip descendants of `overflow:hidden` boxes that are
    /// absolutely positioned, so a pre-paginated page whose content is larger
    /// than its ICB would otherwise paint outside the fixed page (the red
    /// rectangle in `lay-fxl-xhtml-icb_repeated-in-meta`). The renderer clips
    /// the scene to this rectangle instead.
    pub(crate) fn fixed_page_rect(&self, fixed: FixedLayout) -> (f32, f32, f32, f32) {
        let (fit, offset_x, offset_y) = self.fixed_page_transform(fixed);
        let (page_width, page_height) = self.fixed_size(fixed);
        let scale = self.viewport_scale.max(0.1);
        let left = offset_x * scale;
        let top = offset_y * scale;
        let right = left + page_width * fit * scale;
        let bottom = top + page_height * fit * scale;
        (left, top, right, bottom)
    }
}

/// The view and typography values a chunk layout reads.
///
/// Resolved from the document once per pass. The per-chunk options and margins
/// are derived here, so the layout pass depends on a value instead of the
/// `Document` facade.
#[derive(Clone)]
pub(crate) struct LayoutParams {
    geometry: ViewGeometry,
    font_css_size: f32,
    font_family: Option<String>,
    stylesheet: Option<String>,
    embedded_styles_enabled: bool,
}

impl LayoutParams {
    pub(crate) fn new(
        geometry: ViewGeometry,
        font_css_size: f32,
        font_family: Option<String>,
        stylesheet: Option<String>,
        embedded_styles_enabled: bool,
    ) -> Self {
        Self {
            geometry,
            font_css_size,
            font_family,
            stylesheet,
            embedded_styles_enabled,
        }
    }

    /// The view geometry resolved once for both layout and drawing.
    pub(crate) fn geometry(&self) -> ViewGeometry {
        self.geometry
    }

    /// The pixel height of a pre-paginated page, for the page-list pass.
    pub(crate) fn fixed_height(&self, fixed: FixedLayout) -> f32 {
        self.geometry.fixed_size(fixed).1
    }

    /// The options used to lay a chunk out, including its pre-paginated
    /// viewport when it has one. This replaces the old `Document` wrapper.
    pub(crate) fn options_for_index(
        &self,
        index: usize,
        fixed_layouts: &[Option<FixedLayout>],
    ) -> DocumentOptions {
        self.options_for_chunk(fixed_layouts.get(index).copied().flatten())
    }

    /// The margins the chunk is laid out with.
    pub(crate) fn margins_for_index(
        &self,
        index: usize,
        fixed_layouts: &[Option<FixedLayout>],
    ) -> PageMargins {
        self.margins_for_chunk(fixed_layouts.get(index).copied().flatten())
    }

    fn base_options(&self) -> DocumentOptions {
        DocumentOptions {
            width: self.geometry.width,
            height: self.geometry.height,
            layout_height: self.geometry.layout_height,
            page_margin: self.geometry.page_margin,
            font_size: self.font_css_size,
            font_path: None,
            font_family: self.font_family.clone(),
            fallback_font_paths: Vec::new(),
            stylesheet: self.stylesheet.clone(),
            embedded_styles_enabled: self.embedded_styles_enabled,
            viewport_scale: self.geometry.viewport_scale,
        }
    }

    /// The options used to lay one chunk out, with a pre-paginated page's own
    /// viewport folded in.
    pub(crate) fn options_for_chunk(&self, fixed: Option<FixedLayout>) -> DocumentOptions {
        let mut options = self.base_options();
        if let Some(fixed) = fixed {
            let scale = self.geometry.viewport_scale.max(0.1);
            let (width, height) = self.geometry.fixed_size(fixed);
            options.width = (width * scale).round().max(1.0) as u32;
            options.height = (height * scale).round().max(1.0) as u32;
            options.layout_height = options.height;
            options.page_margin = 0.0;
        }
        options
    }

    /// The margins a chunk is laid out with: none for a pre-paginated page (it
    /// is fitted to the viewport), otherwise the reader's, or the uniform
    /// `page_margin` when the caller never configured them.
    pub(crate) fn margins_for_chunk(&self, fixed: Option<FixedLayout>) -> PageMargins {
        if fixed.is_some() {
            return PageMargins::uniform(0.0);
        }
        if self.geometry.margins.is_explicit() {
            return self.geometry.margins;
        }
        PageMargins::uniform(self.geometry.page_margin)
    }
}

/// Everything a layout worker needs, resolved once by the document
/// orchestration layer. No `Document` method builds or reads this value: the
/// worker owns the snapshot, because `Document` holds `RefCell` caches and is
/// not `Send`.
#[derive(Clone)]
pub struct ChunkLayoutContext {
    pub sources: Arc<[ChunkSource]>,
    pub base_url: String,
    pub net: Arc<dyn NetProvider>,
    pub font_context: Arc<FontContext>,
    pub font_blobs: Vec<FontBlob>,
    pub resources: ResourceSource,
    pub embedded_fonts: bool,
    pub options: Vec<DocumentOptions>,
    pub margins: Vec<PageMargins>,
    pub fixed_heights: Vec<Option<f32>>,
    pub memory: MemoryPolicy,
}

impl ChunkLayoutContext {
    /// Builds the snapshot from already-resolved inputs.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        sources: Arc<[ChunkSource]>,
        base_url: String,
        net: Arc<dyn NetProvider>,
        font_context: Arc<FontContext>,
        font_blobs: Vec<FontBlob>,
        resources: ResourceSource,
        embedded_fonts: bool,
        options: Vec<DocumentOptions>,
        margins: Vec<PageMargins>,
        fixed_heights: Vec<Option<f32>>,
        memory: MemoryPolicy,
    ) -> Self {
        Self {
            sources,
            base_url,
            net,
            font_context,
            font_blobs,
            resources,
            embedded_fonts,
            options,
            margins,
            fixed_heights,
            memory,
        }
    }
}

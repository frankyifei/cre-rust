//! Blitz implementation of the layout-engine port.
//!
//! Every engine touch that upstream handling needs lives here: chunk
//! creation (with the preprocessing pipeline), the stabilization loop, and
//! the helpers whose types are Blitz's. The upper layers only see the trait
//! and its request.

use std::time::Instant;

use super::engine_port::{LayoutEngine, LayoutRequest, PaintRequest};
use super::image::FontBytes;
use super::{
    Blob, Collection, CollectionOptions, ColorScheme, DocumentConfig, FamilyId, FontContext,
    GenericFamily, HtmlDocument, Point, Scene, SourceCache, StyleThreading, Viewport,
};

use crate::style::{
    absolute_font_size_keywords_become_px, contains_ignore_ascii_case,
    font_size_attributes_become_styles, inline_borders_become_blocks, insert_style,
    move_table_captions, normalize_family_name, parse_fixed_layout, strip_author_styles,
    strip_multi_column_declarations, strip_multi_column_styles, widen_table_cell_widths,
};

/// The engine's callback provider over the neutral [`super::NetProvider`].
struct BlitzNet(std::sync::Arc<dyn super::NetProvider>);

impl blitz_traits::net::NetProvider for BlitzNet {
    fn fetch(
        &self,
        _doc_id: usize,
        request: blitz_traits::net::Request,
        handler: Box<dyn blitz_traits::net::NetHandler>,
    ) {
        let url = request.url;
        match self.0.fetch(&url) {
            Ok(bytes) => {
                handler.bytes(url.to_string(), blitz_traits::net::Bytes::from_owner(bytes));
            }
            Err(error) => handler.error(url.to_string(), error),
        }
    }

    fn is_noop(&self) -> bool {
        self.0.is_noop()
    }
}

pub(crate) struct BlitzEngine;

impl LayoutEngine for BlitzEngine {
    type Doc = HtmlDocument;
    type Fonts = std::sync::Arc<FontContext>;

    fn create_fonts(fonts: &[FontBytes], preferred_family: Option<&str>) -> Self::Fonts {
        std::sync::Arc::new(build_font_ctx_with_fallbacks(fonts, preferred_family))
    }

    fn create(request: &LayoutRequest<'_>, fonts: &Self::Fonts) -> HtmlDocument {
        let profile = std::env::var_os("CRE_LAYOUT_PROFILE").is_some();
        let started = Instant::now();
        let config = DocumentConfig {
            // The Blitz viewport is the reader's page, not the chunk. Its
            // height decides what `vh`/`vmin`/`vmax` mean and what
            // `height: 100%` resolves against, so it has to be the page: with
            // the chunk's height here, a page-level section styled
            // `min-height: 100vh` became as tall as the whole chunk and
            // `background-size: cover` zoomed its picture ~125x, leaving one
            // corner of it on the page. The document is not clipped to the
            // viewport - pagination scrolls through it - so a page-sized
            // viewport only fixes the units. `layout_height` used to be passed
            // here and did exactly that damage.
            viewport: Some(Viewport::new(
                request.width,
                request.height,
                request.viewport_scale,
                ColorScheme::Light,
            )),
            base_url: Some(request.base_url.to_string()),
            net_provider: Some(std::sync::Arc::new(BlitzNet(request.net.clone()))),
            font_ctx: Some(fonts.as_ref().clone()),
            style_threading: StyleThreading::Sequential,
            ..Default::default()
        };

        let stripped = if request.embedded_styles_enabled {
            String::new()
        } else {
            strip_author_styles(request.html)
        };
        let preprocessed_at = started.elapsed().as_secs_f64() * 1000.0;
        let base_html = if request.embedded_styles_enabled {
            request.html
        } else {
            stripped.as_str()
        };
        // crengine does not implement CSS multi-column layout: column-count
        // and column-width are ignored and text stays in one column. Blitz
        // parses them but lays the container out badly (the following image
        // was pulled above the overflowing text in Juliet's home page).
        // Remove the declarations before layout so both engines behave the
        // same.
        let html_source = strip_multi_column_styles(base_html);
        let html_source = widen_table_cell_widths(&html_source);
        let html_source = inline_borders_become_blocks(&html_source);
        let html_source = move_table_captions(&html_source);
        // Ruby is not specific to EPUB: KF8/MOBI documents carry the same
        // `<ruby>` markup, and Blitz has no ruby box. Stack the note over its
        // base here, in the one place every format passes through, rather
        // than in the EPUB generator as well.
        let html_source = cre_book::rewrite_ruby(&html_source);
        let html_source = font_size_attributes_become_styles(&html_source, request.font_size);
        let html_source = absolute_font_size_keywords_become_px(&html_source, request.font_size);
        // Every stage above borrows when it has nothing to rewrite; the
        // stages below extend the chunk in place, so pay for one owned copy
        // here instead of one per no-op stage.
        let mut html_source = html_source.into_owned();
        let stripped_at = started.elapsed().as_secs_f64() * 1000.0;
        let mut math_metrics = None;
        if contains_ignore_ascii_case(&html_source, "<math") {
            // Prefer a loaded font with an OpenType MATH table for math
            // content, the way Chromium's `math { font-family: math }` picks
            // the platform math font. KOReader ships FreeSerif (which has a
            // MATH table) in its fallback list; without one the reader font
            // stays in use.
            let math_font = super::mathml::MathFont::from_font_datas(
                request.fonts.iter().map(|blob| blob.as_ref().as_ref()),
            );
            html_source = super::mathml::rewrite_mathml_with(&html_source, math_font.as_ref());
            insert_style(&mut html_source, &super::mathml::css(math_font.as_ref()));
            math_metrics = math_font.as_ref().map(|font| font.metrics);
        }
        if let Some(stylesheet) = request.stylesheet.filter(|value| !value.is_empty())
            && !stylesheet.contains("</style")
        {
            insert_style(
                &mut html_source,
                &strip_multi_column_declarations(stylesheet),
            );
        }

        let scale = request.viewport_scale.max(0.1);
        let margins = &request.margins;
        let margin_left_css = (margins.left / scale).max(0.0);
        let margin_right_css = (margins.right / scale).max(0.0);
        let margin_bottom_css = (margins.bottom / scale).max(0.0);
        // Each format bakes one padding (`margin_x`/`margin_y`) into the body
        // rule it generates, because chunk HTML is built before the reader's
        // settings are known. A reader that sets the margins itself replaces
        // that padding: left and right with its own values, top and bottom
        // with zero, since pagination already places the text inside the top
        // and bottom margins.
        if margins.explicit {
            html_source.push_str(&format!(
                "<style>/* cre-page-margins */ body {{ padding: 0 {margin_right_css:.3}px 0 \
                 {margin_left_css:.3}px; }}</style>"
            ));
        }

        // Keep images whole: cap them to one page's content height (width is
        // already capped), so pagination never has to clip an image. crengine
        // scales oversized images the same way.
        let (_, page_height_css, page_margin_css) = super::css_page_geometry(
            request.width,
            request.height,
            request.viewport_scale,
            request.page_margin,
        );
        let max_image_height = (page_height_css - page_margin_css - margin_bottom_css).max(1.0);

        // A section that carries the book's `<body>` styling is a page of its
        // own: its background (a KF8 title page's engraving, an EPUB cover's
        // `body.cov`) covers the whole page in crengine and in a browser,
        // where a body background propagates to the canvas. The height is the
        // page's, in pixels rather than `100vh`, so it does not depend on what
        // a document-relative viewport unit resolves to inside the layout
        // engine.
        let page_section_height = (page_height_css - margin_bottom_css).max(1.0);
        html_source.push_str(&format!(
            "<style>.cre-page-body {{ min-height: {page_section_height:.0}px; }}</style>"
        ));

        // A page that holds nothing but a picture is laid out through a
        // generated SVG wrapper (`cre-page-fit-...`) that the painter fills
        // with the picture. Give it the reader's whole text area - the box a
        // fixed-layout page gets - so a cover fills the page instead of
        // sitting inside the generator's 40/32 padding. Only when the reader
        // set the margins: then the body has no padding of its own, so a
        // percentage width is the page's.
        if margins.explicit {
            let margin_top_css = (margins.top / scale).max(0.0);
            let picture_height = (page_height_css - margin_top_css - margin_bottom_css).max(1.0);
            let rule = format!(
                "<style>img.cre-page-picture {{ display: block !important; \
                 width: 100% !important; height: {picture_height:.0}px !important; \
                 margin: {margin_top_css:.0}px 0 0 0 !important; \
                 max-width: none !important; max-height: none !important; }}</style>"
            );
            html_source.push_str(&rule);
        }
        html_source.push_str(&format!(
            "<style>img, svg, video, canvas, object, embed {{ max-width: 100%; \
             max-height: {max_image_height:.0}px; height: auto; }}</style>"
        ));
        if parse_fixed_layout(&html_source).is_none() {
            // Blitz applies fixed body dimensions and overflow from author CSS
            // even in reflow mode. A reflowable spine item must use the reader
            // viewport, not the fixed-layout template's width/height. This is
            // especially visible in EPUBs whose fixed and reflowable spine
            // items share a stylesheet (`body { width: 1200px; height: 600px;
            // overflow: hidden }`).
            html_source.push_str(
                "<style>html, body { width: auto !important; height: auto !important; \
                 min-width: 0 !important; min-height: 0 !important; \
                 overflow: visible !important; }</style>",
            );
        }
        // An empty heading still reserves a full line box. Converters leave
        // these behind (the first page of zyj.epub is `<h1></h1>` followed by
        // a full-page image), which produced a blank first page. Only headings
        // are hidden: an empty <p> can be layout-critical (for example
        // `<p class="cb"></p>` clearing floats on a title page).
        html_source.push_str(
            "<style>h1:empty, h2:empty, h3:empty, h4:empty, h5:empty, h6:empty \
             { display: none !important; }</style>",
        );
        // The generators leave the layout values as tokens so the chunk HTML
        // (and the chunk boundaries that page numbers derive from) does not
        // change with them; the current settings are applied here instead.
        // That is what lets a font or margin change relayout the existing
        // chunks instead of reopening the book, for every format.
        let page_margin_css = request.page_margin / request.viewport_scale.max(0.1);
        let html_source =
            match cre_book::css::substitute(&html_source, request.font_size, page_margin_css) {
                std::borrow::Cow::Borrowed(_) => html_source,
                std::borrow::Cow::Owned(substituted) => substituted,
            };
        let from_html_at = started.elapsed().as_secs_f64() * 1000.0;
        let mut doc = HtmlDocument::from_html(html_source.as_str(), config);
        let parsed_at = started.elapsed().as_secs_f64() * 1000.0;
        <Self as LayoutEngine>::settle(&mut doc);
        // Stretched MathML fences were sized from a model of the generated
        // CSS. The content they wrap is in the DOM now, so measure it and
        // replace the estimate with the height the layout actually gave it.
        if let Some(metrics) = math_metrics {
            super::fit_stretched_fences(&mut doc, metrics);
        }
        if profile {
            eprintln!(
                "  create_document: preprocess={:.2}ms strip={:.2}ms setup={:.2}ms from_html={:.2}ms",
                preprocessed_at,
                stripped_at - preprocessed_at,
                from_html_at - stripped_at,
                parsed_at - from_html_at,
            );
        }
        doc
    }

    fn settle(doc: &mut HtmlDocument) {
        let profile = std::env::var_os("CRE_LAYOUT_PROFILE").is_some();
        let started = Instant::now();
        doc.resolve(0.0);
        let first_resolve = started.elapsed().as_secs_f64() * 1000.0;
        for _ in 0..4 {
            doc.handle_messages();
            doc.resolve(0.0);
        }
        if profile {
            eprintln!(
                "  settle: resolve1={first_resolve:.2}ms loop={:.2}ms",
                started.elapsed().as_secs_f64() * 1000.0 - first_resolve
            );
        }
    }

    fn scroll(doc: &mut HtmlDocument, y: f64) {
        doc.set_viewport_scroll(Point { x: 0.0, y });
    }

    fn paint(doc: &mut HtmlDocument, request: &mut PaintRequest<'_>, scene: &mut Scene) {
        super::collect_placed_images(
            doc,
            request.image_nodes,
            request.image_page_bottom,
            request.image_scale,
            request.image_offset_x,
            request.image_offset_y,
            request.images,
            request.resources,
            request.base_url,
            request.placed,
        );
        super::paint_scene(
            scene,
            doc,
            request.scale,
            request.width,
            request.height,
            request.offset_x,
            request.offset_y,
        );
    }
}

/// Geometry of a CSS page box: height, its CSS height and the CSS margin.
fn build_font_ctx_with_fallbacks(
    font_datas: &[FontBytes],
    preferred_family: Option<&str>,
) -> FontContext {
    let mut ctx = FontContext {
        source_cache: SourceCache::new_shared(),
        collection: Collection::new(CollectionOptions {
            // A layout clones the context once per chunk; sharing the inner
            // collection turns that into an Arc bump instead of copying the
            // registry of every registered face.
            shared: true,
            system_fonts: false,
        }),
    };
    let family_ids: Vec<FamilyId> = font_datas
        .iter()
        .flat_map(|data| {
            let registered = ctx.collection.register_fonts(Blob::new(data.clone()), None);
            registered
                .iter()
                .map(|(id, _)| *id)
                .collect::<Vec<FamilyId>>()
        })
        .collect();
    // A collection registers several families from one file. Put the family the
    // reader picked first, so the generators' `serif`/`sans-serif` resolve to
    // that face instead of whichever one happened to be registered first.
    let preferred = preferred_family.and_then(|name| {
        let wanted = normalize_family_name(name);
        let names: Vec<String> = ctx.collection.family_names().map(str::to_string).collect();
        names
            .iter()
            .find(|existing| normalize_family_name(existing) == wanted)
            .and_then(|existing| ctx.collection.family_by_name(existing))
            .map(|family| family.id())
    });
    let mut ordered: Vec<FamilyId> = Vec::with_capacity(family_ids.len());
    if let Some(id) = preferred {
        ordered.push(id);
    }
    ordered.extend(
        family_ids
            .iter()
            .copied()
            .filter(|id| Some(*id) != preferred),
    );
    for generic in [
        GenericFamily::SansSerif,
        GenericFamily::Serif,
        GenericFamily::Monospace,
        GenericFamily::SystemUi,
    ] {
        ctx.collection
            .append_generic_families(generic, ordered.iter().copied());
    }
    ctx
}

pub(crate) fn css_page_geometry(
    width: u32,
    height: u32,
    viewport_scale: f32,
    page_margin: f32,
) -> (u32, f32, f32) {
    let viewport = Viewport::new(width, height, viewport_scale, ColorScheme::Light);
    let (_css_width, css_height) = viewport.logical_size();
    let css_height = css_height.max(1.0);
    let css_margin = page_margin / viewport_scale;
    let css_height_u32 = css_height as u32;
    (css_height_u32, css_height, css_margin)
}

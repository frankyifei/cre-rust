use cre_book::html::{
    contains_ignore_ascii_case, encode_path, escape_attr, escape_text, normalize_path, resolve_href,
};
use std::collections::HashMap;
use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use cre_book::chunk::split_body_html;
use cre_book::fonts::font_faces_in;
use cre_book::images::{PageFitImage, image_sources};

const CONTAINER_PATH: &str = "META-INF/container.xml";

mod chunk;
pub(crate) use chunk::{ChunkBuilder, Piece, push_section_html, split_body_html_for_layout};
mod html;
pub(crate) use html::{
    body_attributes, document_is_single_image, extract_body, extract_styles, is_html_resource,
    is_image_resource, is_svg_resource, rewrite_full_page_image_tags,
    rewrite_inline_svg_image_blocks, rewrite_urls, spine_layout,
};
mod resources;
pub(crate) use cre_book::html::is_external;
pub(crate) use resources::LazyResource;
mod toc;
pub(crate) use toc::{
    DOM_BYTES_PER_HTML_BYTE, decode_text, element_texts, first_child_text, meta_content,
    meta_property_text, parent_dir, parse_container, parse_page_map, parse_svg_viewport, parse_toc,
    parse_viewport, scope_stylesheet,
};

#[derive(Clone, Debug)]
pub struct ManifestItem {
    pub id: String,
    pub href: String,
    pub media_type: String,
    pub properties: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpineLayout {
    Reflowable,
    PrePaginated,
}

/// The initial containing block of a pre-paginated spine item.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FixedViewport {
    /// The `width`/`height` from the viewport meta (in CSS pixels).
    Size(f32, f32),
    /// `width=device-width, height=device-height`: resolve against the reader
    /// viewport, which cre-lib knows at layout time.
    Device,
}

#[derive(Clone, Debug)]
pub struct SpineItem {
    pub idref: String,
    pub href: String,
    pub media_type: String,
    pub properties: String,
    pub linear: bool,
}

#[derive(Clone, Debug)]
pub struct SpineDocument {
    pub index: usize,
    pub id: String,
    pub href: String,
    pub media_type: String,
    pub body_html: String,
    /// `class`/`style` of the document's own `<body>`, carried onto the section
    /// wrapper so `body.cov2 { … }` style rules keep matching (the body element
    /// itself does not survive the chunk assembly).
    pub body_class: Option<String>,
    pub body_style: Option<String>,
    pub css_urls: Vec<String>,
    pub inline_styles: Vec<String>,
    pub nonlinear: bool,
    pub layout: SpineLayout,
    pub viewport: Option<FixedViewport>,
}

#[derive(Clone, Debug)]
pub struct TocItem {
    pub title: String,
    /// Resolved resource path with optional `#fragment`.
    pub href: String,
    pub depth: usize,
}

#[derive(Clone, Debug)]
pub struct PageMapItem {
    pub label: String,
    /// Resolved resource path with optional `#fragment`.
    pub href: String,
}

/// Placeholder for the base font size in generated markup.
///
#[derive(Clone, Debug)]
pub struct HtmlOptions {
    pub line_height: f32,
    pub margin_x: f32,
    pub margin_y: f32,
}

impl Default for HtmlOptions {
    fn default() -> Self {
        Self {
            line_height: 1.5,
            margin_x: 40.0,
            margin_y: 32.0,
        }
    }
}

pub struct EpubBook {
    pub title: Option<String>,
    pub creator: Option<String>,
    pub language: Option<String>,
    pub series: Option<String>,
    pub description: Option<String>,
    pub keywords: Option<String>,
    pub identifiers: Option<String>,
    pub opf_path: String,
    pub opf_dir: String,
    pub manifest: Vec<ManifestItem>,
    pub spine: Vec<SpineItem>,
    pub toc: Vec<TocItem>,
    pub page_map_source: String,
    pub page_map: Vec<PageMapItem>,
    pub resource_provider: LazyResource,
    pub global_layout: SpineLayout,
    /// Generated page-fit wrappers and the original image each stands for.
    ///
    /// Filled while spine documents are decoded; see
    /// [`Self::enable_page_fit`]. Interior mutability keeps the decode path
    /// `&self` without caching rewritten documents anywhere.
    pub page_fit_images: std::cell::RefCell<HashMap<String, PageFitImage>>,
    /// Rewrite image-only inline `<svg>` blocks while decoding.
    inline_svg_normalization: bool,
    /// Content box for the full-page image fit, when enabled.
    page_fit_available: Option<(f32, f32)>,
}

impl EpubBook {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::from_provider(LazyResource::open(path.as_ref())?)
    }

    pub fn from_bytes(data: Vec<u8>) -> Result<Self> {
        let mut archive = zip::ZipArchive::new(Cursor::new(data)).context("open epub zip")?;
        let mut resources = HashMap::new();

        for i in 0..archive.len() {
            let mut file = archive.by_index(i).context("read zip entry")?;
            if file.is_dir() {
                continue;
            }
            let name = normalize_path(file.name());
            let mut bytes = Vec::with_capacity(file.size() as usize);
            std::io::copy(&mut file, &mut bytes).context("decompress zip entry")?;
            resources.insert(name, bytes);
        }

        Self::from_provider(LazyResource::from_map(resources))
    }

    fn from_provider(provider: LazyResource) -> Result<Self> {
        let container = provider
            .get(CONTAINER_PATH)
            .context("epub has no META-INF/container.xml")?;
        let opf_path = parse_container(&container)?;
        let opf = provider
            .get(&opf_path)
            .with_context(|| format!("epub package document missing: {opf_path}"))?;
        let opf_text = decode_text(&opf);
        let opf_dir = parent_dir(&opf_path).to_string();

        let package = roxmltree::Document::parse(&opf_text).context("parse epub package")?;
        let root = package.root_element();

        let title = first_child_text(root, "title");
        let creator = first_child_text(root, "creator");
        let language = first_child_text(root, "language");
        let series = meta_content(root, "calibre:series");
        let description = first_child_text(root, "description");
        let keywords = element_texts(root, "subject");
        let identifiers = element_texts(root, "identifier");
        let global_layout = match meta_property_text(root, "rendition:layout")
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "pre-paginated" => SpineLayout::PrePaginated,
            _ => SpineLayout::Reflowable,
        };

        let manifest_node = root
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "manifest")
            .context("epub package has no manifest")?;
        let mut manifest = Vec::new();
        for item in manifest_node
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "item")
        {
            let id = item.attribute("id").unwrap_or_default().to_string();
            let href = item.attribute("href").unwrap_or_default().to_string();
            let media_type = item.attribute("media-type").unwrap_or_default().to_string();
            let properties = item.attribute("properties").unwrap_or_default().to_string();
            if id.is_empty() || href.is_empty() {
                continue;
            }
            manifest.push(ManifestItem {
                id,
                href: resolve_href(&opf_dir, &href),
                media_type,
                properties,
            });
        }

        let spine_node = root
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "spine")
            .context("epub package has no spine")?;
        let mut spine = Vec::new();
        for itemref in spine_node
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "itemref")
        {
            let idref = itemref.attribute("idref").unwrap_or_default();
            let linear = itemref.attribute("linear") != Some("no");
            let Some(item) = manifest.iter().find(|item| item.id == idref) else {
                continue;
            };
            let itemref_props = itemref.attribute("properties").unwrap_or_default();
            let properties = format!("{} {}", item.properties, itemref_props);
            spine.push(SpineItem {
                idref: idref.to_string(),
                href: item.href.clone(),
                media_type: item.media_type.clone(),
                properties,
                linear,
            });
        }

        if spine.is_empty() {
            bail!("epub spine is empty");
        }

        let toc = parse_toc(&opf, spine_node, &manifest, &opf_dir, &provider);
        let (page_map_source, page_map) =
            parse_page_map(spine_node, &manifest, &opf_dir, &provider);

        Ok(Self {
            title,
            creator,
            language,
            series,
            description,
            keywords,
            identifiers,
            opf_path,
            opf_dir,
            manifest,
            spine,
            toc,
            page_map_source,
            page_map,
            resource_provider: provider,
            global_layout,
            page_fit_images: std::cell::RefCell::new(HashMap::new()),
            inline_svg_normalization: false,
            page_fit_available: None,
        })
    }

    /// Path of the cover image declared by the OPF manifest, when the book
    /// names one. The exact cover-image property wins; the id/filename
    /// fallbacks stay here so `cre-lib` does not need to read the manifest.
    pub fn cover_image_path(&self) -> Option<String> {
        let item = self
            .manifest
            .iter()
            .find(|item| {
                item.properties
                    .split_whitespace()
                    .any(|property| property == "cover-image")
            })
            .or_else(|| {
                self.manifest.iter().find(|item| {
                    item.id.eq_ignore_ascii_case("cover")
                        || item
                            .href
                            .rsplit('/')
                            .next()
                            .is_some_and(|name| name.to_ascii_lowercase().starts_with("cover"))
                })
            })?;
        Some(normalize_path(&item.href))
    }

    /// Family names declared by the book stylesheet resources.
    pub fn font_faces_in_stylesheets(&self) -> Vec<String> {
        self.font_faces_in_stylesheets_impl()
    }

    pub fn resource(&self, path: &str) -> Option<Vec<u8>> {
        let shared = self.resource_provider.get(path)?;
        Some((*shared).clone())
    }

    pub fn resource_url(&self, path: &str) -> String {
        format!("cre://book/{}", encode_path(&normalize_path(path)))
    }

    /// Rewrites image-only inline `<svg>` blocks while spine documents are
    /// decoded.
    ///
    /// The rewrite used to run as a pass over every document at open and the
    /// result was pinned in the resource provider, because a rewritten
    /// document has no zip entry to read again. Folding it into the single
    /// decode point ([`Self::spine_document_at`]) removes those pinned copies:
    /// every consumer of a spine document already decodes it there, and the
    /// rewrite is a pure function of the zip entry.
    pub fn enable_inline_svg_normalization(&mut self) {
        self.inline_svg_normalization = true;
    }

    /// Applies the full-page image fit while spine documents are decoded.
    ///
    /// Like the inline-SVG rewrite this used to be an eager pass whose
    /// rewritten documents were pinned in the provider; the fit is a pure
    /// function of the document and the reader's page box, so it runs at the
    /// decode point instead. Generated wrappers are still kept, but they are
    /// a few KB each rather than a copy of every page.
    pub fn enable_page_fit(
        &mut self,
        page_width: f32,
        page_height: f32,
        margin_x: f32,
        margin_y: f32,
    ) {
        let available_width = page_width - margin_x * 2.0;
        let available_height = page_height - margin_y * 2.0;
        if available_width > 1.0 && available_height > 1.0 {
            self.page_fit_available = Some((available_width, available_height));
        }
    }

    /// Takes the page-fit wrappers generated by the decodes done so far.
    pub fn take_page_fit_images(&self) -> HashMap<String, PageFitImage> {
        std::mem::take(&mut *self.page_fit_images.borrow_mut())
    }

    /// Uncompressed bytes of XHTML in the spine, from the archive directory.
    ///
    /// This is the size the generated chunk HTML is made from, and it is
    /// available without decompressing or parsing anything, so the opening
    /// memory estimate can use it before the book is read.
    pub fn spine_text_bytes(&self) -> u64 {
        self.spine
            .iter()
            .filter(|item| item.linear || item.media_type.to_ascii_lowercase().contains("html"))
            .filter(|item| is_html_resource(&item.media_type, &item.href))
            .filter_map(|item| self.resource_provider.uncompressed_size(&item.href))
            .sum()
    }

    pub fn spine_documents(&self) -> Result<Vec<SpineDocument>> {
        let mut docs = Vec::new();
        for index in 0..self.spine.len() {
            if let Some(doc) = self.spine_document_at(index)? {
                docs.push(doc);
            }
        }
        if docs.is_empty() {
            bail!("no readable spine document");
        }
        Ok(docs)
    }

    /// Decodes one spine item on demand, or `None` when it is not part of the
    /// reading order or is missing from the archive.
    ///
    /// The open path uses this instead of [`Self::spine_documents`] so the
    /// book is never held as one `Vec` of every document's body.
    fn spine_document_at(&self, index: usize) -> Result<Option<SpineDocument>> {
        let item = &self.spine[index];
        let nonlinear = !item.linear;
        let include = item.linear || item.media_type.to_ascii_lowercase().contains("html");
        if !include {
            return Ok(None);
        }
        // A package can list documents that are not in the archive at all
        // (the Readium epub30-test-230 case). Refusing the whole book hides
        // everything else in it, so skip the missing item; its slot keeps
        // its spine index, so the items after it still map correctly.
        let Some(bytes) = self.resource_provider.get(&item.href) else {
            eprintln!("cre-epub: spine document missing: {}", item.href);
            return Ok(None);
        };
        let mut text = decode_text(&bytes);
        let layout = spine_layout(&item.properties, self.global_layout);
        // Both image normalizations run here, at the single decode point, so
        // no rewritten document has to be kept anywhere.
        if item.linear && self.inline_svg_normalization && contains_ignore_ascii_case(&text, "<svg")
        {
            let doc_key = normalize_path(&item.href);
            text = rewrite_inline_svg_image_blocks(
                &text,
                parent_dir(&doc_key),
                &self.resource_provider,
            );
        }
        // A pre-paginated page is already laid out in its own viewport and is
        // scaled by the renderer. Applying the reflow image cap here would
        // scale the image a second time.
        if let Some(available) = self.page_fit_available
            && layout != SpineLayout::PrePaginated
            && contains_ignore_ascii_case(&text, "<img")
        {
            let doc_key = normalize_path(&item.href);
            // A page that holds nothing but one picture is a picture page:
            // the reader scales it to fill the page even when the file is
            // smaller. Pages with text keep the "never enlarge" behaviour of
            // `max-width`.
            let image_only = document_is_single_image(&text);
            let mut generated = HashMap::new();
            let mut page_fit = HashMap::new();
            // Seeding the counter from the spine index keeps the generated
            // keys stable if the same document is decoded twice, so the
            // wrappers and their page-fit entries are not duplicated.
            let mut generated_counter = (index + 1) * 100_000;
            text = rewrite_full_page_image_tags(
                &text,
                parent_dir(&doc_key),
                &self.resource_provider,
                &mut generated,
                &mut page_fit,
                &mut generated_counter,
                available,
                image_only,
            );
            for (key, value) in generated {
                self.resource_provider.put(&key, value);
            }
            self.page_fit_images.borrow_mut().extend(page_fit);
        }
        // A pre-paginated XHTML page declares its initial containing block
        // with `meta name=viewport`; an SVG page uses its `viewBox` (or its
        // width/height) instead. A page with neither falls back to 800x600.
        let viewport = if layout == SpineLayout::PrePaginated {
            let svg_viewport = if is_svg_resource(&item.media_type, &item.href) {
                parse_svg_viewport(&text)
            } else {
                None
            };
            Some(
                parse_viewport(&text)
                    .or(svg_viewport)
                    .unwrap_or(FixedViewport::Size(800.0, 600.0)),
            )
        } else {
            None
        };
        let html_body = extract_body(&text);
        // A spine item does not have to be an XHTML document. EPUB allows
        // SVG and raster images (and, rarely, foreign XML/JSON) directly in
        // the spine. Turning the whole book into an open error because of
        // one such item makes otherwise readable books unusable. Render
        // images as an image page, and fall back to a placeholder for
        // foreign resources so the rest of the publication remains
        // accessible.
        let (mut body, has_html_body) = if let Some(body) = html_body {
            (body, true)
        } else if is_image_resource(&item.media_type, &item.href) {
            let file = item.href.rsplit('/').next().unwrap_or(&item.href);
            // A fixed-layout image page is its own viewport, so the image
            // has to fill it. In reflow the existing fit behaviour is kept.
            let style = if layout == SpineLayout::PrePaginated {
                " style=\"width:100%;height:auto\""
            } else {
                ""
            };
            (
                format!(
                    "<div class=\"cre-image-spine\"><img src=\"{}\"{style} alt=\"\"/></div>",
                    escape_attr(file)
                ),
                false,
            )
        } else if nonlinear {
            return Ok(None);
        } else {
            (
                format!(
                    "<p class=\"cre-unsupported\">Unsupported spine item: {}</p>",
                    escape_text(&item.href)
                ),
                false,
            )
        };
        if let Some(viewport) = viewport {
            // The marker lets cre-lib give this chunk its own layout
            // viewport. The page must remain a single chunk: mixing a
            // pre-paginated page into a reflow chunk would make all its
            // absolutely-positioned children share one containing block.
            let attrs = body_attributes(&text);
            let mut style = attrs.get("style").cloned().unwrap_or_default();
            if !style.trim().is_empty() && !style.trim_end().ends_with(';') {
                style.push(';');
            }
            let (marker, sizing) = match viewport {
                FixedViewport::Size(width, height) => (
                    format!("{width:.0}x{height:.0}"),
                    format!("width:{width:.0}px;height:{height:.0}px;"),
                ),
                FixedViewport::Device => ("device".to_string(), "width:100%;height:100%;".into()),
            };
            style.push_str(&format!(
                "position:absolute;left:0;top:0;{sizing}overflow:hidden;"
            ));
            let mut class = String::from("cre-fxl-page");
            if let Some(original) = attrs.get("class") {
                class.push(' ');
                class.push_str(original);
            }
            let id = attrs
                .get("id")
                .map(|id| format!(" id=\"{}\"", escape_attr(id)))
                .unwrap_or_default();
            body = format!(
                "<div class=\"{}\"{} data-cre-fixed-layout=\"{marker}\" style=\"{}\">{body}</div>",
                escape_attr(&class),
                id,
                escape_attr(&style)
            );
        }
        let (css_urls, inline_styles) = if has_html_body {
            extract_styles(&text, &self.opf_dir, &item.href)
        } else {
            (Vec::new(), Vec::new())
        };
        let body_attrs = body_attributes(&text);
        Ok(Some(SpineDocument {
            index,
            id: item.idref.clone(),
            href: item.href.clone(),
            media_type: item.media_type.clone(),
            body_class: body_attrs.get("class").cloned(),
            body_style: body_attrs.get("style").cloned(),
            body_html: rewrite_urls(&body, parent_dir(&item.href), &self.opf_dir),
            css_urls,
            inline_styles,
            nonlinear,
            layout,
            viewport,
        }))
    }

    pub fn to_html(&self, options: &HtmlOptions) -> Result<String> {
        let docs = self.spine_documents()?;
        let refs: Vec<&SpineDocument> = docs.iter().collect();
        let mut html = self.html_head(options, &refs);
        for doc in &docs {
            push_section_html(&mut html, doc, doc.index as u32 + 1, &doc.body_html, false);
        }
        html.push_str("</body></html>");
        Ok(html)
    }

    pub fn to_html_chunks(&self, options: &HtmlOptions, max_bytes: usize) -> Result<Vec<String>> {
        self.to_html_chunks_budgeted(options, max_bytes, None, usize::MAX)
    }

    /// Like [`Self::to_html_chunks`], but also caps how much image data a
    /// chunk may reference.
    ///
    /// blitz decodes a chunk's images while parsing it, so a text budget
    /// alone cannot bound memory on an illustrated book (measured: a 117 kB
    /// chunk holding 16 JPEGs grew RSS by 57 MB inside `from_html`).
    /// `image_budget` is in *estimated decoded* bytes, estimated from the zip
    /// directory entry size and the image format, without decoding anything.
    pub fn to_html_chunks_budgeted(
        &self,
        options: &HtmlOptions,
        max_bytes: usize,
        image_budget: Option<usize>,
        layout_bytes: usize,
    ) -> Result<Vec<String>> {
        let mut chunks = Vec::new();
        self.to_html_chunks_budgeted_stream(
            options,
            max_bytes,
            image_budget,
            layout_bytes,
            |chunk| {
                chunks.push(chunk);
                Ok(())
            },
        )?;
        Ok(chunks)
    }

    /// Streams the chunk HTML to `emit` one chunk at a time.
    ///
    /// The open path uses this so the book is never held as one `Vec` of every
    /// document's body. Each spine document is decoded on demand; only the
    /// current document and the chunk being assembled are resident before
    /// `emit` takes the chunk (and compresses it).
    pub fn to_html_chunks_budgeted_stream<F>(
        &self,
        options: &HtmlOptions,
        max_bytes: usize,
        image_budget: Option<usize>,
        layout_bytes: usize,
        emit: F,
    ) -> Result<()>
    where
        F: FnMut(String) -> Result<()>,
    {
        let mut builder = ChunkBuilder::new(
            options,
            |options, docs| self.html_head(options, docs),
            max_bytes,
            image_budget,
            layout_bytes,
            emit,
        );
        let mut next_extra_slot = self.included_spine_count() as u32 + 1;
        let mut any = false;
        for index in 0..self.spine.len() {
            let Some(doc) = self.spine_document_at(index)? else {
                continue;
            };
            any = true;
            let doc = Arc::new(doc);
            let pieces = self.spine_pieces(&doc, max_bytes, layout_bytes, &mut next_extra_slot);
            for (piece, images) in pieces {
                builder.push(&doc, &piece, images)?;
            }
        }
        if !any {
            bail!("no readable spine document");
        }
        builder.finish()
    }

    /// Number of spine documents that will be read, matching the length of
    /// [`Self::spine_documents`] without decompressing the archive.
    fn included_spine_count(&self) -> usize {
        self.spine
            .iter()
            .filter(|item| item.linear || item.media_type.to_ascii_lowercase().contains("html"))
            .filter(|item| self.resource_provider.contains(&item.href))
            .count()
    }

    /// Splits one document into the pieces the chunker packs: itself, or its
    /// text/layout parts when it is larger than a chunk.
    fn spine_pieces<'a>(
        &self,
        doc: &'a SpineDocument,
        max_bytes: usize,
        layout_bytes: usize,
        next_extra_slot: &mut u32,
    ) -> Vec<(Piece<'a>, usize)> {
        let real_slot = doc.index as u32 + 1;
        let mut pieces: Vec<Piece<'a>> = Vec::new();
        if doc.body_html.len() <= max_bytes || doc.layout == SpineLayout::PrePaginated {
            pieces.push(Piece {
                doc,
                body: std::borrow::Cow::Borrowed(doc.body_html.as_str()),
                slot: real_slot,
                continuation: false,
            });
        } else {
            for (part_index, part) in split_body_html(&doc.body_html, max_bytes)
                .into_iter()
                .enumerate()
            {
                let slot = if part_index == 0 {
                    real_slot
                } else {
                    let slot = *next_extra_slot;
                    *next_extra_slot += 1;
                    slot
                };
                pieces.push(Piece {
                    doc,
                    body: std::borrow::Cow::Owned(part),
                    slot,
                    continuation: part_index > 0,
                });
            }
        }

        let mut piece_images: Vec<usize> = pieces
            .iter()
            .map(|piece| self.piece_image_bytes(piece))
            .collect();

        // A piece that is heavy on its own (a gallery page, a comic with
        // several images in one XHTML) is split between its images, which is
        // where a page break already falls.
        if layout_bytes != usize::MAX {
            let mut expanded: Vec<Piece<'a>> = Vec::new();
            let mut expanded_images: Vec<usize> = Vec::new();
            let mut split_pending = false;
            for (piece, images) in pieces.into_iter().zip(piece_images) {
                if piece.body.len() * DOM_BYTES_PER_HTML_BYTE + images > layout_bytes {
                    let dir = parent_dir(&piece.doc.href);
                    let parts = split_body_html_for_layout(
                        &piece.body,
                        dir,
                        &self.resource_provider,
                        layout_bytes,
                        0,
                    );
                    if parts.len() > 1 {
                        for (part_index, part) in parts.into_iter().enumerate() {
                            let slot = if part_index == 0 {
                                piece.slot
                            } else {
                                let slot = *next_extra_slot;
                                *next_extra_slot += 1;
                                slot
                            };
                            split_pending |= part_index == 0;
                            expanded.push(Piece {
                                doc: piece.doc,
                                body: std::borrow::Cow::Owned(part),
                                slot,
                                continuation: piece.continuation || part_index > 0,
                            });
                            expanded_images.push(0);
                        }
                        continue;
                    }
                }
                expanded.push(piece);
                expanded_images.push(images);
            }
            if split_pending {
                for (index, piece) in expanded.iter().enumerate() {
                    if expanded_images[index] == 0 {
                        expanded_images[index] = self.piece_image_bytes(piece);
                    }
                }
            }
            pieces = expanded;
            piece_images = expanded_images;
        }

        pieces.into_iter().zip(piece_images).collect()
    }

    fn piece_image_bytes(&self, piece: &Piece<'_>) -> usize {
        let dir = parent_dir(&piece.doc.href);
        image_sources(&piece.body, dir)
            .iter()
            .filter_map(|key| self.resource_provider.estimated_decoded_bytes(key))
            .sum()
    }

    fn html_head(&self, options: &HtmlOptions, docs: &[&SpineDocument]) -> String {
        let mut css_urls = Vec::new();
        let mut seen_inline: Vec<&str> = Vec::new();
        for doc in docs {
            for url in &doc.css_urls {
                if !css_urls.contains(url) {
                    css_urls.push(url.clone());
                }
            }
        }

        let mut html = String::new();
        html.push_str("<!doctype html><html><head><meta charset=\"utf-8\">");
        html.push_str(&format!(
            "<title>{}</title>",
            escape_text(self.title.as_deref().unwrap_or(""))
        ));
        for url in &css_urls {
            html.push_str(&format!(
                "<link rel=\"stylesheet\" href=\"{}\">",
                escape_attr(url)
            ));
        }
        // A `<style>` block belongs to its own spine document, the way a browser
        // loads each XHTML separately. Chunks hold several documents at once, so
        // leaving these rules global let one document restyle the others: the
        // character-entity table's `td { height: 1em; line-height: 1em }` made
        // every other table in the chunk overlap its own rows.
        //
        // TODO(upstream): Blitz has no subtree-scoped stylesheet.
        // `BaseDocument::add_stylesheet_for_node` only records the owning node
        // (the sheet still applies document-wide) and `make_stylesheet` needs
        // stylo's `Origin`, which blitz-dom does not re-export. Until upstream
        // offers scoped sheets (or we render each spine item as a sub-document),
        // prefixing the selectors is the only way to keep a document's CSS to
        // itself. See docs/blitz-dom-adoption-plan.md, item C3.
        for doc in docs {
            let scope = format!("[data-spine-id=\"{}\"]", escape_attr(&doc.id));
            for style in &doc.inline_styles {
                if seen_inline.contains(&style.as_str()) {
                    continue;
                }
                seen_inline.push(style.as_str());
                html.push_str("<style>");
                html.push_str(&scope_stylesheet(style, &scope));
                html.push_str("</style>");
            }
        }
        // crengine gives every EPUB spine item its own <DocFragment> and its
        // epub.css puts `page-break-before: always` on it, so a chapter always
        // starts a new page. Without this, chapters that share a chunk would
        // flow into each other and page numbers would depend on chunk cuts.
        html.push_str("<style>/* cre-render-base */");
        html.push_str(&format!(
            "html, body {{ margin: 0; padding: 0; }}\n\
             html {{ font-size: {}px; }}\n\
             body {{ font-family: serif; font-size: 1em; line-height: {}; \
             padding: {}px {}px; }}\n\
             .cre-spine {{ display: flow-root; page-break-before: always; }}\n",
            cre_book::css::FONT_SIZE,
            options.line_height,
            options.margin_y,
            options.margin_x
        ));
        html.push_str("</style></head><body>");
        html
    }
}

/// Estimated decoded (RGBA) bytes of the images a generated chunk refers to.
///
/// Chunk HTML points at resources through `cre://book/`, so no document
/// directory is needed. `cre-lib` uses this to include the decoded-image cost
/// of a chunk in its low-memory estimate.
pub fn chunk_image_bytes(provider: &LazyResource, chunk_html: &str) -> usize {
    image_sources(chunk_html, "")
        .iter()
        .filter_map(|key| provider.estimated_decoded_bytes(key))
        .sum()
}

/// Family names declared by the book's stylesheet resources.
///
/// A chapter usually keeps its CSS in `<link rel="stylesheet">` rather than an
/// inline `<style>` (Calibre's output does), so the `@font-face` rules a chunk
/// is laid out with are not in the chunk HTML at all: Blitz fetches them from
/// the stylesheet through `cre_lib::EpubNet`. Reading them here keeps
/// [`EpubBook::manifest`] the single source of truth for what the book brings.
impl EpubBook {
    fn font_faces_in_stylesheets_impl(&self) -> Vec<String> {
        let book = self;

        let mut out: Vec<String> = Vec::new();
        for item in &book.manifest {
            let is_css = item.media_type.eq_ignore_ascii_case("text/css")
                || item.href.to_ascii_lowercase().ends_with(".css");
            if !is_css {
                continue;
            }
            // `ManifestItem::href` is already resolved against the OPF directory
            // when the package is parsed.
            let key = item.href.clone();
            let Some(bytes) = book.resource_provider.get(&key) else {
                continue;
            };
            for name in font_faces_in(&String::from_utf8_lossy(&bytes)) {
                if !out
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(&name))
                {
                    out.push(name);
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests;

//! Opening, configuring and laying out a `Document`.
//!
//! `Document` itself stays in the crate root; this module owns every stage of
//! its lifecycle: opening a container, streaming its chunks, applying the
//! reader's settings, running the layout passes and installing their pages.
//! `layout.rs` holds only the geometry and settings snapshot the passes consume.

use super::*;
use crate::layout::{ChunkLayoutContext, LayoutParams, ViewGeometry};
use cre_book::images::fit_cover_images;

mod query;

impl Document {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::with_options(path, &DocumentOptions::default())
    }

    pub fn with_options(path: impl AsRef<Path>, options: &DocumentOptions) -> Result<Self> {
        let font_datas = collect_font_datas(options)?;
        Self::with_options_with_font_data(path, options, &font_datas)
    }

    pub fn with_options_with_font_data(
        path: impl AsRef<Path>,
        options: &DocumentOptions,
        font_datas: &[FontBlob],
    ) -> Result<Self> {
        Self::open_inner(path, options, font_datas, false, None)
    }

    /// Opens a book with only its first chunk laid out and finishes the rest on
    /// the background worker, whatever the book's size.
    ///
    /// [`Self::with_options`] already does this for big books; this forces it,
    /// which is what the tests and the A/B runs use. Until
    /// [`Self::has_background_layout`] turns false, the page numbers are an
    /// estimate (the reader's position is an XPointer, so it is exact either
    /// way).
    pub fn with_options_lazy(path: impl AsRef<Path>, options: &DocumentOptions) -> Result<Self> {
        let font_datas = collect_font_datas(options)?;
        Self::open_inner(path, options, &font_datas, false, Some(true))
    }

    /// Opens a book and lays every chunk out before returning, so page numbers
    /// are exact from the first draw even for a book big enough to open lazily
    /// by default.
    pub fn with_options_exact(path: impl AsRef<Path>, options: &DocumentOptions) -> Result<Self> {
        let font_datas = collect_font_datas(options)?;
        Self::open_inner(path, options, &font_datas, false, Some(false))
    }

    /// Parses the document but defers laying out its pages to
    /// [`Self::ensure_layout`].
    ///
    /// KOReader applies every reading setting between `loadDocument` and
    /// `renderDocument`. Parsing eagerly and laying out lazily means the one
    /// layout that happens uses the final settings, instead of laying the book
    /// out with the defaults and then all over again with the user's font,
    /// margins and so on (~6 s each on a Kindle PW2).
    /// Builds a document from one in-memory HTML page, used to show the
    /// low-memory report instead of opening a book that cannot fit.
    pub fn from_html_page(
        html: &str,
        options: &DocumentOptions,
        font_datas: &[FontBlob],
    ) -> Result<Self> {
        let metadata = DocumentMetadata {
            format: DocumentFormat::Html,
            title: Some("Not enough memory".to_string()),
            creator: None,
            language: None,
            series: None,
            description: None,
            keywords: None,
            identifiers: None,
            item_count: 1,
        };
        Self::build(
            vec![html.to_string()],
            "",
            Arc::new(EmptyNet),
            ResourceSource::empty(),
            Arc::new(ImageRaster::with_fonts(
                options.width,
                options.height,
                font_datas,
                cre_book::memory::MemoryPolicy::detect().image_raster_cache_bytes(),
            )),
            None,
            false,
            metadata,
            Vec::new(),
            String::new(),
            Vec::new(),
            options,
            font_datas,
            false,
            None,
            html.len() as u64,
            0,
        )
    }

    pub fn with_options_with_font_data_parsed(
        path: impl AsRef<Path>,
        options: &DocumentOptions,
        font_datas: &[FontBlob],
    ) -> Result<Self> {
        Self::open_inner(path, options, font_datas, true, None)
    }

    /// `lazy`: `Some(true)`/`Some(false)` force the lazy/full open path, `None`
    /// decides by book size (see [`Self::prefers_lazy_open`]). The decision is
    /// taken in [`Self::ensure_layout`], because a reader that parses on load
    /// and lays out later (cre-lua) only gets there then.
    fn open_inner(
        path: impl AsRef<Path>,
        options: &DocumentOptions,
        font_datas: &[FontBlob],
        defer_layout: bool,
        lazy: Option<bool>,
    ) -> Result<Self> {
        validate_options(options)?;
        let path = path.as_ref();
        let source_bytes = std::fs::metadata(path)
            .map(|metadata| metadata.len())
            .unwrap_or(0);
        let format = detect_format(path);
        // SVG images are rendered at page size: CSS caps them to the page's
        // content box, so this is the largest they can ever be drawn.
        let content_width = ((options.width as f32 - options.page_margin * 2.0)
            * options.viewport_scale)
            .max(1.0) as u32;
        let content_height = ((options.height as f32 - options.page_margin * 2.0)
            * options.viewport_scale)
            .max(1.0) as u32;
        let svg_raster = Arc::new(ImageRaster::with_fonts(
            content_width,
            content_height,
            font_datas,
            cre_book::memory::MemoryPolicy::detect().image_raster_cache_bytes(),
        ));
        match format {
            DocumentFormat::Epub => {
                let phase_started = std::time::Instant::now();
                let mut book = EpubBook::open(path)?;
                let open_book_ms = phase_started.elapsed().as_secs_f64() * 1000.0;
                let (text_budget, _image_budget, layout_budget) =
                    chunk_budgets(available_memory_bytes());
                // The zip directory says how much XHTML the spine holds, so a
                // book that cannot fit is refused before it is decompressed,
                // converted, split and compressed. The exact check still runs
                // after compression for books in the grey zone.
                if let Some(page) = memory_report::preflight(
                    book.spine_text_bytes(),
                    source_bytes,
                    text_budget,
                    book.title.as_deref(),
                ) {
                    return Err(anyhow::Error::new(LowMemory { page }));
                }
                book.enable_inline_svg_normalization();
                let svg_ms = phase_started.elapsed().as_secs_f64() * 1000.0;
                let raw_toc = std::mem::take(&mut book.toc);
                let raw_page_map_source = std::mem::take(&mut book.page_map_source);
                let raw_page_map = std::mem::take(&mut book.page_map);
                let metadata = DocumentMetadata {
                    format,
                    title: book.title.clone(),
                    creator: book.creator.clone(),
                    language: book.language.clone(),
                    series: book.series.clone(),
                    description: book.description.clone(),
                    keywords: book.keywords.clone(),
                    identifiers: book.identifiers.clone(),
                    item_count: book.spine.len(),
                };
                let html_options = HtmlOptions::default();
                let images_started = std::time::Instant::now();
                book.enable_page_fit(
                    options.width as f32 / options.viewport_scale.max(0.1),
                    options.height as f32 / options.viewport_scale.max(0.1),
                    html_options.margin_x,
                    html_options.margin_y,
                );
                let images_ms = images_started.elapsed().as_secs_f64() * 1000.0;
                // Stream the chunks through the compressor instead of returning
                // every chunk's HTML. On a 24 MB book the old path held the
                // whole book two or three times before compression.
                let mut sources: Vec<ChunkSource> = Vec::new();
                let mut fixed_layouts: Vec<Option<FixedLayout>> = Vec::new();
                let mut content_images: Vec<String> = Vec::new();
                let mut embedded_fonts: Vec<String> = Vec::new();
                let mut chunk_image_bytes = 0u64;
                let compression_started = std::time::Instant::now();
                // No image budget: a chunk's pictures are laid out from their
                // headers (see `EpubNet`), so the layout does not pay for the
                // bytes a chunk mentions. Splitting on text alone is what every
                // other format does, and the same section structure now gives
                // the same chunk boundaries everywhere.
                book.to_html_chunks_budgeted_stream(
                    &html_options,
                    text_budget,
                    None,
                    layout_budget,
                    |html| {
                        fixed_layouts.push(parse_fixed_layout(&html));
                        content_images.extend(cre_book::image_sources_in(&html));
                        for name in cre_book::font_faces_in(&html) {
                            if !embedded_fonts
                                .iter()
                                .any(|existing: &String| existing.eq_ignore_ascii_case(&name))
                            {
                                embedded_fonts.push(name);
                            }
                        }
                        chunk_image_bytes =
                            chunk_image_bytes
                                .max(cre_epub::chunk_image_bytes(&book.resource_provider, &html)
                                    as u64);
                        sources.push(ChunkSource::new(html));
                        Ok(())
                    },
                )?;
                // The page-fit wrappers are generated while the spine
                // documents are decoded above, so they become available only
                // once the streaming pass has finished.
                svg_raster.set_page_fit_images(book.take_page_fit_images());
                if std::env::var_os("CRE_LAYOUT_PROFILE").is_some() {
                    eprintln!(
                        "profile epub open: book={open_book_ms:.1}ms svg={:.1}ms images={images_ms:.1}ms \
                         stream+compress={:.1}ms chunks={}",
                        svg_ms - open_book_ms,
                        compression_started.elapsed().as_secs_f64() * 1000.0,
                        sources.len()
                    );
                }
                let cover_image = epub_cover_image(&book);
                let has_non_linear_flows = book.spine.iter().any(|item| !item.linear);
                // The chapter's `<link rel="stylesheet">` is fetched through
                // `EpubNet`, so the stylesheet is where most books declare their
                // fonts. Scan both places: this covers a stylesheet-only book
                // and one that inlines the rules.
                cre_book::fonts::extend_unique(
                    &mut embedded_fonts,
                    book.font_faces_in_stylesheets(),
                );
                let embedded_fonts_flag = Arc::new(std::sync::atomic::AtomicBool::new(true));
                let resource_provider = Arc::new(book.resource_provider);
                let provider: Arc<dyn cre_book::ResourceProvider> = resource_provider.clone();
                let resources = ResourceSource::provider(provider);
                let mut document = Self::build_from_sources(
                    sources,
                    fixed_layouts,
                    content_images,
                    "cre://book/",
                    Arc::new(EpubNet::new(
                        resource_provider.clone(),
                        svg_raster.clone(),
                        embedded_fonts_flag.clone(),
                        resources.css_font_size(),
                        resources.generated(),
                    )),
                    resources,
                    svg_raster.clone(),
                    cover_image,
                    has_non_linear_flows,
                    metadata,
                    raw_toc,
                    raw_page_map_source,
                    raw_page_map,
                    options,
                    font_datas,
                    defer_layout,
                    lazy,
                    source_bytes,
                    chunk_image_bytes,
                )?;
                document.embedded_fonts = embedded_fonts;
                document.embedded_fonts_flag = embedded_fonts_flag;
                Ok(document)
            }
            DocumentFormat::Fb2 => {
                let mut book = Fb2Book::open(path)?;
                let metadata = DocumentMetadata {
                    format,
                    title: book.title.clone(),
                    creator: book.creator.clone(),
                    language: book.language.clone(),
                    series: None,
                    description: book.description.clone(),
                    keywords: None,
                    identifiers: book.isbn.clone().map(|isbn| format!("ISBN: {isbn}")),
                    item_count: book.binary.len(),
                };
                let html_options = Fb2HtmlOptions::default();
                let (body, fb2_toc) = book.to_body_html_with_toc(&html_options)?;
                let raw_toc = fb2_toc
                    .into_iter()
                    .map(|item| RawTocItem {
                        title: item.title,
                        href: item.href,
                        depth: item.depth,
                    })
                    .collect();
                let head = book.html_head(&html_options);
                // Move the pictures and the cover out instead of cloning a
                // second copy of every base64-decoded image.
                let cover_image = book.binary.keys().next().cloned();
                let binary = std::mem::take(&mut book.binary);
                let resources = MapResources::owned(binary);
                let resource_source = ResourceSource::map(resources.clone());
                let mut sink = ChunkSink::new();
                stream_single_document_chunks(&head, &body, &resource_source, |html| {
                    sink.push(html)
                })?;
                // The parsed XML is no longer needed: drop it before the
                // layout so the book is not resident next to its chunks.
                drop(book);
                drop(body);
                Self::build_from_sources(
                    sink.sources,
                    sink.fixed_layouts,
                    sink.content_images,
                    "cre://book/",
                    Arc::new(MapNet::new(
                        resources.clone(),
                        svg_raster.clone(),
                        resource_source.generated(),
                        resource_source.fonts_enabled(),
                        resource_source.css_font_size(),
                    )),
                    resource_source,
                    svg_raster.clone(),
                    cover_image,
                    false,
                    metadata,
                    raw_toc,
                    String::new(),
                    Vec::new(),
                    options,
                    font_datas,
                    defer_layout,
                    lazy,
                    source_bytes,
                    MAP_CHUNK_IMAGE_BYTES,
                )
            }
            DocumentFormat::Mobi => {
                let mut book = MobiBook::open(path)?;
                let metadata = DocumentMetadata {
                    format,
                    title: book.title.clone(),
                    creator: book.creator.clone(),
                    language: book.language.clone(),
                    series: book.series.clone(),
                    description: book.description.clone(),
                    keywords: book.keywords.clone(),
                    identifiers: book.identifiers.clone(),
                    item_count: book.section_count,
                };
                let html_options = MobiHtmlOptions::default();
                let toc = book.toc.clone();
                let raw_toc = toc
                    .into_iter()
                    .map(|item| RawTocItem {
                        title: item.title,
                        href: item.href,
                        depth: item.depth,
                    })
                    .collect();
                let head = book.html_head(&html_options);
                let cover_image = book.cover_image.take();
                let resources = MapResources::index(Arc::new(std::mem::take(&mut book.resources)));
                let resource_source = ResourceSource::map(resources.clone());
                let body = prepare_page_images(
                    book.body_html().to_string(),
                    &resource_source,
                    options,
                    &svg_raster,
                );
                let mut sink = ChunkSink::new();
                stream_single_document_chunks(&head, &body, &resource_source, |html| {
                    sink.push(html)
                })?;
                drop(book);
                Self::build_from_sources(
                    sink.sources,
                    sink.fixed_layouts,
                    sink.content_images,
                    "cre://book/",
                    Arc::new(MapNet::new(
                        resources.clone(),
                        svg_raster.clone(),
                        resource_source.generated(),
                        resource_source.fonts_enabled(),
                        resource_source.css_font_size(),
                    )),
                    resource_source,
                    svg_raster.clone(),
                    cover_image,
                    false,
                    metadata,
                    raw_toc,
                    String::new(),
                    Vec::new(),
                    options,
                    font_datas,
                    defer_layout,
                    lazy,
                    source_bytes,
                    MAP_CHUNK_IMAGE_BYTES,
                )
            }
            DocumentFormat::Azw3 => {
                let mut book = Kf8Book::open(path)?;
                let metadata = DocumentMetadata {
                    format,
                    title: book.title.clone(),
                    creator: book.creator.clone(),
                    language: book.language.clone(),
                    series: book.series.clone(),
                    description: book.description.clone(),
                    keywords: book.keywords.clone(),
                    identifiers: book.identifiers.clone(),
                    item_count: book.section_count,
                };
                let html_options = Kf8HtmlOptions::default();
                let toc = book.toc.clone();
                let raw_toc = toc
                    .into_iter()
                    .map(|item| RawTocItem {
                        title: item.title,
                        href: item.href,
                        depth: item.depth,
                    })
                    .collect();
                let head = book.html_head(&html_options);
                let cover_image = book.cover_image.take();
                let resources = MapResources::index(Arc::new(std::mem::take(&mut book.resources)));
                let resource_source = ResourceSource::map(resources.clone());
                let body = prepare_page_images(
                    book.body_html().to_string(),
                    &resource_source,
                    options,
                    &svg_raster,
                );
                for (name, bytes) in &book.stylesheets {
                    resource_source.insert(name.clone(), Arc::new(bytes.clone()));
                }
                let style_texts: Vec<String> = book
                    .stylesheets
                    .iter()
                    .map(|(_, bytes)| String::from_utf8_lossy(bytes).into_owned())
                    .collect();
                let mut sink = ChunkSink::new();
                // The book's `@font-face` rules live in its stylesheet flows,
                // which are served resources now.
                let check = |url: &str| resources.contains_key(url);
                let mut embedded_fonts: Vec<String> =
                    cre_book::fonts::collect(style_texts.iter().map(String::as_str), Some(&check));
                stream_single_document_chunks(&head, &body, &resource_source, |html| {
                    // Only families whose rule points at a record the book
                    // really has: a converter that drops the font bytes leaves
                    // the rule behind with a placeholder URL.
                    for name in
                        cre_book::loadable_font_faces(&html, |url| resources.contains_key(url))
                    {
                        if !embedded_fonts
                            .iter()
                            .any(|existing| existing.eq_ignore_ascii_case(&name))
                        {
                            embedded_fonts.push(name);
                        }
                    }
                    sink.push(html)
                })?;
                drop(book);
                let mut document = Self::build_from_sources(
                    sink.sources,
                    sink.fixed_layouts,
                    sink.content_images,
                    "cre://book/",
                    Arc::new(MapNet::new(
                        resources.clone(),
                        svg_raster.clone(),
                        resource_source.generated(),
                        resource_source.fonts_enabled(),
                        resource_source.css_font_size(),
                    )),
                    resource_source,
                    svg_raster.clone(),
                    cover_image,
                    false,
                    metadata,
                    raw_toc,
                    String::new(),
                    Vec::new(),
                    options,
                    font_datas,
                    defer_layout,
                    lazy,
                    source_bytes,
                    MAP_CHUNK_IMAGE_BYTES,
                )?;
                document.embedded_fonts = embedded_fonts;
                Ok(document)
            }
            DocumentFormat::Markdown => {
                let book = MarkdownBook::open(path)?;
                let metadata = DocumentMetadata {
                    format,
                    title: book.title.clone(),
                    creator: None,
                    language: None,
                    series: None,
                    description: None,
                    keywords: None,
                    identifiers: None,
                    item_count: 1,
                };
                let html_options = MarkdownHtmlOptions::default();
                let head = book.html_head(&html_options);
                let (body, md_toc) = book.to_body_html_with_toc(&html_options);
                let raw_toc = md_toc
                    .into_iter()
                    .map(|item| RawTocItem {
                        title: item.title,
                        href: item.href,
                        depth: item.depth as usize,
                    })
                    .collect();
                let mut sink = ChunkSink::new();
                cre_book::chunk::stream_single_document_chunks(
                    &head,
                    &body,
                    &ResourceSource::empty(),
                    |chunk| sink.push(chunk),
                )?;
                Self::build_from_sources(
                    sink.sources,
                    sink.fixed_layouts,
                    sink.content_images,
                    "cre://book/",
                    Arc::new(EmptyNet),
                    ResourceSource::empty(),
                    Arc::new(ImageRaster::with_fonts(
                        options.width,
                        options.height,
                        font_datas,
                        cre_book::memory::MemoryPolicy::detect().image_raster_cache_bytes(),
                    )),
                    None,
                    false,
                    metadata,
                    raw_toc,
                    String::new(),
                    Vec::new(),
                    options,
                    font_datas,
                    defer_layout,
                    lazy,
                    source_bytes,
                    0,
                )
            }
            DocumentFormat::Txt => {
                let book = TextBook::open(path)?;
                let metadata = DocumentMetadata {
                    format,
                    title: book.title.clone(),
                    creator: None,
                    language: None,
                    series: None,
                    description: None,
                    keywords: None,
                    identifiers: None,
                    item_count: 1,
                };
                let html_options = TextHtmlOptions::default();
                let html = book.to_html(&html_options);
                let mut sink = ChunkSink::new();
                match cre_book::chunk::html_body_parts(&html) {
                    Some((head, body, _tail)) => cre_book::chunk::stream_single_document_chunks(
                        head,
                        body,
                        &ResourceSource::empty(),
                        |chunk| sink.push(chunk),
                    )?,
                    None => sink.push(html.clone())?,
                }
                Self::build_from_sources(
                    sink.sources,
                    sink.fixed_layouts,
                    sink.content_images,
                    "cre://book/",
                    Arc::new(EmptyNet),
                    ResourceSource::empty(),
                    Arc::new(ImageRaster::with_fonts(
                        options.width,
                        options.height,
                        font_datas,
                        cre_book::memory::MemoryPolicy::detect().image_raster_cache_bytes(),
                    )),
                    None,
                    false,
                    metadata,
                    Vec::new(),
                    String::new(),
                    Vec::new(),
                    options,
                    font_datas,
                    defer_layout,
                    lazy,
                    source_bytes,
                    0,
                )
            }
            DocumentFormat::Html => {
                // A standalone HTML/XHTML file is used as-is; relative
                // resources (images, extra CSS) are loaded from its directory.
                let bytes =
                    std::fs::read(path).with_context(|| format!("read html {}", path.display()))?;
                let mut html = String::from_utf8_lossy(&bytes).into_owned();
                // Mirror the generators: give bare HTML the same base
                // typography and page padding EPUB/FB2 chunks get, so margins
                // and font size behave the same and the first line is not
                // laid out above the page's top margin. Both values are layout
                // settings, so they go in as tokens and are filled in when the
                // chunk is laid out (a font or margin change is then a
                // relayout, not a reopen).
                insert_style(
                    &mut html,
                    &format!(
                        "/* cre-render-base */\n\
                         html, body {{ margin: 0; padding: 0; }}\n\
                         body {{ font-family: serif; font-size: {}px; line-height: 1.2; \
                         padding: {}px; }}\n\
                         img {{ max-width: 100%; height: auto; }}",
                        cre_book::css::FONT_SIZE,
                        cre_book::css::PAGE_MARGIN
                    ),
                );
                let directory = path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| PathBuf::from("."));
                let root = std::fs::canonicalize(&directory).unwrap_or(directory);
                let base_url = url::Url::from_directory_path(&root)
                    .map(|url| url.to_string())
                    .unwrap_or_else(|_| "file:///".to_string());
                let title = path
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let metadata = DocumentMetadata {
                    format,
                    title: Some(title),
                    creator: None,
                    language: None,
                    series: None,
                    description: None,
                    keywords: None,
                    identifiers: None,
                    item_count: 1,
                };
                let mut embedded_fonts: Vec<String> = Vec::new();
                let mut font_sources: Vec<String> = vec![html.clone()];
                // A standalone document keeps its rules in the linked
                // stylesheets, not in the document text; `FileNet` serves them
                // from this directory, so read the same files for the list.
                for href in cre_book::fonts::stylesheet_hrefs(&html) {
                    let href = href.split(['#', '?']).next().unwrap_or("");
                    if href.is_empty() || href.contains("://") {
                        continue;
                    }
                    let decoded = percent_decode_str(href).decode_utf8_lossy();
                    let Ok(css) = std::fs::read_to_string(root.join(decoded.as_ref())) else {
                        continue;
                    };
                    font_sources.push(css);
                }
                cre_book::fonts::extend_unique(
                    &mut embedded_fonts,
                    cre_book::fonts::collect(font_sources.iter().map(String::as_str), None),
                );
                let embedded_fonts_flag = Arc::new(std::sync::atomic::AtomicBool::new(true));
                // A standalone document has no archive to index: its pictures
                // and stylesheets are files next to it, and some are inlined as
                // `data:` URIs. The resource source answers both, so the plate
                // pass and the painter use the same namespace as every other
                // format.
                let resources = ResourceSource::files(root.clone());
                let images = Arc::new(ImageRaster::with_fonts(
                    options.width,
                    options.height,
                    font_datas,
                    cre_book::memory::MemoryPolicy::detect().image_raster_cache_bytes(),
                ));
                let html = prepare_page_images(html, &resources, options, &images);
                // Stream the chunks through the compressor instead of holding
                // every chunk's HTML at once; a standalone document chunks the
                // same way a book body does.
                let mut sink = ChunkSink::new();
                match cre_book::chunk::html_body_parts(&html) {
                    Some((head, body, _tail)) => cre_book::chunk::stream_single_document_chunks(
                        head,
                        body,
                        &resources,
                        |chunk| sink.push(chunk),
                    )?,
                    None => sink.push(html.clone())?,
                }
                let mut document = Self::build_from_sources(
                    sink.sources,
                    sink.fixed_layouts,
                    sink.content_images,
                    &base_url,
                    Arc::new(FileNet::new(
                        root.clone(),
                        images.clone(),
                        embedded_fonts_flag.clone(),
                        resources.css_font_size(),
                        resources.generated(),
                    )),
                    resources,
                    images,
                    None,
                    false,
                    metadata,
                    Vec::new(),
                    String::new(),
                    Vec::new(),
                    options,
                    font_datas,
                    defer_layout,
                    lazy,
                    source_bytes,
                    0,
                )?;
                document.embedded_fonts = embedded_fonts;
                document.embedded_fonts_flag = embedded_fonts_flag;
                Ok(document)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build(
        htmls: Vec<String>,
        base_url: &str,
        net: Arc<dyn NetProvider>,
        resources: ResourceSource,
        images: Arc<ImageRaster>,
        cover_image: Option<String>,
        has_non_linear_flows: bool,
        metadata: DocumentMetadata,
        raw_toc: Vec<RawTocItem>,
        page_map_source: String,
        page_map_items: Vec<RawPageMapItem>,
        options: &DocumentOptions,
        font_datas: &[FontBlob],
        defer_layout: bool,
        lazy: Option<bool>,
        source_bytes: u64,
        chunk_image_bytes: u64,
    ) -> Result<Self> {
        let fixed_layouts: Vec<Option<FixedLayout>> =
            htmls.iter().map(|html| parse_fixed_layout(html)).collect();
        // Only images an `<img>` element references may become a size
        // placeholder: a CSS background image has no other painter, and a
        // fixed-layout page draws its images through its own transform.
        let content_images: Vec<String> = if resources.is_empty() {
            Vec::new()
        } else {
            htmls
                .iter()
                .flat_map(|html| cre_book::image_sources_in(html))
                .collect()
        };
        // The chunks are compressed before the memory check so it can count the
        // text the document actually keeps resident (one LZ4 block per chunk)
        // instead of the generated HTML it is made from. The compression pass
        // runs on every open anyway, so this adds no work to a book that fits.
        let compression_started = std::time::Instant::now();
        let sources: Vec<ChunkSource> = htmls.into_iter().map(ChunkSource::new).collect();
        if std::env::var_os("CRE_LAYOUT_PROFILE").is_some() {
            eprintln!(
                "profile chunk html compress: {:.1}ms chunks={}",
                compression_started.elapsed().as_secs_f64() * 1000.0,
                sources.len()
            );
        }
        Self::build_from_sources(
            sources,
            fixed_layouts,
            content_images,
            base_url,
            net,
            resources,
            images,
            cover_image,
            has_non_linear_flows,
            metadata,
            raw_toc,
            page_map_source,
            page_map_items,
            options,
            font_datas,
            defer_layout,
            lazy,
            source_bytes,
            chunk_image_bytes,
        )
    }

    /// Builds a document from already compressed chunks.
    ///
    /// The EPUB path fills `sources`, `fixed_layouts` and `content_images` while
    /// the chunker streams, so the whole book's generated HTML never exists.
    #[allow(clippy::too_many_arguments)]
    fn build_from_sources(
        sources: Vec<ChunkSource>,
        fixed_layouts: Vec<Option<FixedLayout>>,
        content_images: Vec<String>,
        base_url: &str,
        net: Arc<dyn NetProvider>,
        resources: ResourceSource,
        images: Arc<ImageRaster>,
        cover_image: Option<String>,
        has_non_linear_flows: bool,
        metadata: DocumentMetadata,
        raw_toc: Vec<RawTocItem>,
        page_map_source: String,
        page_map_items: Vec<RawPageMapItem>,
        options: &DocumentOptions,
        font_datas: &[FontBlob],
        defer_layout: bool,
        lazy: Option<bool>,
        source_bytes: u64,
        chunk_image_bytes: u64,
    ) -> Result<Self> {
        let font_context = Arc::new(build_font_ctx_with_fallbacks(
            font_datas,
            options.font_family.as_deref(),
        ));
        if !content_images.is_empty() {
            images.set_content_images(content_images);
        }
        // A book that cannot fit is refused here, before the layout allocates
        // several copies of it; `cre-lua` turns the error into a page that
        // explains the shortfall instead of letting the reader be killed.
        if let Some(page) = memory_report::low_memory_page(
            &sources,
            source_bytes,
            chunk_image_bytes,
            metadata.title.as_deref(),
        ) {
            return Err(anyhow::Error::new(LowMemory { page }));
        }
        // The document and its net providers share one font setting; take the
        // handle before `resources` is moved into the struct.
        let embedded_fonts_flag = resources.fonts_enabled();
        // The font size a served stylesheet resolves its absolute sizes
        // against, recorded before the first layout fetches one.
        let css_font_size = resources.css_font_size();
        resources.set_css_font_size(options.font_size);
        let mut document = Self {
            metadata,
            width: options.width,
            height: options.height,
            layout_height: options.layout_height,
            page_margin: options.page_margin,
            margins: PageMargins::uniform(options.page_margin),
            memory: cre_book::memory::MemoryPolicy::detect(),
            stylesheet: options.stylesheet.clone(),
            embedded_styles_enabled: options.embedded_styles_enabled,
            font_css_size: options.font_size,
            font_family: options.font_family.clone(),
            font_blobs: font_datas.to_vec(),
            viewport_scale: options.viewport_scale,
            font_gamma: 1.0,
            sources: Arc::from(sources),
            fixed_layouts,
            base_url: base_url.to_string(),
            resources,
            images,
            cover_image,
            has_non_linear_flows,
            net,
            font_context,
            page_table: PageTable::new(),
            xpointer_pages: HashMap::new(),
            href_pages: HashMap::new(),
            spine_to_chunk: HashMap::new(),
            spine_real_index: HashMap::new(),
            toc: Vec::new(),
            page_map_source,
            page_map: Vec::new(),
            raw_toc,
            raw_page_map_items: page_map_items,
            embedded_fonts: Vec::new(),
            embedded_fonts_flag,
            css_font_size,
            phase: LayoutPhase::Unstarted,
            lazy_open: lazy,
            active: RefCell::new(None),
            current_page: 1,
            background_color: 0xFF_FFFF,
            page_image_cache: RefCell::new(HashMap::new()),
            page_cache_order: RefCell::new(Vec::new()),
            page_boxes_cache: RefCell::new(None),
            paint_cache: RefCell::new(cre_paint::PaintCache::new()),
            background_installs: 0,
        };
        if !defer_layout {
            document.ensure_layout()?;
        }
        document.resources.drop_pages();
        Ok(document)
    }

    /// Whether this book is worth opening lazily: laying out every chunk before
    /// the first page is shown costs time the reader would rather spend reading,
    /// and the background pass produces exactly the same pages.
    ///
    /// Only big books take the lazy path: their full pass is the expensive one,
    /// and the page numbers in between are an estimate. A small book lays out in
    /// well under a second, so it keeps exact numbers from the first draw.
    pub(crate) fn prefers_lazy_open(&self) -> bool {
        if let Some(requested) = self.lazy_open {
            return requested;
        }
        match std::env::var("CRE_LAZY_OPEN").ok().as_deref() {
            Some("0") => return false,
            Some("1") => return true,
            _ => {}
        }
        let bytes: usize = self.sources.iter().map(|source| source.text_len).sum();
        bytes >= self.memory.lazy_open_threshold()
    }

    /// Overrides the lazy/full open policy for a document that has not been laid
    /// out yet.
    ///
    /// `None` is the default (decide by size, or by `CRE_LAZY_OPEN`);
    /// `Some(false)` forces the full pass, which is what a caller wanting exact
    /// page numbers from the first draw asks for.
    pub fn set_lazy_open(&mut self, lazy: Option<bool>) {
        if !self.phase.started() {
            self.lazy_open = lazy;
        }
    }

    /// The margins a chunk is laid out with.
    /// Sets the four page margins (device pixels) for the next layout.
    ///
    /// The reader configures left, top, right and bottom separately. Only the
    /// top one could be expressed before, so moving the left, right or bottom
    /// margin changed a setting without changing the page. Call this and then
    /// [`Self::relayout`].
    pub fn set_page_margins(&mut self, margins: PageMargins) {
        self.margins = PageMargins::new(margins.left, margins.top, margins.right, margins.bottom);
        self.page_margin = margins.top;
    }

    /// The page margins currently in use.
    pub fn page_margins(&self) -> PageMargins {
        self.margins
    }

    /// Replaces the fonts used by the next chunk layout. Chunks already laid out
    /// keep their own copy until they are laid out again.
    pub fn set_fonts(&mut self, font_datas: &[FontBlob]) {
        self.font_blobs = font_datas.to_vec();
        self.rebuild_font_context();
    }

    /// The viewport geometry layout and rendering read from the document.
    pub(crate) fn view_geometry(&self) -> ViewGeometry {
        ViewGeometry {
            width: self.width,
            height: self.height,
            layout_height: self.layout_height,
            page_margin: self.page_margin,
            margins: self.margins,
            viewport_scale: self.viewport_scale,
        }
    }

    /// The view and typography values a chunk layout pass reads.
    pub(crate) fn layout_params(&self) -> LayoutParams {
        LayoutParams::new(
            self.view_geometry(),
            self.font_css_size,
            self.font_family.clone(),
            self.stylesheet.clone(),
            self.embedded_styles_enabled,
        )
    }

    /// Rebuilds the layout font context from the blobs already held.
    pub(crate) fn rebuild_font_context(&mut self) {
        self.font_context = Arc::new(build_font_ctx_with_fallbacks(
            &self.font_blobs,
            self.font_family.as_deref(),
        ));
        *self.active.borrow_mut() = None;
        self.paint_cache.borrow_mut().clear();
    }

    /// Snapshot of the inputs a layout pass needs. The pass owns everything
    /// here, so it can run on a worker while the reader keeps using this
    /// document.
    pub(crate) fn layout_context(&self, count: usize) -> crate::layout::ChunkLayoutContext {
        let params = self.layout_params();
        let fixed_layout = |index: usize| self.fixed_layouts.get(index).and_then(|fixed| *fixed);
        crate::layout::ChunkLayoutContext::new(
            Arc::clone(&self.sources),
            self.base_url.clone(),
            self.net.clone(),
            Arc::clone(&self.font_context),
            self.font_blobs.clone(),
            self.resources.clone(),
            self.embedded_fonts_flag
                .load(std::sync::atomic::Ordering::SeqCst),
            (0..count)
                .map(|index| params.options_for_chunk(fixed_layout(index)))
                .collect(),
            (0..count)
                .map(|index| params.margins_for_chunk(fixed_layout(index)))
                .collect(),
            (0..count)
                .map(|index| fixed_layout(index).map(|fixed| params.fixed_height(fixed)))
                .collect(),
            self.memory,
        )
    }
}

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

impl Document {
    /// Forget the cached page bitmaps. Layout installs new pages, so the old
    /// images cannot be reused; the orchestration calls this when it replaces
    /// the active chunk.
    pub(crate) fn clear_page_image_cache(&self) {
        self.page_image_cache.borrow_mut().clear();
        self.page_cache_order.borrow_mut().clear();
    }

    /// Installs an already parsed chunk as the active one, skipping the second
    /// parse `ensure_chunk` would do.
    pub(crate) fn install_active(
        &self,
        index: usize,
        doc: HtmlDocument,
        lines: Vec<LineBox>,
        page_starts: Vec<PageWindow>,
    ) {
        let rendered_text_nodes = rendered_text_nodes(&doc, &lines);
        let mut image_nodes = Vec::new();
        collect_image_nodes(doc.root_element(), &mut image_nodes);
        *self.active.borrow_mut() = Some(ActiveChunk {
            index,
            image_nodes,
            rendered_text_nodes,
            doc,
            lines,
            page_starts,
            layout_maps: xpointer::TextMapCache::default(),
        });
    }

    fn apply_options(&mut self, options: &DocumentOptions) {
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
    fn layout_chunk(
        &self,
        chunk_index: usize,
    ) -> Result<(ChunkLayout, HtmlDocument, Vec<LineBox>, Vec<PageWindow>)> {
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
        let fixed_height = self
            .fixed_layouts
            .get(chunk_index)
            .and_then(|fixed| *fixed)
            .map(|fixed| self.view_geometry().fixed_size(fixed).1);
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
        let doc = create_document(
            html,
            base_url,
            net,
            font_context,
            font_blobs,
            options,
            margins,
        );
        timer.mark("parse");
        let root = doc.root_element();
        let mut lines = collect_lines(root);
        timer.mark("lines");
        let math_boxes = collect_math_boxes(&doc, root);
        extend_lines_for_math(&mut lines, &math_boxes);
        timer.mark("math");
        let mut line_indices: HashMap<NodeId, Vec<usize>> = HashMap::new();
        for (local_line, line) in lines.iter().enumerate() {
            line_indices
                .entry(line.node_id)
                .or_default()
                .push(local_line);
        }
        let mut max_flow = 0i64;
        let mut line_flows = lines.iter().map(|_| 0i64).collect::<Vec<i64>>();
        collect_line_flows(root, 0, &mut max_flow, &line_indices, &mut line_flows);
        let line_has_text: Vec<bool> = lines.iter().map(|line| line_has_text(root, line)).collect();
        timer.mark("flows");
        let forced_breaks = page_breaks::collect_forced_breaks(&doc, root);
        let mut boxes = collect_content_boxes(&doc, root);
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
        let text_line_starts: std::collections::HashSet<(NodeId, usize)> = lines
            .iter()
            .filter(|line| line.text_end > line.text_start)
            .map(|line| (line.node_id, line.text_start))
            .collect();
        // One map per block instead of one per entry: the entries are sorted
        // by block, so each block's map is built once and reused.
        let text_maps = xpointer::TextMapCache::default();
        for entry in line_positions.iter() {
            let Some(slot) = page_positions.get_mut(entry.page) else {
                continue;
            };
            if slot.is_some() || !text_line_starts.contains(&(entry.block, entry.offset as usize)) {
                continue;
            }
            *slot = xpointer::position_for_layout_offset(
                root,
                &text_maps,
                root.with(entry.block),
                entry.offset as usize,
            )
            .map(|position| position.to_xpointer());
        }
        // A page that holds only images can have no line with a text offset.
        // Use the same fallback the on-demand lookup uses, and store it in the
        // page table, so `xpointer_from_page` and `page_from_xpointer` agree.
        for (index, slot) in page_positions.iter_mut().enumerate() {
            if slot.is_none()
                && let Ok(xpointer) =
                    xpointer::xpointer_from_page(&doc, &lines, &page_starts, index + 1)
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
        for (key, node_id) in collect_anchor_maps(root) {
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

impl Document {
    /// Opens a big book with only its first chunk laid out.
    ///
    /// The full open-time pass costs one layout per chunk before the first page
    /// is shown, which is most of the "opening" a reader waits for on a large
    /// book. Here the opening chunk is laid out (its DOM stays active, so the
    /// first page draws without parsing it again), every other chunk stands in
    /// with a page estimate, and the background worker lays them out in reading
    /// order. The reader's position is restored by XPointer, which
    /// [`Self::ensure_xpointer_layout`] turns into "lay out that one chunk", so
    /// the content is right immediately; the page numbers are estimates until
    /// the pass ends (cre-lua reports that through `hasPendingRerendering`, and
    /// KOReader's plugin refreshes page totals and the TOC then).
    fn begin_lazy_open(&mut self) -> Result<()> {
        self.begin_lazy_open_body()
    }

    fn begin_lazy_open_body(&mut self) -> Result<()> {
        self.phase = LayoutPhase::Complete;
        let count = self.sources.len();
        self.page_table.reset(count);
        if count == 0 {
            self.rebuild_view();
            return Ok(());
        }
        let (layout, doc, lines, page_starts) = self.layout_chunk(0)?;
        let opening_pages = layout.pages.len();
        self.page_table.install(0, layout);
        self.estimate_provisional_pages(opening_pages);
        self.rebuild_view();
        trim_memory();
        self.install_active(0, doc, lines, page_starts);
        self.start_background_layout();
        Ok(())
    }

    /// Fills in the page count assumed for every chunk that has no layout yet,
    /// from the pages the opening chunk really got.
    ///
    /// Pages are roughly proportional to the HTML a chunk holds, so the opening
    /// chunk's bytes-per-page scales the rest; a pre-paginated chunk is always
    /// one page. The number only has to be close: it decides the page index, the
    /// total and the progress bar until the worker replaces it, and the reader
    /// is positioned by XPointer, not by page number.
    fn estimate_provisional_pages(&mut self, opening_pages: usize) {
        let bytes_per_page = if opening_pages > 0 {
            self.sources[0].text_len as f32 / opening_pages as f32
        } else {
            0.0
        };
        // Under a few hundred bytes per page the opening chunk is nearly empty
        // (a cover, a single image): too little to scale a whole book from.
        let bytes_per_page = if bytes_per_page >= 256.0 {
            bytes_per_page
        } else {
            2048.0
        };
        for index in 0..self.page_table.len() {
            if self.page_table.layout(index).is_some() {
                continue;
            }
            let pages = if self
                .fixed_layouts
                .get(index)
                .and_then(|fixed| *fixed)
                .is_some()
            {
                1
            } else {
                let pages = self.sources[index].text_len as f32 / bytes_per_page;
                pages.round().max(1.0) as usize
            };
            self.page_table.set_provisional(index, pages);
        }
    }

    /// Lays out `chunk_index` and keeps its DOM active, ready to draw.
    fn lay_out_chunk_now(&mut self, chunk_index: usize) -> Result<()> {
        let (layout, doc, lines, page_starts) = self.layout_chunk(chunk_index)?;
        self.page_table.install(chunk_index, layout);
        let mut image_nodes = Vec::new();
        collect_image_nodes(doc.root_element(), &mut image_nodes);
        *self.active.borrow_mut() = Some(ActiveChunk {
            index: chunk_index,
            image_nodes,
            rendered_text_nodes: rendered_text_nodes(&doc, &lines),
            doc,
            lines,
            page_starts,
            layout_maps: xpointer::TextMapCache::default(),
        });
        *self.page_boxes_cache.borrow_mut() = None;
        self.clear_page_image_cache();
        Ok(())
    }

    /// Applies new layout settings without re-parsing the document.
    ///
    /// Only the chunk holding the current position is laid out now; every other
    /// chunk keeps its previous pages as a provisional page list and is laid out
    /// again the first time it is needed (see [`Self::ensure_page_layout`]).
    /// That turns a font change on a large book from "lay out the whole book"
    /// into "lay out the chapter being read", which is what crengine's partial
    /// rerendering does. Returns `false` when the change needs a reopen.
    pub fn relayout(&mut self, options: &DocumentOptions) -> Result<bool> {
        if !self.can_relayout_with(options) {
            return Ok(false);
        }
        // The chunk being read is laid out again straight away, so the page the
        // reader is on is exact; everything else stays provisional.
        let anchor = self
            .current_page
            .saturating_sub(1)
            .min(self.page_table.page_count().saturating_sub(1));
        let (anchor_chunk, anchor_local) = match self.page_table.page_at(anchor) {
            Some(page) => (
                page.chunk(),
                anchor + 1 - self.page_table.first_page(page.chunk()),
            ),
            None => (0, 0),
        };
        self.apply_options(options);
        // Every chunk has to be laid out for the new settings. A chunk that
        // already has a layout keeps it as a provisional page list until it is
        // laid out again; a chunk that never had one keeps its estimate.
        self.page_table.mark_all_stale();
        *self.page_boxes_cache.borrow_mut() = None;
        self.clear_page_image_cache();
        let old_anchor_pages = self
            .page_table
            .layout(anchor_chunk)
            .map(|layout| layout.pages.len())
            .unwrap_or(0);
        self.lay_out_chunk_now(anchor_chunk)?;
        // The chunk that was laid out says what the new settings do to a page
        // count; apply that ratio to the chunks that keep their old pages, so the
        // total the reader is shown is close to the truth until it settles.
        if old_anchor_pages > 0 {
            let new_anchor_pages = self
                .page_table
                .layout(anchor_chunk)
                .map(|layout| layout.pages.len())
                .unwrap_or(0);
            if new_anchor_pages > 0 {
                let ratio = new_anchor_pages as f32 / old_anchor_pages as f32;
                if (ratio - 1.0).abs() > 0.02 {
                    self.page_table.resample_stale(ratio);
                }
            }
        }
        self.rebuild_view();
        let first_page = self.page_table.first_page(anchor_chunk);
        let page_count = self
            .page_table
            .layout(anchor_chunk)
            .map(|layout| layout.pages.len())
            .unwrap_or(1);
        self.current_page = first_page + anchor_local.min(page_count.saturating_sub(1));
        // `can_relayout_with` guarantees a pass has started, so this is the
        // live one (Complete or Completing) and ends up Complete, cancelling a
        // worker that still belongs to the old settings.
        self.stop_background_layout();
        trim_memory();
        // The current chunk is laid out, so the page under the reader is
        // usable; the rest are laid out in the background, in reading order,
        // and installed as they finish.
        self.start_background_layout();
        Ok(true)
    }

    /// Lays the remaining stale chunks out on a worker thread, in reading
    /// order, and hands each layout back over a channel.
    ///
    /// The worker owns a [`ChunkLayoutPass`] (sources, fonts, net, resources,
    /// settings and the memory safeguards), so the document can keep rendering
    /// pages; `Document` itself is not `Send` and is never touched by the
    /// worker.
    fn start_background_layout(&mut self) {
        // Testing knob: keep the old behaviour (only the chunk under the reader
        // is laid out) so the two can be compared on a device.
        if std::env::var_os("CRE_NO_BACKGROUND_LAYOUT").is_some() {
            return;
        }
        let indices: Vec<usize> = self.page_table.pending();
        if indices.is_empty() {
            return;
        }
        // A pass that is still running belongs to the settings that were in
        // force when it started, so it goes now. `stop` leaves the book
        // `Complete`; the new pass replaces that below.
        self.phase.stop();
        let cancel = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let cancel_source = Arc::clone(&cancel);
        // The pass owns everything the worker needs; `Document` itself is not
        // `Send`, and both memory safeguards travel with the pass.
        let pass = ChunkLayoutPass::new(self.layout_context(self.sources.len()));
        let total = indices.len();
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for &index in &indices {
                if cancel_source.load(std::sync::atomic::Ordering::SeqCst) != 0 {
                    break;
                }
                let Ok(layout) = pass.layout_pages(index) else {
                    break;
                };
                if sender.send((index, layout)).is_err() {
                    break;
                }
            }
        });
        self.phase = LayoutPhase::Completing(BackgroundLayout {
            total,
            done: 0,
            receiver,
            cancel,
        });
    }

    /// Installs the layouts the background worker has finished.
    ///
    /// The reader's position is kept on the same chunk and local page, so the
    /// page numbers can move under it without the content jumping. Returns
    /// whether the page table changed.
    pub fn drain_background_layouts(&mut self) -> bool {
        let mut received = Vec::new();
        let mut finished = false;
        let none_left;
        {
            let LayoutPhase::Completing(job) = &mut self.phase else {
                return false;
            };
            loop {
                match job.receiver.try_recv() {
                    Ok(item) => received.push(item),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        finished = true;
                        break;
                    }
                }
            }
            none_left = finished || job.done >= job.total;
        }
        // Remember where the reader is by (chunk, local page): the page numbers
        // of the earlier chunks change as their layouts are installed.
        let anchor = self
            .page_table
            .page_at(self.current_page.saturating_sub(1))
            .map(|page| {
                (
                    page.chunk(),
                    self.current_page
                        .saturating_sub(self.page_table.first_page(page.chunk())),
                )
            });
        let mut installed = 0usize;
        for (index, layout) in received {
            if !self.page_table.needs_layout(index) {
                continue;
            }
            self.page_table.install(index, layout);
            installed += 1;
        }
        if installed == 0 {
            if none_left {
                self.phase = LayoutPhase::Complete;
            }
            return false;
        }
        self.rebuild_view();
        if let Some((chunk, local)) = anchor {
            let first = self.page_table.first_page(chunk);
            let count = self
                .page_table
                .layout(chunk)
                .map(|layout| layout.pages.len())
                .unwrap_or(1);
            self.current_page = first + local.min(count.saturating_sub(1));
        }
        // KOReader polls this to notice that page numbers changed and to put
        // the reader back on its XPointer (ReaderRolling:handlePartialRerendering).
        self.background_installs = self.background_installs.saturating_add(installed as i64);
        let mut stop = false;
        if let LayoutPhase::Completing(job) = &mut self.phase {
            job.done += installed;
            stop = finished || job.done >= job.total;
        }
        if stop {
            self.phase = LayoutPhase::Complete;
        }
        true
    }

    /// Lays out `page`'s chunk if it still holds a provisional page list.
    ///
    /// Returns the page index to use: a chunk whose page count changes moves the
    /// pages after it, including the requested page.
    pub fn ensure_page_layout(&mut self, page: usize) -> Result<usize> {
        let Some(index) = page.checked_sub(1) else {
            return Ok(page);
        };
        let Some(snapshot) = self.page_table.page_at(index) else {
            return Ok(page);
        };
        let chunk = snapshot.chunk();
        if !self.page_table.needs_layout(chunk) {
            return Ok(page);
        }
        let old_head = self.page_table.first_page(chunk);
        let old_count = self
            .page_table
            .layout(chunk)
            .map(|layout| layout.pages.len())
            .unwrap_or(0);
        let local = page.saturating_sub(old_head);
        self.lay_out_chunk_now(chunk)?;
        self.rebuild_view();
        let new_count = self
            .page_table
            .layout(chunk)
            .map(|layout| layout.pages.len())
            .unwrap_or(1);
        self.rebase_pages(chunk, old_count, new_count);
        Ok(old_head + local.min(new_count.saturating_sub(1)))
    }

    /// Lays out the chunk an XPointer points into, if it is still provisional.
    ///
    /// Every XPointer names its `DocFragment` (spine item), and a spine item
    /// belongs to exactly one chunk, so the target chunk is known without the
    /// page list.
    pub fn ensure_xpointer_layout(&mut self, xpointer: &str) -> Result<()> {
        let Ok(position) = parse_text_position(xpointer) else {
            return Ok(());
        };
        let Some(chunk) = self.spine_to_chunk.get(&position.spine_index).copied() else {
            return Ok(());
        };
        if self.page_table.needs_layout(chunk) {
            let head = self.page_table.first_page(chunk);
            let _ = self.ensure_page_layout(head)?;
        }
        Ok(())
    }

    /// Lays out every chunk that still lacks a layout for the current settings,
    /// synchronously.
    ///
    /// Whole-book queries that cannot work from estimates call this: full-text
    /// search walks every page. It is exactly the background pass's work, so it
    /// is only worth calling when the answer has to be complete right now.
    pub fn ensure_layout_complete(&mut self) -> Result<()> {
        let missing: Vec<usize> = self.page_table.pending();
        if missing.is_empty() {
            return Ok(());
        }
        let anchor = self.current_anchor();
        let pass = ChunkLayoutPass::new(self.layout_context(self.sources.len()));
        for index in missing {
            // Only the page metadata is needed here; the DOM of the chunk that
            // is on screen stays the active one.
            let layout = pass.layout_pages(index)?;
            self.page_table.install(index, layout);
        }
        self.rebuild_view();
        if let Some(anchor) = anchor {
            self.restore_anchor(anchor);
        }
        Ok(())
    }

    /// Lays out the book, building the page list, TOC page numbers and page
    /// map. Cheap to call more than once.
    ///
    /// This is where the open decides between the full pass and the lazy one:
    /// the reader parses on `loadDocument` and lays out on `renderDocument`
    /// (cre-lua's deferred open), so a decision taken in the constructor would
    /// never run there.
    pub fn ensure_layout(&mut self) -> Result<()> {
        self.ensure_layout_body()
    }

    fn ensure_layout_body(&mut self) -> Result<()> {
        if self.phase.started() {
            return Ok(());
        }
        if self.prefers_lazy_open() {
            return self.begin_lazy_open();
        }
        self.phase = LayoutPhase::Complete;
        self.page_table.reset(self.sources.len());
        let count = self.sources.len();
        if count == 0 {
            self.rebuild_view();
            return Ok(());
        }
        // Chunk 0 is the page the reader opens on, and it is laid out last so
        // its DOM becomes the first active chunk without being parsed twice.
        // Page numbering only depends on chunk indices, so the order the chunks
        // are laid out in is free.
        //
        // The last chunk goes first, as a probe: how much memory one chunk's
        // layout costs is only known once one has run, and that decides how
        // many chunks can be laid out at once on this device.
        // The probe is the chunk that looks most expensive to lay out: the one
        // with the most embedded images, then the largest HTML. That chunk has
        // to be laid out anyway, so measuring it costs nothing, and it keeps
        // the worker count from being decided by a cheap text chunk while an
        // image-heavy one waits behind it.
        // Chunk 0 is never the probe: when the pass runs on one thread its DOM
        // is kept from here to the first page, and laying the other chunks out
        // next to it would add a whole chunk's layout to the peak for nothing.
        let probe_index = (1..count)
            .max_by_key(|&index| {
                let source = &self.sources[index];
                (source.images, source.text_len)
            })
            .unwrap_or(0);
        // Everything the pass needs, resolved once: options, margins, page
        // heights and the two memory safeguards.
        let pass = ChunkLayoutPass::new(self.layout_context(count));
        let pass_started = std::time::Instant::now();
        let rss_before = resident_bytes();
        let (probe_layout, doc, lines, page_starts) = pass.layout(probe_index)?;
        // Measured before the DOM is released: this is what one chunk's layout
        // costs while it is resident.
        let rss_after = resident_bytes();
        self.page_table.install(probe_index, probe_layout);
        // When the probe is the opening chunk (a cover, usually the most
        // image-heavy chunk of all) its DOM is what the first page needs, so
        // keep it instead of dropping it and parsing it again.
        let mut opening = if probe_index == 0 {
            Some((doc, lines, page_starts))
        } else {
            drop(doc);
            drop(lines);
            drop(page_starts);
            None
        };
        trim_memory();
        let workers = layout_worker_count(
            &self.memory,
            count.saturating_sub(2),
            self.sources
                .iter()
                .map(|source| source.text_len)
                .max()
                .unwrap_or(0),
            rss_before,
            rss_after,
        );
        if std::env::var_os("CRE_LAYOUT_PROFILE").is_some() {
            eprintln!(
                "profile workers={workers} probe_chunk={probe_index} rss_before={}MB rss_after={}MB",
                rss_before.map(|bytes| bytes / (1024 * 1024)).unwrap_or(0),
                rss_after.map(|bytes| bytes / (1024 * 1024)).unwrap_or(0)
            );
        }
        if workers > 1 {
            // Several chunks at once: the per-chunk work is independent, so
            // this is what the open-time pass otherwise leaves on the table.
            // Options are cheap to build here because `Document` itself is not
            // `Send` (it holds `RefCell` caches), so the workers only get the
            // pieces they need.
            let results: std::sync::Mutex<Vec<Option<ChunkLayout>>> =
                std::sync::Mutex::new((0..count).map(|_| None).collect());
            let failure: std::sync::Mutex<Option<anyhow::Error>> = std::sync::Mutex::new(None);
            let stop = std::sync::atomic::AtomicBool::new(false);
            // Workers take every chunk except the probe and the opening one.
            let next = std::sync::atomic::AtomicUsize::new(1);
            let work = ChunkLayoutWork {
                pass: &pass,
                results: &results,
                failure: &failure,
                stop: &stop,
                next: &next,
                probe_index,
                count,
            };
            std::thread::scope(|scope| {
                for _ in 1..workers {
                    scope.spawn(|| work.run());
                }
                work.run();
            });
            // The workers' chunks are gone, but glibc keeps their arenas. Trim
            // before the opening chunk is laid out, so that memory is returned
            // to the kernel instead of being pinned by the DOM we must keep.
            trim_memory();
            // The opening chunk is laid out afterwards, on this thread: its DOM
            // stays resident for the first page, so laying it out while the
            // workers are still running would hold it next to theirs.
            let opening = match opening.take() {
                Some(active) => active,
                None => {
                    let (layout, doc, lines, page_starts) = pass.layout(0)?;
                    self.page_table.install(0, layout);
                    (doc, lines, page_starts)
                }
            };
            if let Some(error) = failure.into_inner().unwrap() {
                return Err(error);
            }
            for (index, layout) in results.into_inner().unwrap().into_iter().enumerate() {
                if let Some(layout) = layout {
                    self.page_table.install(index, layout);
                }
            }
            let (doc, lines, page_starts) = opening;
            self.rebuild_view();
            trim_memory();
            self.install_active(0, doc, lines, page_starts);
            if std::env::var_os("CRE_LAYOUT_PROFILE").is_some() {
                eprintln!(
                    "profile layout pass: {:.1}ms chunks={count}",
                    pass_started.elapsed().as_secs_f64() * 1000.0
                );
            }
            return Ok(());
        }
        for chunk_index in 1..count {
            if chunk_index == probe_index {
                continue;
            }
            // Lays the chunk out and releases its DOM; the page metadata is all
            // the page list needs.
            let layout = pass.layout_pages(chunk_index)?;
            self.page_table.install(chunk_index, layout);
        }
        let (doc, lines, page_starts) = match opening.take() {
            Some(active) => active,
            None => {
                let (layout, doc, lines, page_starts) = pass.layout(0)?;
                self.page_table.install(0, layout);
                (doc, lines, page_starts)
            }
        };
        self.rebuild_view();
        trim_memory();
        self.install_active(0, doc, lines, page_starts);
        if std::env::var_os("CRE_LAYOUT_PROFILE").is_some() {
            eprintln!(
                "profile layout pass: {:.1}ms chunks={count}",
                pass_started.elapsed().as_secs_f64() * 1000.0
            );
        }
        Ok(())
    }
}

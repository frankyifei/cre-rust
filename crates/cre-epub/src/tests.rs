//! Unit tests for the crate-root book builder and fixtures.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

use crate::html::clean_css;
use crate::resources::ResourceCache;
use crate::toc::parse_viewport_content;
use crate::{
    EpubBook, FixedViewport, HtmlOptions, LazyResource, SpineLayout, parse_svg_viewport,
    parse_viewport, spine_layout,
};
use cre_book::fonts::{font_face_declarations, loadable_font_faces, strip_font_faces};
use cre_book::images::inline_svg_images_to_data_uris;
use cre_book::ruby::ruby_cell;
use std::sync::Mutex;

/// The key of the generated page-fit wrapper, whatever its number.
fn page_fit_key(book: &EpubBook) -> String {
    book.page_fit_images
        .borrow()
        .keys()
        .find(|key| key.starts_with("cre-page-fit-"))
        .cloned()
        .expect("a generated page-fit wrapper")
}

#[test]
fn a_font_face_reports_its_family_and_urls() {
    let css = "\
@font-face { src: url(fonts/00001.ttf); font-family: \"One\"; }
@font-face { font-family: Two; src: local(\"Songti\"), url( 'two.otf' ); }
@font-face { font-family: Local Only; src: local(\"STSong\"); }";
    let declarations = font_face_declarations(css);
    assert_eq!(declarations.len(), 3, "{declarations:?}");
    assert_eq!(declarations[0].family, "One");
    assert_eq!(declarations[0].urls, ["fonts/00001.ttf"]);
    assert_eq!(declarations[1].urls, ["two.otf"]);
    assert!(declarations[2].urls.is_empty(), "{declarations:?}");
}

#[test]
fn only_faces_with_a_loadable_source_are_reported() {
    // The shape a stripped AZW3 leaves behind: the rules survive, the font
    // records do not, so the URL is a placeholder that resolves to nothing.
    let css = "\
@font-face { font-family: \"zw\"; src: local(\"Songti\"), url(XXXXXXXXXXXXXXXX); }
@font-face { font-family: \"kt\"; src: url(mobi-image-5); }
@font-face { font-family: \"local-only\"; src: local(\"STSong\"); }";
    let families = loadable_font_faces(css, |url| url == "mobi-image-5");
    assert_eq!(families, ["kt"], "{families:?}");
    // With nothing available, nothing is offered.
    assert!(loadable_font_faces(css, |_| false).is_empty());
}

#[test]
fn font_faces_are_collected_once_per_family() {
    let css = "\
@font-face { src: url(fonts/00001.ttf); font-family: \"FZBeiWeiKaiShu-S19_GB18030\"; }
@font-face { src: local(\"STSong\"); font-family: 'Song'; }
@font-face { src: url(fonts/00002.ttf); font-family: STXingkai; }
@font-face { src: url(fonts/00003.ttf); font-family: \"Song\"; }";
    assert_eq!(
        super::font_faces_in(css),
        vec![
            "FZBeiWeiKaiShu-S19_GB18030".to_string(),
            "Song".to_string(),
            "STXingkai".to_string(),
        ]
    );
    // HTML without any rule is the common case and must stay free of work.
    assert!(super::font_faces_in("<p>plain</p>").is_empty());
}

#[test]
fn stripping_font_faces_leaves_the_rest_of_the_stylesheet() {
    let css = "\
@page { margin: 5pt; }
@font-face { src: url(fonts/00001.ttf); font-family: One; }
p { font-family: One, serif; }";
    let stripped = strip_font_faces(css);
    assert!(!stripped.contains("@font-face"), "{stripped}");
    assert!(stripped.contains("@page { margin: 5pt; }"), "{stripped}");
    assert!(stripped.contains("font-family: One, serif"), "{stripped}");
    // The `font-family` declaration is kept on purpose: a family that no
    // longer resolves falls back to the next one in the list.
    assert_eq!(stripped.matches("font-family").count(), 1, "{stripped}");
    // No rule, no copy.
    assert!(matches!(
        strip_font_faces("<p>plain</p>"),
        std::borrow::Cow::Borrowed(_)
    ));
    assert_eq!(
        strip_font_faces(css).as_ref(),
        stripped.as_ref(),
        "stripping must be idempotent"
    );
}

#[test]
fn inline_svg_images_resolve_any_resource_name() {
    // KF8 names its images `mobi-image-N`; the EPUB path passes
    // `cre://book/…` hrefs. Both have to reach the fetch closure, or
    // usvg drops the picture.
    let mut resources = std::collections::HashMap::new();
    resources.insert("mobi-image-2", b"\x89PNG\r\n\x1a\nrest".to_vec());
    resources.insert("images/one.jpg", b"\xff\xd8\xffrest".to_vec());
    let fetch = |key: &str| {
        resources
            .get(key)
            .map(|data| std::sync::Arc::new(data.clone()))
    };

    let html = r#"<svg viewBox="0 0 10 10"><image xlink:href="mobi-image-2" width="10" height="10"/></svg>"#;
    let out = inline_svg_images_to_data_uris(html, &fetch).expect("a KF8 image should inline");
    assert!(out.contains("data:image/png;base64,"), "{out}");

    let html = r#"<svg viewBox="0 0 10 10"><image href="cre://book/images/one.jpg"/></svg>"#;
    let out = inline_svg_images_to_data_uris(html, &fetch).expect("an EPUB image should inline");
    assert!(out.contains("data:image/jpeg;base64,"), "{out}");
}

#[test]
fn zhuyin_ruby_squeezes_the_note_onto_the_character() {
    let cell = ruby_cell("想<rt>ㄒㄧㄤˇ</rt>").unwrap();
    // Tone mark on its own row, flush right over the character.
    assert!(cell.contains("right:0;top:0"), "{cell}");
    assert!(cell.contains(">ˇ</span>"), "{cell}");
    // The three letters are centred over the base and squeezed to fit it.
    assert!(cell.contains("translateX(-50%)"), "{cell}");
    assert!(cell.contains("scaleX("), "{cell}");
    assert!(cell.contains("padding-top:0.82em"), "{cell}");
    // The base still sits in flow, so the cell keeps the character's width.
    assert!(cell.contains(">想</span>"), "{cell}");
}

#[test]
fn kana_ruby_is_squeezed_onto_its_characters() {
    // No tone mark: one note row, the note is still fitted to the base.
    let cell = ruby_cell("東京<rt>とうきょう</rt>").unwrap();
    assert!(cell.contains("scaleX("), "{cell}");
    assert!(cell.contains("padding-top:0.5em"), "{cell}");
    assert!(!cell.contains("right:0;top:0"), "{cell}");
    // The base comes first so the cell reports its baseline.
    let base_at = cell.find(">東京<").unwrap();
    let note_at = cell.find("position:absolute").unwrap();
    assert!(base_at < note_at, "{cell}");
}

#[test]
fn image_budget_splits_chunks() {
    // juliet.epub has a page-fit cover image; with a tiny image budget it
    // must be kept apart from the rest of the text.
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/koreader-test-data/juliet.epub");
    if !path.exists() {
        eprintln!("skipping: fixture missing");
        return;
    }
    let book = EpubBook::open(&path).unwrap();
    let options = HtmlOptions::default();
    let free = book
        .to_html_chunks_budgeted(&options, 8 * 1024 * 1024, None, usize::MAX)
        .unwrap();
    let capped = book
        .to_html_chunks_budgeted(&options, 8 * 1024 * 1024, Some(1024 * 1024), usize::MAX)
        .unwrap();
    assert!(
        capped.len() > free.len(),
        "image budget did not split: {} vs {} chunks",
        capped.len(),
        free.len()
    );
}

#[test]
fn resource_cache_is_byte_bounded() {
    let mut cache = ResourceCache::new(1000);
    for index in 0..10 {
        cache.insert(format!("k{index}"), Arc::new(vec![index as u8; 300]));
    }
    let (entries, bytes) = (cache.entry_count(), cache.bytes);
    assert!(bytes <= 1000, "cache holds {bytes} bytes");
    assert!(entries <= 4, "cache kept {entries} entries");
    // The most recently inserted entry survives, the oldest is evicted.
    assert!(cache.get("k9").is_some());
    assert!(cache.get("k0").is_none());
}

#[test]
fn generated_resources_survive_cache_pressure() {
    let provider = LazyResource {
        epub_path: None,
        cache: Arc::new(Mutex::new(ResourceCache::new(64))),
        pinned: Arc::new(Mutex::new(HashMap::new())),
        probe_cache: Arc::new(Mutex::new(HashMap::new())),
        zip_archive: Arc::new(Mutex::new(None)),
    };
    provider.put("cre-page-fit-1.svg", Arc::new(vec![7u8; 128]));
    for index in 0..10 {
        provider
            .cache
            .lock()
            .unwrap()
            .insert(format!("img{index}"), Arc::new(vec![index as u8; 32]));
    }
    assert_eq!(
        provider.get("cre-page-fit-1.svg").map(|value| value.len()),
        Some(128),
        "a generated resource must not be evicted by zip entries"
    );
}

fn juliet() -> EpubBook {
    EpubBook::open("../../fixtures/koreader-test-data/juliet.epub").unwrap()
}

#[test]
fn parses_juliet_metadata_and_spine() {
    let book = juliet();
    assert_eq!(book.title.as_deref(), Some("Romeo and Juliet"));
    assert!(book.spine.len() > 20);
    assert_eq!(book.spine[0].href, "OPS/cover.xml");
    let docs = book.spine_documents().unwrap();
    assert!(docs.iter().any(|doc| doc.body_html.contains("SAMPSON")));
}

#[test]
fn parses_juliet_ncx_toc() {
    let book = juliet();
    assert!(book.toc.len() > 20);
    assert_eq!(book.toc[0].title, "Title");
    assert_eq!(book.toc[0].href, "OPS/title.xml");
    assert_eq!(book.toc[0].depth, 1);
    assert!(
        book.toc
            .iter()
            .any(|item| item.depth > 1 && item.href.contains("#section_"))
    );
}

/// A page's layout is decided by the image's header, so the header has to
/// come out of the zip entry without inflating the picture: a zip entry is
/// one deflate stream, and reading it whole to learn "1000x1500" is what
/// made an illustrated book expensive to open.
#[test]
fn an_image_header_is_read_from_a_prefix() {
    let book = juliet();
    let provider = &book.resource_provider;
    // The largest image, so the prefix is a small part of it.
    let image = book
        .manifest
        .iter()
        .filter(|item| item.media_type.starts_with("image/"))
        .max_by_key(|item| provider.entry_size(&item.href).unwrap_or(0))
        .expect("juliet has an image");
    let whole = provider.get(&image.href).expect("image bytes");
    let size = cre_book::image_dimensions(&whole).expect("raster image");
    assert!(
        whole.len() > 512 * 1024,
        "this test needs a picture larger than the probe's largest prefix"
    );

    let header = provider.header(&image.href, 8 * 1024).expect("prefix");
    assert_eq!(header.len(), 8 * 1024, "the prefix stops at the limit");

    // The probe sizes the picture from a prefix like that one (`cre-book`
    // pins the exact step with a counting provider), and it must agree with
    // a full read.
    assert_eq!(
        cre_book::images::probe_image(provider, &image.href).and_then(|probe| probe.size),
        Some(size)
    );
}

#[test]
fn builds_combined_html_with_rewritten_resources() {
    let book = juliet();
    let html = book.to_html(&HtmlOptions::default()).unwrap();
    assert!(html.contains("cre://book/OPS/css/main.css"));
    assert!(html.contains("cre://book/OPS/images/logo-feedbooks-tiny.png"));
    assert!(html.contains("data-spine-index=\"1\""));
    assert!(html.contains("data-spine-href=\"OPS/cover.xml\""));
    assert!(html.contains("Romeo and Juliet"));
}

#[test]
fn parses_epub3_nav_toc_from_synthetic_epub() {
    let book = EpubBook::from_bytes(synthetic_epub3_nav()).unwrap();
    assert_eq!(book.toc.len(), 2);
    assert_eq!(book.toc[0].title, "Chapter One");
    assert_eq!(book.toc[0].href, "sec1.xhtml#sec1");
    assert_eq!(book.toc[0].depth, 1);
    assert_eq!(book.toc[1].title, "Nested");
    assert_eq!(book.toc[1].href, "sec1.xhtml#sub");
    assert_eq!(book.toc[1].depth, 2);
}

#[test]
fn parses_epub3_page_list_from_synthetic_epub() {
    let book = EpubBook::from_bytes(synthetic_epub3_page_list()).unwrap();
    assert_eq!(book.page_map_source, "page-list");
    assert_eq!(book.page_map.len(), 2);
    assert_eq!(book.page_map[0].label, "page 1");
    assert_eq!(book.page_map[0].href, "sec1.xhtml#p1");
    assert_eq!(book.page_map[1].label, "page 2");
    assert_eq!(book.page_map[1].href, "sec1.xhtml#p2");
}

#[test]
fn parses_ncx_page_map_from_synthetic_epub() {
    let book = EpubBook::from_bytes(synthetic_ncx_page_map_epub()).unwrap();
    assert_eq!(book.page_map_source, "ncx");
    assert_eq!(book.page_map.len(), 2);
    assert_eq!(book.page_map[0].label, "Page 1");
    assert_eq!(book.page_map[0].href, "sec1.xhtml#p1");
    assert_eq!(book.page_map[1].label, "Page 2");
    assert_eq!(book.page_map[1].href, "sec1.xhtml#p2");
}

#[test]
fn strips_cdata_and_comment_wrappers_from_inline_styles() {
    assert_eq!(
        clean_css("<![CDATA[\n   p { color: red; }\n]]>"),
        "p { color: red; }"
    );
    assert_eq!(clean_css("<!-- p { color: red; } -->"), "p { color: red; }");
    assert_eq!(clean_css("  \n p { a: b } \n "), "p { a: b }");
    assert_eq!(clean_css("<![CDATA[<!-- p { a: b } -->]]>"), "p { a: b }");
    assert_eq!(clean_css(""), "");
}

#[test]
fn combined_html_has_cdata_free_inline_styles() {
    let book = EpubBook::from_bytes(synthetic_cdata_styled_epub()).unwrap();
    let html = book.to_html(&HtmlOptions::default()).unwrap();
    // The style is scoped to its spine document (a chunk holds several
    // documents, and their styles must not leak into each other), so the
    // selector is prefixed; the declaration itself is unchanged.
    assert!(html.contains("p.cdata-marker"), "{html}");
    assert!(html.contains("color: #ff0000"), "{html}");
    assert!(!html.contains("<![CDATA["));
    assert!(!html.contains("]]>"));
}

#[test]
fn image_only_svg_blocks_become_plain_images() {
    let mut book = EpubBook::from_bytes(synthetic_inline_svg_epub()).unwrap();
    book.enable_inline_svg_normalization();

    // An image-only SVG is an image with a viewBox, not a drawing: it must
    // be rewritten to an <img> that points at the image itself, with no
    // generated wrapper carrying a base64 copy.
    assert!(book.resource("cre-inline-svg-1.svg").is_none());

    let html = book.to_html(&HtmlOptions::default()).unwrap();
    assert!(html.contains("cre://book/images/one.jpg"));
    assert!(html.contains("max-width:100%;height:auto"));
    assert!(!html.contains("data:image/jpeg;base64,"));
}

#[test]
fn ignores_complex_inline_svg_blocks() {
    let mut book = EpubBook::from_bytes(synthetic_complex_inline_svg_epub()).unwrap();
    book.enable_inline_svg_normalization();
    let html = book.to_html(&HtmlOptions::default()).unwrap();
    assert!(book.resource("cre-inline-svg-1.svg").is_none());
    assert!(html.contains("<svg"), "a drawing must stay an SVG: {html}");
}

#[test]
fn normalizes_full_page_height_images_to_page_fit_svg() {
    let mut book = EpubBook::from_bytes(synthetic_full_page_image_epub()).unwrap();
    book.enable_page_fit(600.0, 800.0, 40.0, 32.0);
    let html = book.to_html(&HtmlOptions::default()).unwrap();

    let generated_key = page_fit_key(&book);
    let generated_svg = String::from_utf8(book.resource(&generated_key).unwrap()).unwrap();
    assert!(generated_svg.contains("viewBox=\"0 0 520 736\""));
    assert!(
        !generated_svg.contains("data:image"),
        "the wrapper must not inline the picture: {generated_svg}"
    );
    let fit = book
        .page_fit_images
        .borrow()
        .get(&generated_key)
        .cloned()
        .expect("wrapper must map to the original image");
    assert!(fit.source.ends_with("images/one.jpg"), "{:?}", fit.source);
    // The fixture image has no readable header, so it falls back to
    // filling the page box; real pictures keep their aspect ratio.
    assert!(!fit.contain);
    assert_eq!((fit.width, fit.height), (520, 736));

    assert!(html.contains(&format!("cre://book/{generated_key}")));
    assert!(html.contains("style=\"max-width:100%;height:auto\""));
    assert!(!html.contains("height: 100%; max-width: 100%"));
}

#[test]
fn leaves_inline_images_without_full_height_style_unchanged() {
    let mut book = EpubBook::from_bytes(synthetic_normal_image_epub()).unwrap();
    book.enable_page_fit(600.0, 800.0, 40.0, 32.0);
    let _ = book.to_html(&HtmlOptions::default()).unwrap();
    assert!(book.page_fit_images.borrow().is_empty());
}

#[test]
fn pre_paginated_images_are_not_rescaled_by_the_reflow_cap() {
    // A pre-paginated page already carries its own viewport and the
    // renderer scales the whole page into the reader. Applying the reflow
    // full-page-image fit here would scale the image a second time (the
    // `15.epub` cover rendered as a small centered picture).
    let container = r#"<?xml version="1.0"?>
<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0">
  <rootfiles>
<rootfile full-path="pkg.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#;
    let opf = r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="id">urn:uuid:fixed-image-test</dc:identifier>
<dc:title>Fixed Image Test</dc:title>
<dc:language>en</dc:language>
  </metadata>
  <manifest>
<item id="s1" href="sec1.xhtml" media-type="application/xhtml+xml"/>
<item id="img" href="images/one.jpg" media-type="image/jpeg"/>
  </manifest>
  <spine>
<itemref idref="s1" properties="rendition:layout-pre-paginated"/>
  </spine>
</package>"#;
    let doc = r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
  <head>
<title>Fixed</title>
<meta name="viewport" content="width=600, height=800"/>
  </head>
  <body>
<img src="images/one.jpg" alt="Cover" style="height: 100%; max-width: 100%;" />
  </body>
</html>"#;
    let mut book = EpubBook::from_bytes(synthetic_epub_fixture(
        container,
        opf,
        doc,
        &jpg_fixture_bytes(),
    ))
    .unwrap();
    book.enable_page_fit(600.0, 800.0, 40.0, 32.0);
    let chunks = book
        .to_html_chunks(&HtmlOptions::default(), 1_000_000)
        .unwrap();
    assert!(book.page_fit_images.borrow().is_empty());
    assert_eq!(chunks.len(), 1);
    assert!(chunks[0].contains("data-cre-fixed-layout=\"600x800\""));
}

#[test]
fn fixed_layout_spine_item_gets_its_own_viewport_marker() {
    let container = r#"<?xml version="1.0"?>
<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0">
  <rootfiles>
<rootfile full-path="pkg.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#;
    let opf = r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="id">urn:uuid:fixed-layout-test</dc:identifier>
<dc:title>Fixed Layout Test</dc:title>
<dc:language>en</dc:language>
  </metadata>
  <manifest>
<item id="s1" href="sec1.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine>
<itemref idref="s1" properties="rendition:layout-pre-paginated"/>
  </spine>
</package>"#;
    let doc = r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
  <head>
<title>Fixed</title>
<meta name="viewport" content="width=900, height=600"/>
  </head>
  <body><p>Fixed page.</p></body>
</html>"#;
    let book = EpubBook::from_bytes(synthetic_epub_fixture(
        container,
        opf,
        doc,
        &jpg_fixture_bytes(),
    ))
    .unwrap();
    let docs = book.spine_documents().unwrap();
    assert_eq!(docs[0].layout, SpineLayout::PrePaginated);
    assert_eq!(docs[0].viewport, Some(FixedViewport::Size(900.0, 600.0)));
    let chunks = book
        .to_html_chunks(&HtmlOptions::default(), 1_000_000)
        .unwrap();
    assert_eq!(chunks.len(), 1);
    assert!(chunks[0].contains("data-cre-fixed-layout=\"900x600\""));
}

#[test]
fn viewport_meta_uses_the_first_declaration_and_ignores_units() {
    assert_eq!(
        parse_viewport_content("width=900, height=600, width=1000, height=1000"),
        Some(FixedViewport::Size(900.0, 600.0))
    );
    assert_eq!(
        parse_viewport_content("width=1000px, height=600mm"),
        Some(FixedViewport::Size(1000.0, 600.0))
    );
    assert_eq!(
        parse_viewport_content("width=900, height=600, something, foo"),
        Some(FixedViewport::Size(900.0, 600.0))
    );
    assert_eq!(
        parse_viewport_content("width=device-width, height=device-height"),
        Some(FixedViewport::Device)
    );
    assert_eq!(parse_viewport_content("user-scalable=no"), None);
}

#[test]
fn only_the_first_viewport_meta_is_used() {
    let html = r#"<html><head>
        <meta name="viewport" content="width=1000, height=600"/>
        <meta name="viewport" content="width=500, height=300"/>
    </head><body></body></html>"#;
    assert_eq!(
        parse_viewport(html),
        Some(FixedViewport::Size(1000.0, 600.0))
    );
}

#[test]
fn svg_viewbox_is_the_fixed_layout_viewport() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1200 600"></svg>"#;
    assert_eq!(
        parse_svg_viewport(svg),
        Some(FixedViewport::Size(1200.0, 600.0))
    );
}

#[test]
fn first_spine_layout_override_wins() {
    assert_eq!(
        spine_layout(
            "rendition:layout-reflowable rendition:layout-pre-paginated",
            SpineLayout::PrePaginated
        ),
        SpineLayout::Reflowable
    );
    assert_eq!(
        spine_layout(
            "rendition:layout-pre-paginated rendition:layout-reflowable",
            SpineLayout::Reflowable
        ),
        SpineLayout::PrePaginated
    );
    assert_eq!(
        spine_layout("", SpineLayout::PrePaginated),
        SpineLayout::PrePaginated
    );
}

#[test]
fn svg_spine_item_uses_its_viewbox_as_the_fixed_viewport() {
    let container = r#"<?xml version="1.0"?>
<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0">
  <rootfiles>
<rootfile full-path="pkg.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#;
    let opf = r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="id">urn:uuid:svg-fxl-test</dc:identifier>
<dc:title>SVG Fixed Layout Test</dc:title>
<dc:language>en</dc:language>
<meta property="rendition:layout">pre-paginated</meta>
  </metadata>
  <manifest>
<item id="s1" href="page_001.xhtml" media-type="application/xhtml+xml"/>
<item id="s2" href="page_002.svg" media-type="image/svg+xml"/>
  </manifest>
  <spine>
<itemref idref="s1"/>
<itemref idref="s2"/>
  </spine>
</package>"#;
    let page = r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
  <head>
<title>Fixed</title>
<meta name="viewport" content="width=900, height=600"/>
  </head>
  <body><p>Fixed page.</p></body>
</html>"#;
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1200 600"><rect width="1200" height="600" fill="red"/></svg>"#;
    let mut buf = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buf);
        let options = zip::write::SimpleFileOptions::default();
        write_zip_bytes(&mut writer, options, "mimetype", b"application/epub+zip");
        write_zip_bytes(
            &mut writer,
            options,
            "META-INF/container.xml",
            container.as_bytes(),
        );
        write_zip_bytes(&mut writer, options, "pkg.opf", opf.as_bytes());
        write_zip_bytes(&mut writer, options, "page_001.xhtml", page.as_bytes());
        write_zip_bytes(&mut writer, options, "page_002.svg", svg.as_bytes());
        writer.finish().unwrap();
    }
    let book = EpubBook::from_bytes(buf.into_inner()).unwrap();
    let docs = book.spine_documents().unwrap();
    assert_eq!(docs.len(), 2);
    assert_eq!(docs[1].layout, SpineLayout::PrePaginated);
    assert_eq!(docs[1].viewport, Some(FixedViewport::Size(1200.0, 600.0)));
    let chunks = book
        .to_html_chunks(&HtmlOptions::default(), 1_000_000)
        .unwrap();
    assert_eq!(chunks.len(), 2);
    assert!(chunks[1].contains("data-cre-fixed-layout=\"1200x600\""));
    assert!(chunks[1].contains("width:100%;height:auto"));
}

#[test]
fn image_in_spine_does_not_abort_the_book() {
    let container = r#"<?xml version="1.0"?>
<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0">
  <rootfiles>
<rootfile full-path="pkg.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#;
    let opf = r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="id">urn:uuid:image-spine-test</dc:identifier>
<dc:title>Image Spine Test</dc:title>
<dc:language>en</dc:language>
  </metadata>
  <manifest>
<item id="s1" href="sec1.xhtml" media-type="application/xhtml+xml"/>
<item id="img" href="images/one.jpg" media-type="image/jpeg"/>
  </manifest>
  <spine>
<itemref idref="s1"/>
<itemref idref="img"/>
  </spine>
</package>"#;
    let doc = r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
  <head><title>Sec1</title></head>
  <body><p>Text before the image page.</p></body>
</html>"#;
    let book = EpubBook::from_bytes(synthetic_epub_fixture(
        container,
        opf,
        doc,
        &jpg_fixture_bytes(),
    ))
    .unwrap();
    let docs = book.spine_documents().unwrap();
    assert_eq!(docs.len(), 2, "the image spine item must remain a page");
    assert!(
        docs[1].body_html.contains("cre-image-spine"),
        "image spine item was not converted to an image page: {}",
        docs[1].body_html
    );
    let html = book.to_html(&HtmlOptions::default()).unwrap();
    assert!(html.contains("cre://book/images/one.jpg"));
}

/// A tall image is not only used as a cover: a chapter can hold one inline.
/// Such an image must be capped to the page too, or it overflows the page
/// and paints over the following text. Its own style (borders, margins)
/// must survive when the fit properties are appended.
#[test]
fn caps_a_tall_inline_image_and_keeps_its_style() {
    let mut book = EpubBook::from_bytes(synthetic_tall_image_with_text_epub()).unwrap();
    book.enable_page_fit(600.0, 800.0, 40.0, 32.0);
    let html = book.to_html(&HtmlOptions::default()).unwrap();
    assert!(html.contains("cre://book/images/one.jpg"));
    assert!(html.contains("max-height:736px"));
    assert!(
        html.contains("border: 1px solid red;max-width:100%;max-height:736px"),
        "the original inline style was lost: {html}"
    );
    assert!(!html.contains("height: 100%"));
}

/// The inline-SVG rewrite turns a lone full-page SVG image into
/// `<img src="cre://book/...">`. The full-page pass must accept that
/// scheme too, or a tall cover stays unclipped, gets its own page, and
/// leaves the preceding page blank (14.epub/15.epub at a 1080x1440 view).
#[test]
fn fits_a_full_page_image_with_an_epub_url_source() {
    let mut book = EpubBook::from_bytes(synthetic_epub_url_image_epub()).unwrap();
    book.enable_page_fit(600.0, 800.0, 40.0, 32.0);
    let html = book.to_html(&HtmlOptions::default()).unwrap();
    let generated_key = page_fit_key(&book);
    // An image-only page is scaled to the page through a generated SVG.
    assert!(book.resource(&generated_key).is_some());
    assert!(html.contains(&format!("cre://book/{generated_key}")));
    assert!(!html.contains("height: 100%"));
}

#[test]
fn parses_extended_metadata() {
    let book = EpubBook::from_bytes(synthetic_metadata_epub()).unwrap();
    assert_eq!(book.title.as_deref(), Some("Metadata Test"));
    assert_eq!(book.creator.as_deref(), Some("Test Author"));
    assert_eq!(book.language.as_deref(), Some("zh"));
    assert_eq!(book.series.as_deref(), Some("Test Series"));
    assert_eq!(book.description.as_deref(), Some("Description text"));
    assert_eq!(book.keywords.as_deref(), Some("alpha, beta"));
    assert_eq!(
        book.identifiers.as_deref(),
        Some("urn:uuid:metadata-test, urn:isbn:123")
    );
}

fn synthetic_full_page_image_epub() -> Vec<u8> {
    let container = r#"<?xml version="1.0"?>
<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0">
  <rootfiles>
<rootfile full-path="pkg.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#;
    let opf = r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="id">urn:uuid:page-image-test</dc:identifier>
<dc:title>Page Image Test</dc:title>
<dc:language>en</dc:language>
  </metadata>
  <manifest>
<item id="s1" href="sec1.xhtml" media-type="application/xhtml+xml"/>
<item id="img" href="images/one.jpg" media-type="image/jpeg"/>
  </manifest>
  <spine>
<itemref idref="s1"/>
  </spine>
</package>"#;
    let doc = r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
  <head><title>Sec1</title></head>
  <body>
<div style="text-align: center; page-break-after: always;">
  <img src="images/one.jpg" alt="Cover" style="height: 100%; max-width: 100%;" />
</div>
  </body>
</html>"#;
    synthetic_epub_fixture(container, opf, doc, &jpg_fixture_bytes())
}

fn synthetic_normal_image_epub() -> Vec<u8> {
    let container = r#"<?xml version="1.0"?>
<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0">
  <rootfiles>
<rootfile full-path="pkg.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#;
    let opf = r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="id">urn:uuid:normal-image-test</dc:identifier>
<dc:title>Normal Image Test</dc:title>
<dc:language>en</dc:language>
  </metadata>
  <manifest>
<item id="s1" href="sec1.xhtml" media-type="application/xhtml+xml"/>
<item id="img" href="images/one.jpg" media-type="image/jpeg"/>
  </manifest>
  <spine>
<itemref idref="s1"/>
  </spine>
</package>"#;
    let doc = r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
  <head><title>Sec1</title></head>
  <body>
<p>An inline picture in a page of text.</p>
<img src="images/one.jpg" alt="Inline" style="max-width: 100%; height: auto;" />
<p>And the text continues after it.</p>
  </body>
</html>"#;
    synthetic_epub_fixture(container, opf, doc, &jpg_fixture_bytes())
}

fn synthetic_tall_image_with_text_epub() -> Vec<u8> {
    let container = r#"<?xml version="1.0"?>
<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0">
  <rootfiles>
<rootfile full-path="pkg.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#;
    let opf = r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="id">urn:uuid:tall-inline-image-test</dc:identifier>
<dc:title>Tall Inline Image Test</dc:title>
<dc:language>en</dc:language>
  </metadata>
  <manifest>
<item id="s1" href="sec1.xhtml" media-type="application/xhtml+xml"/>
<item id="img" href="images/one.jpg" media-type="image/jpeg"/>
  </manifest>
  <spine>
<itemref idref="s1"/>
  </spine>
</package>"#;
    let doc = r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
  <head><title>Sec1</title></head>
  <body>
<p>Text before the picture.</p>
<img src="images/one.jpg" alt="Tall" style="border: 1px solid red;" />
  </body>
</html>"#;
    synthetic_epub_fixture(container, opf, doc, &tall_png_bytes(100, 1000))
}

fn synthetic_epub_url_image_epub() -> Vec<u8> {
    let container = r#"<?xml version="1.0"?>
<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0">
  <rootfiles>
<rootfile full-path="pkg.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#;
    let opf = r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="id">urn:uuid:epub-url-image-test</dc:identifier>
<dc:title>EPUB URL Image Test</dc:title>
<dc:language>en</dc:language>
  </metadata>
  <manifest>
<item id="s1" href="sec1.xhtml" media-type="application/xhtml+xml"/>
<item id="img" href="images/one.jpg" media-type="image/jpeg"/>
  </manifest>
  <spine>
<itemref idref="s1"/>
  </spine>
</package>"#;
    let doc = r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
  <head><title>Cover</title></head>
  <body>
<img src="cre://book/images/one.jpg" alt="Cover" style="max-width:100%;height:auto" />
  </body>
</html>"#;
    synthetic_epub_fixture(container, opf, doc, &tall_png_bytes(100, 1000))
}

/// PNG header with the given dimensions; enough for `image_dimensions`.
fn tall_png_bytes(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.extend_from_slice(&13u32.to_be_bytes());
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0, 0]);
    bytes
}

fn synthetic_metadata_epub() -> Vec<u8> {
    let container = r#"<?xml version="1.0"?>
<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0">
  <rootfiles>
<rootfile full-path="pkg.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#;
    let opf = r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="uid">urn:uuid:metadata-test</dc:identifier>
<dc:title>Metadata Test</dc:title>
<dc:creator>Test Author</dc:creator>
<dc:language>zh</dc:language>
<dc:subject>alpha</dc:subject>
<dc:subject>beta</dc:subject>
<dc:identifier>urn:isbn:123</dc:identifier>
<dc:description>Description text</dc:description>
<meta name="calibre:series" content="Test Series"/>
  </metadata>
  <manifest>
<item id="s1" href="sec1.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine>
<itemref idref="s1"/>
  </spine>
</package>"#;
    let doc = r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
  <head><title>Sec1</title></head>
  <body><p>metadata test</p></body>
</html>"#;
    synthetic_epub_fixture(container, opf, doc, b"")
}

fn synthetic_cdata_styled_epub() -> Vec<u8> {
    let mut buf = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buf);
        let options = zip::write::SimpleFileOptions::default();

        write_zip_file(&mut writer, options, "mimetype", "application/epub+zip");
        write_zip_file(
            &mut writer,
            options,
            "META-INF/container.xml",
            r#"<?xml version="1.0"?>
<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0">
  <rootfiles>
<rootfile full-path="pkg.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#,
        );
        write_zip_file(
            &mut writer,
            options,
            "pkg.opf",
            r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="id">urn:uuid:cdata-test</dc:identifier>
<dc:title>CDATA Test</dc:title>
<dc:language>en</dc:language>
  </metadata>
  <manifest>
<item id="s1" href="sec1.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine>
<itemref idref="s1"/>
  </spine>
</package>"#,
        );
        write_zip_file(
            &mut writer,
            options,
            "sec1.xhtml",
            r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
  <head>
<title>Sec1</title>
<style type="text/css"><![CDATA[
   p.cdata-marker { color: #ff0000; }
]]></style>
  </head>
  <body>
<p class="cdata-marker">styled paragraph</p>
  </body>
</html>"#,
        );

        writer.finish().unwrap();
    }
    buf.into_inner()
}

fn synthetic_epub3_nav() -> Vec<u8> {
    let mut buf = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buf);
        let options = zip::write::SimpleFileOptions::default();

        write_zip_file(&mut writer, options, "mimetype", "application/epub+zip");
        write_zip_file(
            &mut writer,
            options,
            "META-INF/container.xml",
            r#"<?xml version="1.0"?>
<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0">
  <rootfiles>
<rootfile full-path="pkg.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#,
        );
        write_zip_file(
            &mut writer,
            options,
            "pkg.opf",
            r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="id">urn:uuid:test</dc:identifier>
<dc:title>Nav Test</dc:title>
<dc:language>en</dc:language>
  </metadata>
  <manifest>
<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
<item id="s1" href="sec1.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine>
<itemref idref="s1"/>
  </spine>
</package>"#,
        );
        write_zip_file(
            &mut writer,
            options,
            "nav.xhtml",
            r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
  <head><title>Nav</title></head>
  <body>
<nav epub:type="toc">
  <ol>
    <li>
      <a href="sec1.xhtml#sec1">Chapter One</a>
      <ol>
        <li><a href="sec1.xhtml#sub">Nested</a></li>
      </ol>
    </li>
  </ol>
</nav>
  </body>
</html>"#,
        );
        write_zip_file(
            &mut writer,
            options,
            "sec1.xhtml",
            r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
  <head><title>Sec1</title></head>
  <body>
<h1 id="sec1">Chapter One</h1>
<h2 id="sub">Nested</h2>
  </body>
</html>"#,
        );

        writer.finish().unwrap();
    }
    buf.into_inner()
}

fn synthetic_epub3_page_list() -> Vec<u8> {
    let mut buf = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buf);
        let options = zip::write::SimpleFileOptions::default();

        write_zip_file(&mut writer, options, "mimetype", "application/epub+zip");
        write_zip_file(
            &mut writer,
            options,
            "META-INF/container.xml",
            r#"<?xml version="1.0"?>
<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0">
  <rootfiles>
<rootfile full-path="pkg.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#,
        );
        write_zip_file(
            &mut writer,
            options,
            "pkg.opf",
            r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="id">urn:uuid:page-list-test</dc:identifier>
<dc:title>Page List Test</dc:title>
<dc:language>en</dc:language>
  </metadata>
  <manifest>
<item id="pagelist" href="pagelist.xhtml" media-type="application/xhtml+xml" properties="page-list"/>
<item id="s1" href="sec1.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine>
<itemref idref="s1"/>
  </spine>
</package>"#,
        );
        write_zip_file(
            &mut writer,
            options,
            "pagelist.xhtml",
            r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
  <head><title>Page List</title></head>
  <body>
<nav epub:type="page-list">
  <ol>
    <li>
      <a href="sec1.xhtml#p1">page 1</a>
      <ol>
        <li><a href="sec1.xhtml#p2">page 2</a></li>
      </ol>
    </li>
  </ol>
</nav>
  </body>
</html>"#,
        );
        write_zip_file(
            &mut writer,
            options,
            "sec1.xhtml",
            r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
  <head><title>Sec1</title></head>
  <body>
<h1 id="p1">Page 1</h1>
<p id="p2">Page 2</p>
  </body>
</html>"#,
        );

        writer.finish().unwrap();
    }
    buf.into_inner()
}

fn synthetic_ncx_page_map_epub() -> Vec<u8> {
    let mut buf = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buf);
        let options = zip::write::SimpleFileOptions::default();

        write_zip_file(&mut writer, options, "mimetype", "application/epub+zip");
        write_zip_file(
            &mut writer,
            options,
            "META-INF/container.xml",
            r#"<?xml version="1.0"?>
<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0">
  <rootfiles>
<rootfile full-path="pkg.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#,
        );
        write_zip_file(
            &mut writer,
            options,
            "pkg.opf",
            r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="id">urn:uuid:ncx-page-map-test</dc:identifier>
<dc:title>NCX Page Map Test</dc:title>
<dc:language>en</dc:language>
  </metadata>
  <manifest>
<item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>
<item id="s1" href="sec1.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine toc="ncx">
<itemref idref="s1"/>
  </spine>
</package>"#,
        );
        write_zip_file(
            &mut writer,
            options,
            "toc.ncx",
            r#"<?xml version="1.0" encoding="UTF-8"?>
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1">
  <head>
<meta name="dtb:uid" content="urn:uuid:ncx-page-map-test"/>
  </head>
  <docTitle><text>NCX Page Map Test</text></docTitle>
  <pageMap>
<pageTarget playLevel="1">
  <navLabel><text>Page 1</text></navLabel>
  <content src="sec1.xhtml#p1"/>
</pageTarget>
<pageTarget playLevel="1">
  <navLabel><text>Page 2</text></navLabel>
  <content src="sec1.xhtml#p2"/>
</pageTarget>
  </pageMap>
</ncx>"#,
        );
        write_zip_file(
            &mut writer,
            options,
            "sec1.xhtml",
            r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
  <head><title>Sec1</title></head>
  <body>
<h1 id="p1">Page 1</h1>
<p id="p2">Page 2</p>
  </body>
</html>"#,
        );

        writer.finish().unwrap();
    }
    buf.into_inner()
}

fn synthetic_inline_svg_epub() -> Vec<u8> {
    let container = r#"<?xml version="1.0"?>
<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0">
  <rootfiles>
<rootfile full-path="pkg.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#;
    let opf = r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="id">urn:uuid:svg-test</dc:identifier>
<dc:title>Inline SVG Test</dc:title>
<dc:language>en</dc:language>
  </metadata>
  <manifest>
<item id="s1" href="sec1.xhtml" media-type="application/xhtml+xml"/>
<item id="img" href="images/one.jpg" media-type="image/jpeg"/>
  </manifest>
  <spine>
<itemref idref="s1"/>
  </spine>
</package>"#;
    let doc = r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:xlink="http://www.w3.org/1999/xlink">
  <head><title>Sec1</title></head>
  <body>
<svg width="100%" height="100%" viewBox="0 0 100 200">
  <image width="100" height="200" xlink:href="images/one.jpg" />
</svg>
  </body>
</html>"#;
    synthetic_epub_fixture(container, opf, doc, &jpg_fixture_bytes())
}

fn synthetic_complex_inline_svg_epub() -> Vec<u8> {
    let container = r#"<?xml version="1.0"?>
<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0">
  <rootfiles>
<rootfile full-path="pkg.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#;
    let opf = r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="id">urn:uuid:svg-complex-test</dc:identifier>
<dc:title>Complex Inline SVG Test</dc:title>
<dc:language>en</dc:language>
  </metadata>
  <manifest>
<item id="s1" href="sec1.xhtml" media-type="application/xhtml+xml"/>
<item id="img" href="images/one.jpg" media-type="image/jpeg"/>
  </manifest>
  <spine>
<itemref idref="s1"/>
  </spine>
</package>"#;
    let doc = r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:xlink="http://www.w3.org/1999/xlink">
  <head><title>Sec1</title></head>
  <body>
<svg width="100%" height="100%" viewBox="0 0 100 200">
  <rect width="100" height="200" fill="blue" />
  <image width="100" height="200" xlink:href="images/one.jpg" />
  <text x="10" y="50">caption</text>
</svg>
  </body>
</html>"#;
    synthetic_epub_fixture(container, opf, doc, &jpg_fixture_bytes())
}

fn synthetic_epub_fixture(container: &str, opf: &str, doc: &str, image_bytes: &[u8]) -> Vec<u8> {
    let mut buf = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buf);
        let options = zip::write::SimpleFileOptions::default();

        write_zip_bytes(&mut writer, options, "mimetype", b"application/epub+zip");
        write_zip_bytes(
            &mut writer,
            options,
            "META-INF/container.xml",
            container.as_bytes(),
        );
        write_zip_bytes(&mut writer, options, "pkg.opf", opf.as_bytes());
        write_zip_bytes(&mut writer, options, "sec1.xhtml", doc.as_bytes());
        write_zip_bytes(&mut writer, options, "images/one.jpg", image_bytes);

        writer.finish().unwrap();
    }
    buf.into_inner()
}

fn jpg_fixture_bytes() -> Vec<u8> {
    vec![0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0x4a, 0x46, 0x49, 0x46]
}

fn write_zip_file(
    writer: &mut zip::ZipWriter<&mut Cursor<Vec<u8>>>,
    options: zip::write::SimpleFileOptions,
    name: &str,
    contents: &str,
) {
    write_zip_bytes(writer, options, name, contents.as_bytes());
}

fn write_zip_bytes(
    writer: &mut zip::ZipWriter<&mut Cursor<Vec<u8>>>,
    options: zip::write::SimpleFileOptions,
    name: &str,
    contents: &[u8],
) {
    use std::io::Write;
    writer.start_file(name, options).unwrap();
    writer.write_all(contents).unwrap();
}

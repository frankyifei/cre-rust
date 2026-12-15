//! Every extension KOReader's `CreDocument:register()` hands to crengine.
//!
//! Formats whose reader already existed (or that are a cheap wrapper around
//! one) must open; the rest must be recognised as registered-but-stubbed,
//! never mistaken for an EPUB or an unreadable zip.

use std::io::Write;
use std::path::{Path, PathBuf};

use cre_lib::{Document, DocumentFormat, DocumentOptions};

fn options() -> DocumentOptions {
    DocumentOptions {
        width: 600,
        height: 800,
        layout_height: 100_000,
        page_margin: 32.0,
        font_size: 18.0,
        font_path: Some(
            Path::new("/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf").to_path_buf(),
        ),
        fallback_font_paths: Vec::new(),
        font_family: None,
        stylesheet: None,
        embedded_styles_enabled: true,
        viewport_scale: 1.0,
    }
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/koreader-test-data")
        .join(name)
}

fn test_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join("cre-registered-formats")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create test dir");
    dir
}

fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
    let file = std::fs::File::create(path).expect("create zip");
    let mut zip = zip::ZipWriter::new(file);
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, bytes) in entries {
        zip.start_file(*name, stored).expect("start zip entry");
        zip.write_all(bytes).expect("write zip entry");
    }
    zip.finish().expect("finish zip");
}

fn page_text(path: &Path) -> String {
    let doc = Document::with_options(path, &options()).expect("open document");
    (1..=doc.page_count().min(2))
        .filter_map(|page| doc.page_text(page).ok())
        .collect::<Vec<_>>()
        .join("\n")
}

fn assert_missing_font() {
    let font = Path::new("/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf");
    assert!(font.exists(), "missing test font {}", font.display());
}

#[test]
fn log_file_opens_as_plain_text() {
    assert_missing_font();
    let dir = test_dir("log");
    let path = dir.join("run.log");
    std::fs::write(&path, "LOG-MARK line one\n\nsecond paragraph").unwrap();
    let doc = Document::with_options(&path, &options()).unwrap();
    assert_eq!(doc.metadata().format, DocumentFormat::Txt);
    assert_eq!(doc.metadata().title.as_deref(), Some("run"));
    assert!(doc.page_text(1).unwrap().contains("LOG-MARK"));
}

#[test]
fn epub3_extension_opens_as_epub() {
    assert_missing_font();
    let dir = test_dir("epub3");
    let path = dir.join("juliet.epub3");
    std::fs::copy(fixture("juliet.epub"), &path).unwrap();
    let doc = Document::with_options(&path, &options()).unwrap();
    assert_eq!(doc.metadata().format, DocumentFormat::Epub);
    assert!(doc.page_count() > 1);
}

fn tcr_bytes(text: &str) -> Vec<u8> {
    // A valid one-code dictionary: code 0 empty, every other code takes one
    // byte of `text`, and the packed stream indexes the original bytes.
    let mut bytes = b"!!8-Bit!!".to_vec();
    bytes.push(0);
    for value in 1u8..=255 {
        bytes.push(1);
        bytes.push(value);
    }
    bytes.extend_from_slice(text.as_bytes());
    bytes
}

#[test]
fn tcr_file_decodes_to_text() {
    assert_missing_font();
    let dir = test_dir("tcr");
    let path = dir.join("compressed.tcr");
    std::fs::write(&path, tcr_bytes("TCR-MARK first line\n\nsecond paragraph")).unwrap();
    let doc = Document::with_options(&path, &options()).unwrap();
    assert_eq!(doc.metadata().format, DocumentFormat::Txt);
    assert_eq!(doc.metadata().title.as_deref(), Some("compressed"));
    assert!(doc.page_text(1).unwrap().contains("TCR-MARK"));

    // crengine also decodes a TCR stream whose extension is `.txt`.
    let disguised = dir.join("disguised.txt");
    std::fs::write(&disguised, tcr_bytes("DISGUISED-TCR-MARK")).unwrap();
    assert!(page_text(&disguised).contains("DISGUISED-TCR-MARK"));
}

#[test]
fn zip_wrapped_text_formats_open() {
    assert_missing_font();
    let dir = test_dir("zip-text");

    let txt = dir.join("book.txt.zip");
    write_zip(&txt, &[("book.txt", b"ZIP-TXT-MARK body text")]);
    let doc = Document::with_options(&txt, &options()).unwrap();
    assert_eq!(doc.metadata().format, DocumentFormat::Txt);
    assert_eq!(doc.metadata().title.as_deref(), Some("book"));
    assert!(doc.page_text(1).unwrap().contains("ZIP-TXT-MARK"));

    let log = dir.join("diary.log.zip");
    write_zip(&log, &[("diary.log", b"ZIP-LOG-MARK body text")]);
    assert_eq!(
        Document::with_options(&log, &options())
            .unwrap()
            .metadata()
            .format,
        DocumentFormat::Txt
    );
    assert!(page_text(&log).contains("ZIP-LOG-MARK"));

    let md = dir.join("notes.md.zip");
    write_zip(&md, &[("notes.md", b"# ZIP-MD-MARK\n\nparagraph text")]);
    let doc = Document::with_options(&md, &options()).unwrap();
    assert_eq!(doc.metadata().format, DocumentFormat::Markdown);
    assert_eq!(doc.metadata().title.as_deref(), Some("notes"));
    assert!(page_text(&md).contains("ZIP-MD-MARK"));
}

#[test]
fn zip_wrapped_fb2_opens() {
    assert_missing_font();
    let dir = test_dir("zip-fb2");
    let fb2_bytes = std::fs::read(fixture("sample.fb2")).unwrap();
    let path = dir.join("sample.fb2.zip");
    write_zip(&path, &[("sample.fb2", &fb2_bytes)]);
    let doc = Document::with_options(&path, &options()).unwrap();
    assert_eq!(doc.metadata().format, DocumentFormat::Fb2);
    assert_eq!(doc.metadata().title.as_deref(), Some("FB2 Fixture"));
    assert!(!page_text(&path).trim().is_empty());
}

#[test]
fn htmlz_serves_html_and_its_images_from_the_zip() {
    assert_missing_font();
    let dir = test_dir("htmlz");
    let image = image::RgbImage::from_pixel(600, 400, image::Rgb([0, 0, 0]));
    let mut jpeg = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90);
    encoder
        .encode(image.as_raw(), 600, 400, image::ExtendedColorType::Rgb8)
        .unwrap();
    let html = br#"<!DOCTYPE html><html><head><meta charset="utf-8"><title>x</title></head>
<body><p>ZIP-HTML-MARK</p><img src="pic.jpg" alt=""/><p>ZIP-HTML-AFTER</p></body></html>"#;
    let path = dir.join("book.htmlz");
    write_zip(&path, &[("index.html", html), ("pic.jpg", &jpeg)]);

    let mut doc = Document::with_options(&path, &options()).unwrap();
    assert_eq!(doc.metadata().format, DocumentFormat::Html);
    assert_eq!(doc.metadata().title.as_deref(), Some("book"));
    let text = doc.page_text(1).unwrap();
    assert!(text.contains("ZIP-HTML-MARK"), "page text: {text:?}");
    // The 600x400 black picture is served from the archive and painted.
    let bitmap = doc.render_page(1).unwrap();
    let ink = bitmap.data.iter().filter(|value| **value < 128).count();
    assert!(ink > 20_000, "zip image should be painted, ink={ink}");

    // `html.zip` with the document in a subdirectory resolves relative
    // resources against that entry's directory.
    let nested = dir.join("nested.html.zip");
    write_zip(
        &nested,
        &[
            (
                "docs/page.html",
                b"<p>NESTED-HTML-MARK</p><img src=\"pic.jpg\"/>",
            ),
            ("docs/pic.jpg", &jpeg),
        ],
    );
    assert!(page_text(&nested).contains("NESTED-HTML-MARK"));
}

#[test]
fn standalone_svg_renders_as_a_page() {
    assert_missing_font();
    let dir = test_dir("svg");
    let path = dir.join("drawing.svg");
    std::fs::write(
        &path,
        r##"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" width="300" height="200" viewBox="0 0 300 200">
  <rect width="300" height="200" fill="#ff0000"/>
</svg>"##,
    )
    .unwrap();
    let mut doc = Document::with_options(&path, &options()).unwrap();
    assert_eq!(doc.metadata().format, DocumentFormat::Svg);
    assert_eq!(doc.metadata().title.as_deref(), Some("drawing"));
    assert!(doc.page_count() >= 1);
    let (bitmap, _, _) = doc.render_page_color_with_stats(1).unwrap();
    let red = bitmap
        .data
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| pixel[0] > 180 && pixel[1] < 100 && pixel[2] < 100)
        .count();
    assert!(
        red > 5_000,
        "expected the red SVG rect to paint, got {red} red pixels"
    );
}

#[test]
fn unimplemented_registered_formats_return_stub_errors() {
    assert_missing_font();
    let dir = test_dir("stubs");
    for extension in ["doc", "docx", "docm", "odt", "rtf", "rtf.zip", "chm"] {
        let path = dir.join(format!("book.{extension}"));
        std::fs::write(&path, b"not implemented yet").unwrap();
        let error = match Document::with_options(&path, &options()) {
            Ok(_) => panic!(".{extension} should be a registered stub"),
            Err(error) => error.to_string(),
        };
        assert!(
            error.contains("registered but not implemented yet"),
            ".{extension}: unexpected error: {error}"
        );
    }
}

#[test]
fn fb3_package_opens_and_renders() {
    assert_missing_font();
    let dir = test_dir("fb3");
    let path = dir.join("sample.fb3");

    let content_types = r#"<?xml version="1.0"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="png" ContentType="image/png"/>
  <Default Extension="jpg" ContentType="image/jpeg"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/fb3/description.xml" ContentType="application/fb3-description+xml"/>
  <Override PartName="/fb3/body.xml" ContentType="application/fb3-body+xml"/>
</Types>"#;
    let root_rels = r#"<?xml version="1.0"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://www.fictionbook.org/FictionBook3/relationships/Book" Target="fb3/description.xml"/>
</Relationships>"#;
    let description = r#"<?xml version="1.0" encoding="UTF-8"?>
<fb3-description xmlns="http://www.fictionbook.org/FictionBook3/description" id="b1" version="1.0">
  <title><main>FB3 Fixture</main></title>
  <fb3-relations><subject id="a1" link="author"><title><main>Jane Doe</main></title><first-name>Jane</first-name><last-name>Doe</last-name></subject></fb3-relations>
  <lang>en</lang>
  <annotation><p>An FB3 fixture.</p></annotation>
</fb3-description>"#;
    let description_rels = r#"<?xml version="1.0"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://www.fictionbook.org/FictionBook3/relationships/body" Target="body.xml"/>
</Relationships>"#;
    let body = r#"<?xml version="1.0" encoding="UTF-8"?>
<fb3-body xmlns="http://www.fictionbook.org/FictionBook3/body" id="h1">
  <section id="sec-1">
    <title><p>Chapter One</p></title>
    <p>FB3-MARK first paragraph.</p>
    <p>Second paragraph with <em>emphasis</em>.</p>
    <p><img src="img1"/></p>
  </section>
</fb3-body>"#;
    let body_rels = r#"<?xml version="1.0"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="img1" Type="http://www.fictionbook.org/FictionBook3/relationships/image" Target="img/pic.jpg"/>
</Relationships>"#;
    let image = image::RgbImage::from_pixel(600, 400, image::Rgb([0, 0, 0]));
    let mut jpeg = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90);
    encoder
        .encode(image.as_raw(), 600, 400, image::ExtendedColorType::Rgb8)
        .unwrap();

    write_zip(
        &path,
        &[
            ("[Content_Types].xml", content_types.as_bytes()),
            ("_rels/.rels", root_rels.as_bytes()),
            ("fb3/description.xml", description.as_bytes()),
            (
                "fb3/_rels/description.xml.rels",
                description_rels.as_bytes(),
            ),
            ("fb3/body.xml", body.as_bytes()),
            ("fb3/_rels/body.xml.rels", body_rels.as_bytes()),
            ("fb3/img/pic.jpg", jpeg.as_slice()),
        ],
    );

    let mut doc = Document::with_options(&path, &options()).expect("open fb3");
    assert_eq!(doc.metadata().format, DocumentFormat::Fb3);
    assert_eq!(doc.metadata().title.as_deref(), Some("FB3 Fixture"));
    assert_eq!(doc.metadata().creator.as_deref(), Some("Jane Doe"));
    let text = page_text(&path);
    assert!(text.contains("FB3-MARK"), "page text: {text}");
    assert!(text.contains("Second paragraph"), "page text: {text}");
    assert!(
        doc.toc().iter().any(|entry| entry.title == "Chapter One"),
        "toc: {:?}",
        doc.toc()
    );
    // The body picture is resolved through the body `.rels` and painted.
    let ink: usize = (1..=doc.page_count())
        .map(|page| {
            doc.render_page(page)
                .unwrap()
                .data
                .iter()
                .filter(|value| **value < 128)
                .count()
        })
        .sum();
    assert!(ink > 20_000, "fb3 image should be painted, ink={ink}");
}

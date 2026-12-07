//! Small style helpers the upper layers still need after the engine seam.
//!
//! The compatibility rewrites themselves moved to `cre_book::preprocess`
//! (Phase 7) so the engine adapter crate can share them; they are re-exported
//! here because the chunk pipeline and the stylesheet provider still call
//! them through the crate root.

pub(crate) use cre_book::fonts::normalize_family_name;
pub(crate) use cre_book::preprocess::*;

pub(crate) fn parse_fixed_layout(html: &str) -> Option<FixedLayout> {
    const MARKER: &str = "data-cre-fixed-layout=\"";
    let start = html.find(MARKER)? + MARKER.len();
    let end = html[start..].find('"')?;
    let value = &html[start..start + end];
    if value.eq_ignore_ascii_case("device") {
        return Some(FixedLayout::Device);
    }
    let (width, height) = value.split_once('x')?;
    let width = width.parse::<f32>().ok()?;
    let height = height.parse::<f32>().ok()?;
    (width > 0.0 && height > 0.0).then_some(FixedLayout::Pixel { width, height })
}

#[cfg(test)]
mod layout_plan_tests {
    use super::*;
    use cre_book::chunk::{LAYOUT_BYTES_PER_HTML_BYTE, MAX_CHUNK_BYTES, MIN_CHUNK_BYTES};

    use cre_book::chunk::plan_chunk_bytes;

    use crate::pagination::chunk::scan_spine_sections;

    #[test]
    fn parses_fixed_layout_chunk_marker() {
        let fixed = parse_fixed_layout(
            "<div class=\"cre-fxl-page\" data-cre-fixed-layout=\"900x600\">x</div>",
        )
        .unwrap();
        assert_eq!(
            fixed,
            FixedLayout::Pixel {
                width: 900.0,
                height: 600.0
            }
        );
        assert_eq!(
            parse_fixed_layout("<div data-cre-fixed-layout=\"device\">x</div>"),
            Some(FixedLayout::Device)
        );
        assert!(parse_fixed_layout("<div>reflow</div>").is_none());
    }

    #[test]
    fn device_fixed_layout_resolves_against_the_reader() {
        let fixed = FixedLayout::Device;
        assert_eq!(fixed.size(768.0, 1024.0), (768.0, 1024.0));
        let pixel = FixedLayout::Pixel {
            width: 900.0,
            height: 600.0,
        };
        assert_eq!(pixel.size(768.0, 1024.0), (900.0, 600.0));
    }

    #[test]
    fn strips_column_declarations_from_inline_and_block_styles() {
        let html = r#"<html><head><style>div { column-count: 3; color: red; }</style></head>
<body><div style="column-count: 3; color: blue; -webkit-column-width: 10px">x</div>
<p style='columns: 2'>y</p></body></html>"#;
        let stripped = strip_multi_column_styles(html);
        assert!(!stripped.contains("column-count"));
        assert!(!stripped.contains("column-width"));
        assert!(!stripped.contains("columns: 2"));
        assert!(stripped.contains("color: red"));
        assert!(stripped.contains("color: blue"));
        assert!(stripped.contains(">x<"));
        assert!(stripped.contains(">y<"));
    }

    const MB: usize = 1024 * 1024;

    #[test]
    fn small_book_fits_in_one_layout_on_a_kindle() {
        // PW2 with the framework stopped: ~80 MB free, a 250 kB novel.
        assert_eq!(plan_chunk_bytes(250 * 1024, Some(80 * MB)), usize::MAX);
    }

    #[test]
    fn spine_sections_are_read_from_the_markup() {
        // The EPUB generator: slot and real index plus the resource path.
        let epub = "<section class=\"calibre\" data-spine-index=\"7\" \
                    data-spine-real-index=\"3\" data-spine-id=\"id7\" \
                    data-spine-href=\"text/part0029.html\"><p>one</p></section>";
        let sections = scan_spine_sections(epub);
        assert_eq!(sections.len(), 1);
        // XPointers number fragments from `data-spine-index + 1`.
        assert_eq!(sections[0].slot, 8);
        assert_eq!(sections[0].real, 3);
        assert_eq!(sections[0].href.as_deref(), Some("text/part0029.html"));

        // MOBI/KF8 emit the slot only, and put other attributes after it.
        let mobi = "<section class=\"cre-spine\" data-spine-index=\"1\" id=\"cre-sec-1\">\
                    <p>x</p></section>";
        let sections = scan_spine_sections(mobi);
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].slot, 2);
        assert_eq!(sections[0].real, 2);
        assert_eq!(sections[0].href, None);

        // Several sections in one chunk, and no marker at all (FB2/TXT).
        let many = "<section class=\"cre-spine\" data-spine-index=\"1\"></section>\
                    <section class=\"cre-spine\" data-spine-index=\"2\"></section>";
        assert_eq!(scan_spine_sections(many).len(), 2);
        assert!(scan_spine_sections("<p>no sections</p>").is_empty());
    }

    #[test]
    fn large_book_is_split_to_fit_available_memory() {
        // 80 MB available: budget is min(available - 24 MB, available / 2)
        // = 40 MB of layout, i.e. 320 kB of HTML per layout (also the cap).
        let target = plan_chunk_bytes(4 * MB, Some(80 * MB));
        assert_eq!(target, MAX_CHUNK_BYTES);
        let chunks = (4 * MB).div_ceil(target);
        assert_eq!(chunks, 32, "4 MB should be split into 32 chunks at the cap");
        // Each planned layout stays well inside the budget: 128 kB * 128.
        assert!(target * LAYOUT_BYTES_PER_HTML_BYTE <= 40 * MB);
    }

    #[test]
    fn chunk_size_is_clamped_to_sane_bounds() {
        // Plenty of memory: never go above a megabyte per chunk.
        assert_eq!(plan_chunk_bytes(64 * MB, Some(512 * MB)), MAX_CHUNK_BYTES);
        // Almost nothing left: never go below a page-sized chunk.
        assert_eq!(plan_chunk_bytes(64 * MB, Some(MB)), MIN_CHUNK_BYTES);
    }

    #[test]
    fn unknown_memory_keeps_the_whole_book() {
        assert_eq!(plan_chunk_bytes(4 * MB, None), usize::MAX);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum FixedLayout {
    Pixel {
        width: f32,
        height: f32,
    },
    /// `width=device-width, height=device-height`: the initial containing block
    /// is the reader viewport, resolved when the chunk is laid out.
    Device,
}

impl FixedLayout {
    pub(crate) fn size(self, reader_width: f32, reader_height: f32) -> (f32, f32) {
        match self {
            FixedLayout::Pixel { width, height } => (width, height),
            FixedLayout::Device => (reader_width.max(1.0), reader_height.max(1.0)),
        }
    }
}

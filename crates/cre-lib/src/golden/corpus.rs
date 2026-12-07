//! The golden-master corpus and the settings matrix.
//!
//! Books that ship with the repository live under `tests/fixtures` or
//! `fixtures/koreader-test-data` (the second root can be pointed elsewhere with
//! `CRE_GOLDEN_CORPUS`, which is how a developer adds private books without
//! committing them). A book that is not present is skipped, so a checkout
//! without the private corpus still runs the public part of the golden master.
//!
//! Fonts are pinned the same way: `CRE_GOLDEN_FONT` (one face) and
//! `CRE_GOLDEN_FALLBACK_FONTS` (colon-separated) override the machine defaults,
//! and the design never reads system fonts (`system_fonts: false`).

use std::path::{Path, PathBuf};

use crate::DocumentOptions;

pub(crate) enum Root {
    /// `crates/cre-lib/tests/fixtures`, always in the repository.
    Fixtures,
    /// `fixtures/koreader-test-data`, or the `CRE_GOLDEN_CORPUS` directory.
    Corpus,
}

pub(crate) struct Book {
    pub(crate) id: &'static str,
    pub(crate) root: Root,
    pub(crate) file: &'static str,
    /// Text is stored as a digest instead of a snippet. Set for books that are
    /// not in the repository, so the golden file carries no excerpt of them.
    pub(crate) private: bool,
    /// Large enough to open lazily by default; the matrix adds a lazy-open run.
    pub(crate) large: bool,
}

const fn fixtures(id: &'static str, file: &'static str) -> Book {
    Book {
        id,
        root: Root::Fixtures,
        file,
        private: false,
        large: false,
    }
}

const fn corpus(id: &'static str, file: &'static str, private: bool, large: bool) -> Book {
    Book {
        id,
        root: Root::Corpus,
        file,
        private,
        large,
    }
}

pub(crate) const BOOKS: &[Book] = &[
    // Small engineering fixtures: one behaviour each (images, ruby, tables,
    // hidden text, links, MathML, ...).
    fixtures("fixture-cdata-image", "cdata-image.epub"),
    fixtures("fixture-cover-overflow", "cover-overflow.epub"),
    fixtures("fixture-float-dropcap", "float-dropcap.html"),
    fixtures("fixture-heading-inline", "heading-inline.html"),
    fixtures("fixture-heading-linked", "heading-linked.html"),
    fixtures("fixture-heading", "heading.html"),
    fixtures("fixture-hidden-text", "hidden-text.html"),
    fixtures("fixture-image-page-break", "image-page-break.epub"),
    fixtures("fixture-mathml", "mathml.html"),
    fixtures("fixture-multibyte-link", "multibyte-link.html"),
    fixtures("fixture-no-ruby", "no-ruby.html"),
    fixtures("fixture-pagebreak", "pagebreak.epub"),
    fixtures("fixture-picture-section", "picture-section.html"),
    fixtures("fixture-ruby", "ruby.html"),
    fixtures("fixture-sample", "sample.html"),
    fixtures("fixture-svg-image", "svg-image.epub"),
    fixtures("fixture-svg-pattern", "svg-pattern.epub"),
    fixtures("fixture-table-compat", "table-compat.html"),
    fixtures("fixture-toc-title-margin", "toc-title-margin.epub"),
    // Public and synthetic books committed under fixtures/koreader-test-data.
    corpus("juliet", "juliet.epub", false, false),
    corpus("leaves", "leaves.epub", false, false),
    corpus("links", "links.epub", false, false),
    corpus("sample-fb2", "sample.fb2", false, false),
    corpus("sample-md", "sample.md", false, false),
    corpus("sample-txt", "sample.txt", false, false),
    // Private books, supplied through CRE_GOLDEN_CORPUS: CJK, vertical text,
    // SVG spine, MOBI, KF8, and large enough books to chunk and open lazily.
    corpus("sous-le-vent", "sous-le-vent.epub", true, false),
    corpus(
        "cjk-journey-west",
        "\u{897f}\u{6e38}\u{8bb0}.epub",
        true,
        true,
    ),
    corpus("svg-in-spine", "svg-in-spine.epub", true, false),
    corpus("mobi-can", "can.mobi", true, false),
    corpus("kf8-yuan", "yuan.azw", true, false),
    corpus("large-three", "3.epub", true, true),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Setting {
    Default,
    Font24,
    Margin40,
    NoEmbeddedStyles,
    SmallChunks,
    Lazy,
}

impl Setting {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Setting::Default => "default",
            Setting::Font24 => "font24",
            Setting::Margin40 => "margin40",
            Setting::NoEmbeddedStyles => "no-embedded-styles",
            Setting::SmallChunks => "small-chunks",
            Setting::Lazy => "lazy",
        }
    }

    /// Memory figure the open should pretend to see, for the small-chunk run.
    pub(crate) fn available_mb(self) -> Option<u32> {
        match self {
            Setting::SmallChunks => Some(64),
            _ => None,
        }
    }

    fn apply(self, options: &mut DocumentOptions) {
        match self {
            Setting::Font24 => options.font_size = 24.0,
            Setting::Margin40 => options.page_margin = 40.0,
            Setting::NoEmbeddedStyles => options.embedded_styles_enabled = false,
            Setting::Default | Setting::SmallChunks | Setting::Lazy => {}
        }
    }
}

pub(crate) fn settings_for(book: &Book) -> Vec<Setting> {
    let mut settings = vec![
        Setting::Default,
        Setting::Font24,
        Setting::Margin40,
        Setting::NoEmbeddedStyles,
        Setting::SmallChunks,
    ];
    if book.large {
        settings.push(Setting::Lazy);
    }
    settings
}

pub(crate) fn options(setting: Setting) -> DocumentOptions {
    let mut options = DocumentOptions {
        font_path: Some(font_path()),
        fallback_font_paths: fallback_fonts(),
        ..DocumentOptions::default()
    };
    setting.apply(&mut options);
    options
}

fn font_path() -> PathBuf {
    std::env::var_os("CRE_GOLDEN_FONT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf"))
}

fn fallback_fonts() -> Vec<PathBuf> {
    if let Some(list) = std::env::var_os("CRE_GOLDEN_FALLBACK_FONTS") {
        return list
            .to_string_lossy()
            .split(':')
            .filter(|entry| !entry.is_empty())
            .map(PathBuf::from)
            .collect();
    }
    [
        "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
        "/usr/share/fonts/truetype/cjk/NotoSansSC-VF.ttf",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    ]
    .iter()
    .map(PathBuf::from)
    .filter(|path| path.exists())
    .collect()
}

pub(crate) fn corpus_root() -> PathBuf {
    std::env::var_os("CRE_GOLDEN_CORPUS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/koreader-test-data")
        })
}

pub(crate) fn book_path(book: &Book) -> Option<PathBuf> {
    let path = match book.root {
        Root::Fixtures => Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(book.file),
        Root::Corpus => corpus_root().join(book.file),
    };
    path.exists().then_some(path)
}

//! Markdown → generated HTML for the reader's shared HTML pipeline.
//!
//! Like `cre-text`, this crate owns only the container: comrak parses the
//! Markdown into HTML, and `cre-lib` chunks, compresses and lays it out.
//! The crate never depends on `cre-lib`.

use anyhow::{Context, Result};
use comrak::nodes::NodeValue;
use comrak::{Arena, Options, parse_document};
use cre_book::html::escape_html;
use std::path::Path;

/// A parsed Markdown document. The source text is dropped after conversion;
/// generated HTML is what `cre-lib` keeps (as compressed chunks).
pub struct MarkdownBook {
    pub title: Option<String>,
    pub markdown: String,
}

#[derive(Debug, Clone)]
pub struct MarkdownTocItem {
    pub title: String,
    pub href: String,
    pub depth: u32,
}

pub struct MarkdownHtmlOptions {
    pub language: String,
}

impl Default for MarkdownHtmlOptions {
    fn default() -> Self {
        Self {
            language: "und".to_string(),
        }
    }
}

impl MarkdownBook {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let bytes = std::fs::read(path.as_ref()).context("read markdown")?;
        let title = path
            .as_ref()
            .file_stem()
            .and_then(|stem| stem.to_str())
            .map(str::to_string);
        Ok(Self::from_bytes(&bytes, title))
    }

    pub fn from_bytes(bytes: &[u8], title: Option<String>) -> Self {
        let text = String::from_utf8_lossy(bytes);
        // A UTF-8 BOM is data, not a heading marker.
        let markdown = text.strip_prefix('\u{feff}').unwrap_or(&text).to_string();
        Self { title, markdown }
    }

    /// `<head>` up to and including `<body>`; pair with a body and
    /// `"</body></html>"`, or use [`Self::to_html`] for the whole document.
    pub fn html_head(&self, opts: &MarkdownHtmlOptions) -> String {
        let css = "/* cre-render-base */\n\
                   html, body { margin: 0; padding: 0; }\n\
                   body { font-family: serif; font-size: __CRE_FONT_SIZE_PX__px; line-height: 1.4; \
                   padding: __CRE_PAGE_MARGIN_PX__px; background: white; color: black; }\n\
                   img { max-width: 100%; height: auto; }\n\
                   h1,h2,h3,h4,h5,h6 { font-family: sans-serif; }\n\
                   a.anchor { display: none; }\n\
                   pre { white-space: pre-wrap; }\n\
                   table { border-collapse: collapse; }\n\
                   td, th { border: 1px solid #888; padding: 0.2em 0.4em; }\n\
                   blockquote { border-left: 3px solid #888; padding-left: 1em; margin: 1em 0; }\n\
                   code { font-family: monospace; }";
        format!(
            "<!DOCTYPE html><html lang=\"{}\"><head><meta charset=\"utf-8\"><title>{}</title><style>{css}</style></head><body>",
            escape_html(&opts.language),
            escape_html(self.title.as_deref().unwrap_or("")),
        )
    }

    /// Complete HTML document with headings carrying ids for in-document links.
    pub fn to_html(&self, opts: &MarkdownHtmlOptions) -> String {
        let (body, _toc) = self.to_body_html_with_toc(opts);
        format!("{}{body}</body></html>", self.html_head(opts))
    }

    /// Parses once and returns both the body HTML and the heading TOC.
    ///
    /// The heading ids come from comrak's `header_id_prefix`; we mirror its
    /// slugger so the TOC links point at exactly the ids in the HTML.
    pub fn to_body_html_with_toc(
        &self,
        _opts: &MarkdownHtmlOptions,
    ) -> (String, Vec<MarkdownTocItem>) {
        let options = md_options();
        let arena = Arena::new();
        let root = parse_document(&arena, &self.markdown, &options);
        let mut html = String::with_capacity(self.markdown.len() * 3 / 2);
        comrak::format_html(root, &options, &mut html).expect("format_html writes to a String");

        let mut toc = Vec::new();
        let mut anchorizer = comrak::Anchorizer::new();
        for node in root.descendants() {
            if let NodeValue::Heading(heading) = &node.data().value {
                let title = node.collect_text();
                // comrak reserves footnote and explicit ids before writing
                // anchors; headings here have no explicit ids because the
                // `attributes` feature is off, so the plain slugger matches.
                let id = anchorizer.anchorize(&title);
                toc.push(MarkdownTocItem {
                    title,
                    href: format!("#{id}"),
                    depth: heading.level as u32,
                });
            }
        }
        (html, toc)
    }
}

fn md_options() -> Options<'static> {
    let mut options = Options::default();
    let ext = &mut options.extension;
    // GFM and extensions a reader is likely to meet in real Markdown files.
    ext.strikethrough = true;
    ext.table = true;
    ext.autolink = true;
    ext.tasklist = true;
    ext.footnotes = true;
    ext.cjk_friendly_emphasis = true;
    ext.description_lists = true;
    ext.multiline_block_quotes = true;
    ext.alerts = true;
    ext.math_dollars = true;
    ext.math_dollars_block = true;
    ext.math_latex = true;
    ext.math_code = true;
    ext.underline = true;
    ext.subscript = true;
    ext.superscript = true;
    ext.spoiler = true;
    ext.highlight = true;
    ext.insert = true;
    ext.wikilinks_title_after_pipe = true;
    ext.wikilinks_title_before_pipe = false; // ambiguous with the "after" form
    ext.header_id_prefix = Some(String::new());
    // Parse/render settings that suit reading rather than HTML publishing.
    options.parse.smart = true;
    options.parse.relaxed_tasklist_matching = true;
    options.parse.tasklist_in_table = true;
    options.parse.relaxed_autolinks = true;
    options.render.tasklist_classes = true;
    options.render.r#unsafe = true; // local books may embed raw HTML
    options
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_gfm_and_heading_anchors() {
        let book = MarkdownBook::from_bytes(
            b"# Title\n\nA **bold** word and a [link](x.html).\n\n| a | b |\n|---|---|\n| c | d |\n",
            None,
        );
        let (html, toc) = book.to_body_html_with_toc(&MarkdownHtmlOptions::default());
        assert!(html.contains("<h1 id=\"title\">"));
        assert!(html.contains("<strong>bold</strong>"));
        assert!(html.contains("<table>"));
        assert_eq!(toc.len(), 1);
        assert_eq!(toc[0].title, "Title");
        assert_eq!(toc[0].href, "#title");
        assert_eq!(toc[0].depth, 1);
    }

    #[test]
    fn cjk_emphasis_and_raw_html_are_preserved() {
        let book = MarkdownBook::from_bytes(
            "**中文粗体**后续\n\n<aside class=\"note\">raw HTML</aside>\n".as_bytes(),
            None,
        );
        let (html, _) = book.to_body_html_with_toc(&MarkdownHtmlOptions::default());
        assert!(html.contains("<strong>中文粗体</strong>后续"));
        assert!(html.contains("<aside class=\"note\">raw HTML</aside>"));
    }

    #[test]
    fn duplicate_headings_get_distinct_anchors() {
        let book = MarkdownBook::from_bytes(b"# Same\n\n# Same\n", None);
        let (html, toc) = book.to_body_html_with_toc(&MarkdownHtmlOptions::default());
        assert!(html.contains("id=\"same\""));
        assert!(html.contains("id=\"same-1\""));
        assert_eq!(toc[0].href, "#same");
        assert_eq!(toc[1].href, "#same-1");
    }

    #[test]
    fn head_uses_layout_tokens() {
        let book = MarkdownBook::from_bytes(b"# Hi\n", Some("Book".to_string()));
        let head = book.html_head(&MarkdownHtmlOptions::default());
        assert!(head.contains(cre_book::css::FONT_SIZE));
        assert!(head.contains(cre_book::css::PAGE_MARGIN));
        assert!(head.contains("<title>Book</title>"));
    }
    #[test]
    fn renders_reader_extensions() {
        let book = MarkdownBook::from_bytes(
            "Term\n: Definition\n\n> [!note]\n> Take care.\n\n$x^2$ and ==marked==\n\n- [x] done\n"
                .as_bytes(),
            None,
        );
        let (html, _) = book.to_body_html_with_toc(&MarkdownHtmlOptions::default());
        assert!(html.contains("<dl>"), "description lists");
        assert!(html.contains("markdown-alert-note"), "GFM alerts");
        assert!(html.contains("data-math-style=\"inline\""), "inline math");
        assert!(html.contains("<mark>marked</mark>"), "highlight");
        assert!(html.contains("task-list-item"), "task list classes");
    }
}

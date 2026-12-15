mod fb3;

pub use fb3::{Fb3Book, Fb3HtmlOptions, Fb3TocItem};

use anyhow::{Context, Result, bail};
use cre_book::html::{encode_path, escape_html, escape_text};
use std::collections::HashMap;
use std::path::Path;

pub struct Fb2Book {
    pub title: Option<String>,
    pub creator: Option<String>,
    pub publisher: Option<String>,
    pub language: Option<String>,
    pub isbn: Option<String>,
    pub description: Option<String>,
    pub binary: HashMap<String, Vec<u8>>,
    /// Binary key of the picture `<coverpage>` names, if the book has one.
    pub cover_image: Option<String>,
    /// Root `<stylesheet type="text/css">` blocks, applied ahead of the book.
    pub stylesheets: Vec<String>,
    pub fb2_xml: String,
}

impl Fb2Book {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let bytes = std::fs::read(path).context("read fb2")?;
        Self::from_bytes(&bytes)
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let xml = std::str::from_utf8(bytes).context("fb2 not utf8")?;
        Self::from_xml(xml)
    }

    pub fn from_xml(xml: &str) -> Result<Self> {
        let doc = roxmltree::Document::parse(xml).context("parse fb2 xml")?;
        let root = doc.root_element();
        if root.tag_name().name() != "FictionBook" {
            bail!(
                "not a FictionBook2 document (root element: {})",
                root.tag_name().name()
            );
        }

        let mut title = None;
        let mut creator = None;
        let mut publisher = None;
        let mut language = None;
        let mut isbn = None;
        let mut description = None;
        let mut binary = HashMap::new();
        let mut cover_image = None;
        let mut stylesheets = Vec::new();

        for sheet in root.children().filter(|n| n.has_tag_name("stylesheet")) {
            if sheet
                .attribute("type")
                .is_some_and(|kind| kind.eq_ignore_ascii_case("text/css"))
            {
                let css = sheet.text().unwrap_or("").trim();
                if !css.is_empty() {
                    stylesheets.push(css.to_string());
                }
            }
        }

        if let Some(desc) = root.children().find(|n| n.has_tag_name("description")) {
            if let Some(ti) = desc.children().find(|n| n.has_tag_name("title-info")) {
                title = text_of(&ti, "book-title");
                language = text_of(&ti, "lang");
                creator = author_of(&ti);
                publisher = text_of(&desc, "publisher");
                isbn = text_of(&desc, "isbn");
                // `<coverpage><image xlink:href="#cover.jpg"/></coverpage>`:
                // the href is a fragment into the `<binary>` table.
                cover_image = ti
                    .children()
                    .find(|n| n.has_tag_name("coverpage"))
                    .and_then(|cover| cover.descendants().find(|n| n.has_tag_name("image")))
                    .and_then(|image| attr_local(image, "href"))
                    .map(image_key)
                    .filter(|key| !key.is_empty());
            }
            if let Some(d) = desc.children().find(|n| n.has_tag_name("description")) {
                let html = body_node_to_html(d);
                if !html.trim().is_empty() {
                    description = Some(html);
                }
            }
        }

        for bin in root.children().filter(|n| n.has_tag_name("binary")) {
            // FictionBook 2 names the table entry `id`; some tools (and this
            // crate's original fixture) write `name`. Both name the same table.
            let name = bin
                .attribute("id")
                .or_else(|| bin.attribute("name"))
                .unwrap_or_default();
            let content_type = bin
                .attribute("content-type")
                .unwrap_or("application/octet-stream");
            if name.is_empty() {
                continue;
            }
            let b64 = bin
                .text()
                .unwrap_or_default()
                .replace(char::is_whitespace, "");
            if let Ok(data) = base64_decode(&b64) {
                let _ = content_type;
                binary.insert(name.to_string(), data);
            }
        }

        Ok(Self {
            title,
            creator,
            publisher,
            language,
            isbn,
            description,
            binary,
            cover_image,
            stylesheets,
            fb2_xml: xml.to_string(),
        })
    }

    pub fn to_html(&self, opts: &Fb2HtmlOptions) -> Result<String> {
        Ok(self.to_html_with_toc(opts)?.0)
    }

    pub fn to_html_with_toc(&self, opts: &Fb2HtmlOptions) -> Result<(String, Vec<Fb2TocItem>)> {
        let (body, toc) = self.to_body_html_with_toc(opts)?;
        let html = format!("{}{body}</body></html>", self.html_head(opts));
        Ok((html, toc))
    }

    /// The document prefix through the `<body>` open tag.
    ///
    /// [`Self::to_body_html_with_toc`] + this + `"</body></html>"` is exactly
    /// [`Self::to_html_with_toc`], which lets a caller build one chunk at a
    /// time instead of materializing the whole generated document.
    pub fn html_head(&self, opts: &Fb2HtmlOptions) -> String {
        let css = format!(
            "/* cre-render-base */\nbody {{ font-family: serif; font-size: {}px; line-height: {}; padding: {}px {}px; background: white; color: black; }}
img {{ max-width: 100%; height: auto; }}
h1,h2,h3,h4,h5,h6 {{ font-family: sans-serif; }}
blockquote {{ border-left: 3px solid #888; padding-left: 1em; margin: 1em 0; font-style: italic; }}
.cre-author {{ font-style: italic; text-align: right; }}
.cre-annotation {{ background: #f0f0f0; padding: 0.5em; margin-bottom: 1em; }}
.poem {{ font-style: normal; }}
.stanza {{ margin: 0.6em 0; }}
.cre-v {{ margin: 0; }}
table {{ border-collapse: collapse; }}
td, th {{ padding: 0.2em 0.4em; vertical-align: top; }}
th {{ font-weight: bold; }}",
            cre_book::css::FONT_SIZE, opts.line_height, opts.margin_y, opts.margin_x,
        );
        let book_css = self
            .stylesheets
            .iter()
            .map(|css| escape_style_end(css))
            .collect::<Vec<_>>()
            .join("\n");
        let book_style = if book_css.is_empty() {
            String::new()
        } else {
            format!("<style>{book_css}</style>")
        };
        let title_html = escape_html(self.title.as_deref().unwrap_or(""));
        format!(
            "<!DOCTYPE html><html lang=\"{}\"><head><meta charset=\"utf-8\"><title>{title_html}</title><style>{css}</style>{book_style}</head><body>",
            self.language.as_deref().unwrap_or("und"),
        )
    }

    pub fn to_body_html_with_toc(
        &self,
        _opts: &Fb2HtmlOptions,
    ) -> Result<(String, Vec<Fb2TocItem>)> {
        let doc = roxmltree::Document::parse(&self.fb2_xml)?;
        let root = doc.root_element();

        let mut body_html = String::new();
        let mut state = RenderState::new(&self.binary);

        if let Some(desc_html) = &self.description {
            body_html.push_str(&format!(
                "<div class=\"cre-annotation\">{desc_html}</div>\n"
            ));
        }

        for (index, body) in root
            .children()
            .filter(|n| n.has_tag_name("body"))
            .enumerate()
        {
            let name = body.attribute("name").unwrap_or("");
            let section_id = format!("fb2-body-{index}");
            // Notes and comments are reached through links, not by reading
            // front to back; they would only crowd the table of contents.
            let body_in_toc = !matches!(name, "notes" | "comments");
            state.begin_body(body_in_toc);
            if body_in_toc
                && let Some(title) = body
                    .children()
                    .find(|n| n.has_tag_name("title"))
                    .map(collapse_text)
                    .filter(|text| !text.is_empty())
            {
                state.push_toc(title, &section_id, 1);
            }
            body_html.push_str(&format!(
                "<section id=\"{section_id}\" class=\"cre-body\" data-name=\"{}\">\n",
                escape_html(name)
            ));
            body_html.push_str(&state.blocks_html(body, 0));
            body_html.push_str("</section>\n");
        }

        let toc = state.toc;
        let title_html = escape_html(self.title.as_deref().unwrap_or(""));
        let meta_html = if let Some(ref author) = self.creator {
            format!(
                "<h1 class=\"cre-title\">{title_html}</h1><p class=\"cre-author\">{}</p>",
                escape_html(author)
            )
        } else {
            format!("<h1 class=\"cre-title\">{title_html}</h1>")
        };

        Ok((format!("{meta_html}{body_html}"), toc))
    }
}

#[derive(Debug, Clone)]
pub struct Fb2TocItem {
    pub title: String,
    pub href: String,
    pub depth: usize,
}

pub struct Fb2HtmlOptions {
    pub line_height: f64,
    pub margin_x: u32,
    pub margin_y: u32,
}

impl Default for Fb2HtmlOptions {
    fn default() -> Self {
        Self {
            line_height: 1.5,
            margin_x: 40,
            margin_y: 32,
        }
    }
}

fn base64_decode(s: &str) -> Result<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
        .decode(s)
        .context("base64 decode")
}

fn text_of(parent: &roxmltree::Node, tag: &str) -> Option<String> {
    parent
        .children()
        .find(|n| n.has_tag_name(tag))
        .and_then(|n| {
            let t = n.text()?.trim();
            if t.is_empty() {
                None
            } else {
                Some(t.to_string())
            }
        })
}

fn author_of(title_info: &roxmltree::Node) -> Option<String> {
    let authors: Vec<String> = title_info
        .children()
        .filter(|n| n.has_tag_name("author"))
        .filter_map(|a| {
            let first = text_of(&a, "first-name").unwrap_or_default();
            let middle = text_of(&a, "middle-name").unwrap_or_default();
            let last = text_of(&a, "last-name").unwrap_or_default();
            let nick = text_of(&a, "nickname").unwrap_or_default();
            let display_name = text_of(&a, "display-name").unwrap_or_default();
            let parts: Vec<String> = [first, middle, last, nick, display_name]
                .iter()
                .filter(|s| !s.is_empty())
                .cloned()
                .collect();
            if parts.is_empty() {
                None
            } else {
                Some(parts.join(" "))
            }
        })
        .collect();
    if authors.is_empty() {
        None
    } else {
        Some(authors.join(", "))
    }
}

/// One HTML/TOC pass over a body.
///
/// FB2 marks headings in two ways: a `<title>` inside a `<section>`, and -
/// in books whose producer flattened the structure - ordinary paragraphs set
/// entirely in `<emphasis>`/`<strong>` or introduced by "Chapter". This state
/// tracks both, and the short run of lines a single heading may span.
struct RenderState<'a> {
    binary: &'a HashMap<String, Vec<u8>>,
    h_level: u32,
    toc: Vec<Fb2TocItem>,
    toc_enabled: bool,
    /// Set while rendering a section that is itself a table of contents, whose
    /// plain-text chapter list must not become the table of contents.
    suppress_headings: bool,
    next_section_id: usize,
    next_heading_id: usize,
    /// Heading lines collected in the open run, 0 when the run is closed.
    heading_run: usize,
    /// True until the first paragraph of the current block container, where an
    /// emphasis-only title page heading is allowed to open a TOC entry.
    block_start: bool,
}

impl<'a> RenderState<'a> {
    fn new(binary: &'a HashMap<String, Vec<u8>>) -> Self {
        Self {
            binary,
            h_level: 0,
            toc: Vec::new(),
            toc_enabled: true,
            suppress_headings: false,
            next_section_id: 0,
            next_heading_id: 0,
            heading_run: 0,
            block_start: true,
        }
    }

    /// Resets the state for a new `<body>` and says whether its headings join
    /// the table of contents.
    fn begin_body(&mut self, toc_enabled: bool) {
        self.toc_enabled = toc_enabled;
        self.heading_run = 0;
    }

    fn push_heading(&mut self) -> u32 {
        self.h_level = (self.h_level + 1).min(6);
        self.h_level
    }

    fn pop_heading(&mut self) {
        self.h_level = self.h_level.saturating_sub(1);
    }

    fn push_toc(&mut self, title: String, id: &str, depth: usize) {
        self.toc.push(Fb2TocItem {
            title,
            href: format!("#{id}"),
            depth: depth.max(1),
        });
    }

    /// An id for a heading or a section: the book's own when it has one, so
    /// links into the document keep working, otherwise a generated one.
    fn anchor_id(&mut self, node: roxmltree::Node, section: bool) -> String {
        if let Some(id) = node.attribute("id") {
            return id.to_string();
        }
        if section {
            let id = format!("fb2-sec-{}", self.next_section_id);
            self.next_section_id += 1;
            id
        } else {
            let id = format!("fb2-h-{}", self.next_heading_id);
            self.next_heading_id += 1;
            id
        }
    }

    /// Renders the block children of a body or a section and collects the TOC
    /// entries they carry.
    fn blocks_html(&mut self, parent: roxmltree::Node, depth: usize) -> String {
        let mut out = String::new();
        self.block_start = true;
        for child in parent.children() {
            if child.is_text() {
                out.push_str(&escape_text(child.text().unwrap_or("")));
                continue;
            }
            if !child.is_element() {
                continue;
            }
            match child.tag_name().name() {
                "p" => out.push_str(&self.paragraph_html(child, depth)),
                "subtitle" => out.push_str(&self.subtitle_html(child, depth)),
                "section" => {
                    self.heading_run = 0;
                    out.push_str(&self.section_html(child, depth + 1));
                    self.block_start = false;
                }
                "empty-line" | "image" => {
                    self.heading_run = 0;
                    out.push_str(&self.node_html(child));
                }
                _ => {
                    self.heading_run = 0;
                    self.block_start = false;
                    out.push_str(&self.node_html(child));
                }
            }
            out.push('\n');
        }
        out
    }

    fn paragraph_html(&mut self, node: roxmltree::Node, depth: usize) -> String {
        let text = collapse_text(node);
        let mut id = None;
        if self.toc_enabled && !self.suppress_headings && !text.is_empty() {
            if is_heading_paragraph(node, &text, self.block_start) {
                self.heading_run = 1;
                let anchor = self.anchor_id(node, false);
                self.push_toc(text.clone(), &anchor, depth);
                id = Some(anchor);
            } else if self.heading_run > 0 && self.heading_run < 3 {
                if is_heading_continuation(node, &text) {
                    // A chapter opening split over several short lines, e.g.
                    // "Chapter 1" / "THE NETHERLANDS" / "Happiness Is a Number".
                    self.heading_run += 1;
                    if let Some(last) = self.toc.last_mut() {
                        last.title.push(' ');
                        last.title.push_str(&text);
                    }
                } else {
                    self.heading_run = 0;
                }
            } else {
                self.heading_run = 0;
            }
        } else if !text.is_empty() && !self.suppress_headings {
            // A paragraph with no text (an image-only block) does not end a
            // title page's heading run.
            self.heading_run = 0;
        }
        if !text.is_empty() {
            self.block_start = false;
        }
        let id_attr = match id {
            Some(id) => format!(" id=\"{}\"", escape_html(&id)),
            None => element_id_attr(node),
        };
        let inner = self.inline_html(node);
        format!("<p{id_attr}{}>{inner}</p>", element_style_attr(node))
    }

    fn subtitle_html(&mut self, node: roxmltree::Node, depth: usize) -> String {
        self.heading_run = 0;
        self.block_start = false;
        let text = collapse_text(node);
        let id = if self.toc_enabled && !self.suppress_headings && !text.is_empty() {
            let anchor = self.anchor_id(node, false);
            self.push_toc(text, &anchor, depth);
            Some(anchor)
        } else {
            None
        };
        let id_attr = match id {
            Some(id) => format!(" id=\"{}\"", escape_html(&id)),
            None => element_id_attr(node),
        };
        let level = self.push_heading();
        let inner = self.inline_html(node);
        self.pop_heading();
        format!(
            "<h{level} class=\"cre-subtitle\"{id_attr}{}>{inner}</h{level}>",
            element_style_attr(node)
        )
    }

    fn section_html(&mut self, node: roxmltree::Node, depth: usize) -> String {
        let id = self.anchor_id(node, true);
        let contents_heading = self.toc_enabled.then(|| contents_heading(node)).flatten();
        if self.toc_enabled {
            if let Some(title) = section_title(node) {
                self.push_toc(title, &id, depth);
            } else if let Some(title) = &contents_heading {
                self.push_toc(title.clone(), &id, depth);
            }
        }
        self.heading_run = 0;
        let previous = self.suppress_headings;
        if contents_heading.is_some() {
            self.suppress_headings = true;
        }
        let inner = self.blocks_html(node, depth);
        self.suppress_headings = previous;
        self.heading_run = 0;
        format!("<section id=\"{}\">{inner}</section>", escape_html(&id))
    }

    fn node_html(&mut self, node: roxmltree::Node) -> String {
        if node.is_text() {
            return escape_text(node.text().unwrap_or(""));
        }
        if !node.is_element() {
            return String::new();
        }
        let name = node.tag_name().name();
        match name {
            "p" => format!(
                "<p{}{}>{}</p>",
                element_id_attr(node),
                element_style_attr(node),
                self.inline_html(node)
            ),
            "empty-line" => "<br/><br/>".to_string(),
            "title" => {
                let level = self.push_heading();
                let inner = self.inline_html(node);
                self.pop_heading();
                format!("<h{level}{}>{inner}</h{level}>", element_id_attr(node))
            }
            "subtitle" => {
                let level = self.push_heading();
                let inner = self.inline_html(node);
                self.pop_heading();
                format!(
                    "<h{level} class=\"cre-subtitle\"{}{}>{inner}</h{level}>",
                    element_id_attr(node),
                    element_style_attr(node)
                )
            }
            // Poem verse line: a block of its own, or every line of a stanza
            // would run together on one row.
            "v" => format!(
                "<div class=\"cre-v\"{}>{}</div>",
                element_id_attr(node),
                self.inline_html(node)
            ),
            // Named inline style (`<style name="...">`); the matching rules
            // come from the book's `<stylesheet>` or the reader's CSS.
            "style" => {
                let style_name = node.attribute("name").unwrap_or("").trim();
                let inner = self.inline_html(node);
                if style_name.is_empty() {
                    inner
                } else {
                    format!("<span class=\"{}\">{inner}</span>", escape_html(style_name))
                }
            }
            "table" => format!(
                "<table{}{}>{}</table>",
                element_id_attr(node),
                element_style_attr(node),
                self.inline_html(node)
            ),
            "tr" => {
                let align = match node.attribute("align") {
                    Some("left" | "right" | "center") => {
                        format!(" align=\"{}\"", node.attribute("align").unwrap_or(""))
                    }
                    _ => String::new(),
                };
                format!("<tr{align}>{}</tr>", self.inline_html(node))
            }
            "th" => format!("<th{}>{}</th>", cell_attrs(node), self.inline_html(node)),
            "td" => format!("<td{}>{}</td>", cell_attrs(node), self.inline_html(node)),
            "cite" => format!(
                "<blockquote{}>{}</blockquote>",
                element_id_attr(node),
                self.inline_html(node)
            ),
            "poem" => format!(
                "<div class=\"poem\"{}>{}</div>",
                element_id_attr(node),
                self.inline_html(node)
            ),
            "stanza" => format!(
                "<div class=\"stanza\"{}>{}</div>",
                element_id_attr(node),
                self.inline_html(node)
            ),
            "text-author" => format!(
                "<p class=\"cre-author\"{}>{}</p>",
                element_id_attr(node),
                self.inline_html(node)
            ),
            "strong" => format!("<strong>{}</strong>", self.inline_html(node)),
            "emphasis" => format!("<em>{}</em>", self.inline_html(node)),
            "strikethrough" => format!("<s>{}</s>", self.inline_html(node)),
            "sub" => format!("<sub>{}</sub>", self.inline_html(node)),
            "sup" => format!("<sup>{}</sup>", self.inline_html(node)),
            "code" => format!("<code>{}</code>", self.inline_html(node)),
            "anchor" => {
                let id = escape_html(node.attribute("id").unwrap_or(""));
                format!("<a id=\"{id}\"></a>")
            }
            "a" => {
                // Real books spell this `xlink:href` (or `l:href`), which a
                // plain `attribute("href")` does not match.
                let href = attr_local(node, "href").unwrap_or("");
                let inner = self.inline_html(node);
                let href = escape_html(href);
                format!("<a href=\"{href}\">{inner}</a>")
            }
            "image" => {
                let key = attr_local(node, "href").map(image_key).unwrap_or_default();
                if key.is_empty() {
                    return String::new();
                }
                let src = escape_html(&encode_path(&key));
                let alt = attr_local(node, "alt")
                    .filter(|alt| !alt.trim().is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| {
                        if self.binary.contains_key(&key) {
                            String::new()
                        } else {
                            format!("[missing image: {key}]")
                        }
                    });
                let title = attr_local(node, "title")
                    .filter(|title| !title.trim().is_empty())
                    .map(|title| format!(" title=\"{}\"", escape_html(title)))
                    .unwrap_or_default();
                format!(
                    "<img src=\"cre://binary/{src}\" alt=\"{}\"{title}>",
                    escape_html(&alt)
                )
            }
            "epigraph" => format!(
                "<blockquote class=\"epigraph\"{}>{}</blockquote>",
                element_id_attr(node),
                self.inline_html(node)
            ),
            "annotation" => format!(
                "<div class=\"cre-annotation\">{}</div>",
                self.inline_html(node)
            ),
            "section" => self.section_html(node, 1),
            _ => self.inline_html(node),
        }
    }

    fn inline_html(&mut self, node: roxmltree::Node) -> String {
        node.children().map(|c| self.node_html(c)).collect()
    }
}

fn element_id_attr(node: roxmltree::Node) -> String {
    match node.attribute("id") {
        Some(id) => format!(" id=\"{}\"", escape_html(id)),
        None => String::new(),
    }
}

/// The FB2 `style` attribute on `<p>`, `<subtitle>`, `<table>` and cells.
fn element_style_attr(node: roxmltree::Node) -> String {
    match node.attribute("style") {
        Some(style) if !style.trim().is_empty() => {
            format!(" style=\"{}\"", escape_html(style))
        }
        _ => String::new(),
    }
}

/// Attributes of a `<td>`/`<th>`: id, spans, alignment enums and style.
fn cell_attrs(node: roxmltree::Node) -> String {
    let mut out = element_id_attr(node);
    for attr in ["colspan", "rowspan"] {
        if let Some(value) = node.attribute(attr)
            && !value.is_empty()
            && value.chars().all(|c| c.is_ascii_digit())
        {
            out.push_str(&format!(" {attr}=\"{}\"", escape_html(value)));
        }
    }
    if let Some(align @ ("left" | "right" | "center")) = node.attribute("align") {
        out.push_str(&format!(" align=\"{align}\""));
    }
    if let Some(valign @ ("top" | "middle" | "bottom")) = node.attribute("valign") {
        out.push_str(&format!(" valign=\"{valign}\""));
    }
    out.push_str(&element_style_attr(node));
    out
}

/// Keeps a book stylesheet from closing the `<style>` element it is inlined
/// into; CSS never needs a literal `</style`.
fn escape_style_end(css: &str) -> String {
    let lower = css.to_ascii_lowercase();
    let mut out = String::with_capacity(css.len());
    let mut last = 0;
    let mut search = 0;
    while let Some(found) = lower[search..].find("</style") {
        let at = search + found;
        out.push_str(&css[last..at]);
        out.push_str("<\\/style");
        last = at + "</style".len();
        search = last;
    }
    out.push_str(&css[last..]);
    out
}

fn body_node_to_html(node: roxmltree::Node) -> String {
    let empty = HashMap::new();
    let mut state = RenderState::new(&empty);
    state.begin_body(false);
    state.blocks_html(node, 0)
}

/// An attribute by local name, whatever its namespace.
///
/// FictionBook spells links `xlink:href` (Calibre and friends) or `l:href`
/// (other producers); matching the local name accepts both and a bare `href`.
fn attr_local<'a, 'input>(node: roxmltree::Node<'a, 'input>, name: &str) -> Option<&'a str> {
    node.attributes()
        .find(|attr| attr.name() == name)
        .map(|attr| attr.value())
}

/// The `<binary>` table key an `<image href>` names.
fn image_key(href: &str) -> String {
    href.trim_start_matches('#').trim().to_string()
}

fn collapse_text(node: roxmltree::Node) -> String {
    let text = node
        .descendants()
        .filter(|n| n.is_text())
        .filter_map(|n| n.text())
        .collect::<Vec<_>>()
        .join(" ");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn section_title(section: roxmltree::Node) -> Option<String> {
    let title = section.children().find(|n| n.has_tag_name("title"))?;
    let text = collapse_text(title);
    (!text.is_empty()).then_some(text)
}

/// The heading text of a printed table of contents, whose chapter list is
/// plain paragraphs and must not be read as headings.
fn contents_heading(section: roxmltree::Node) -> Option<String> {
    for child in section.children().filter(|n| n.is_element()) {
        if !matches!(child.tag_name().name(), "p" | "subtitle") {
            continue;
        }
        let text = collapse_text(child);
        if text.is_empty() {
            continue;
        }
        return matches!(
            text.to_lowercase().as_str(),
            "contents" | "table of contents" | "目次" | "目录" | "目錄"
        )
        .then_some(text);
    }
    None
}

fn is_emphasis_only(node: roxmltree::Node) -> bool {
    let mut elements = 0;
    let mut plain_text = false;
    for child in node.children() {
        if child.is_text() {
            if !child.text().unwrap_or("").trim().is_empty() {
                plain_text = true;
            }
        } else if child.is_element() {
            elements += 1;
            if !matches!(
                child.tag_name().name(),
                "strong" | "emphasis" | "strikethrough"
            ) {
                return false;
            }
        }
    }
    elements > 0 && !plain_text
}

fn is_heading_text(text: &str) -> bool {
    let lower = text.to_lowercase();
    let first = lower
        .split(|c: char| !c.is_alphanumeric())
        .find(|word| !word.is_empty())
        .unwrap_or("");
    matches!(
        first,
        "chapter"
            | "part"
            | "book"
            | "volume"
            | "section"
            | "prologue"
            | "epilogue"
            | "introduction"
            | "preface"
            | "foreword"
            | "contents"
            | "appendix"
            | "notes"
            | "afterword"
            | "acknowledgments"
            | "acknowledgements"
    )
}

fn is_heading_paragraph(node: roxmltree::Node, text: &str, at_block_start: bool) -> bool {
    is_heading_text(text)
        // An emphasis-only line is only a heading when it opens a section: the
        // same markup is used for dedication lines and epigraphs elsewhere.
        || (at_block_start
            && is_emphasis_only(node)
            && starts_upper(text)
            && looks_like_title_line(text))
}

fn starts_upper(text: &str) -> bool {
    text.chars()
        .find(|c| !c.is_whitespace())
        .is_some_and(|c| c.is_uppercase() || c.is_ascii_digit())
}

/// A short line that continues the heading run a chapter opening started,
/// e.g. "THE NETHERLANDS" under "Chapter 1".
fn looks_like_title_line(text: &str) -> bool {
    let last = text.chars().last();
    text.chars().count() <= 60
        && text.split_whitespace().count() <= 8
        && text.chars().next().is_some_and(char::is_alphabetic)
        && !matches!(
            last,
            Some('.' | '!' | '?' | ';' | '。' | '！' | '？' | '：' | ':')
        )
}

fn is_heading_continuation(node: roxmltree::Node, text: &str) -> bool {
    is_heading_text(text) || is_emphasis_only(node) || looks_like_title_line(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_minimal_fb2() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<FictionBook xmlns="http://www.gribnau.de/Books/FictionBook/2">
  <description>
    <title-info>
      <book-title>Test Book</book-title>
      <lang>en</lang>
      <author><first-name>Jane</first-name><last-name>Doe</last-name></author>
    </title-info>
  </description>
  <body>
    <section>
      <title><p>Chapter 1</p></title>
      <p>Hello <strong>world</strong>.</p>
      <empty-line/>
      <p>Bye</p>
    </section>
  </body>
</FictionBook>"#;
        let b = Fb2Book::from_xml(xml).unwrap();
        assert_eq!(b.title.as_deref(), Some("Test Book"));
        assert_eq!(b.creator.as_deref(), Some("Jane Doe"));
        let html = b.to_html(&Fb2HtmlOptions::default()).unwrap();
        assert!(html.contains("Chapter 1"));
        assert!(html.contains("<strong>world</strong>"));
        assert!(html.contains("Hello"));
    }

    #[test]
    fn parse_fb2_with_image() {
        // The spelling Calibre and most producers use: `<binary id>` and
        // `xlink:href="#id"`.
        let xml = r##"<?xml version="1.0" encoding="UTF-8"?>
<FictionBook xmlns="http://www.gribnau.de/Books/FictionBook/2"
             xmlns:xlink="http://www.w3.org/1999/xlink">
  <description>
    <title-info>
      <book-title>Img Test</book-title>
      <lang>en</lang>
      <coverpage><image xlink:href="#cover.jpg"/></coverpage>
    </title-info>
  </description>
  <body><p>Before<image xlink:href="#img1.png"/>After</p></body>
  <binary id="img1.png" content-type="image/png">iVBORw0KGgo=</binary>
  <binary id="cover.jpg" content-type="image/jpeg">iVBORw0KGgo=</binary>
</FictionBook>"##;
        let b = Fb2Book::from_xml(xml).unwrap();
        assert!(b.binary.contains_key("img1.png"));
        assert_eq!(b.cover_image.as_deref(), Some("cover.jpg"));
        let html = b.to_html(&Fb2HtmlOptions::default()).unwrap();
        assert!(html.contains("cre://binary/img1.png"), "{html}");
        assert!(!html.contains("cre://binary/%23img1.png"), "{html}");
    }

    #[test]
    fn section_titles_become_nested_toc_entries() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<FictionBook xmlns="http://www.gribnau.de/Books/FictionBook/2">
  <description><title-info><book-title>Toc Test</book-title><lang>en</lang></title-info></description>
  <body>
    <section>
      <title><p>Part One</p></title>
      <section><title><p>Chapter One</p></title><p>Text.</p></section>
      <section><title><p>Chapter Two</p></title><p>Text.</p></section>
    </section>
    <section><title><p>Part Two</p></title><p>Text.</p></section>
  </body>
</FictionBook>"#;
        let book = Fb2Book::from_xml(xml).unwrap();
        let (html, toc) = book
            .to_body_html_with_toc(&Fb2HtmlOptions::default())
            .unwrap();
        let titles: Vec<&str> = toc.iter().map(|item| item.title.as_str()).collect();
        assert_eq!(
            titles,
            ["Part One", "Chapter One", "Chapter Two", "Part Two"]
        );
        let depths: Vec<usize> = toc.iter().map(|item| item.depth).collect();
        assert_eq!(depths, [1, 2, 2, 1]);
        assert!(toc.iter().all(|item| item.href.starts_with("#fb2-sec-")));
        assert!(html.contains("<section id=\"fb2-sec-0\""));
    }

    #[test]
    fn heading_paragraphs_form_toc_without_title_elements() {
        // Calibre's FB2 export flattens chapters into plain paragraphs with no
        // `<title>` and no nested `<section>`; the chapter opening is the only
        // structure left to build a table of contents from.
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<FictionBook xmlns="http://www.gribnau.de/Books/FictionBook/2">
  <description><title-info><book-title>Flat Test</book-title><lang>en</lang></title-info></description>
  <body>
    <section>
      <p><strong>Chapter 1</strong></p>
      <p>THE NETHERLANDS</p>
      <p>Happiness Is a Number</p>
      <p>It is a fact of human nature that we derive pleasure from watching others.</p>
      <p><emphasis>Chapter 2</emphasis></p>
      <p>More prose that is far too long to be mistaken for a chapter title line.</p>
    </section>
  </body>
  <body name="notes">
    <p><strong>Chapter 9</strong></p>
    <p>A note.</p>
  </body>
</FictionBook>"#;
        let book = Fb2Book::from_xml(xml).unwrap();
        let (_html, toc) = book
            .to_body_html_with_toc(&Fb2HtmlOptions::default())
            .unwrap();
        let titles: Vec<&str> = toc.iter().map(|item| item.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Chapter 1 THE NETHERLANDS Happiness Is a Number",
                "Chapter 2"
            ]
        );
        assert!(toc.iter().all(|item| item.href.starts_with("#fb2-h-")));
    }

    #[test]
    fn printed_contents_list_is_not_itself_the_toc() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<FictionBook xmlns="http://www.gribnau.de/Books/FictionBook/2">
  <description><title-info><book-title>Contents Test</book-title><lang>en</lang></title-info></description>
  <body>
    <section>
      <p>Contents</p>
      <p>Introduction</p>
      <p>Chapter 1: A Number</p>
      <p>Chapter 2: Boredom</p>
    </section>
    <section>
      <p><strong>Chapter 1</strong></p>
      <p>A NUMBER</p>
      <p>Prose.</p>
    </section>
  </body>
</FictionBook>"#;
        let book = Fb2Book::from_xml(xml).unwrap();
        let (_html, toc) = book
            .to_body_html_with_toc(&Fb2HtmlOptions::default())
            .unwrap();
        let titles: Vec<&str> = toc.iter().map(|item| item.title.as_str()).collect();
        assert_eq!(titles, ["Contents", "Chapter 1 A NUMBER"]);
    }

    #[test]
    fn schema_blocks_tables_verse_and_named_styles() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<FictionBook xmlns="http://www.gribnau.de/Books/FictionBook/2">
  <stylesheet type="text/css">.accent { color: red; }</stylesheet>
  <description><title-info><book-title>Schema Test</book-title><lang>en</lang></title-info></description>
  <body>
    <section>
      <poem><stanza><v>line one</v><v>line two</v></stanza></poem>
      <table id="t" style="width: 100%">
        <tr align="center"><th colspan="2">Head</th></tr>
        <tr><td rowspan="2" align="right" valign="bottom" style="color: red">A</td><td>B</td></tr>
      </table>
      <p style="text-align: center"><style name="accent">hi</style></p>
      <p><image href="none.png" alt="a picture" title="caption"/></p>
    </section>
  </body>
</FictionBook>"#;
        let book = Fb2Book::from_xml(xml).unwrap();
        let html = book.to_html(&Fb2HtmlOptions::default()).unwrap();
        assert!(
            html.contains("<style>.accent { color: red; }</style>"),
            "{html}"
        );
        assert!(
            html.contains("<div class=\"cre-v\">line one</div>"),
            "{html}"
        );
        assert!(
            html.contains("<table id=\"t\" style=\"width: 100%\">"),
            "{html}"
        );
        assert!(html.contains("<tr align=\"center\">"), "{html}");
        assert!(html.contains("<th colspan=\"2\">Head</th>"), "{html}");
        assert!(
            html.contains(
                "<td rowspan=\"2\" align=\"right\" valign=\"bottom\" style=\"color: red\">A</td>"
            ),
            "{html}"
        );
        assert!(html.contains("<p style=\"text-align: center\">"), "{html}");
        assert!(html.contains("<span class=\"accent\">hi</span>"), "{html}");
        assert!(
            html.contains(
                "<img src=\"cre://binary/none.png\" alt=\"a picture\" title=\"caption\">"
            ),
            "{html}"
        );
    }

    #[test]
    fn parses_real_fb2_fixture() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/koreader-test-data/sample.fb2"
        );
        let book = Fb2Book::open(path).unwrap();
        assert_eq!(book.title.as_deref(), Some("FB2 Fixture"));
        assert_eq!(book.creator.as_deref(), Some("Test M. Author"));
        assert_eq!(book.language.as_deref(), Some("en"));
        assert!(book.binary.contains_key("pixel.png"));

        let html = book.to_html(&Fb2HtmlOptions::default()).unwrap();
        assert!(html.len() > 1000);
        assert!(html.contains("cre://binary/pixel.png"));
        assert!(html.contains("Chapter One"));
    }

    #[test]
    fn link_and_anchor_attributes_are_escaped() {
        // Untrusted attributes must not break out of the generated markup.
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<FictionBook xmlns="http://www.gribnau.de/Books/FictionBook/2">
  <description><title-info><book-title>Escape Test</book-title><lang>en</lang></title-info></description>
  <body><p><anchor id="bad&quot;id"/><a href='x"y'>link</a><image href="nope&quot;here"/></p></body>
</FictionBook>"#;
        let book = Fb2Book::from_xml(xml).unwrap();
        let html = book.to_html(&Fb2HtmlOptions::default()).unwrap();
        assert!(html.contains(r#"id="bad&quot;id""#), "{html}");
        assert!(html.contains(r#"href="x&quot;y""#), "{html}");
        assert!(!html.contains("x\"y"), "{html}");
        assert!(
            html.contains(r#"alt="[missing image: nope&quot;here]""#),
            "{html}"
        );
    }
}

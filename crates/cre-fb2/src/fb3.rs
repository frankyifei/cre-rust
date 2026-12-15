//! FictionBook 3 (FB3) reader.
//!
//! An FB3 book is an Open Packaging Conventions (OPC) zip: root
//! relationships point at a description part (`fb3-description`) and that
//! part's relationships at the body part (`fb3-body`). Images are addressed
//! from the body through relationship ids (`<img src="img1"/>`), and the
//! description carries the metadata the reader displays in catalogues.
//!
//! The body is rendered to HTML the same way FB2 is: sections become nested
//! `<section>` elements, their titles become headings and table-of-contents
//! entries, and images are served under `cre://binary/` from the resources
//! table the opening code already hands to the layout and painter.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek};
use std::path::Path;

use anyhow::{Context, Result, bail};
use cre_book::html::{encode_path, escape_html, escape_text};
use percent_encoding::percent_decode_str;

pub type Fb3HtmlOptions = crate::Fb2HtmlOptions;
pub type Fb3TocItem = crate::Fb2TocItem;

const CONTENT_TYPE_DESCRIPTION: &str = "application/fb3-description+xml";
const CONTENT_TYPE_BODY: &str = "application/fb3-body+xml";

pub struct Fb3Book {
    pub title: Option<String>,
    pub creator: Option<String>,
    pub publisher: Option<String>,
    pub language: Option<String>,
    pub isbn: Option<String>,
    pub series: Option<String>,
    pub description: Option<String>,
    /// Image bytes keyed by their canonical path inside the package; the
    /// generated markup names them as `cre://binary/<key>`.
    pub binary: HashMap<String, Vec<u8>>,
    /// Resource key of the package thumbnail named by the root `.rels`.
    pub cover_image: Option<String>,
    body_xml: String,
    body_dir: String,
    /// Body image relationship id -> resource key.
    image_ids: HashMap<String, String>,
    /// Lower-cased canonical archive path -> resource key.
    image_paths: HashMap<String, String>,
}

impl Fb3Book {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let file =
            std::fs::File::open(path).with_context(|| format!("open fb3 {}", path.display()))?;
        let mut archive = zip::ZipArchive::new(file)
            .with_context(|| format!("open fb3 zip {}", path.display()))?;
        let entries = read_entries(&mut archive)?;
        Self::from_entries(entries)
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let mut archive =
            zip::ZipArchive::new(std::io::Cursor::new(bytes)).context("open fb3 zip")?;
        let entries = read_entries(&mut archive)?;
        Self::from_entries(entries)
    }

    /// Builds a book from the zip entries keyed by their zip names.
    ///
    /// Names and relationship targets are resolved as OPC paths: percent
    /// escapes are decoded, `.`/`..` are folded, and lookups are
    /// case-insensitive, which is what real FB3 packages need (the FB3
    /// project's file-structure example mixes `_RELS`/`META.XML.RELS` case).
    pub fn from_entries(raw_entries: HashMap<String, Vec<u8>>) -> Result<Self> {
        let package = Package::new(raw_entries)?;
        let root_rels = package
            .entry("_rels/.rels")
            .and_then(xml_text)
            .map(parse_relationships)
            .unwrap_or_default();

        let description_path = find_description(&package, &root_rels)?;
        let description_text = package
            .entry(&description_path)
            .and_then(xml_text)
            .context("fb3 description is not utf-8 xml")?;
        let meta = parse_description(description_text)?;

        let body_path = find_body(&package, &description_path)?;
        let body_xml = package
            .entry(&body_path)
            .and_then(xml_text)
            .with_context(|| format!("fb3 body {body_path} is not utf-8 xml"))?
            .to_string();

        let body_rels = package
            .entry(&rels_path_for(&body_path))
            .and_then(xml_text)
            .map(parse_relationships)
            .unwrap_or_default();

        let mut image_ids: HashMap<String, String> = HashMap::new();
        let mut needed: HashSet<String> = HashSet::new();

        for rel in &body_rels {
            let target = resolve_target(&body_path, &rel.target);
            let Some(key) = package.resolve(&target) else {
                continue;
            };
            let Some(bytes) = package.bytes_for_key(&key) else {
                continue;
            };
            let rel_is_image = rel_type_ends(&rel.rel_type, "/relationships/image");
            let typed_image = package
                .content_type(&key)
                .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("image/"));
            if rel_is_image || typed_image || looks_like_image(bytes) {
                image_ids.insert(rel.id.clone(), key.clone());
                needed.insert(key);
            }
        }

        // Every picture in the package is addressable by its path too, for
        // producers that write `<img src="img/foo.png">` without a rel id.
        for (key, bytes) in package.iter() {
            let typed_image = package
                .content_type(key)
                .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("image/"));
            if typed_image || looks_like_image(bytes) {
                needed.insert(key.to_string());
            }
        }

        let cover_image = root_rels
            .iter()
            .find(|rel| rel_type_ends(&rel.rel_type, "/metadata/thumbnail"))
            .and_then(|rel| package.resolve(&resolve_target("", &rel.target)))
            .filter(|key| package.has_entry(key));
        if let Some(key) = &cover_image {
            needed.insert(key.clone());
        }

        let mut entries = package.into_entries();
        let mut binary = HashMap::new();
        for key in needed {
            if let Some(bytes) = entries.remove(&key) {
                binary.insert(key, bytes);
            }
        }
        let mut image_paths = HashMap::new();
        for key in binary.keys() {
            image_paths.insert(key.to_ascii_lowercase(), key.clone());
        }
        let body_dir = body_path
            .rsplit_once('/')
            .map(|(dir, _)| dir.to_string())
            .unwrap_or_default();

        Ok(Self {
            title: meta.title,
            creator: meta.creator,
            publisher: meta.publisher,
            language: meta.language,
            isbn: meta.isbn,
            series: meta.series,
            description: meta.description,
            binary,
            cover_image,
            body_xml,
            body_dir,
            image_ids,
            image_paths,
        })
    }

    pub fn to_html(&self, opts: &Fb3HtmlOptions) -> Result<String> {
        Ok(self.to_html_with_toc(opts)?.0)
    }

    pub fn to_html_with_toc(&self, opts: &Fb3HtmlOptions) -> Result<(String, Vec<Fb3TocItem>)> {
        let (body, toc) = self.to_body_html_with_toc(opts)?;
        let html = format!("{}{body}</body></html>", self.html_head(opts));
        Ok((html, toc))
    }

    pub fn html_head(&self, opts: &Fb3HtmlOptions) -> String {
        let css = format!(
            "/* cre-render-base */\nbody {{ font-family: serif; font-size: {}px; line-height: {}; padding: {}px {}px; background: white; color: black; }}
img {{ max-width: 100%; height: auto; }}
h1,h2,h3,h4,h5,h6 {{ font-family: sans-serif; }}
blockquote {{ border-left: 3px solid #888; padding-left: 1em; margin: 1em 0; font-style: italic; }}
.cre-author {{ font-style: italic; text-align: right; }}
.cre-annotation {{ background: #f0f0f0; padding: 0.5em; margin-bottom: 1em; }}
.cre-subtitle {{ font-weight: bold; text-align: center; margin: 0.8em 0; }}
.poem {{ font-style: normal; }}
.stanza {{ margin: 0.6em 0; }}
.cre-v {{ margin: 0; }}
.cre-subscription {{ font-style: italic; text-align: right; }}
.cre-smallcaps {{ font-variant: small-caps; }}
.cre-spacing {{ letter-spacing: 0.15em; }}
.cre-block-title,.cre-list-title,.cre-table-title,.cre-poem-title,.cre-stanza-title,.cre-cell-title {{ font-weight: bold; margin: 0.5em 0; }}
.cre-notes {{ margin-top: 1.5em; }}
.cre-notebody {{ margin: 0.4em 0; }}
table {{ border-collapse: collapse; }}
td, th {{ padding: 0.2em 0.4em; vertical-align: top; }}
th {{ font-weight: bold; }}",
            cre_book::css::FONT_SIZE,
            opts.line_height,
            opts.margin_y,
            opts.margin_x,
        );
        let title_html = escape_html(self.title.as_deref().unwrap_or(""));
        let lang = escape_html(self.language.as_deref().unwrap_or("und"));
        format!(
            "<!DOCTYPE html><html lang=\"{lang}\"><head><meta charset=\"utf-8\"><title>{title_html}</title><style>{css}</style></head><body>"
        )
    }

    pub fn to_body_html_with_toc(
        &self,
        _opts: &Fb3HtmlOptions,
    ) -> Result<(String, Vec<Fb3TocItem>)> {
        let doc = roxmltree::Document::parse(self.body_xml.trim_start_matches('\u{feff}'))
            .context("parse fb3 body xml")?;
        let root = doc.root_element();
        if root.tag_name().name() != "fb3-body" {
            bail!(
                "not a FictionBook3 body (root element: {})",
                root.tag_name().name()
            );
        }

        let mut renderer = Renderer::new(&self.image_ids, &self.image_paths, &self.body_dir, true);
        let mut body_html = String::new();

        if let Some(desc_html) = &self.description {
            body_html.push_str(&format!(
                "<div class=\"cre-annotation\">{desc_html}</div>\n"
            ));
        }

        let body_id = "fb3-body-0";
        body_html.push_str(&format!("<section id=\"{body_id}\" class=\"cre-body\">\n"));

        // The body `<title>` is the fancy replacement for the description's
        // plain-text title; when the book has one it is the visible heading.
        let body_title = child(root, "title");
        if let Some(title) = body_title {
            let text = collapse_text(title);
            if renderer.toc_enabled && !text.is_empty() {
                renderer.push_toc(text, body_id, 1);
            }
            let inner = renderer.title_inline(title);
            if !inner.trim().is_empty() {
                body_html.push_str(&format!("<h1 class=\"cre-title\">{inner}</h1>\n"));
            }
        } else if let Some(title) = &self.title {
            body_html.push_str(&format!(
                "<h1 class=\"cre-title\">{}</h1>\n",
                escape_html(title)
            ));
        }
        if let Some(creator) = &self.creator {
            body_html.push_str(&format!(
                "<p class=\"cre-author\">{}</p>\n",
                escape_html(creator)
            ));
        }

        for node in root.children() {
            if !node.is_element() {
                continue;
            }
            let html = match node.tag_name().name() {
                "title" => String::new(),
                "section" => renderer.section_html(node, 1),
                "notes" => renderer.notes_html(node, 1),
                _ => renderer.block_html(node, 1),
            };
            if !html.is_empty() {
                body_html.push_str(&html);
                body_html.push('\n');
            }
        }
        body_html.push_str("</section>\n");

        Ok((body_html, renderer.toc))
    }
}

struct DescriptionMeta {
    title: Option<String>,
    creator: Option<String>,
    publisher: Option<String>,
    language: Option<String>,
    isbn: Option<String>,
    series: Option<String>,
    description: Option<String>,
}

fn parse_description(xml: &str) -> Result<DescriptionMeta> {
    let doc = roxmltree::Document::parse(xml.trim_start_matches('\u{feff}'))
        .context("parse fb3 description xml")?;
    let root = doc.root_element();
    if root.tag_name().name() != "fb3-description" {
        bail!(
            "not a FictionBook3 description (root element: {})",
            root.tag_name().name()
        );
    }

    let title_node = child(root, "title");
    let title = title_node
        .and_then(|node| child(node, "main"))
        .and_then(simple_text)
        .or_else(|| {
            title_node
                .and_then(|node| child(node, "sub"))
                .and_then(simple_text)
        });
    let creator = authors_of(root);
    let language = child(root, "lang").and_then(simple_text);
    let publisher = child(root, "paper-publish-info")
        .and_then(|node| node.attribute("publisher"))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let isbn = child(root, "document-info")
        .and_then(|node| child(node, "isbn"))
        .and_then(simple_text)
        .or_else(|| {
            child(root, "paper-publish-info")
                .and_then(|node| child(node, "isbn"))
                .and_then(simple_text)
        });
    let series = child(root, "sequence")
        .and_then(|node| child(node, "title"))
        .and_then(|node| child(node, "main"))
        .and_then(simple_text);
    let description = child(root, "annotation")
        .map(render_annotation)
        .filter(|html| !html.trim().is_empty());

    Ok(DescriptionMeta {
        title,
        creator,
        publisher,
        language,
        isbn,
        series,
        description,
    })
}

fn render_annotation(node: roxmltree::Node) -> String {
    let ids = HashMap::new();
    let paths = HashMap::new();
    let mut renderer = Renderer::new(&ids, &paths, "", false);
    renderer.blocks_html(node, 0)
}

fn authors_of(description: roxmltree::Node) -> Option<String> {
    let relations = child(description, "fb3-relations")?;
    let authors: Vec<String> = relations
        .children()
        .filter(|node| node.is_element() && node.tag_name().name() == "subject")
        .filter(|node| {
            node.attribute("link")
                .is_some_and(|link| link.eq_ignore_ascii_case("author"))
        })
        .filter_map(|subject| {
            let parts: Vec<String> = ["first-name", "middle-name", "last-name"]
                .iter()
                .filter_map(|tag| child(subject, tag).and_then(simple_text))
                .collect();
            if parts.is_empty() {
                child(subject, "title")
                    .and_then(|title| child(title, "main"))
                    .and_then(simple_text)
            } else {
                Some(parts.join(" "))
            }
        })
        .collect();
    (!authors.is_empty()).then(|| authors.join(", "))
}

fn read_entries<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
) -> Result<HashMap<String, Vec<u8>>> {
    let mut entries = HashMap::new();
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .with_context(|| format!("read fb3 zip entry {index}"))?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().to_string();
        let mut bytes = Vec::new();
        entry
            .read_to_end(&mut bytes)
            .with_context(|| format!("read fb3 zip entry {name}"))?;
        entries.entry(name).or_insert(bytes);
    }
    Ok(entries)
}

#[derive(Default)]
struct ContentTypes {
    defaults: HashMap<String, String>,
    overrides: HashMap<String, String>,
}

fn parse_content_types(xml: &str) -> ContentTypes {
    let mut types = ContentTypes::default();
    let Ok(doc) = roxmltree::Document::parse(xml.trim_start_matches('\u{feff}')) else {
        return types;
    };
    for node in doc.descendants().filter(|node| node.is_element()) {
        match node.tag_name().name() {
            "Default" => {
                if let (Some(extension), Some(content_type)) =
                    (node.attribute("Extension"), node.attribute("ContentType"))
                {
                    types.defaults.insert(
                        extension
                            .trim()
                            .trim_start_matches('.')
                            .to_ascii_lowercase(),
                        content_type.trim().to_string(),
                    );
                }
            }
            "Override" => {
                if let (Some(part), Some(content_type)) =
                    (node.attribute("PartName"), node.attribute("ContentType"))
                {
                    types.overrides.insert(
                        canonical_path(part.trim_start_matches('/')).to_ascii_lowercase(),
                        content_type.trim().to_string(),
                    );
                }
            }
            _ => {}
        }
    }
    types
}

struct Package {
    /// Canonical decoded path -> bytes.
    entries: HashMap<String, Vec<u8>>,
    /// Lower-cased canonical path -> canonical path.
    lower: HashMap<String, String>,
    types: ContentTypes,
}

impl Package {
    fn new(raw_entries: HashMap<String, Vec<u8>>) -> Result<Self> {
        let mut entries: HashMap<String, Vec<u8>> = HashMap::new();
        for (name, bytes) in raw_entries {
            if name.ends_with('/') {
                continue;
            }
            let key = canonical_path(&name);
            if key.is_empty() {
                continue;
            }
            entries.entry(key).or_insert(bytes);
        }
        let mut lower = HashMap::new();
        for key in entries.keys() {
            lower
                .entry(key.to_ascii_lowercase())
                .or_insert_with(|| key.clone());
        }
        let types = lower
            .get("[content_types].xml")
            .and_then(|key| entries.get(key))
            .and_then(|bytes| xml_text(bytes))
            .map(parse_content_types)
            .unwrap_or_default();
        Ok(Self {
            entries,
            lower,
            types,
        })
    }

    fn resolve(&self, path: &str) -> Option<String> {
        let canon = canonical_path(path);
        if self.entries.contains_key(&canon) {
            return Some(canon);
        }
        self.lower.get(&canon.to_ascii_lowercase()).cloned()
    }

    fn entry(&self, path: &str) -> Option<&[u8]> {
        let key = self.resolve(path)?;
        self.bytes_for_key(&key)
    }

    /// Bytes for an exact canonical key, without another path lookup.
    fn bytes_for_key(&self, key: &str) -> Option<&[u8]> {
        self.entries.get(key).map(Vec::as_slice)
    }

    /// Whether an exact canonical key exists.
    fn has_entry(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }

    /// Every `(canonical path, bytes)` pair in the package.
    fn iter(&self) -> impl Iterator<Item = (&str, &[u8])> + '_ {
        self.entries
            .iter()
            .map(|(key, bytes)| (key.as_str(), bytes.as_slice()))
    }

    /// Canonical keys of every entry, for fallback scans.
    fn keys(&self) -> impl Iterator<Item = &str> + '_ {
        self.entries.keys().map(String::as_str)
    }

    /// Consumes the package, handing back the entry table so callers can move
    /// picture bytes out without cloning them.
    fn into_entries(self) -> HashMap<String, Vec<u8>> {
        self.entries
    }

    fn content_type(&self, path: &str) -> Option<&str> {
        let lower = canonical_path(path).to_ascii_lowercase();
        if let Some(content_type) = self.types.overrides.get(&lower) {
            return Some(content_type);
        }
        let file = lower
            .rsplit_once('/')
            .map(|(_, file)| file)
            .unwrap_or(&lower);
        let (_, extension) = file.rsplit_once('.')?;
        self.types.defaults.get(extension).map(String::as_str)
    }

    fn override_for(&self, content_type: &str) -> Option<String> {
        let part = self
            .types
            .overrides
            .iter()
            .find(|(_, value)| value.eq_ignore_ascii_case(content_type))
            .map(|(part, _)| part.clone())?;
        self.resolve(&part).filter(|key| self.has_entry(key))
    }
}

#[derive(Debug, Clone)]
struct Relationship {
    id: String,
    rel_type: String,
    target: String,
}

fn parse_relationships(xml: &str) -> Vec<Relationship> {
    let Ok(doc) = roxmltree::Document::parse(xml.trim_start_matches('\u{feff}')) else {
        return Vec::new();
    };
    doc.descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "Relationship")
        .filter_map(|node| {
            let target = node.attribute("Target").unwrap_or("").trim();
            if target.is_empty() {
                return None;
            }
            Some(Relationship {
                id: node.attribute("Id").unwrap_or("").to_string(),
                rel_type: node.attribute("Type").unwrap_or("").to_string(),
                target: target.to_string(),
            })
        })
        .collect()
}

fn find_description(package: &Package, root_rels: &[Relationship]) -> Result<String> {
    if let Some(rel) = root_rels
        .iter()
        .find(|rel| rel_type_ends(&rel.rel_type, "/relationships/book"))
    {
        let target = resolve_target("", &rel.target);
        if let Some(key) = package.resolve(&target)
            && package.has_entry(&key)
        {
            return Ok(key);
        }
    }
    if let Some(key) = package.override_for(CONTENT_TYPE_DESCRIPTION) {
        return Ok(key);
    }
    for key in package.keys() {
        if key.to_ascii_lowercase().ends_with("description.xml") {
            return Ok(key.to_string());
        }
    }
    for (key, bytes) in package.iter() {
        if let Some(text) = xml_text(bytes)
            && text.contains("<fb3-description")
        {
            return Ok(key.to_string());
        }
    }
    bail!("not a FictionBook3 package: no fb3-description part")
}

fn find_body(package: &Package, description_path: &str) -> Result<String> {
    let desc_rels = package
        .entry(&rels_path_for(description_path))
        .and_then(xml_text)
        .map(parse_relationships)
        .unwrap_or_default();
    if let Some(rel) = desc_rels
        .iter()
        .find(|rel| rel_type_ends(&rel.rel_type, "/relationships/body"))
    {
        let target = resolve_target(description_path, &rel.target);
        if let Some(key) = package.resolve(&target)
            && package.has_entry(&key)
        {
            return Ok(key);
        }
    }
    if let Some(key) = package.override_for(CONTENT_TYPE_BODY) {
        return Ok(key);
    }
    for key in package.keys() {
        if package
            .content_type(key)
            .is_some_and(|ct| ct.eq_ignore_ascii_case(CONTENT_TYPE_BODY))
        {
            return Ok(key.to_string());
        }
    }
    for (key, bytes) in package.iter() {
        if let Some(text) = xml_text(bytes)
            && text.contains("<fb3-body")
        {
            return Ok(key.to_string());
        }
    }
    bail!("not a FictionBook3 package: no fb3-body part")
}

fn rel_type_ends(rel_type: &str, suffix: &str) -> bool {
    rel_type.len() >= suffix.len()
        && rel_type[rel_type.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

/// The `.rels` part OPC places next to a part: `a/b/c.xml` -> `a/b/_rels/c.xml.rels`.
fn rels_path_for(part: &str) -> String {
    let part = canonical_path(part);
    match part.rsplit_once('/') {
        Some((dir, file)) => format!("{dir}/_rels/{file}.rels"),
        None => format!("_rels/{part}.rels"),
    }
}

/// Resolves a relationship target against the part that owns the relationship.
fn resolve_target(source_part: &str, target: &str) -> String {
    let target = target.trim();
    if let Some(absolute) = target.strip_prefix('/') {
        return canonical_path(absolute);
    }
    let dir = source_part
        .rsplit_once('/')
        .map(|(dir, _)| dir)
        .unwrap_or("");
    if dir.is_empty() {
        canonical_path(target)
    } else {
        canonical_path(&format!("{dir}/{target}"))
    }
}

/// Decodes percent escapes and folds `.`/`..`; the key every path is compared by.
fn canonical_path(path: &str) -> String {
    let decoded = percent_decode_str(path).decode_utf8_lossy();
    cre_book::html::normalize_path(decoded.as_ref())
}

fn xml_text(bytes: &[u8]) -> Option<&str> {
    std::str::from_utf8(bytes)
        .ok()
        .map(|text| text.trim_start_matches('\u{feff}'))
}

fn looks_like_image(bytes: &[u8]) -> bool {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G'])
        || bytes.starts_with(&[0xff, 0xd8, 0xff])
        || bytes.starts_with(b"GIF8")
        || (bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP")
        || bytes.starts_with(b"BM")
    {
        return true;
    }
    let head = &bytes[..bytes.len().min(1024)];
    String::from_utf8_lossy(head)
        .to_ascii_lowercase()
        .contains("<svg")
}

struct Renderer<'a> {
    image_ids: &'a HashMap<String, String>,
    image_paths: &'a HashMap<String, String>,
    body_dir: &'a str,
    toc: Vec<Fb3TocItem>,
    toc_enabled: bool,
    next_section_id: usize,
    next_note_id: usize,
}

impl<'a> Renderer<'a> {
    fn new(
        image_ids: &'a HashMap<String, String>,
        image_paths: &'a HashMap<String, String>,
        body_dir: &'a str,
        toc_enabled: bool,
    ) -> Self {
        Self {
            image_ids,
            image_paths,
            body_dir,
            toc: Vec::new(),
            toc_enabled,
            next_section_id: 0,
            next_note_id: 0,
        }
    }

    fn push_toc(&mut self, title: String, id: &str, depth: usize) {
        self.toc.push(Fb3TocItem {
            title,
            href: format!("#{id}"),
            depth: depth.max(1),
        });
    }

    fn section_anchor(&mut self, node: roxmltree::Node) -> String {
        if let Some(id) = node.attribute("id").filter(|id| !id.is_empty()) {
            return id.to_string();
        }
        let id = format!("fb3-sec-{}", self.next_section_id);
        self.next_section_id += 1;
        id
    }

    fn blocks_html(&mut self, parent: roxmltree::Node, depth: usize) -> String {
        let mut out = String::new();
        for child in parent.children() {
            if child.is_text() {
                let text = child.text().unwrap_or("");
                if !text.trim().is_empty() {
                    out.push_str(&escape_text(text));
                }
                continue;
            }
            if !child.is_element() {
                continue;
            }
            let html = self.block_html(child, depth);
            if !html.is_empty() {
                out.push_str(&html);
                out.push('\n');
            }
        }
        out
    }

    fn block_html(&mut self, node: roxmltree::Node, depth: usize) -> String {
        match node.tag_name().name() {
            "p" => format!(
                "<p{}{}>{}</p>",
                element_id_attr(node),
                element_style_attr(node),
                self.inline_children(node)
            ),
            "subtitle" => format!(
                "<p class=\"cre-subtitle\"{}{}>{}</p>",
                element_id_attr(node),
                element_style_attr(node),
                self.inline_children(node)
            ),
            "section" => self.section_html(node, depth + 1),
            "ol" => self.list_html(node, true, depth),
            "ul" => self.list_html(node, false, depth),
            "pre" => self.pre_html(node, depth),
            "blockquote" => self.blockquote_html(node, depth),
            "table" => self.table_html(node, depth),
            "poem" => self.poem_html(node, depth),
            "div" => self.div_html(node, depth),
            "epigraph" => self.epigraph_html(node, depth),
            "annotation" => format!(
                "<div class=\"cre-annotation\"{}>{}</div>",
                element_id_attr(node),
                self.blocks_html(node, depth)
            ),
            "title" => format!(
                "<div class=\"cre-block-title\">{}</div>",
                self.title_inline(node)
            ),
            "subscription" => self.subscription_html(node, depth),
            "br" => "<br/>".to_string(),
            "notes" => self.notes_html(node, depth),
            "paper-page-break" | "clipped" => String::new(),
            "img" => self.image_html(node),
            _ => self.inline_children(node),
        }
    }

    fn section_html(&mut self, node: roxmltree::Node, depth: usize) -> String {
        let id = self.section_anchor(node);
        let title_node = child(node, "title");
        let title_text = title_node.and_then(|title| {
            let text = collapse_text(title);
            (!text.is_empty()).then_some(text)
        });
        if self.toc_enabled
            && let Some(title) = &title_text
        {
            self.push_toc(title.clone(), &id, depth);
        }

        let mut inner = String::new();
        if let Some(title) = title_node {
            let heading = self.title_inline(title);
            if !heading.trim().is_empty() {
                let level = depth.clamp(1, 6);
                inner.push_str(&format!(
                    "<h{level} class=\"cre-section-title\">{heading}</h{level}>\n"
                ));
            }
        }
        for child in node.children() {
            if !child.is_element() {
                continue;
            }
            match child.tag_name().name() {
                "title" | "fb3-relations" | "fb3-classification" => {}
                _ => {
                    let html = self.block_html(child, depth);
                    if !html.is_empty() {
                        inner.push_str(&html);
                        inner.push('\n');
                    }
                }
            }
        }
        format!(
            "<section id=\"{}\" class=\"cre-section\">{inner}</section>",
            escape_html(&id)
        )
    }

    fn title_inline(&mut self, node: roxmltree::Node) -> String {
        let mut out = String::new();
        let mut started = false;
        for child in node.children() {
            if child.is_text() {
                let text = child.text().unwrap_or("");
                if !text.trim().is_empty() {
                    out.push_str(&escape_text(text));
                    started = true;
                }
                continue;
            }
            if !child.is_element() {
                continue;
            }
            match child.tag_name().name() {
                "p" => {
                    if started {
                        out.push_str("<br/>");
                    }
                    out.push_str(&self.inline_children(child));
                    started = true;
                }
                "br" => {
                    out.push_str("<br/>");
                    started = true;
                }
                "subscription" => {
                    if started {
                        out.push_str("<br/>");
                    }
                    let inner = self.inline_children(child);
                    out.push_str(&format!("<span class=\"cre-subscription\">{inner}</span>"));
                    started = true;
                }
                _ => {
                    out.push_str(&self.inline_node(child));
                    started = true;
                }
            }
        }
        out
    }

    fn epigraph_html(&mut self, node: roxmltree::Node, depth: usize) -> String {
        let inner = self.blocks_html(node, depth);
        format!(
            "<blockquote class=\"epigraph\"{}>{inner}</blockquote>",
            element_id_attr(node)
        )
    }

    fn list_html(&mut self, node: roxmltree::Node, ordered: bool, depth: usize) -> String {
        let tag = if ordered { "ol" } else { "ul" };
        let mut header = String::new();
        if let Some(title) = child(node, "title") {
            header.push_str(&format!(
                "<div class=\"cre-list-title\">{}</div>",
                self.title_inline(title)
            ));
        }
        for child in node.children() {
            if child.is_element() && child.tag_name().name() == "epigraph" {
                header.push_str(&self.epigraph_html(child, depth));
            }
        }
        let mut items = String::new();
        for child in node.children() {
            if !child.is_element() {
                continue;
            }
            match child.tag_name().name() {
                "li" => items.push_str(&format!(
                    "<li{}{}>{}</li>",
                    element_id_attr(child),
                    element_style_attr(child),
                    self.inline_children(child)
                )),
                "ol" => items.push_str(&format!(
                    "<li class=\"cre-nested-list\">{}</li>",
                    self.list_html(child, true, depth + 1)
                )),
                "ul" => items.push_str(&format!(
                    "<li class=\"cre-nested-list\">{}</li>",
                    self.list_html(child, false, depth + 1)
                )),
                _ => {}
            }
        }
        let id = element_id_attr(node);
        format!("{header}<{tag}{id}>{items}</{tag}>")
    }

    fn pre_html(&mut self, node: roxmltree::Node, depth: usize) -> String {
        let mut header = String::new();
        if let Some(title) = child(node, "title") {
            header.push_str(&format!(
                "<div class=\"cre-block-title\">{}</div>",
                self.title_inline(title)
            ));
        }
        for child in node.children() {
            if child.is_element() && child.tag_name().name() == "epigraph" {
                header.push_str(&self.epigraph_html(child, depth));
            }
        }
        let mut lines = String::new();
        let mut subscription = String::new();
        for child in node.children() {
            if !child.is_element() {
                continue;
            }
            match child.tag_name().name() {
                "p" => {
                    let line = self.inline_children(child);
                    lines.push_str(line.trim());
                    lines.push('\n');
                }
                "br" => lines.push('\n'),
                "subscription" => subscription = self.subscription_html(child, depth),
                _ => {}
            }
        }
        format!("{header}<pre class=\"cre-pre\">{lines}</pre>{subscription}")
    }

    fn blockquote_html(&mut self, node: roxmltree::Node, depth: usize) -> String {
        let inner = self.blocks_html(node, depth);
        format!(
            "<blockquote class=\"cre-blockquote\"{}>{inner}</blockquote>",
            element_id_attr(node)
        )
    }

    fn subscription_html(&mut self, node: roxmltree::Node, depth: usize) -> String {
        let inner = self.blocks_html(node, depth);
        format!(
            "<div class=\"cre-subscription\"{}>{inner}</div>",
            element_id_attr(node)
        )
    }

    fn notes_html(&mut self, node: roxmltree::Node, depth: usize) -> String {
        let saved = self.toc_enabled;
        self.toc_enabled = false;
        let mut inner = String::new();
        for note in node.children() {
            if !note.is_element() {
                continue;
            }
            match note.tag_name().name() {
                "title" => {
                    let heading = self.title_inline(note);
                    if !heading.trim().is_empty() {
                        let level = depth.clamp(1, 6);
                        inner.push_str(&format!(
                            "<h{level} class=\"cre-notes-title\">{heading}</h{level}>\n"
                        ));
                    }
                }
                "notebody" => {
                    let id = match note.attribute("id").filter(|id| !id.is_empty()) {
                        Some(id) => id.to_string(),
                        None => {
                            let id = format!("fb3-note-{}", self.next_note_id);
                            self.next_note_id += 1;
                            id
                        }
                    };
                    let mut body = String::new();
                    if let Some(title) = child(note, "title") {
                        let heading = self.title_inline(title);
                        if !heading.trim().is_empty() {
                            let level = (depth + 1).clamp(1, 6);
                            body.push_str(&format!(
                                "<h{level} class=\"cre-notebody-title\">{heading}</h{level}>\n"
                            ));
                        }
                    }
                    for grandchild in note.children() {
                        if !grandchild.is_element() || grandchild.tag_name().name() == "title" {
                            continue;
                        }
                        let html = self.block_html(grandchild, depth);
                        if !html.is_empty() {
                            body.push_str(&html);
                            body.push('\n');
                        }
                    }
                    inner.push_str(&format!(
                        "<div id=\"{}\" class=\"cre-notebody\">{body}</div>\n",
                        escape_html(&id)
                    ));
                }
                _ => {
                    let html = self.block_html(note, depth);
                    if !html.is_empty() {
                        inner.push_str(&html);
                        inner.push('\n');
                    }
                }
            }
        }
        self.toc_enabled = saved;
        format!(
            "<section class=\"cre-notes\"{}>{inner}</section>",
            element_id_attr(node)
        )
    }

    fn table_html(&mut self, node: roxmltree::Node, depth: usize) -> String {
        let mut header = String::new();
        for child in node.children() {
            if !child.is_element() {
                continue;
            }
            match child.tag_name().name() {
                "title" => header.push_str(&format!(
                    "<div class=\"cre-table-title\">{}</div>",
                    self.title_inline(child)
                )),
                "epigraph" => header.push_str(&self.epigraph_html(child, depth)),
                _ => {}
            }
        }
        let mut rows = String::new();
        for child in node.children() {
            if child.is_element() && child.tag_name().name() == "tr" {
                rows.push_str(&self.table_row_html(child, depth));
            }
        }
        format!(
            "{header}<table{}{}>{rows}</table>",
            element_id_attr(node),
            element_style_attr(node)
        )
    }

    fn table_row_html(&mut self, node: roxmltree::Node, depth: usize) -> String {
        let mut attrs = element_id_attr(node);
        if let Some(align @ ("left" | "right" | "center" | "justify")) =
            node.attribute("align").map(str::trim)
        {
            attrs.push_str(&format!(" align=\"{align}\""));
        }
        let mut cells = String::new();
        for cell in node.children() {
            if !cell.is_element() {
                continue;
            }
            match cell.tag_name().name() {
                "th" => cells.push_str(&self.table_cell_html(cell, "th", depth)),
                "td" => cells.push_str(&self.table_cell_html(cell, "td", depth)),
                _ => {}
            }
        }
        format!("<tr{attrs}>{cells}</tr>")
    }

    fn table_cell_html(&mut self, node: roxmltree::Node, tag: &str, depth: usize) -> String {
        let mut attrs = element_id_attr(node);
        for span in ["colspan", "rowspan"] {
            if let Some(value) = node.attribute(span)
                && !value.is_empty()
                && value.chars().all(|c| c.is_ascii_digit())
            {
                attrs.push_str(&format!(" {span}=\"{}\"", escape_html(value)));
            }
        }
        if let Some(align @ ("left" | "right" | "center" | "justify")) =
            node.attribute("align").map(str::trim)
        {
            attrs.push_str(&format!(" align=\"{align}\""));
        }
        if let Some(valign @ ("top" | "middle" | "bottom")) =
            node.attribute("valign").map(str::trim)
        {
            attrs.push_str(&format!(" valign=\"{valign}\""));
        }
        attrs.push_str(&element_style_attr(node));

        let mut inner = String::new();
        for child in node.children() {
            if child.is_text() {
                let text = child.text().unwrap_or("");
                if !text.trim().is_empty() {
                    inner.push_str(&escape_text(text));
                }
                continue;
            }
            if !child.is_element() {
                continue;
            }
            match child.tag_name().name() {
                "title" => inner.push_str(&format!(
                    "<div class=\"cre-cell-title\">{}</div>",
                    self.title_inline(child)
                )),
                "p" => inner.push_str(&format!(
                    "<p{}{}>{}</p>",
                    element_id_attr(child),
                    element_style_attr(child),
                    self.inline_children(child)
                )),
                "subtitle" => inner.push_str(&format!(
                    "<p class=\"cre-subtitle\"{}{}>{}</p>",
                    element_id_attr(child),
                    element_style_attr(child),
                    self.inline_children(child)
                )),
                "br" => inner.push_str("<br/>"),
                "subscription" => {
                    inner.push_str(&self.subscription_html(child, depth));
                    inner.push('\n');
                }
                "ol" | "ul" | "pre" | "blockquote" | "table" | "poem" | "div" | "epigraph"
                | "annotation" | "notes" => {
                    let html = self.block_html(child, depth);
                    if !html.is_empty() {
                        inner.push_str(&html);
                        inner.push('\n');
                    }
                }
                _ => inner.push_str(&self.inline_node(child)),
            }
        }
        format!("<{tag}{attrs}>{inner}</{tag}>")
    }

    fn poem_html(&mut self, node: roxmltree::Node, depth: usize) -> String {
        let mut inner = String::new();
        for child in node.children() {
            if !child.is_element() {
                continue;
            }
            match child.tag_name().name() {
                "title" => inner.push_str(&format!(
                    "<div class=\"cre-poem-title\">{}</div>",
                    self.title_inline(child)
                )),
                "stanza" => inner.push_str(&self.stanza_html(child, depth)),
                "epigraph" => inner.push_str(&self.epigraph_html(child, depth)),
                "subscription" => inner.push_str(&self.subscription_html(child, depth)),
                _ => {}
            }
        }
        format!("<div class=\"poem\"{}>{inner}</div>", element_id_attr(node))
    }

    fn stanza_html(&mut self, node: roxmltree::Node, depth: usize) -> String {
        let mut inner = String::new();
        for child in node.children() {
            if !child.is_element() {
                continue;
            }
            match child.tag_name().name() {
                "title" => inner.push_str(&format!(
                    "<div class=\"cre-stanza-title\">{}</div>",
                    self.title_inline(child)
                )),
                "epigraph" => inner.push_str(&self.epigraph_html(child, depth)),
                "p" => inner.push_str(&format!(
                    "<div class=\"cre-v\"{}>{}</div>",
                    element_id_attr(child),
                    self.inline_children(child)
                )),
                "br" => inner.push_str("<br/>"),
                "subscription" => inner.push_str(&self.subscription_html(child, depth)),
                _ => {
                    let html = self.block_html(child, depth);
                    inner.push_str(&html);
                }
            }
        }
        format!(
            "<div class=\"stanza\"{}>{inner}</div>",
            element_id_attr(node)
        )
    }

    fn div_html(&mut self, node: roxmltree::Node, depth: usize) -> String {
        let style = div_style(node);
        let mut inner = String::new();
        for child in node.children() {
            if !child.is_element() {
                continue;
            }
            match child.tag_name().name() {
                "title" => inner.push_str(&format!(
                    "<div class=\"cre-block-title\">{}</div>",
                    self.title_inline(child)
                )),
                "marker" => {
                    let mut marker = String::new();
                    for node in child.children().filter(|node| node.is_element()) {
                        marker.push_str(&self.image_html(node));
                    }
                    inner.push_str(&format!("<span class=\"cre-marker\">{marker}</span>"));
                }
                _ => {
                    let html = self.block_html(child, depth);
                    if !html.is_empty() {
                        inner.push_str(&html);
                        inner.push('\n');
                    }
                }
            }
        }
        format!(
            "<div class=\"cre-div\"{}{style}>{inner}</div>",
            element_id_attr(node)
        )
    }

    fn inline_children(&mut self, node: roxmltree::Node) -> String {
        node.children()
            .map(|child| self.inline_node(child))
            .collect()
    }

    fn inline_node(&mut self, node: roxmltree::Node) -> String {
        if node.is_text() {
            return escape_text(node.text().unwrap_or(""));
        }
        if !node.is_element() {
            return String::new();
        }
        match node.tag_name().name() {
            "strong" => format!("<strong>{}</strong>", self.inline_children(node)),
            "em" | "emphasis" => format!("<em>{}</em>", self.inline_children(node)),
            "strikethrough" => format!("<s>{}</s>", self.inline_children(node)),
            "sub" => format!("<sub>{}</sub>", self.inline_children(node)),
            "sup" => format!("<sup>{}</sup>", self.inline_children(node)),
            "code" => format!("<code>{}</code>", self.inline_children(node)),
            "underline" => format!("<u>{}</u>", self.inline_children(node)),
            "spacing" => format!(
                "<span class=\"cre-spacing\">{}</span>",
                self.inline_children(node)
            ),
            "smallcaps" => format!(
                "<span class=\"cre-smallcaps\">{}</span>",
                self.inline_children(node)
            ),
            "span" => {
                let inner = self.inline_children(node);
                match node
                    .attribute("class")
                    .map(str::trim)
                    .filter(|class| !class.is_empty())
                {
                    Some(class) => {
                        format!("<span class=\"{}\">{inner}</span>", escape_html(class))
                    }
                    None => format!("<span>{inner}</span>"),
                }
            }
            "note" => {
                let inner = self.inline_children(node);
                let href = attr_local(node, "href").unwrap_or("").trim();
                if href.is_empty() {
                    inner
                } else {
                    format!(
                        "<a class=\"cre-note\" href=\"#{}\">{inner}</a>",
                        escape_html(href.trim_start_matches('#'))
                    )
                }
            }
            "a" => {
                let href = attr_local(node, "href").unwrap_or("");
                let inner = self.inline_children(node);
                format!("<a href=\"{}\">{inner}</a>", escape_html(href))
            }
            "img" => self.image_html(node),
            "br" => "<br/>".to_string(),
            "paper-page-break" => String::new(),
            _ => self.inline_children(node),
        }
    }

    fn image_html(&mut self, node: roxmltree::Node) -> String {
        let src = node.attribute("src").map(str::trim).unwrap_or("");
        if src.is_empty() {
            return String::new();
        }
        let alt = node.attribute("alt").map(str::trim).unwrap_or("");
        let style = sizing_style_attr(node);
        let title = node
            .attribute("title")
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .map(|title| format!(" title=\"{}\"", escape_html(title)))
            .unwrap_or_default();
        match self.resolve_image(src) {
            Some(key) => {
                let encoded = escape_html(&encode_path(&key));
                format!(
                    "<img src=\"cre://binary/{encoded}\" alt=\"{}\"{title}{style}>",
                    escape_html(alt)
                )
            }
            None => {
                let shown = if alt.is_empty() {
                    format!("[missing image: {src}]")
                } else {
                    alt.to_string()
                };
                format!(
                    "<img src=\"cre://binary/{}\" alt=\"{}\"{title}{style}>",
                    escape_html(&encode_path(src)),
                    escape_html(&shown)
                )
            }
        }
    }

    fn resolve_image(&self, src: &str) -> Option<String> {
        let src = src.trim();
        if let Some(found) = self.image_ids.get(src) {
            return Some(found.clone());
        }
        let fragment = src.trim_start_matches('#').trim();
        if let Some(found) = self.image_ids.get(fragment) {
            return Some(found.clone());
        }
        let target = if let Some(absolute) = fragment.strip_prefix('/') {
            canonical_path(absolute)
        } else if self.body_dir.is_empty() {
            canonical_path(fragment)
        } else {
            canonical_path(&format!("{}/{fragment}", self.body_dir))
        };
        self.image_paths.get(&target.to_ascii_lowercase()).cloned()
    }
}

fn element_id_attr(node: roxmltree::Node) -> String {
    match node.attribute("id") {
        Some(id) if !id.is_empty() => format!(" id=\"{}\"", escape_html(id)),
        _ => String::new(),
    }
}

fn element_style_attr(node: roxmltree::Node) -> String {
    match node.attribute("style") {
        Some(style) if !style.trim().is_empty() => {
            format!(" style=\"{}\"", escape_html(style))
        }
        _ => String::new(),
    }
}

fn is_css_size(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.' || c == '%' || c.is_ascii_alphabetic())
}

fn sizing_style_attr(node: roxmltree::Node) -> String {
    let mut decls = Vec::new();
    for prop in ["width", "min-width", "max-width"] {
        if let Some(value) = node.attribute(prop) {
            let value = value.trim();
            if is_css_size(value) {
                decls.push(format!("{prop}: {value}"));
            }
        }
    }
    if decls.is_empty() {
        String::new()
    } else {
        format!(" style=\"{}\"", escape_html(&decls.join("; ")))
    }
}

fn div_style(node: roxmltree::Node) -> String {
    let mut decls: Vec<String> = Vec::new();
    if let Some(align @ ("left" | "right" | "center" | "justify")) =
        node.attribute("align").map(str::trim)
    {
        decls.push(format!("text-align: {align}"));
    }
    if let Some(float) = node.attribute("float").map(str::trim) {
        match float {
            "left" => decls.push("float: left".to_string()),
            "right" => decls.push("float: right".to_string()),
            "center" => {
                decls.push("margin-left: auto".to_string());
                decls.push("margin-right: auto".to_string());
                decls.push("text-align: center".to_string());
            }
            _ => {}
        }
    }
    for prop in ["width", "min-width", "max-width"] {
        if let Some(value) = node.attribute(prop) {
            let value = value.trim();
            if is_css_size(value) {
                decls.push(format!("{prop}: {value}"));
            }
        }
    }
    if node
        .attribute("border")
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("true"))
    {
        decls.push("border: 1px solid #888".to_string());
        decls.push("padding: 0.3em".to_string());
    }
    if decls.is_empty() {
        String::new()
    } else {
        format!(" style=\"{}\"", escape_html(&decls.join("; ")))
    }
}

/// An attribute by local name, whatever its namespace (`href` matches `xlink:href`).
fn attr_local<'a, 'input>(node: roxmltree::Node<'a, 'input>, name: &str) -> Option<&'a str> {
    node.attributes()
        .find(|attr| attr.name() == name)
        .map(|attr| attr.value())
}

fn child<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
    name: &str,
) -> Option<roxmltree::Node<'a, 'input>> {
    node.children()
        .find(|node| node.is_element() && node.tag_name().name() == name)
}

fn simple_text(node: roxmltree::Node) -> Option<String> {
    let text = node
        .descendants()
        .filter(|node| node.is_text())
        .filter_map(|node| node.text())
        .collect::<Vec<_>>()
        .join(" ");
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!collapsed.is_empty()).then_some(collapsed)
}

fn collapse_text(node: roxmltree::Node) -> String {
    let text = node
        .descendants()
        .filter(|node| node.is_text())
        .filter_map(|node| node.text())
        .collect::<Vec<_>>()
        .join(" ");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(list: &[(&str, &[u8])]) -> HashMap<String, Vec<u8>> {
        list.iter()
            .map(|(name, bytes)| ((*name).to_string(), bytes.to_vec()))
            .collect()
    }

    fn minimal_entries(body: &str, extra: &[(&str, &[u8])]) -> HashMap<String, Vec<u8>> {
        let content_types = br#"<?xml version="1.0"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="png" ContentType="image/png"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/fb3/description.xml" ContentType="application/fb3-description+xml"/>
  <Override PartName="/fb3/body.xml" ContentType="application/fb3-body+xml"/>
</Types>"#;
        let root_rels = br#"<?xml version="1.0"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://www.fictionbook.org/FictionBook3/relationships/Book" Target="fb3/description.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/thumbnail" Target="fb3/img/cover.png"/>
</Relationships>"#;
        let description = br#"<?xml version="1.0" encoding="UTF-8"?>
<fb3-description xmlns="http://www.fictionbook.org/FictionBook3/description" id="b1" version="1.0">
  <title><main>Test Book</main><sub>A subtitle</sub></title>
  <sequence id="s1" number="2"><title><main>Test Series</main></title></sequence>
  <fb3-relations>
    <subject id="a1" link="author"><title><main>Ignored Name</main></title><first-name>Jane</first-name><last-name>Doe</last-name></subject>
    <subject id="a2" link="author"><title><main>Second Author</main></title></subject>
    <subject id="a3" link="illustrator"><title><main>Not An Author</main></title></subject>
  </fb3-relations>
  <fb3-classification><subject>fiction</subject></fb3-classification>
  <lang>en</lang>
  <paper-publish-info title="Test Book" publisher="Test Press"><isbn>978-0-00-000000-0</isbn></paper-publish-info>
  <annotation><p>An <strong>annotated</strong> book.</p></annotation>
</fb3-description>"#;
        let description_rels = br#"<?xml version="1.0"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://www.fictionbook.org/FictionBook3/relationships/body" Target="body.xml"/>
</Relationships>"#;
        let body_rels = br#"<?xml version="1.0"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="img1" Type="http://www.fictionbook.org/FictionBook3/relationships/image" Target="img/pic.png"/>
</Relationships>"#;
        let cover_png: &[u8] = &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        let pic_png: &[u8] = &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 1];
        let mut all: HashMap<String, Vec<u8>> = entries(&[
            ("[Content_Types].xml", content_types),
            ("_rels/.rels", root_rels),
            ("fb3/description.xml", description),
            ("fb3/_rels/description.xml.rels", description_rels),
            ("fb3/body.xml", body.as_bytes()),
            ("fb3/_rels/body.xml.rels", body_rels),
            ("fb3/img/cover.png", cover_png),
            ("fb3/img/pic.png", pic_png),
        ]);
        for (name, bytes) in extra {
            all.insert((*name).to_string(), bytes.to_vec());
        }
        all
    }

    #[test]
    fn reads_opc_metadata_and_body() {
        let body = r#"<?xml version="1.0" encoding="UTF-8"?>
<fb3-body xmlns="http://www.fictionbook.org/FictionBook3/body" xmlns:xlink="http://www.w3.org/1999/xlink" id="h1">
  <title><p>Fancy <strong>Title</strong></p></title>
  <section id="sec-1">
    <title><p>Chapter One</p></title>
    <p>Hello <em>world</em>.<img src="img1"/></p>
    <section id="sec-1-1"><title><p>Nested</p></title><p>Inner.</p></section>
  </section>
  <notes><title><p>Notes</p></title><notebody id="n_1"><title><p>1</p></title><p>Note text.</p></notebody></notes>
  <p>After <note href="n_1">marker</note>.</p>
</fb3-body>"#;
        let book = Fb3Book::from_entries(minimal_entries(body, &[])).unwrap();
        assert_eq!(book.title.as_deref(), Some("Test Book"));
        assert_eq!(book.creator.as_deref(), Some("Jane Doe, Second Author"));
        assert_eq!(book.language.as_deref(), Some("en"));
        assert_eq!(book.series.as_deref(), Some("Test Series"));
        assert_eq!(book.isbn.as_deref(), Some("978-0-00-000000-0"));
        assert_eq!(book.publisher.as_deref(), Some("Test Press"));
        assert_eq!(book.cover_image.as_deref(), Some("fb3/img/cover.png"));
        assert!(
            book.description
                .as_deref()
                .unwrap()
                .contains("<strong>annotated</strong>")
        );
        assert!(book.binary.contains_key("fb3/img/pic.png"));

        let opts = Fb3HtmlOptions::default();
        let (body_html, toc) = book.to_body_html_with_toc(&opts).unwrap();
        assert!(
            body_html.contains("<h1 class=\"cre-title\">Fancy <strong>Title</strong></h1>"),
            "{body_html}"
        );
        assert!(
            body_html.contains("cre://binary/fb3/img/pic.png"),
            "{body_html}"
        );
        assert!(
            body_html.contains("class=\"cre-note\" href=\"#n_1\""),
            "{body_html}"
        );
        assert!(
            body_html.contains("id=\"n_1\" class=\"cre-notebody\""),
            "{body_html}"
        );
        let titles: Vec<&str> = toc.iter().map(|item| item.title.as_str()).collect();
        assert_eq!(titles, ["Fancy Title", "Chapter One", "Nested"]);
        let depths: Vec<usize> = toc.iter().map(|item| item.depth).collect();
        assert_eq!(depths, [1, 1, 2]);
        assert!(toc.iter().all(|item| item.title != "Notes"));
    }

    #[test]
    fn resolves_opc_paths_case_insensitively_with_percent_encoding() {
        // Mirrors the FB3 project's Hardcore_file_structure.fb3 layout:
        // percent-encoded names, upper-case directory/rels names, `..` and
        // `./` in targets, and extension-less overridden image names.
        let content_types = r#"<?xml version="1.0"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="png" ContentType="image/png"/>
  <Override PartName="/%D1%84%D0%B13/foo/meta.xml" ContentType="application/fb3-description+xml"/>
  <Override PartName="/%D0%BA%D0%BD%D0%B8%D0%B3%D0%B0" ContentType="application/fb3-body+xml"/>
  <Override PartName="/Pictures/j.o.p.a.jPeG" ContentType="image/svg+xml"/>
  <Override PartName="/Pictures/MyPictures/imge91e" ContentType="image/jpeg"/>
</Types>"#;
        let root_rels = r#"<?xml version="1.0"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId0" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/thumbnail" Target="cover/thumb.svg"/>
  <Relationship Id="rId2" Type="http://www.fictionbook.org/FictionBook3/relationships/Book" Target="%D1%84%D0%B13/FOO/meta.xml"/>
</Relationships>"#;
        let description = r#"<?xml version="1.0"?>
<fb3-description xmlns="http://www.fictionbook.org/FictionBook3/description" id="b1" version="1.0">
  <title><main>Hardcore</main></title>
  <fb3-relations><subject id="a1" link="author"><title><main>A</main></title><last-name>Author</last-name></subject></fb3-relations>
  <lang>ru</lang>
</fb3-description>"#;
        let desc_rels = r#"<?xml version="1.0"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId0" Type="http://www.fictionbook.org/FictionBook3/relationships/body" Target="../../%D0%BA%D0%BD%D0%B8%D0%B3%D0%B0"/>
</Relationships>"#;
        let body = r#"<?xml version="1.0"?>
<fb3-body xmlns="http://www.fictionbook.org/FictionBook3/body" xmlns:xlink="http://www.w3.org/1999/xlink" id="h1">
  <section id="s1"><title><p>Mark</p></title><p>Hardcore body <img src="really_it_is_svg"/><img src="img3"/></p></section>
</fb3-body>"#;
        let body_rels = r#"<?xml version="1.0"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="really_it_is_svg" Type="http://www.fictionbook.org/FictionBook3/relationships/image" Target="./Pictures/j.o.p.a.jPeG"/>
  <Relationship Id="img3" Type="http://www.fictionbook.org/FictionBook3/relationships/image" Target="Pictures/MyPictures/imge91e"/>
</Relationships>"#;
        let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1\" height=\"1\"/>";
        let jpeg = &[0xff, 0xd8, 0xff, 0xe0, 1, 2, 3][..];
        let thumb = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1\" height=\"1\"/>";
        let raw = entries(&[
            ("[Content_Types].xml", content_types.as_bytes()),
            ("_rels/.rels", root_rels.as_bytes()),
            ("%D1%84%D0%B13/foo/meta.xml", description.as_bytes()),
            (
                "%D1%84%D0%B13/foo/_RELS/META.XML.RELS",
                desc_rels.as_bytes(),
            ),
            ("%D0%BA%D0%BD%D0%B8%D0%B3%D0%B0", body.as_bytes()),
            (
                "_rels/%D0%BA%D0%BD%D0%B8%D0%B3%D0%B0.rels",
                body_rels.as_bytes(),
            ),
            ("cover/thumb.SVG", thumb),
            ("Pictures/j.o.p.a.jPeG", svg),
            ("Pictures/MyPictures/imge91e", jpeg),
        ]);
        let book = Fb3Book::from_entries(raw).unwrap();
        assert_eq!(book.title.as_deref(), Some("Hardcore"));
        assert_eq!(book.creator.as_deref(), Some("Author"));
        assert_eq!(book.cover_image.as_deref(), Some("cover/thumb.SVG"));
        let html = book.to_html(&Fb3HtmlOptions::default()).unwrap();
        assert!(html.contains("Hardcore body"), "{html}");
        assert!(
            html.contains("cre://binary/Pictures/j.o.p.a.jPeG"),
            "{html}"
        );
        assert!(
            html.contains("cre://binary/Pictures/MyPictures/imge91e"),
            "{html}"
        );
    }

    #[test]
    fn renders_fb3_blocks_and_inline_styles() {
        let body = r##"<?xml version="1.0"?>
<fb3-body xmlns="http://www.fictionbook.org/FictionBook3/body" xmlns:xlink="http://www.w3.org/1999/xlink" id="h1">
  <section id="s1">
    <title><p>Blocks</p><p>Second line</p></title>
    <epigraph><p>Quote</p><subscription><p>Author</p></subscription></epigraph>
    <subtitle>Not <strong>in</strong> toc</subtitle>
    <p id="p1"><strong>b</strong><em>i</em><strikethrough>s</strikethrough><sub>x</sub><sup>y</sup><code>c</code><underline>u</underline><spacing>w</spacing><smallcaps>sc</smallcaps><span class="cls">sp</span></p>
    <ol><title><p>List title</p></title><li>One</li><ul><title><p>Inner</p></title><li>Nested</li></ul></ol>
    <pre><title><p>Code</p></title><p>line 1</p><p>line 2</p></pre>
    <blockquote><title><p>Cite</p></title><p>Quoted</p></blockquote>
    <div id="d1" align="center" width="80%" border="true"><title><p>Div title</p></title><marker><img src="img1"/></marker><p>Inside div</p><subscription><p>Caption</p></subscription></div>
    <table id="t1"><title><p>Table title</p></title><tr align="center"><th colspan="2">Head</th></tr><tr><td rowspan="2" align="right" valign="bottom">Cell <p>x</p></td><td>B</td></tr></table>
    <poem id="pm"><title><p>Poem</p></title><stanza><title><p>Stanza title</p></title><p>line one</p><p>line two</p></stanza><subscription><p>Poet</p></subscription></poem>
    <p>Broken<a xlink:href="#p1">link</a><img src="missing"/></p>
  </section>
</fb3-body>"##;
        let book = Fb3Book::from_entries(minimal_entries(body, &[])).unwrap();
        let (html, toc) = book
            .to_body_html_with_toc(&Fb3HtmlOptions::default())
            .unwrap();
        let titles: Vec<&str> = toc.iter().map(|item| item.title.as_str()).collect();
        assert_eq!(titles, ["Blocks Second line"]);
        assert!(
            html.contains("<h1 class=\"cre-title\">Test Book</h1>"),
            "{html}"
        );
        assert!(
            html.contains("<h1 class=\"cre-section-title\">Blocks<br/>Second line</h1>"),
            "{html}"
        );
        assert!(
            html.contains("<blockquote class=\"epigraph\"><p>Quote</p>"),
            "{html}"
        );
        assert!(
            html.contains("<p class=\"cre-subtitle\">Not <strong>in</strong> toc</p>"),
            "{html}"
        );
        assert!(
            html.contains("<p id=\"p1\"><strong>b</strong><em>i</em><s>s</s><sub>x</sub><sup>y</sup><code>c</code><u>u</u><span class=\"cre-spacing\">w</span><span class=\"cre-smallcaps\">sc</span><span class=\"cls\">sp</span></p>"),
            "{html}"
        );
        assert!(
            html.contains("<div class=\"cre-list-title\">List title</div><ol><li>One</li><li class=\"cre-nested-list\"><div class=\"cre-list-title\">Inner</div><ul><li>Nested</li></ul></li></ol>"),
            "{html}"
        );
        assert!(
            html.contains("<pre class=\"cre-pre\">line 1\nline 2\n</pre>"),
            "{html}"
        );
        assert!(
            html.contains(
                "<blockquote class=\"cre-blockquote\"><div class=\"cre-block-title\">Cite</div>"
            ),
            "{html}"
        );
        assert!(
            html.contains("<div class=\"cre-div\" id=\"d1\" style=\"text-align: center; width: 80%; border: 1px solid #888; padding: 0.3em\"><div class=\"cre-block-title\">Div title</div><span class=\"cre-marker\"><img src=\"cre://binary/fb3/img/pic.png\""),
            "{html}"
        );
        assert!(
            html.contains("<div class=\"cre-subscription\"><p>Caption</p>"),
            "{html}"
        );
        assert!(
            html.contains("<table id=\"t1\"><tr align=\"center\"><th colspan=\"2\">Head</th></tr><tr><td rowspan=\"2\" align=\"right\" valign=\"bottom\">Cell <p>x</p>"),
            "{html}"
        );
        assert!(html.contains("<td>B</td>"), "{html}");
        assert!(html.contains("<div class=\"poem\" id=\"pm\">"), "{html}");
        assert!(
            html.contains("<div class=\"cre-v\">line one</div>"),
            "{html}"
        );
        assert!(html.contains("<a href=\"#p1\">link</a>"), "{html}");
        assert!(html.contains("alt=\"[missing image: missing]\""), "{html}");
    }

    #[test]
    fn rejects_non_fb3_packages() {
        let err = Fb3Book::from_entries(entries(&[("mimetype", b"application/epub+zip")]))
            .err()
            .unwrap()
            .to_string();
        assert!(err.contains("not a FictionBook3 package"), "{err}");
    }
}

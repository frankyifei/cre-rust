use std::collections::HashMap;
use std::ffi::c_int;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::Ordering;

use cre_lib::{Document, DocumentFormat, DocumentOptions};
use mlua::ffi as lua;
use mlua::lua_State;

mod bridge_helpers;
pub(crate) use bridge_helpers::*;
mod ffi;

pub(crate) use ffi::{
    GAMMA_INDEX, find_font_face, font_family_paths, font_family_style_paths, gamma_level_for_index,
};

pub(crate) const CREDOC: &[u8] = b"credocument\0";
pub(crate) const CREIMAGE: &[u8] = b"creimage\0";
pub(crate) const INDEX: &[u8] = b"__index\0";

/// Text-bearing elements the reader's typography rules apply to.
const TEXT_ELEMENTS: &str = "body, div, p, span, li, td, th, h1, h2, h3, h4, h5, h6";

/// OpenType features crengine's HarfBuzz light mode omits (ligatures,
/// contextual and required substitutions, fractions, alternates). HarfRust
/// always shapes with the full pipeline, so the reader's kerning modes are
/// approximated by switching these features off.
const LIGHT_OMITTED_FEATURES: [&str; 17] = [
    "liga", "rlig", "clig", "ccmp", "calt", "rclt", "rvrn", "ltra", "ltrm", "rtla", "rtlm", "frac",
    "numr", "dnom", "rand", "trak", "vert",
];

#[repr(C)]
pub(crate) struct BlitBuffer {
    w: u32,
    pixel_stride: u32,
    h: u32,
    stride: usize,
    data: *mut u8,
    config: u8,
}

#[derive(Clone)]
struct PageMapEntry {
    page: usize,
    xpointer: String,
    doc_y: i64,
    label: String,
}

struct Doc {
    inner: Option<Document>,
    width: u32,
    height: u32,
    layout_height: u32,
    margins: (i32, i32, i32, i32),
    font_face: String,
    /// Canonical family of the selected face, for font files that hold several
    /// families (TTC/OTC collections).
    font_family: Option<String>,
    font_path: Option<PathBuf>,
    font_size: i32,
    path: Option<PathBuf>,
    /// Error text of the last failed `open`, consumed by `doc_load` after the
    /// temporary borrow ends so Lua callbacks can re-enter document methods.
    open_error: Option<String>,
    last_range: Option<(String, String)>,
    last_boxes: Vec<cre_lib::TextBox>,
    properties: HashMap<String, String>,
    alt_properties: HashMap<String, String>,
    view_mode: i32,
    visible_page_count: i32,
    header_height: i32,
    interline: i32,
    stylesheet: String,
    embedded_stylesheet_enabled: bool,
    /// Whether the book's own `@font-face` fonts are used
    /// (`crengine.doc.embedded.fonts.enabled`). Off means a relayout without
    /// the rules, which falls back to the reader's font.
    embedded_fonts_enabled: bool,
    background_color: String,
    background_color_value: u32,
    background_image: String,
    battery: i32,
    partial_rerendering: bool,
    rerender_count: usize,
    history: Vec<String>,
    history_index: usize,
    page_map: Vec<PageMapEntry>,
    page_map_source: String,
    page_map_chars: usize,
    render_dpi: u32,
    scale_font_with_dpi: bool,
    highlight: Option<(String, String)>,
    callback: Option<c_int>,
    render_requested: bool,
    font_data_cache: Vec<cre_lib::FontBlob>,
    font_cache_paths: Vec<PathBuf>,
    render_state_snapshot: String,
    /// Set when a setting changed something layout depends on. The rebuild is
    /// deferred to the next call that reads the layout, so applying a batch of
    /// settings (font size, margins, interline, dpi, ...) costs one rebuild
    /// instead of one per setting.
    needs_relayout: bool,
    /// Set when the document was parsed but its pages are not laid out yet.
    /// KOReader applies every reading setting between loadDocument and
    /// renderDocument, so laying out during the load would use the defaults
    /// and force a second layout afterwards.
    needs_layout: bool,
    /// The page map is derived from the layout and must be rebuilt after it.
    page_map_stale: bool,
}

/// `cre.newDocView` view modes, matching cre.cpp.
pub(crate) const SCROLL_VIEW_MODE: i32 = 0;
pub(crate) const PAGE_VIEW_MODE: i32 = 1;

impl Doc {
    fn new(width: u32, height: u32, view_mode: i32) -> Self {
        Self {
            inner: None,
            width: width.max(1),
            height: height.max(1),
            layout_height: 100_000,
            margins: (0, 0, 0, 0),
            font_face: "Noto Serif".to_string(),
            font_family: None,
            font_path: None,
            font_size: 22,
            path: None,
            open_error: None,
            last_range: None,
            last_boxes: Vec::new(),
            properties: HashMap::new(),
            alt_properties: HashMap::new(),
            view_mode: if view_mode == SCROLL_VIEW_MODE {
                SCROLL_VIEW_MODE
            } else {
                PAGE_VIEW_MODE
            },
            visible_page_count: 1,
            header_height: 0,
            interline: 100,
            stylesheet: String::new(),
            embedded_stylesheet_enabled: true,
            embedded_fonts_enabled: true,
            background_color: String::new(),
            background_color_value: 0xFF_FFFF,
            background_image: String::new(),
            battery: 0,
            partial_rerendering: false,
            rerender_count: 0,
            history: Vec::new(),
            history_index: 0,
            page_map: Vec::new(),
            page_map_source: String::new(),
            page_map_chars: 0,
            render_dpi: 96,
            scale_font_with_dpi: false,
            highlight: None,
            callback: None,
            render_requested: false,
            font_data_cache: Vec::new(),
            font_cache_paths: Vec::new(),
            render_state_snapshot: String::new(),
            needs_relayout: false,
            needs_layout: false,
            page_map_stale: false,
        }
    }

    /// Points the document at the face a name resolves to (or just at the
    /// name, so a later family match can pick it up), and relayouts when that
    /// changed.
    fn assign_font_face(&mut self, face: String) {
        let selected = find_font_face(&face, false, false);
        let font_path = selected.as_ref().map(|font| font.path.clone());
        let font_family = selected
            .as_ref()
            .map(|font| font.family.clone())
            .or_else(|| (!face.trim().is_empty()).then(|| face.clone()));
        let changed = self.font_face != face
            || self.font_path != font_path
            || self.font_family != font_family;
        self.font_face = face;
        self.font_path = font_path;
        self.font_family = font_family;
        if changed && self.inner.is_some() {
            self.relayout();
        }
    }

    fn render_viewport_scale(&self) -> f32 {
        if self.render_dpi == 0 || self.render_dpi == 96 {
            1.0
        } else {
            (self.render_dpi as f32) / 96.0
        }
    }

    fn effective_font_size(&self) -> i32 {
        let requested = self.font_size.max(1);
        if !self.scale_font_with_dpi {
            return requested;
        }
        let scale = self.render_viewport_scale();
        if scale == 1.0 {
            return requested;
        }
        let scaled = ((requested as f32) * scale).round() as i32;
        scaled.clamp(1, 512)
    }

    fn render_font_css_size(&self) -> f32 {
        let requested = self.font_size.max(1) as f32;
        let scale = self.render_viewport_scale();
        if self.scale_font_with_dpi || scale == 1.0 {
            return requested;
        }
        requested / scale
    }

    fn font_feature_css(&self) -> String {
        // `chws` squeezes CJK punctuation and spacing marks, which is what
        // crengine's character-width handling does. `halt` (alternate
        // half-widths) is deliberately not enabled: it also changes Latin
        // punctuation and some spacing glyphs to half an em, which crengine
        // never does.
        let mut features: Vec<String> = vec![r#""chws" 1"#.to_string()];
        // Only modes weaker than HarfRust's default shaping add features, and
        // they must win over the book's own `font-feature-settings`.
        let mut forced = false;
        match self.int_property("font.kerning.mode") {
            // off: no pair kerning and none of the substitution features.
            Some(0) => {
                features.push(r#""kern" 0"#.to_string());
                features.extend(
                    LIGHT_OMITTED_FEATURES
                        .iter()
                        .chain(&["mark", "mkmk", "curs", "locl"])
                        .map(|tag| format!(r#""{tag}" 0"#)),
                );
                forced = true;
            }
            // fast: FreeType kerning without ligatures or complex shaping.
            Some(1) => {
                features.push(r#""kern" 1"#.to_string());
                features.extend(
                    LIGHT_OMITTED_FEATURES
                        .iter()
                        .chain(&["mark", "mkmk", "curs", "locl"])
                        .map(|tag| format!(r#""{tag}" 0"#)),
                );
                forced = true;
            }
            // good: HarfBuzz light — kerning and mark positioning, no
            // ligatures or substitutions.
            Some(2) => {
                for tag in ["kern", "mark", "mkmk", "curs", "locl"] {
                    features.push(format!(r#""{tag}" 1"#));
                }
                features.extend(
                    LIGHT_OMITTED_FEATURES
                        .iter()
                        .map(|tag| format!(r#""{tag}" 0"#)),
                );
                forced = true;
            }
            // best (and unset): HarfRust's defaults already enable kerning and
            // standard ligatures, like crengine's full HarfBuzz mode.
            _ => {}
        }
        let declaration = format!("font-feature-settings: {}", features.join(", "));
        if forced {
            format!("{TEXT_ELEMENTS} {{ {declaration} !important; }}")
        } else {
            format!("{TEXT_ELEMENTS} {{ {declaration}; }}")
        }
    }

    /// The reader's settings that are expressed as CSS, plus the reader's own
    /// stylesheet (the "Style" menu choice and the style tweaks).
    ///
    /// Every KOReader property that has a CSS counterpart is handled in
    /// [`Doc::properties_css`]; this only joins the result with the stylesheet.
    fn settings_stylesheet(&self) -> String {
        let settings_css = self.properties_css().join("\n");
        if self.stylesheet.is_empty() {
            return settings_css;
        }
        if settings_css.is_empty() {
            return self.stylesheet.clone();
        }
        format!("{}\n{}", settings_css, self.stylesheet)
    }

    /// CSS for the reader properties, in one place.
    ///
    /// KOReader configures the engine through crengine properties. Those that
    /// are CSS in disguise are collected here, so adding one means adding a
    /// block below rather than editing several call sites. The rest are
    /// handled by `Doc::apply_int_property` / `Doc::apply_string_property`
    /// (state changes) and by the renderer (paint-only ones).
    ///
    /// | property | rule |
    /// | --- | --- |
    /// | `crengine.interline.space` | `line-height` on the text elements |
    /// | `font.face.base.weight`, `font.face.weight.embolden` | `font-weight` |
    /// | `crengine.style.space.width.scale.percent` | `word-spacing` |
    /// | `crengine.style.max.added.letter.spacing.percent` | `letter-spacing` |
    fn properties_css(&self) -> Vec<String> {
        let text_elements = TEXT_ELEMENTS;
        let mut rules: Vec<String> = Vec::new();
        let feature_css = self.font_feature_css();
        if !feature_css.is_empty() {
            rules.push(feature_css);
        }
        if self.interline != 100 {
            let percent = self.interline.clamp(1, 1000);
            let line_height = (((percent as f32) / 100.0) * 1.2).clamp(0.2, 10.0);
            rules.push(format!(
                "{text_elements} {{ line-height: {line_height:.3} !important; }}"
            ));
        }
        if let Some(weight) = self
            .int_property("font.face.base.weight")
            .or_else(|| self.int_property("font.face.weight.embolden"))
            && (1..=1000).contains(&weight)
            && weight != 400
        {
            rules.push(format!(
                "{text_elements} {{ font-weight: {weight} !important; }}"
            ));
        }
        // Word Spacing: `word-spacing` takes a length that is *added* to the
        // space glyph, while crengine scales the glyph itself, so the scale is
        // approximated from a typical 0.25em space. The companion
        // `crengine.style.space.condensing.percent` (shrink spaces to fit more
        // words) has no CSS counterpart and is left to the engine one day.
        if let Some(percent) = self.int_property("crengine.style.space.width.scale.percent")
            && percent != 100
        {
            let extra_em = (percent as f32 - 100.0) / 100.0 * 0.25;
            rules.push(format!(
                "{text_elements} {{ word-spacing: {extra_em:.4}em !important; }}"
            ));
        }
        // Word Expansion: crengine caps how much letter spacing it may add to
        // justify a line, so this is a maximum; CSS applies it to every
        // character of the matched elements.
        if let Some(percent) = self.int_property("crengine.style.max.added.letter.spacing.percent")
            && percent > 0
        {
            let letter_em = percent as f32 / 100.0;
            rules.push(format!(
                "{text_elements} {{ letter-spacing: {letter_em:.4}em !important; }}"
            ));
        }
        rules
    }

    pub(crate) fn render_font_gamma(&self) -> f32 {
        if let Some(value) = self.properties.get("font.gamma")
            && let Ok(gamma) = value.trim().parse::<f32>()
        {
            return gamma.clamp(0.5, 2.0);
        }
        if let Some(value) = self.properties.get("font.gamma.index")
            && let Ok(index) = value.trim().parse::<i64>()
        {
            let index = index.clamp(0, 30) as f32;
            return (0.65 + (index * 0.7 / 30.0)).clamp(0.5, 2.0);
        }
        let global_gamma = gamma_level_for_index(GAMMA_INDEX.load(Ordering::Relaxed));
        if global_gamma.is_finite() && global_gamma != 1.0 {
            return (global_gamma as f32).clamp(0.1, 15.0);
        }
        1.0
    }

    /// The reader's glyph hinting mode (`font.hinting.mode`): 0 off, 1 native
    /// bytecode, 2 automatic. An unset property keeps the engine default.
    pub(crate) fn render_font_hinting(&self) -> cre_lib::GlyphHinting {
        match self.int_property("font.hinting.mode") {
            Some(0) => cre_lib::GlyphHinting::Disabled,
            Some(1) => cre_lib::GlyphHinting::Bytecode,
            Some(2) => cre_lib::GlyphHinting::AutoHint,
            _ => cre_lib::GlyphHinting::AutoFallback,
        }
    }

    fn render_state_snapshot(&self, path: PathBuf) -> String {
        // Only the properties the layout actually reads may invalidate it.
        // Hashing the whole map meant a contrast, highlight-colour or battery
        // change re-parsed and re-paginated the book for nothing.
        //
        // Anything that becomes CSS is covered by `properties_css()` below, so
        // a new typography property is picked up there without a second list to
        // keep in sync.
        const LAYOUT_PROPERTIES: &[&str] = &[
            "crengine.font.fallback.faces",
            "crengine.font.family.faces",
            "font.face.base.weight",
            "font.face.weight.embolden",
            "window.pages.two.visible.as.one.page.number",
        ];
        let settings_css = self.properties_css();
        let properties = LAYOUT_PROPERTIES
            .iter()
            .filter_map(|key| {
                self.properties
                    .get(*key)
                    .map(|value| ((*key).to_string(), value.clone()))
            })
            .collect::<Vec<(String, String)>>();
        // `alt_properties` (setAltDocumentProp) are never read by the layout.
        let alt_properties: Vec<(String, String)> = Vec::new();
        // Gamma (KOReader's contrast) is applied when painting and must not
        // invalidate the layout: rebuilding the whole book for it was a
        // multi-second freeze that changed nothing on the page.
        format!(
            "{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}{:?}",
            path,
            self.width,
            self.height,
            self.layout_height,
            self.margins,
            self.font_face,
            self.font_path,
            self.font_size,
            self.view_mode,
            self.visible_page_count,
            self.header_height,
            self.interline,
            self.stylesheet,
            self.embedded_stylesheet_enabled,
            self.embedded_fonts_enabled,
            self.render_dpi,
            self.scale_font_with_dpi,
            properties,
            alt_properties,
            settings_css,
        )
    }

    /// The engine options the current settings ask for.
    fn document_options(&self) -> DocumentOptions {
        let effective_stylesheet = self.settings_stylesheet();
        DocumentOptions {
            width: self.width,
            height: self.height,
            layout_height: self.layout_height,
            page_margin: self.margins.1.max(0) as f32,
            font_size: self.render_font_css_size(),
            font_path: self.font_path.clone(),
            font_family: self.font_family.clone(),
            fallback_font_paths: self.fallback_font_paths(),
            stylesheet: (!effective_stylesheet.is_empty()).then(|| effective_stylesheet.clone()),
            embedded_styles_enabled: self.embedded_stylesheet_enabled,
            viewport_scale: self.render_viewport_scale(),
        }
    }

    /// One of the reader's integer properties (`setIntProperty`), if set.
    fn int_property(&self, name: &str) -> Option<i64> {
        self.properties.get(name)?.trim().parse().ok()
    }

    /// Stores an integer property and applies what it configures. Returns
    /// whether the layout has to run again.
    ///
    /// This is the single place that knows what a KOReader property means;
    /// `doc_set_int_property` only stores the value and schedules the relayout.
    /// Properties that become CSS live in [`Doc::properties_css`] instead.
    fn apply_int_property(&mut self, name: &str, value: i64) -> bool {
        let previous = self.int_property(name);
        self.properties.insert(name.to_string(), value.to_string());
        match name {
            "font.size" => {
                let size = value.clamp(1, 512) as i32;
                if size == self.font_size {
                    return false;
                }
                self.font_size = size;
                true
            }
            "view.mode" => {
                let scroll = value == i64::from(SCROLL_VIEW_MODE);
                self.view_mode = if scroll {
                    SCROLL_VIEW_MODE
                } else {
                    PAGE_VIEW_MODE
                };
                if let Some(inner) = self.inner.as_mut() {
                    inner.set_view_mode(scroll);
                }
                false
            }
            "crengine.page.margin.left" => {
                self.margins.0 = value as i32;
                true
            }
            "crengine.page.margin.top" => {
                self.margins.1 = value as i32;
                true
            }
            "crengine.page.margin.right" => {
                self.margins.2 = value as i32;
                true
            }
            "crengine.page.margin.bottom" => {
                self.margins.3 = value as i32;
                true
            }
            "crengine.interline.space" => {
                let interline = value.clamp(0, 1000) as i32;
                if interline == self.interline {
                    return false;
                }
                self.interline = interline;
                true
            }
            "window.status.battery.percent" => {
                self.battery = value as i32;
                false
            }
            "crengine.doc.embedded.styles.enabled" => {
                let enabled = value != 0;
                if enabled == self.embedded_stylesheet_enabled {
                    return false;
                }
                self.embedded_stylesheet_enabled = enabled;
                true
            }
            "crengine.render.dpi" => {
                let dpi = value.clamp(0, i64::from(u32::MAX)) as u32;
                if dpi == self.render_dpi {
                    return false;
                }
                self.render_dpi = dpi;
                true
            }
            "crengine.render.scale.font.with.dpi" => {
                let enabled = value != 0;
                if enabled == self.scale_font_with_dpi {
                    return false;
                }
                self.scale_font_with_dpi = enabled;
                true
            }
            "crengine.doc.embedded.fonts.enabled" => {
                let enabled = value != 0;
                if enabled == self.embedded_fonts_enabled {
                    return false;
                }
                self.embedded_fonts_enabled = enabled;
                true
            }
            // Typography sliders: they end up in the settings stylesheet.
            "crengine.style.space.width.scale.percent"
            | "crengine.style.space.condensing.percent"
            | "crengine.style.max.added.letter.spacing.percent"
            | "crengine.style.cjk.width.scale.percent" => true,
            // Weight changes the font the chunks are laid out with.
            "font.face.base.weight" | "font.face.weight.embolden" => true,
            // Kerning changes glyph advances and therefore line breaks; the
            // mode reaches the page as a `font-feature-settings` rule.
            "font.kerning.mode" => (0..=3).contains(&value) && previous != Some(value),
            // Hinting changes glyph masks only: paint it on the next draw and
            // clear the cached page image there (see `render_font_hinting`).
            "font.hinting.mode" => false,
            // font.gamma / font.gamma.index are paint-only (see
            // `render_state_snapshot`): they repaint without a relayout.
            _ => false,
        }
    }

    /// Page margins in the order KOReader sends them: left, top, right, bottom,
    /// in device pixels.
    fn page_margins(&self) -> cre_lib::PageMargins {
        cre_lib::PageMargins::new(
            self.margins.0.max(0) as f32,
            self.margins.1.max(0) as f32,
            self.margins.2.max(0) as f32,
            self.margins.3.max(0) as f32,
        )
    }

    /// Loads the font files the settings ask for, reusing the previous load when
    /// the paths did not change. Returns whether they changed.
    fn refresh_font_data(&mut self, options: &DocumentOptions) -> anyhow::Result<bool> {
        let font_paths = cre_lib::resolve_font_paths(options)?;
        if self.font_cache_paths == font_paths {
            return Ok(false);
        }
        self.font_data_cache = cre_lib::load_font_datas(&font_paths);
        self.font_cache_paths = font_paths;
        Ok(true)
    }

    fn open(&mut self, path: PathBuf) -> anyhow::Result<()> {
        let result = self.open_inner(path);
        self.open_error = result.as_ref().err().map(|error| error.to_string());
        result
    }

    fn open_inner(&mut self, path: PathBuf) -> anyhow::Result<()> {
        let snapshot = self.render_state_snapshot(path.clone());
        if self.inner.is_some() && self.render_state_snapshot == snapshot {
            return Ok(());
        }
        self.render_state_snapshot = snapshot;
        let options = self.document_options();
        let _ = self.refresh_font_data(&options)?;
        // Parse now, lay out on the first read: the settings KOReader applies
        // right after loadDocument then shape the single layout instead of
        // forcing a second one.
        let mut opened = match Document::with_options_with_font_data_parsed(
            &path,
            &options,
            &self.font_data_cache,
        ) {
            Ok(document) => document,
            // The book cannot fit in this device's memory. Show the engine's
            // explanation as a one-page document instead of letting the layout
            // run out of memory and the reader process be killed.
            Err(error) => match error.downcast_ref::<cre_lib::LowMemory>() {
                Some(low) => {
                    eprintln!("cre: {}", error);
                    Document::from_html_page(&low.page, &options, &self.font_data_cache)?
                }
                None => return Err(error),
            },
        };
        opened.set_font_gamma(self.render_font_gamma());
        opened.set_font_hinting(self.render_font_hinting());
        opened.set_background_color(self.background_color_value);
        opened.set_page_margins(self.page_margins());
        // The setting survives a reopen (a page-size change reopens the book):
        // `Document` always opens with the book's own fonts enabled.
        opened.set_embedded_fonts(self.embedded_fonts_enabled);
        opened.set_view_mode(self.view_mode == SCROLL_VIEW_MODE);
        self.inner = Some(opened);
        self.path = Some(path);
        self.needs_layout = true;
        self.page_map_stale = true;
        Ok(())
    }

    /// Font assigned to the CSS `math` family. KOReader sends the per-family
    /// font names in `crengine.font.family.faces`; the math slot is 7th
    /// (ignore|serif|sans-serif|cursive|fantasy|monospace|math|emoji|fangsong).
    fn math_font_path(&self) -> Option<PathBuf> {
        let value = self.properties.get("crengine.font.family.faces")?;
        let name = value.split('|').nth(6)?.trim();
        if name.is_empty() {
            return None;
        }
        let face = find_font_face(name, false, false);
        face.map(|face| face.path)
    }

    fn fallback_font_paths(&self) -> Vec<PathBuf> {
        let mut paths: Vec<PathBuf> = Vec::new();
        let mut push = |path: PathBuf| {
            if !paths.iter().any(|existing| existing == &path) {
                paths.push(path);
            }
        };
        // The selected family's other faces (bold, italic, bold-italic, and
        // every weight for the weight slider). Without them CSS bold has no
        // face to select and silently draws the regular one.
        for path in font_family_paths(&self.font_face) {
            push(path);
        }
        // KOReader always assigns the `math` family (FreeSerif by default, or
        // whatever the user picked in the font-family menu). Add its face so
        // the MathML rewrite can find the MATH table in the loaded fonts.
        if let Some(math_path) = self.math_font_path() {
            push(math_path);
        }
        let value = self
            .properties
            .get("crengine.font.fallback.faces")
            .cloned()
            .unwrap_or(String::new());
        for name in value.split('|') {
            // Fallback families only need the four reader styles; loading
            // every weight of a large CJK family would map many extra files.
            for path in font_family_style_paths(name) {
                push(path);
            }
        }
        paths
    }

    fn two_visible_pages_count_as_one(&self) -> bool {
        match self
            .properties
            .get("window.pages.two.visible.as.one.page.number")
        {
            Some(value) => value == "1",
            None => self.visible_page_count.max(1) > 1,
        }
    }

    fn visible_page_number_count(&self) -> i64 {
        if self.two_visible_pages_count_as_one()
            || self
                .inner
                .as_ref()
                .is_some_and(|inner| inner.is_scroll_mode())
        {
            1
        } else {
            i64::from(self.visible_page_count.max(1))
        }
    }

    /// Real EPUB spine index behind a position read from an XPointer. Equal
    /// to the slot unless a spine item was split into parts (CFI use).
    fn real_spine_index(&self, slot: u32) -> u32 {
        self.inner
            .as_ref()
            .map_or(slot, |inner| inner.real_spine_index(slot))
    }

    /// Marks the built document stale instead of rebuilding it. Successive
    /// setting changes coalesce into a single rebuild in [`Self::sync_layout`].
    fn relayout(&mut self) {
        if self.inner.is_some() {
            self.needs_relayout = true;
        }
    }

    /// Applies a deferred rebuild, if any. Called from every path that reads
    /// the laid out document, so callers never observe a stale layout.
    fn sync_layout(&mut self) {
        if self.needs_relayout {
            self.rebuild_with_current_settings();
        }
        self.layout_now();
        // Layouts finished by the background worker change page numbers; the
        // next page draw must see them.
        if let Some(inner) = self.inner.as_mut() {
            inner.drain_background_layouts();
        }
    }

    /// Applies the settings that were changed since the last layout.
    ///
    /// The document is *not* re-parsed and the whole book is not laid out again:
    /// the chunk holding the current position is laid out with the new settings
    /// and every other chunk keeps its previous pages as a provisional page
    /// list, to be laid out the first time it is read. That is how crengine's
    /// partial rerendering keeps a font change instant on a large book, and it
    /// is also why the page count can settle over the next few page turns.
    ///
    /// Falls back to a full reopen when the change cannot be applied this way
    /// (formats whose HTML embeds the settings, or a different page size).
    fn rebuild_with_current_settings(&mut self) {
        self.needs_relayout = false;
        let Some(path) = self.path.clone() else {
            return;
        };
        // Settings that do not change the rendered layout must not cost a
        // rebuild.
        let snapshot = self.render_state_snapshot(path.clone());
        if self.inner.is_some() && self.render_state_snapshot == snapshot {
            return;
        }
        self.rerender_count = self.rerender_count.saturating_add(1);
        let xpointer = self.current_xpointer();
        let options = self.document_options();
        let margins = self.page_margins();
        let fonts_changed = self.refresh_font_data(&options).unwrap_or(false);
        if let Some(inner) = self.inner.as_mut() {
            inner.set_page_margins(margins);
            inner.set_embedded_fonts(self.embedded_fonts_enabled);
        }
        if self
            .inner
            .as_ref()
            .is_some_and(|inner| inner.can_relayout_with(&options))
        {
            let fonts = &self.font_data_cache;
            let relaid = match self.inner.as_mut() {
                Some(inner) => {
                    if fonts_changed {
                        inner.set_fonts(fonts);
                    }
                    match inner.relayout(&options) {
                        Ok(true) => {
                            if let Some(xpointer) = xpointer.as_deref() {
                                let _ = inner.go_to_xpointer(xpointer);
                            }
                            true
                        }
                        _ => false,
                    }
                }
                None => false,
            };
            if relaid {
                self.render_state_snapshot = snapshot;
                self.needs_layout = false;
                self.page_map_stale = true;
                return;
            }
        }
        // `open` only replaces the document on success, so a failed rebuild
        // leaves the old layout usable.
        if self.open(path).is_err() {
            return;
        }
        if let (Some(xpointer), Some(inner)) = (xpointer, self.inner.as_mut()) {
            let _ = inner.go_to_xpointer(&xpointer);
        }
    }

    /// Lays the pages out if that has not happened yet, and refreshes the page
    /// map, which is derived from the layout.
    fn layout_now(&mut self) {
        if self.needs_layout {
            if let Some(inner) = self.inner.as_mut() {
                let _ = inner.ensure_layout();
            }
            self.needs_layout = false;
        }
        if self.page_map_stale {
            self.page_map_stale = false;
            self.load_document_page_map();
        }
    }

    fn current_xpointer(&self) -> Option<String> {
        self.inner.as_ref().and_then(|inner| {
            inner
                .xpointer_from_page(inner.current_page())
                .ok()
                .filter(|xpointer| !xpointer.is_empty())
        })
    }

    fn load_document_page_map(&mut self) {
        self.page_map.clear();
        self.page_map_source.clear();
        self.page_map_chars = 0;
        let Some(inner) = self.inner.as_ref() else {
            return;
        };
        self.page_map_source = inner.document_page_map_source().to_string();
        self.page_map = inner
            .document_page_map()
            .iter()
            .map(|entry| PageMapEntry {
                page: entry.page,
                xpointer: entry.xpointer.clone().unwrap_or_default(),
                doc_y: entry.doc_y,
                label: entry.label.clone(),
            })
            .collect();
    }

    fn record_history(&mut self) {
        let Some(xpointer) = self.current_xpointer() else {
            return;
        };
        if self.history.get(self.history_index) == Some(&xpointer) {
            return;
        }
        self.history.truncate(self.history_index + 1);
        if self.history.last() == Some(&xpointer) {
            return;
        }
        self.history.push(xpointer);
        self.history_index = self.history.len().saturating_sub(1);
    }

    fn build_synthetic_page_map(&mut self, chars_per_page: usize) {
        let Some(inner) = self.inner.as_ref() else {
            return;
        };
        let chars_per_page = chars_per_page.max(1);
        let mut entries = Vec::new();
        let mut characters = 0usize;
        let mut next_label_at = 0usize;
        let mut label = 1usize;
        for page in 1..=inner.page_count() {
            if (characters >= next_label_at || page == 1)
                && let Ok(xpointer) = inner.xpointer_from_page(page)
            {
                entries.push(PageMapEntry {
                    page,
                    xpointer,
                    doc_y: (page.saturating_sub(1) * self.height as usize) as i64,
                    label: label.to_string(),
                });
                label += 1;
                next_label_at = characters + chars_per_page;
            }
            characters += inner.page_text(page).map_or(0, |text| text.chars().count());
        }
        self.page_map = entries;
        self.page_map_chars = chars_per_page;
        self.page_map_source = "synthetic".to_string();
    }

    fn page_map_index_for_doc_y_below(&self, y: i64) -> Option<usize> {
        if self.page_map.is_empty() {
            return None;
        }
        let index = self
            .page_map
            .partition_point(|entry| entry.doc_y < y)
            .saturating_sub(1);
        Some(index)
    }

    fn page_map_index_for_doc_y_at_or_below(&self, y: i64) -> Option<usize> {
        if self.page_map.is_empty() {
            return None;
        }
        let index = self
            .page_map
            .partition_point(|entry| entry.doc_y <= y)
            .saturating_sub(1);
        Some(index)
    }

    fn page_map_first_index_at_or_above(&self, y: i64) -> Option<usize> {
        if self.page_map.is_empty() {
            return None;
        }
        Some(self.page_map.partition_point(|entry| entry.doc_y < y))
    }

    fn current_page(&self) -> usize {
        self.inner.as_ref().map_or(1, Document::current_page)
    }

    fn page_count(&self) -> usize {
        self.inner.as_ref().map_or(0, Document::page_count)
    }
}

pub(crate) struct CreImage {
    image: Option<(Vec<u8>, u32, u32)>,
}

impl CreImage {
    pub(crate) fn from_svg(data: &[u8]) -> Option<Self> {
        let (_, width, height) = cre_lib::render_svg_image(data, None, None)?;
        Some(Self {
            image: Some((data.to_vec(), width, height)),
        })
    }

    pub(crate) fn free(&mut self) {
        self.image = None;
    }
}

/// Returns argument 1 only when it is a `credocument` userdata.
///
/// Document methods can be borrowed by Lua and called with any value as the
/// self argument. Comparing metatable identity before the cast keeps an
/// unrelated buffer from being read as a `Doc` (R2).
unsafe fn doc_userdata<'a>(l: *mut lua_State) -> Option<&'a mut Doc> {
    // SAFETY: `l` is the active Lua state and index 1 is the method's self.
    unsafe {
        let ptr = lua::lua_touserdata(l, 1).cast::<Doc>();
        if ptr.is_null() || lua::lua_getmetatable(l, 1) == 0 {
            return None;
        }
        lua::luaL_getmetatable(l, CREDOC.as_ptr().cast());
        let matches = lua::lua_rawequal(l, -1, -2) != 0;
        lua::lua_pop(l, 2);
        if !matches {
            return None;
        }
        // SAFETY: metatable identity proves the userdata came from
        // `new_doc_view`, and no other reference is alive during a method.
        ptr.as_mut()
    }
}

/// Mutable access to the document, for calls that may have to lay a chunk out.
unsafe fn doc_ref_mut<'a>(l: *mut lua_State) -> Option<&'a mut Doc> {
    let doc = unsafe { doc_userdata(l) }?;
    doc.sync_layout();
    Some(doc)
}

unsafe fn doc_ref<'a>(l: *mut lua_State) -> Option<&'a Doc> {
    let doc = unsafe { doc_userdata(l) }?;
    // Readers must never see a layout that predates a pending setting change.
    doc.sync_layout();
    Some(doc)
}

/// Reader that does not lay the document out, for the metadata and settings
/// that are available straight after parsing (title, format, font size,
/// margins, current property values). Anything that touches pages must use
/// `doc_ref`/`doc_mut_synced` instead, which lay the book out on demand.
unsafe fn doc_lazy_ref<'a>(l: *mut lua_State) -> Option<&'a Doc> {
    let doc = unsafe { doc_userdata(l) }?;
    Some(doc)
}

unsafe fn doc_mut<'a>(l: *mut lua_State) -> Option<&'a mut Doc> {
    unsafe { doc_userdata(l) }
}

/// Mutable access for methods that read the laid out document and then change
/// its position or page state (rendering, navigation, text lookup). Applies a
/// deferred rebuild first, so they never work on a stale layout.
unsafe fn doc_mut_synced<'a>(l: *mut lua_State) -> Option<&'a mut Doc> {
    // SAFETY: callers are doc methods receiving our userdata at stack index 1.
    let doc = unsafe { doc_mut(l) }?;
    doc.sync_layout();
    Some(doc)
}

/// Real EPUB spine index for a position read from an XPointer (they differ
/// when a spine item was split into parts).
pub(crate) fn spine_index_for_position(l: *mut lua_State, slot: u32) -> u32 {
    // SAFETY: `l` is the active Lua state, and this only reads the userdata.
    unsafe { doc_ref(l).map_or(slot, |doc| doc.real_spine_index(slot)) }
}

pub(crate) unsafe fn push_str(l: *mut lua_State, value: &str) {
    // SAFETY: `value` is valid for the duration of the call and Lua copies it.
    unsafe { lua::lua_pushlstring_(l, value.as_ptr().cast(), value.len()) };
}

pub(crate) unsafe fn push_bytes(l: *mut lua_State, value: &[u8]) {
    // SAFETY: `value` is valid for the duration of the call and Lua copies it.
    unsafe { lua::lua_pushlstring_(l, value.as_ptr().cast(), value.len()) };
}

pub(crate) unsafe fn push_malloc_bytes(l: *mut lua_State, value: &[u8]) -> bool {
    // SAFETY: `malloc` is matched by the caller's `free` (KOReader ffi.C.free).
    unsafe {
        let buffer = libc::malloc(value.len().max(1)).cast::<u8>();
        if buffer.is_null() {
            return false;
        }
        ptr::copy_nonoverlapping(value.as_ptr(), buffer, value.len());
        lua::lua_pushlightuserdata(l, buffer.cast());
        push_int(l, value.len() as i64);
    }
    true
}

pub(crate) unsafe fn arg_str(l: *mut lua_State, index: c_int) -> Option<String> {
    let mut len = 0;
    // SAFETY: `index` is a valid Lua stack index for this call.
    let ptr = unsafe { lua::lua_tolstring(l, index, &mut len) };
    if ptr.is_null() {
        return None;
    }
    // SAFETY: Lua guarantees `ptr` points to `len` readable bytes.
    let bytes = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len) };
    Some(String::from_utf8_lossy(bytes).into_owned())
}

pub(crate) unsafe fn arg_bytes(l: *mut lua_State, index: c_int) -> Option<Vec<u8>> {
    let mut len = 0;
    // SAFETY: `index` is a valid Lua stack index for this call.
    let ptr = unsafe { lua::lua_tolstring(l, index, &mut len) };
    if ptr.is_null() {
        return None;
    }
    // SAFETY: Lua guarantees `ptr` points to `len` readable bytes.
    Some(unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len) }.to_vec())
}

#[allow(clippy::useless_conversion)]
pub(crate) unsafe fn arg_int(l: *mut lua_State, index: c_int) -> i64 {
    // SAFETY: `index` is a valid Lua stack index for this call.
    let raw = unsafe { lua::lua_tointeger_(l, index) };
    i64::try_from(raw).unwrap_or(0)
}

pub(crate) unsafe fn arg_bool(l: *mut lua_State, index: c_int) -> bool {
    // SAFETY: `index` is a valid Lua stack index for this call.
    unsafe { lua::lua_toboolean(l, index) != 0 }
}

pub(crate) unsafe fn push_image(l: *mut lua_State, value: CreImage) {
    // SAFETY: `l` is the active Lua state; the userdata is initialized below and
    // is owned by Lua once its metatable is installed.
    unsafe {
        let ptr = lua::lua_newuserdata(l, std::mem::size_of::<CreImage>()).cast::<CreImage>();
        ptr::write(ptr, value);
        lua::luaL_getmetatable(l, CREIMAGE.as_ptr().cast());
        lua::lua_setmetatable(l, -2);
    }
}

unsafe fn image_mut<'a>(l: *mut lua_State, index: c_int) -> Option<&'a mut CreImage> {
    // SAFETY: `l` is the active Lua state; the caller supplies a valid stack index.
    unsafe {
        let ptr = lua::lua_touserdata(l, index).cast::<CreImage>();
        if ptr.is_null() { None } else { Some(&mut *ptr) }
    }
}

pub(crate) unsafe fn push_bool(l: *mut lua_State, value: bool) {
    // SAFETY: Lua takes the boolean by value.
    unsafe { lua::lua_pushboolean(l, c_int::from(value)) };
}

pub(crate) unsafe fn push_int(l: *mut lua_State, value: i64) {
    // SAFETY: Lua takes the integer by value.
    // LuaJIT built for 32-bit targets has a 32-bit `lua_Integer`; a value
    // outside its range must saturate toward the value's own sign, or a
    // large negative number would reach Lua as a large positive one.
    let value = lua::lua_Integer::try_from(value).unwrap_or(if value < 0 {
        lua::lua_Integer::MIN
    } else {
        lua::lua_Integer::MAX
    });
    unsafe { lua::lua_pushinteger(l, value) };
}

pub(crate) unsafe fn copy_page_bitmap_to_blit(
    bitmap: &cre_lib::PageBitmap,
    color: bool,
    bb: &BlitBuffer,
) {
    let rows = bitmap.height.min(bb.h) as usize;
    let cols = bitmap.width.min(bb.w) as usize;
    let dst =
        unsafe { std::slice::from_raw_parts_mut(bb.data, bb.stride.saturating_mul(bb.h as usize)) };
    if color {
        for y in 0..rows {
            let src = &bitmap.data[y * bitmap.width as usize..];
            let dst_row = &mut dst[y * bb.stride..];
            for (x, &value) in src.iter().take(cols).enumerate() {
                let offset = x * 4;
                dst_row[offset] = value;
                dst_row[offset + 1] = value;
                dst_row[offset + 2] = value;
                dst_row[offset + 3] = 0xFF;
            }
        }
    } else {
        for y in 0..rows {
            let src = &bitmap.data[y * bitmap.width as usize..];
            let dst_row = &mut dst[y * bb.stride..];
            dst_row[..cols].copy_from_slice(&src[..cols]);
        }
    }
}

pub(crate) unsafe fn copy_color_page_bitmap_to_blit(
    bitmap: &cre_lib::ColorPageBitmap,
    bb: &BlitBuffer,
) {
    let rows = bitmap.height.min(bb.h) as usize;
    let cols = bitmap.width.min(bb.w) as usize;
    let dst =
        unsafe { std::slice::from_raw_parts_mut(bb.data, bb.stride.saturating_mul(bb.h as usize)) };
    for y in 0..rows {
        let src = &bitmap.data[y * bitmap.width as usize * 4..];
        let dst_row = &mut dst[y * bb.stride..];
        for x in 0..cols {
            let src_offset = x * 4;
            for channel in 0..3 {
                if let Some(value) = src.get(src_offset + channel) {
                    dst_row[x * 4 + channel] = *value;
                }
            }
            dst_row[x * 4 + 3] = 0xFF;
        }
    }
}

pub(crate) unsafe fn format_name(format: DocumentFormat) -> &'static str {
    match format {
        DocumentFormat::Epub => "EPUB",
        DocumentFormat::Fb2 => "FB2",
        DocumentFormat::Txt => "TXT",
        DocumentFormat::Html => "HTML",
        DocumentFormat::Markdown => "MD",
        // crengine reports every Palm Database book as "PDB"
        // (`getDocFormatName(doc_format_pdb)`), and KOReader compares against
        // that string when migrating XPointers.
        DocumentFormat::Mobi | DocumentFormat::Azw3 => "PDB",
        DocumentFormat::Svg => "SVG",
        DocumentFormat::Fb3 => "FB3",
        DocumentFormat::Doc => "DOC",
        DocumentFormat::Docx => "DOCX",
        DocumentFormat::Odt => "ODT",
        DocumentFormat::Rtf => "RTF",
        DocumentFormat::Chm => "CHM",
    }
}

/// Compatibility fallback for devices whose libc predates glibc 2.16
/// (e.g. Kindle Paperwhite 2, glibc 2.12).
///
/// Rust std calls `getauxval(AT_MINSIGSTKSZ)` from `sigstack_size()` while
/// setting up the alternate signal stack for every thread, but glibc only
/// started exporting `getauxval` in 2.16. Without this definition the module
/// cannot be loaded on such devices ("undefined symbol: getauxval").
///
/// Only compiled with the `old-glibc` feature (Kindle cross builds). The
/// implementation matches glibc semantics (0 when the entry is absent), so
/// exposing it harmlessly shadows the newer libc function on newer devices.
#[cfg(feature = "old-glibc")]
mod old_glibc {
    use std::os::raw::c_ulong;

    /// Reads the process auxiliary vector, mirroring glibc's `getauxval`.
    ///
    /// # Safety
    /// Matches `getauxval`'s C contract; no pointers are dereferenced.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn getauxval(kind: c_ulong) -> c_ulong {
        // AUXV entries are pairs of native-word values terminated by AT_NULL.
        // This shim is only built for 32-bit ARM Linux (ARMv7) targets.
        let Ok(bytes) = std::fs::read("/proc/self/auxv") else {
            return 0;
        };
        let word = std::mem::size_of::<c_ulong>();
        let mut offset = 0usize;
        while offset + word * 2 <= bytes.len() {
            let mut a_type = [0u8; std::mem::size_of::<c_ulong>()];
            let mut a_val = [0u8; std::mem::size_of::<c_ulong>()];
            a_type.copy_from_slice(&bytes[offset..offset + word]);
            a_val.copy_from_slice(&bytes[offset + word..offset + 2 * word]);
            let entry_type = c_ulong::from_ne_bytes(a_type);
            if entry_type == 0 {
                break;
            }
            if entry_type == kind {
                return c_ulong::from_ne_bytes(a_val);
            }
            offset += word * 2;
        }
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reader_doc() -> Doc {
        Doc::new(600, 800, 0)
    }

    #[test]
    fn typography_sliders_become_css() {
        let mut doc = reader_doc();
        assert!(
            !doc.properties_css()
                .iter()
                .any(|rule| rule.contains("word-spacing"))
        );

        // Word Spacing: 150% of the normal space width, approximated as 0.5 of
        // the typical 0.25em space.
        assert!(doc.apply_int_property("crengine.style.space.width.scale.percent", 150));
        let css = doc.properties_css().join("\n");
        assert!(css.contains("word-spacing: 0.1250em"), "{css}");

        // Word Expansion: 5% of the font size of added letter spacing.
        assert!(doc.apply_int_property("crengine.style.max.added.letter.spacing.percent", 5));
        let css = doc.properties_css().join("\n");
        assert!(css.contains("letter-spacing: 0.0500em"), "{css}");
        assert!(css.contains("word-spacing: 0.1250em"), "{css}");

        // Back to neutral: the rules go away again.
        assert!(doc.apply_int_property("crengine.style.space.width.scale.percent", 100));
        assert!(doc.apply_int_property("crengine.style.max.added.letter.spacing.percent", 0));
        let css = doc.properties_css().join("\n");
        assert!(!css.contains("word-spacing"), "{css}");
        assert!(!css.contains("letter-spacing"), "{css}");
    }

    #[test]
    fn property_effects_match_what_they_change() {
        let mut doc = reader_doc();
        // Layout settings.
        assert!(doc.apply_int_property("crengine.page.margin.left", 40));
        assert!(doc.apply_int_property("crengine.interline.space", 120));
        assert!(doc.apply_int_property("crengine.doc.embedded.styles.enabled", 0));
        // CSS-only, but still needs a layout run.
        assert!(doc.apply_int_property("crengine.style.space.condensing.percent", 75));
        // Paint-only or no-op: no relayout.
        assert!(!doc.apply_int_property("window.status.battery.percent", 42));
        assert!(!doc.apply_int_property("view.mode", 0));
        assert!(!doc.apply_int_property("unknown.property", 1));
        // Same value twice is not a change.
        assert!(doc.apply_int_property("font.size", 20));
        assert!(!doc.apply_int_property("font.size", 20));
    }

    #[test]
    fn kerning_mode_becomes_font_features() {
        let mut doc = reader_doc();
        let css = doc.properties_css().join("\n");
        assert!(css.contains(r#"font-feature-settings: "chws" 1;"#), "{css}");
        assert!(!css.contains("kern"), "{css}");

        // off: no kerning, no ligatures, forced over the book's own features.
        assert!(doc.apply_int_property("font.kerning.mode", 0));
        let css = doc.properties_css().join("\n");
        assert_eq!(css.matches("font-feature-settings").count(), 1, "{css}");
        assert!(css.contains(r#""chws" 1"#), "{css}");
        assert!(css.contains(r#""kern" 0"#), "{css}");
        assert!(css.contains(r#""liga" 0"#), "{css}");
        assert!(css.contains("!important"), "{css}");

        // fast: kerning on, still no ligatures.
        assert!(doc.apply_int_property("font.kerning.mode", 1));
        let css = doc.properties_css().join("\n");
        assert!(css.contains(r#""kern" 1"#), "{css}");
        assert!(css.contains(r#""liga" 0"#), "{css}");

        // good: HarfBuzz light keeps mark positioning and keeps ligatures off.
        assert!(doc.apply_int_property("font.kerning.mode", 2));
        let css = doc.properties_css().join("\n");
        assert!(css.contains(r#""kern" 1"#), "{css}");
        assert!(css.contains(r#""mark" 1"#), "{css}");
        assert!(css.contains(r#""liga" 0"#), "{css}");

        // best returns to the shaper defaults; the same value is not a change
        // and an out-of-range mode never reaches the stylesheet.
        assert!(doc.apply_int_property("font.kerning.mode", 3));
        let css = doc.properties_css().join("\n");
        assert!(css.contains(r#"font-feature-settings: "chws" 1;"#), "{css}");
        assert!(!css.contains("kern"), "{css}");
        assert!(!doc.apply_int_property("font.kerning.mode", 3));
        assert!(!doc.apply_int_property("font.kerning.mode", 9));
        let css = doc.properties_css().join("\n");
        assert!(!css.contains("kern"), "{css}");
    }

    #[test]
    fn kerning_mode_invalidates_the_layout() {
        let mut doc = reader_doc();
        let book = std::path::PathBuf::from("book.epub");
        let before = doc.render_state_snapshot(book.clone());
        assert!(doc.apply_int_property("font.kerning.mode", 0));
        assert_ne!(before, doc.render_state_snapshot(book));
    }

    #[test]
    fn hinting_mode_is_paint_only() {
        use cre_lib::GlyphHinting;
        let mut doc = reader_doc();
        assert_eq!(doc.render_font_hinting(), GlyphHinting::AutoFallback);
        assert!(!doc.apply_int_property("font.hinting.mode", 0));
        assert_eq!(doc.render_font_hinting(), GlyphHinting::Disabled);
        assert!(!doc.apply_int_property("font.hinting.mode", 1));
        assert_eq!(doc.render_font_hinting(), GlyphHinting::Bytecode);
        assert!(!doc.apply_int_property("font.hinting.mode", 2));
        assert_eq!(doc.render_font_hinting(), GlyphHinting::AutoHint);
        // Not a layout setting: the render state (and the chunk layout) stays.
        let book = std::path::PathBuf::from("book.epub");
        let before = doc.render_state_snapshot(book.clone());
        assert!(!doc.apply_int_property("font.hinting.mode", 0));
        assert_eq!(before, doc.render_state_snapshot(book));
    }

    #[test]
    fn typography_change_invalidates_the_layout() {
        let mut doc = reader_doc();
        let book = std::path::PathBuf::from("book.epub");
        let before = doc.render_state_snapshot(book.clone());
        assert!(doc.apply_int_property("crengine.style.max.added.letter.spacing.percent", 5));
        let after = doc.render_state_snapshot(book);
        assert_ne!(
            before, after,
            "a typography property must change the render state, or the reader skips the relayout"
        );
    }
}

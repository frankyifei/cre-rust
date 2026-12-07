//! HTML and CSS rewrites that compensate for gaps in the layout engine.
//!
//! These are compatibility rewrites, not reader settings: they turn markup a
//! book already contains into markup Blitz lays out the way a browser would.
//! Both the chunk pipeline and the stylesheet provider call the same helpers,
//! so a `<style>` block and a linked sheet get identical treatment.

use std::borrow::Cow;

pub(crate) fn normalize_family_name(name: &str) -> String {
    name.chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

pub(crate) fn column_declaration_regex() -> &'static regex::Regex {
    static REGEX: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    REGEX.get_or_init(|| {
        regex::Regex::new(
            r"(?i)(?:-webkit-)?column-(?:count|width)\s*:\s*[^;{}]*;?|(?i)(?:-webkit-)?columns\s*:\s*[^;{}]*;?",
        )
        .expect("column declaration regex is valid")
    })
}

/// ASCII case-insensitive substring search, for quick "can this rule match at
/// all" checks.
pub(crate) fn contains_ignore_ascii_case(haystack: &str, needle: &str) -> bool {
    let needle = needle.as_bytes();
    if needle.is_empty() {
        return true;
    }
    haystack
        .as_bytes()
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle))
}

pub(crate) fn strip_multi_column_declarations(css: &str) -> String {
    if !contains_ignore_ascii_case(css, "column") {
        return css.to_string();
    }
    column_declaration_regex().replace_all(css, "").into_owned()
}

/// Turns `<font size="N">` into an inline `font-size`.
///
/// `<font>` is a legacy element whose `size` attribute maps to one of the
/// absolute CSS sizes (1 → x-small … 7 → xxx-large, with `+1`/`-1` counted from
/// 3). Blitz's presentational-hint pass handles `align`, `bgcolor`, `border`,
/// `width`/`height` and `hspace`/`vspace` but not the `font` element, so MOBI
/// and KF8 titles marked up with `<font size="6">` came out at body size.
///
/// blitz-dom has mapped the `font` element's `size` and `face` attributes
/// since 27f5c777, but it resolves legacy sizes against a fixed 16px medium
/// while our base is the reader's font size (`size=7`: 54px upstream vs 48px
/// here). Keep this rewrite until that semantic difference is resolved; the
/// `face` half is now redundant. See docs/blitz-beta6-workaround-review.md W1.
pub(crate) fn font_size_attributes_become_styles(html: &str, base: f32) -> Cow<'_, str> {
    if !contains_ignore_ascii_case(html, "<font") {
        return Cow::Borrowed(html);
    }
    static TAG: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static SIZE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static STYLE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let tag = TAG.get_or_init(|| {
        regex::Regex::new(r"(?is)<font\b([^>]*)>").expect("font tag regex is valid")
    });
    let size = SIZE.get_or_init(|| {
        regex::Regex::new(r#"(?is)\bsize\s*=\s*(?:"([^"]*)"|'([^']*)')"#)
            .expect("font size regex is valid")
    });
    let style = STYLE.get_or_init(|| {
        regex::Regex::new(r#"(?is)\bstyle\s*=\s*(?:"([^"]*)"|'([^']*)')"#)
            .expect("style attribute regex is valid")
    });
    tag.replace_all(html, |captures: &regex::Captures<'_>| {
        let attrs = &captures[1];
        let Some(size_match) = size.captures(attrs) else {
            return captures[0].to_string();
        };
        let raw = size_match
            .get(1)
            .or_else(|| size_match.get(2))
            .map_or("", |value| value.as_str());
        let Some(level) = font_size_level(raw) else {
            return captures[0].to_string();
        };
        let Some(pixels) = css_font_size_for_level(level, base) else {
            return captures[0].to_string();
        };
        // An author declaration wins over the attribute, like it does in a
        // browser.
        let whole = size_match.get(0).expect("the whole size attribute");
        let mut rest = String::with_capacity(attrs.len());
        rest.push_str(attrs[..whole.start()].trim_end());
        rest.push_str(&attrs[whole.end()..]);
        if contains_ignore_ascii_case(&rest, "font-size") {
            return captures[0].to_string();
        }
        let rebuilt = match style.captures(&rest) {
            Some(existing) => {
                let whole = existing.get(0).expect("the whole style attribute");
                let value = existing
                    .get(1)
                    .or_else(|| existing.get(2))
                    .map_or("", |value| value.as_str());
                let separator = if value.trim().is_empty() || value.trim_end().ends_with(';') {
                    ""
                } else {
                    ";"
                };
                format!(
                    "{}style=\"{}font-size:{pixels}px{}\"{}",
                    &rest[..whole.start()],
                    value,
                    separator,
                    &rest[whole.end()..]
                )
            }
            None => format!("{rest} style=\"font-size:{pixels}px\""),
        };
        format!("<font{rebuilt}>")
    })
}

/// The HTML `<font size>` level: absolute 1..7, or `+1`/`-2` from the default
/// of 3.
pub(crate) fn font_size_level(raw: &str) -> Option<i32> {
    let raw = raw.trim();
    let (base, value) = match raw.strip_prefix('+') {
        Some(rest) => (3, rest.parse::<i32>().ok()?),
        None => match raw.strip_prefix('-') {
            Some(rest) => (3, -rest.parse::<i32>().ok()?),
            None => (0, raw.parse::<i32>().ok()?),
        },
    };
    Some(if base == 0 { value } else { base + value }.clamp(1, 7))
}

/// The scale browsers apply to the absolute sizes, xx-small to xxx-large.
pub(crate) const FONT_SIZE_FACTORS: [f32; 8] = [0.6, 0.75, 0.89, 1.0, 1.2, 1.5, 2.0, 3.0];

/// Pixel size for an absolute size level (1 = x-small ... 7 = xxx-large),
/// rounded up.
///
/// The factor applies to the *medium* size, which is the reader's font size
/// here so headings scale with the setting; only the pixels are rounded, which
/// keeps every step distinct (16px: 10, 12, 15, 16, 20, 24, 32, 48).
pub(crate) fn css_font_size_for_level(level: i32, base: f32) -> Option<u32> {
    if !(1..=7).contains(&level) {
        return None;
    }
    // Level 1 is x-small, the second factor; HTML's `size` never means
    // xx-small, so the levels line up with the factors one to one.
    let factor = FONT_SIZE_FACTORS[level as usize];
    Some((base.max(1.0) * factor).ceil() as u32)
}

/// Pixel size for a CSS absolute-size keyword, or `None` for anything else.
pub(crate) fn css_font_size_keyword_px(keyword: &str, base: f32) -> Option<u32> {
    let index = match keyword.to_ascii_lowercase().as_str() {
        "xx-small" => 0,
        "x-small" => 1,
        "small" => 2,
        "medium" => 3,
        "large" => 4,
        "x-large" => 5,
        "xx-large" => 6,
        "xxx-large" => 7,
        _ => return None,
    };
    Some((base.max(1.0) * FONT_SIZE_FACTORS[index]).ceil() as u32)
}

/// Rewrites the absolute `font-size` keywords in a document's CSS to the pixel
/// sizes browsers compute.
///
/// The keywords are absolute: Chrome applies the scale to the *medium* size and
/// ignores the parent (a page whose body is 100px still renders
/// `font-size: large` at 19px). stylo does the same but against a fixed 16px
/// default, while the reader's font size moves with the setting, so a book's
/// `large` heading did not change size with it. Compute the same table from the
/// reader size — 0.6, 0.75, 0.89, 1, 1.2, 1.5, 2, 3, rounded up to whole
/// pixels so the steps stay distinct.
///
/// TODO(upstream): drop this if stylo ever takes the medium size from the
/// document instead of its built-in default.
pub(crate) fn absolute_font_size_keywords_become_px(html: &str, base: f32) -> Cow<'_, str> {
    if !contains_ignore_ascii_case(html, "font-size") {
        return Cow::Borrowed(html);
    }
    static SIZES: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let sizes = SIZES.get_or_init(|| {
        regex::Regex::new(
            r"(?i)(font-size\s*:\s*)(xx-small|x-small|small|medium|large|x-large|xx-large|xxx-large)\b",
        )
        .expect("font-size keyword regex is valid")
    });
    sizes.replace_all(html, |captures: &regex::Captures<'_>| {
        let Some(pixels) = css_font_size_keyword_px(&captures[2], base) else {
            return captures[0].to_string();
        };
        format!("{}{pixels}px", &captures[1])
    })
}

/// Blitz only paints borders, padding and background on boxes it builds for
/// block-level and atomic inline elements; a bordered `<span>` gets nothing, so
/// `border: thin dotted black` on an inline element is invisible (and takes no
/// space). Turn such elements into inline blocks, which does paint the border
/// and reserve its width, like a browser does for the same markup.
pub(crate) fn inline_borders_become_blocks(html: &str) -> Cow<'_, str> {
    if !contains_ignore_ascii_case(html, "style") || !contains_ignore_ascii_case(html, "border") {
        return Cow::Borrowed(html);
    }
    static TAG: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static STYLE_ATTR: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let tag = TAG.get_or_init(|| {
        regex::Regex::new(r"(?is)<([a-zA-Z][a-zA-Z0-9]*)\b([^>]*)>").expect("tag regex is valid")
    });
    let style_attr = STYLE_ATTR.get_or_init(|| {
        regex::Regex::new(r#"(?is)\bstyle\s*=\s*(?:"([^"]*)"|'([^']*)')"#)
            .expect("style attribute regex is valid")
    });
    tag.replace_all(html, |captures: &regex::Captures<'_>| {
        let name = captures[1].to_ascii_lowercase();
        if !matches!(
            name.as_str(),
            "span"
                | "a"
                | "em"
                | "strong"
                | "b"
                | "i"
                | "cite"
                | "code"
                | "abbr"
                | "dfn"
                | "var"
                | "kbd"
                | "samp"
                | "q"
                | "small"
                | "big"
                | "sub"
                | "sup"
                | "u"
                | "s"
                | "mark"
                | "time"
                | "label"
        ) {
            return captures[0].to_string();
        }
        let attrs = &captures[2];
        let Some(style) = style_attr.captures(attrs) else {
            return captures[0].to_string();
        };
        let value = style
            .get(1)
            .or_else(|| style.get(2))
            .map_or("", |m| m.as_str());
        let lower = value.to_ascii_lowercase();
        if !has_border_declaration(&lower) || lower.contains("display") {
            return captures[0].to_string();
        }
        // Rebuild the tag with `display:inline-block` added to its style value.
        // Capture offsets are absolute in the haystack, but the style capture was
        // taken over the attribute text, so shift it by where the attributes start
        // inside the tag (`<` + name).
        let whole_style = style.get(0).unwrap();
        let attrs_off = 1 + captures[1].len();
        let start = attrs_off + whole_style.start();
        let end = attrs_off + whole_style.end();
        let mut out = String::with_capacity(captures[0].len() + 28);
        out.push_str(&captures[0][..start]);
        out.push_str(&format!(
            "style=\"display:inline-block;line-height:inherit;{value}\""
        ));
        out.push_str(&captures[0][end..]);
        out
    })
}

/// True when a lower-cased `style` value sets a border on any side.
pub(crate) fn has_border_declaration(style: &str) -> bool {
    style.split(';').any(|declaration| {
        let name = declaration
            .split(':')
            .next()
            .unwrap_or("")
            .trim()
            .trim_start_matches("-webkit-")
            .trim_start_matches("-moz-");
        name == "border" || name.starts_with("border-")
    })
}

/// Blitz's automatic table layout treats a cell's `width`/`height` as exact
/// width, while browsers treat it as a minimum and let the column grow to fit the
/// cell's content. Books that set a small width on every cell (`td { width: 1em }`
/// is common for character tables) therefore collapse their cells onto each other
/// and the text overlaps. Rewriting the declaration to `min-width` gives Blitz the
/// browser behaviour: the declared width stays a floor, the content sets the size.
pub(crate) fn widen_table_cell_widths(html: &str) -> Cow<'_, str> {
    if !contains_ignore_ascii_case(html, "<style") {
        return Cow::Borrowed(html);
    }
    static STYLE_BLOCK: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let style_block = STYLE_BLOCK.get_or_init(|| {
        regex::Regex::new(r"(?is)(<style\b[^>]*>)(.*?)(</style\s*>)").expect("style regex is valid")
    });
    style_block.replace_all(html, |captures: &regex::Captures<'_>| {
        format!(
            "{}{}{}",
            &captures[1],
            widen_cell_dimensions_in_stylesheet(&captures[2]),
            &captures[3]
        )
    })
}

/// True when the rule's subject is a table cell (`td`/`th`).
pub(crate) fn selector_targets_cell(selector: &str) -> bool {
    selector.split(',').any(|part| {
        let last = part.split_whitespace().last().unwrap_or("");
        let last = last.trim_start_matches(['>', '+', '~']);
        let name = last
            .split(['.', '#', ':', '['])
            .next()
            .unwrap_or("")
            .trim_end_matches(')');
        name.eq_ignore_ascii_case("td") || name.eq_ignore_ascii_case("th")
    })
}

pub(crate) fn widen_cell_dimensions_in_stylesheet(css: &str) -> String {
    if !contains_ignore_ascii_case(css, "width") && !contains_ignore_ascii_case(css, "height") {
        return css.to_string();
    }
    // `table-layout: fixed` really does use the declared widths; leave it alone.
    if contains_ignore_ascii_case(css, "table-layout")
        && css.to_ascii_lowercase().contains("table-layout: fixed")
    {
        return css.to_string();
    }
    static RULE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static WIDTH: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static HEIGHT: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let rule = RULE.get_or_init(|| {
        regex::Regex::new(r"(?is)([^{}]+)\{([^{}]*)\}").expect("CSS rule regex is valid")
    });
    let width = WIDTH.get_or_init(|| {
        regex::Regex::new(r"(?i)(^|;)(\s*)width(\s*):").expect("CSS width regex is valid")
    });
    let height = HEIGHT.get_or_init(|| {
        regex::Regex::new(r"(?i)(^|;)(\s*)height(\s*):").expect("CSS height regex is valid")
    });
    rule.replace_all(css, |captures: &regex::Captures<'_>| {
        let declarations = &captures[2];
        if !selector_targets_cell(&captures[1]) {
            return captures[0].to_string();
        }
        // A table cell's width and height are minima in CSS 2.1; Blitz treats a
        // declared height as the row's exact height, so `td { height: 1em }`
        // collapsed every row of the entity table and the cells painted over
        // the content below. `min-width`/`min-height` keep the floor and let the
        // row/cell grow to its content.
        let mut rewritten = declarations.to_string();
        if width.is_match(&rewritten) {
            rewritten = width
                .replace_all(&rewritten, "${1}${2}min-width${3}:")
                .into_owned();
        }
        if height.is_match(&rewritten) {
            rewritten = height
                .replace_all(&rewritten, "${1}${2}min-height${3}:")
                .into_owned();
        }
        format!("{}{{{}}}", &captures[1], rewritten)
    })
    .into_owned()
}

/// Blitz ignores `<caption>` (the table layout logs and skips it), so the title
/// of a table disappears. Move a leading caption in front of the table as a
/// centred block, which is where the reader would draw it.
pub(crate) fn move_table_captions(html: &str) -> Cow<'_, str> {
    if !contains_ignore_ascii_case(html, "<caption") {
        return Cow::Borrowed(html);
    }
    static CAPTION: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let caption = CAPTION.get_or_init(|| {
        regex::Regex::new(r"(?is)(<table\b[^>]*>)(\s*)<caption\b[^>]*>(.*?)</caption\s*>")
            .expect("caption regex is valid")
    });
    caption.replace_all(html, |captures: &regex::Captures<'_>| {
        format!(
            r#"<div class="cre-caption" style="display:block;text-align:center;">{}</div>{}"#,
            &captures[3], &captures[1]
        )
    })
}

pub(crate) fn strip_multi_column_styles(html: &str) -> Cow<'_, str> {
    // These regexes run over every chunk's HTML; a chunk without a
    // `column-*`/`columns` declaration cannot match and is skipped entirely.
    if !contains_ignore_ascii_case(html, "column") {
        return Cow::Borrowed(html);
    }
    static STYLE_BLOCK: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static STYLE_ATTR: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let style_block = STYLE_BLOCK.get_or_init(|| {
        regex::Regex::new(r"(?is)(<style\b[^>]*>)(.*?)(</style\s*>)").expect("style regex is valid")
    });
    let html = style_block
        .replace_all(html, |captures: &regex::Captures<'_>| {
            format!(
                "{}{}{}",
                &captures[1],
                strip_multi_column_declarations(&captures[2]),
                &captures[3]
            )
        })
        .into_owned();
    let style_attr = STYLE_ATTR.get_or_init(|| {
        regex::Regex::new(r#"(?is)(\sstyle\s*=\s*)(?:"([^"]*)"|'([^']*)')"#)
            .expect("style attribute regex is valid")
    });
    let out = style_attr
        .replace_all(&html, |captures: &regex::Captures<'_>| {
            if let Some(value) = captures.get(2) {
                format!(
                    "{}\"{}\"",
                    &captures[1],
                    strip_multi_column_declarations(value.as_str())
                )
            } else {
                format!(
                    "{}'{}'",
                    &captures[1],
                    strip_multi_column_declarations(captures.get(3).map_or("", |m| m.as_str()))
                )
            }
        })
        .into_owned();
    Cow::Owned(out)
}

/// block's layout text.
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

/// Inserts a `<style>` block into an HTML document: before `</head>` when the
/// document has one, else before `</body>`, else at the end.
///
/// Appending after `</html>` (which is what a bare `push_str` does) makes the
/// HTML parser drop the block, so standalone documents lost the base typography
/// and the MathML styles while generated chunk HTML - built with a head of our
/// own - did not.
fn rfind_ignore_ascii_case(haystack: &str, needle: &str) -> Option<usize> {
    let needle = needle.as_bytes();
    if needle.is_empty() {
        return Some(haystack.len());
    }
    haystack
        .as_bytes()
        .windows(needle.len())
        .rposition(|window| window.eq_ignore_ascii_case(needle))
}

pub(crate) fn insert_style(html: &mut String, css: &str) {
    let block = format!("<style>{css}</style>");
    let at = rfind_ignore_ascii_case(html, "</head>")
        .or_else(|| rfind_ignore_ascii_case(html, "</body>"))
        .unwrap_or(html.len());
    html.insert_str(at, &block);
}

pub(crate) fn strip_author_styles(html: &str) -> String {
    let bytes = remove_style_blocks(html.as_bytes().to_vec());
    let bytes = remove_link_stylesheets(bytes);
    String::from_utf8(bytes).unwrap_or_else(|_| html.to_string())
}

fn lower_ascii(bytes: &[u8]) -> Vec<u8> {
    let mut out = bytes.to_vec();
    for value in out.iter_mut() {
        if *value >= b'A' && *value <= b'Z' {
            *value += 32;
        }
    }
    out
}

pub(crate) fn find_case_insensitive(
    haystack: &[u8],
    needle_lower: &[u8],
    from: usize,
) -> Option<usize> {
    if needle_lower.is_empty() {
        return Some(from);
    }
    if from > haystack.len() || from + needle_lower.len() > haystack.len() {
        return None;
    }
    let upper = haystack.len() - needle_lower.len();
    (from..=upper).find(|start| {
        needle_lower
            .iter()
            .enumerate()
            .all(|(offset, needle)| haystack[start + offset].to_ascii_lowercase() == *needle)
    })
}

fn contains_in_range(haystack: &[u8], needle_lower: &[u8], start: usize, end: usize) -> bool {
    find_case_insensitive(haystack, needle_lower, start).is_some_and(|position| position <= end)
}

fn remove_range(bytes: &[u8], start: usize, end: usize) -> Vec<u8> {
    let end = end.min(bytes.len());
    let start = start.min(end);
    let mut out = Vec::with_capacity(bytes.len().saturating_sub(end - start));
    out.extend(bytes[..start].iter());
    out.extend(bytes[end..].iter());
    out
}

fn remove_style_blocks(bytes: Vec<u8>) -> Vec<u8> {
    let mut current = bytes;
    let mut search_from = 0usize;
    loop {
        let lower = lower_ascii(&current);
        let Some(start) = find_case_insensitive(&lower, b"<style", search_from) else {
            break;
        };
        // Style tags in our generated chunks may carry attributes.
        let Some(open_end) = find_case_insensitive(&lower, b">", start) else {
            break;
        };
        let Some(close_tag) = find_case_insensitive(&lower, b"</style>", open_end) else {
            break;
        };
        let close = close_tag + b"</style>".len();
        if base_style_block_is_marker(&current[open_end + 1..close_tag]) {
            // Our generated base typography CSS (font size, line height,
            // page padding) must survive "disable embedded styles": it is
            // our render parameter, not author styling. Keep and continue
            // searching after it.
            search_from = close;
        } else {
            current = remove_range(&current, start, close);
            search_from = 0;
        }
    }
    current
}

fn remove_link_stylesheets(bytes: Vec<u8>) -> Vec<u8> {
    let mut current = bytes;
    let mut start = 0usize;
    loop {
        let lower = lower_ascii(&current);
        let Some(tag_start) = find_case_insensitive(&lower, b"<link", start) else {
            break;
        };
        let Some(tag_end) = find_case_insensitive(&lower, b">", tag_start) else {
            break;
        };
        let is_stylesheet_link = contains_in_range(&lower, b"stylesheet", tag_start, tag_end)
            || contains_in_range(&lower, b"text/css", tag_start, tag_end);
        if is_stylesheet_link {
            current = remove_range(&current, tag_start, tag_end + 1);
            continue;
        }
        start = tag_end + 1;
    }
    current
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

#[cfg(test)]
#[test]
fn strip_author_styles_removes_embedded_style_and_stylesheet_link() {
    let html = r#"
<html>
<head>
<link rel="stylesheet" href="cover.css"></link>
<style>.hidden { visibility: hidden; }</style>
<style type="text/css">/* cre-render-base */
body { font-size: 20px; }
</style>
</head>
<body><p class="hidden">visible</p></body>
</html>
"#;
    let stripped = strip_author_styles(html);
    let bytes = stripped.as_bytes();
    // author styles are dropped
    assert!(find_case_insensitive(bytes, b"hidden { visibility", 0).is_none());
    assert!(find_case_insensitive(bytes, b"<link", 0).is_none());
    // our base typography CSS survives so font size (and page margins)
    // keep working with embedded styles disabled
    assert!(find_case_insensitive(bytes, b"cre-render-base", 0).is_some());
    assert!(find_case_insensitive(bytes, b"font-size: 20px", 0).is_some());
    assert!(find_case_insensitive(bytes, b"visible", 0).is_some());
}

#[cfg(test)]
mod font_size_tests {
    use super::*;

    #[test]
    fn absolute_font_size_keywords_use_the_browser_ratios() {
        let html = concat!(
            "<p style=\"font-size: x-large\">x</p>",
            "<style>h1 { font-size: large; } h2 { font-size: XX-SMALL; }</style>"
        );
        // 18px medium: x-large 1.5 -> 27, large 1.2 -> 22 (21.6 rounded up),
        // xx-small 0.6 -> 11 (10.8 rounded up).
        let out = absolute_font_size_keywords_become_px(html, 18.0);
        assert!(out.contains("font-size: 27px"), "{out}");
        assert!(out.contains("font-size: 22px"), "{out}");
        assert!(out.contains("font-size: 11px"), "{out}");
        // `smaller`/`larger` are relative keywords and stay as they are.
        let relative = absolute_font_size_keywords_become_px("p { font-size: smaller }", 18.0);
        assert_eq!(relative, "p { font-size: smaller }");
    }

    #[test]
    fn font_tags_get_pixel_sizes_from_the_reader_size() {
        let out = font_size_attributes_become_styles(
            "<font size=\"5\">x</font><font size=\"+1\">y</font><font size=\"1\">z</font>",
            18.0,
        );
        // 5 = x-large 27px, +1 = large 22px, 1 = x-small 14px (13.5 up).
        assert!(out.contains("font-size:27px"), "{out}");
        assert!(out.contains("font-size:22px"), "{out}");
        assert!(out.contains("font-size:14px"), "{out}");
        // An explicit declaration wins, like it does in a browser.
        let styled = font_size_attributes_become_styles(
            "<font size=\"6\" style=\"font-size:10px\">x</font>",
            18.0,
        );
        assert!(styled.contains("font-size:10px"), "{styled}");
        assert!(!styled.contains("font-size:36px"), "{styled}");
    }
}

pub(crate) fn base_style_block_is_marker(body: &[u8]) -> bool {
    // Cheap check; the marker is our own constant and ASCII.
    body.windows(MARKER_INNER.len())
        .any(|window| window == MARKER_INNER)
}

pub(crate) const MARKER_INNER: &[u8] = b"cre-render-base";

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

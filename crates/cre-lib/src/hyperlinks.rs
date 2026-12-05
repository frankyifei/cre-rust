//! Word, href and page lookup helpers shared by text building and navigation.

use std::collections::HashMap;

use anyhow::{Context, Result};
use percent_encoding::percent_decode_str;

use crate::{PageLink, TextBox, normalize_path};

/// Whether a character takes part in a word for text navigation.
pub(crate) fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '\'' | '\u{2019}' | '-' | '_')
}

/// Appends one link rectangle, merging segments with the same href.
pub(crate) fn push_link_segment(
    links: &mut Vec<PageLink>,
    href: &str,
    rect: &TextBox,
    start: usize,
    end: usize,
    char_count: usize,
    internal: bool,
) {
    if start >= end {
        return;
    }
    let x0 = rect.x + rect.width * (start as f32 / char_count as f32);
    let x1 = rect.x + rect.width * (end as f32 / char_count as f32);
    let segment = TextBox {
        text: String::new(),
        page: rect.page,
        x: x0,
        y: rect.y,
        width: (x1 - x0).max(1.0),
        height: rect.height,
    };
    if let Some(link) = links.iter_mut().find(|link| link.href == href) {
        link.rects.push(segment);
    } else {
        links.push(PageLink {
            href: href.to_string(),
            internal,
            rects: vec![segment],
        });
    }
}

/// Byte offset of a character offset, past the end when out of range.
pub(crate) fn byte_offset_for_char(text: &str, char_offset: usize) -> usize {
    text.char_indices()
        .nth(char_offset)
        .map_or(text.len(), |(offset, _)| offset)
}

/// Byte range of the word containing a byte offset.
pub(crate) fn word_byte_range(text: &str, byte_offset: usize) -> Option<(usize, usize)> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    if chars.is_empty() {
        return None;
    }

    let mut index = chars
        .iter()
        .position(|(offset, _)| *offset >= byte_offset)
        .unwrap_or(chars.len() - 1);
    if index >= chars.len() {
        index = chars.len() - 1;
    }

    if !is_word_char(chars[index].1) {
        if let Some(next) = chars[index + 1..]
            .iter()
            .position(|(_, ch)| is_word_char(*ch))
        {
            index += next + 1;
        } else {
            index = chars[..index]
                .iter()
                .rposition(|(_, ch)| is_word_char(*ch))?;
        }
    }

    let mut start = index;
    while start > 0 && is_word_char(chars[start - 1].1) {
        start -= 1;
    }

    let mut end = index + 1;
    while end < chars.len() && is_word_char(chars[end].1) {
        end += 1;
    }

    let start_byte = chars[start].0;
    let end_byte = chars.get(end).map_or(text.len(), |(offset, _)| *offset);
    (start_byte < end_byte).then_some((start_byte, end_byte))
}

/// Resource key and fragment of an href, decoded and normalized.
pub(crate) fn href_key(href: &str) -> (String, Option<String>) {
    let (path, fragment) = split_toc_href(href);
    let path = if path.contains("://") {
        url::Url::parse(path)
            .map(|url| {
                percent_decode_str(url.path().trim_start_matches('/'))
                    .decode_utf8_lossy()
                    .into_owned()
            })
            .unwrap_or_else(|_| path.to_string())
    } else {
        percent_decode_str(path).decode_utf8_lossy().into_owned()
    };
    let path = normalize_path(&path);
    let fragment = fragment.map(|fragment| {
        percent_decode_str(fragment)
            .decode_utf8_lossy()
            .into_owned()
    });
    (path, fragment)
}

/// Page of a navigation target, falling back to a resource-only match.
pub(crate) fn page_for_href(
    href_pages: &HashMap<(String, Option<String>), usize>,
    href: &str,
) -> Result<usize> {
    let (path, fragment) = href_key(href);
    href_pages
        .get(&(path.clone(), fragment))
        .or_else(|| href_pages.get(&(path, None)))
        .copied()
        .context("navigation target was not found in the rendered document")
}

/// Stand-in page for a navigation target whose chunk is not laid out yet.
pub(crate) fn provisional_page_for_href(
    first_pages: &HashMap<String, usize>,
    href: &str,
) -> Option<usize> {
    let (path, _fragment) = href_key(href);
    first_pages.get(&path).copied()
}

fn split_toc_href(href: &str) -> (&str, Option<&str>) {
    match href.find('#') {
        Some(index) => (&href[..index], Some(&href[index + 1..])),
        None => (href, None),
    }
}

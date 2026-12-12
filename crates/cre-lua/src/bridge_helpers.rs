use cre_lib::{ColorPageBitmap, Document, PageBitmap, PagePosition, TextBox, TextPosition};

/// Where a page-local text box lands in the visible window.
///
/// Page view only shows `current_page`, so boxes on other pages are dropped.
/// Scroll view may show parts of two or three pages, and a selection anchor can
/// be above the viewport, so the box is placed on the document y axis and
/// clipped to the window.
pub(crate) fn text_box_window_rect(
    inner: &Document,
    text_box: &TextBox,
    visible_page_count: i32,
) -> Option<(f32, f32, f32, f32)> {
    if !text_box.x.is_finite()
        || !text_box.y.is_finite()
        || !text_box.width.is_finite()
        || !text_box.height.is_finite()
        || text_box.width <= 0.0
        || text_box.height <= 0.0
    {
        return None;
    }

    if inner.is_scroll_mode() {
        let (page_start, _) = inner.page_band(text_box.page);
        let top = inner.viewport_top() as f32;
        let window_height = inner.page_height() as f32;
        let y0 = (page_start as f32 + text_box.y - top).max(0.0);
        let y1 = (page_start as f32 + text_box.y + text_box.height - top).min(window_height);
        if y1 <= y0 {
            return None;
        }
        return Some((text_box.x, y0, text_box.x + text_box.width, y1));
    }

    let current = inner.current_page();
    let visible_count = visible_page_count.max(1) as usize;
    if text_box.page < current || text_box.page >= current + visible_count {
        return None;
    }
    let x_offset = if text_box.page == current {
        0.0
    } else {
        inner.page_width() as f32
    };
    Some((
        text_box.x + x_offset,
        text_box.y,
        text_box.x + text_box.width + x_offset,
        text_box.y + text_box.height,
    ))
}

pub(crate) fn apply_color_text_highlight(
    bitmap: &mut ColorPageBitmap,
    boxes: &[TextBox],
    inner: &Document,
    visible_page_count: i32,
) {
    for text_box in boxes {
        let Some((x0, y0, x1, y1)) = text_box_window_rect(inner, text_box, visible_page_count)
        else {
            continue;
        };
        let left = x0.floor().max(0.0) as u32;
        let top = y0.floor().max(0.0) as u32;
        let right = x1.ceil().max(0.0) as u32;
        let bottom = y1.ceil().max(0.0) as u32;
        let right = right.min(bitmap.width);
        let bottom = bottom.min(bitmap.height);
        for y in top..bottom {
            for x in left..right {
                let index = ((y * bitmap.width + x) as usize) * 4;
                for channel in 0..3 {
                    if let Some(value) = bitmap.data.get_mut(index + channel) {
                        *value = 255 - *value;
                    }
                }
            }
        }
    }
}

pub(crate) fn apply_text_highlight(
    bitmap: &mut PageBitmap,
    boxes: &[TextBox],
    inner: &Document,
    visible_page_count: i32,
) {
    for text_box in boxes {
        let Some((x0, y0, x1, y1)) = text_box_window_rect(inner, text_box, visible_page_count)
        else {
            continue;
        };
        let left = x0.floor().max(0.0) as u32;
        let top = y0.floor().max(0.0) as u32;
        let right = x1.ceil().max(0.0) as u32;
        let bottom = y1.ceil().max(0.0) as u32;
        let right = right.min(bitmap.width);
        let bottom = bottom.min(bitmap.height);
        for y in top..bottom {
            for x in left..right {
                let index = (y * bitmap.width + x) as usize;
                if let Some(pixel) = bitmap.data.get_mut(index) {
                    *pixel = 255 - *pixel;
                }
            }
        }
    }
}

/// `spine_index` is the EPUB spine index, which differs from the XPointer's
/// DocFragment slot when a spine item was split into several parts.
pub(crate) fn cfi_for_position(position: &TextPosition, spine_index: u32) -> String {
    let mut path = String::new();
    for segment in &position.path {
        path.push('/');
        path.push_str(&(segment.index.saturating_mul(2)).to_string());
    }
    format!(
        "epubcfi(/6/{}!/4{}:{})",
        spine_index.saturating_mul(2),
        path,
        position.codepoint_offset
    )
}

pub(crate) fn cfi_range_for_positions(
    start: &TextPosition,
    end: &TextPosition,
    start_spine_index: u32,
) -> String {
    let base = cfi_for_position(start, start_spine_index);
    let base = base
        .strip_prefix("epubcfi(")
        .and_then(|value| value.strip_suffix(')'))
        .unwrap_or(base.as_str());
    format!(
        "epubcfi({},/1:{},/1:{})",
        base, start.codepoint_offset, end.codepoint_offset
    )
}

/// Where the reader is in the document: the top of the page being shown.
///
/// This used to add the page's first line offset, which made the text-box
/// mapping subtract it as well: a word's box came out one line offset too high,
/// and a box belonging to another page was shifted by whole pages. The renderer
/// draws a page from its start, so the page start is the position KOReader's
/// `getCurrentPos`/`gotoPos` round trip must use.
pub(crate) fn current_document_pos(inner: &Document) -> i64 {
    inner.viewport_top()
}

pub(crate) fn expand_to_visible_word_start(inner: &Document, xpointer: &str) -> String {
    let page = match inner.page_from_xpointer(xpointer).ok() {
        None => return xpointer.to_string(),
        Some(page) => page,
    };
    let (x, y) = match inner.point_from_xpointer(xpointer).ok().unwrap_or(None) {
        None => return xpointer.to_string(),
        Some((x, y)) => (x + 1.0, y),
    };
    let word = match inner
        .word_at(PagePosition { page, x, y })
        .ok()
        .unwrap_or(None)
    {
        None => return xpointer.to_string(),
        Some(word) => word,
    };
    let expanded = word.xpointer_range.start.to_xpointer();
    // An expansion may move the start backwards, never forwards: a point that
    // resolves to the wrong character would otherwise leave part of the
    // selection out.
    match inner.compare_xpointers(&expanded, xpointer) {
        Ok(ordering) if ordering >= 0 => expanded,
        _ => xpointer.to_string(),
    }
}

pub(crate) fn expand_to_visible_word_end(inner: &Document, xpointer: &str) -> String {
    let page = match inner.page_from_xpointer(xpointer).ok() {
        None => return xpointer.to_string(),
        Some(page) => page,
    };
    let (x, y) = match inner.point_from_xpointer(xpointer).ok().unwrap_or(None) {
        None => return xpointer.to_string(),
        Some((x, y)) => (x - 1.0, y),
    };
    let word = match inner
        .word_at(PagePosition { page, x, y })
        .ok()
        .unwrap_or(None)
    {
        None => return xpointer.to_string(),
        Some(word) => word,
    };
    let expanded = word
        .xpointer_range
        .end
        .as_ref()
        .map(|position| position.to_xpointer())
        .unwrap_or_else(|| xpointer.to_string());
    // An expansion may move the end forwards, never backwards.
    match inner.compare_xpointers(xpointer, &expanded) {
        Ok(ordering) if ordering >= 0 => expanded,
        _ => xpointer.to_string(),
    }
}

/// Maps a text box from its page's coordinates onto the window being shown.
///
/// The engine only renders page view (see `doc_set_view_mode`), so the window
/// is always the current page — plus the next one when the reader shows two
/// columns.
pub(crate) fn window_rect_for_page_box(
    visible_page_count: i32,
    inner: &Document,
    text_box: &TextBox,
) -> Option<(f32, f32, f32, f32)> {
    text_box_window_rect(inner, text_box, visible_page_count)
}

use std::sync::atomic::Ordering;

use mlua::ffi as lua;
use mlua::lua_State;

use super::{REGEX_SEARCH_ERROR, REGEX_SEARCH_ERROR_INVALID_PATTERN};
use crate::*;

pub(crate) unsafe extern "C-unwind" fn doc_find_text(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(query) = arg_str(l, 2) else {
            return 0;
        };
        let origin = arg_int(l, 3) as i32;
        let reverse = arg_bool(l, 4);
        let case_insensitive = arg_bool(l, 5);
        let pattern_is_regex = arg_bool(l, 6);
        let requested = arg_int(l, 7);
        let search_flags = arg_int(l, 8) as i32;
        let Some(inner) = doc_mut_synced(l).and_then(|doc| doc.inner.as_mut()) else {
            return 0;
        };
        // Full-text search walks every page, so a book that is still being laid
        // out in the background (or was opened lazily) has to be completed
        // first: chunks without lines would silently hide matches.
        if inner.ensure_layout_complete().is_err() {
            return 0;
        }
        let Some(hits) = find_text_document_hits(
            inner,
            &query,
            case_insensitive,
            pattern_is_regex,
            origin,
            reverse,
            search_flags,
            requested,
        ) else {
            return 0;
        };
        if hits.is_empty() {
            return 0;
        }
        let limit = if requested <= 0 {
            hits.len()
        } else {
            hits.len().min(requested as usize)
        };
        lua::lua_createtable(l, limit as c_int, 0);
        for (index, hit) in hits.iter().take(limit).enumerate() {
            push_match(l, hit, None);
            lua::lua_rawseti_(l, -2, (index + 1) as c_int);
        }
        push_int(l, limit as i64);
    }
    2
}

#[allow(clippy::too_many_arguments)]
fn find_text_document_hits(
    inner: &cre_lib::Document,
    query: &str,
    case_insensitive: bool,
    pattern_is_regex: bool,
    origin: i32,
    reverse: bool,
    search_flags: i32,
    requested: i64,
) -> Option<Vec<cre_lib::SearchHit>> {
    if query.is_empty() {
        return Some(Vec::new());
    }
    let max_hits = (requested > 0).then_some(requested as usize);
    match inner.find_text_with_direction_flags(
        query,
        case_insensitive,
        pattern_is_regex,
        origin,
        reverse,
        search_flags,
        max_hits,
    ) {
        Ok(hits) => Some(hits),
        Err(_) => {
            if pattern_is_regex {
                REGEX_SEARCH_ERROR.store(REGEX_SEARCH_ERROR_INVALID_PATTERN, Ordering::Relaxed);
            }
            None
        }
    }
}

fn find_all_document_hits(
    inner: &cre_lib::Document,
    query: &str,
    case_insensitive: bool,
    pattern_is_regex: bool,
    search_flags: i32,
    requested: i64,
) -> Option<Vec<cre_lib::SearchHit>> {
    if query.is_empty() {
        return Some(Vec::new());
    }
    let max_hits = (requested > 0).then_some(requested as usize);
    match inner.find_text_with_search_flags(
        query,
        case_insensitive,
        pattern_is_regex,
        search_flags,
        max_hits,
    ) {
        Ok(hits) => Some(hits),
        Err(_) => {
            if pattern_is_regex {
                REGEX_SEARCH_ERROR.store(REGEX_SEARCH_ERROR_INVALID_PATTERN, Ordering::Relaxed);
            }
            None
        }
    }
}

unsafe fn push_match(l: *mut lua_State, hit: &cre_lib::SearchHit, matched_text: Option<&str>) {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        lua::lua_createtable(l, 0, 7);
        push_str(l, "start");
        push_str(l, &hit.xpointer_range.start.to_xpointer());
        lua::lua_rawset(l, -3);
        push_str(l, "end");
        let end = hit.xpointer_range.end.as_ref().map_or_else(
            || hit.xpointer_range.start.to_xpointer(),
            |end| end.to_xpointer(),
        );
        push_str(l, &end);
        lua::lua_rawset(l, -3);
        if let Some(text) = matched_text {
            push_str(l, "matched_text");
            push_str(l, text);
            lua::lua_rawset(l, -3);
            push_str(l, "prev_text");
            push_str(l, "");
            lua::lua_rawset(l, -3);
            push_str(l, "matched_word_prefix");
            push_str(l, "");
            lua::lua_rawset(l, -3);
            push_str(l, "matched_word_suffix");
            push_str(l, "");
            lua::lua_rawset(l, -3);
        }
    }
}

pub(crate) unsafe extern "C-unwind" fn doc_find_all_text(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(query) = arg_str(l, 2) else {
            return 0;
        };
        let case_insensitive = arg_bool(l, 3);
        let pattern_is_regex = arg_bool(l, 4);
        let requested = arg_int(l, 5);
        let get_matched_text = arg_bool(l, 6);
        let search_flags = arg_int(l, 8) as i32;
        let Some(inner) = doc_mut_synced(l).and_then(|doc| doc.inner.as_mut()) else {
            return 0;
        };
        if inner.ensure_layout_complete().is_err() {
            return 0;
        }
        let Some(hits) = find_all_document_hits(
            inner,
            &query,
            case_insensitive,
            pattern_is_regex,
            search_flags,
            requested,
        ) else {
            return 0;
        };
        if hits.is_empty() {
            return 0;
        }
        let limit = if requested <= 0 {
            hits.len()
        } else {
            hits.len().min(requested as usize)
        };
        lua::lua_createtable(l, limit as c_int, 0);
        for (index, hit) in hits.iter().take(limit).enumerate() {
            push_match(l, hit, get_matched_text.then_some(query.as_str()));
            lua::lua_rawseti_(l, -2, (index + 1) as c_int);
        }
        push_int(l, limit as i64);
    }
    2
}

pub(crate) unsafe extern "C-unwind" fn doc_word_from_position(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let x = arg_int(l, 2) as f32;
        let y = arg_int(l, 3) as f32;
        let word = doc_ref(l).and_then(|doc| {
            let inner = doc.inner.as_ref()?;
            inner
                .word_at(cre_lib::PagePosition {
                    page: inner.current_page(),
                    x,
                    y,
                })
                .ok()
                .flatten()
        });
        let Some(word) = word else {
            return 0;
        };
        let rect = word.rects.first();
        lua::lua_createtable(l, 0, 6);
        push_str(l, "word");
        push_str(l, &word.text);
        lua::lua_rawset(l, -3);
        push_str(l, "text");
        push_str(l, &word.text);
        lua::lua_rawset(l, -3);
        push_str(l, "pos0");
        push_str(l, &word.xpointer_range.start.to_xpointer());
        lua::lua_rawset(l, -3);
        push_str(l, "pos1");
        let end = word
            .xpointer_range
            .end
            .as_ref()
            .map_or_else(String::new, |position| position.to_xpointer());
        push_str(l, &end);
        lua::lua_rawset(l, -3);
        for (key, value) in rect.map_or(
            [("x0", 0.0), ("y0", 0.0), ("x1", 0.0), ("y1", 0.0)],
            |rect| {
                [
                    ("x0", rect.x),
                    ("y0", rect.y),
                    ("x1", rect.x + rect.width),
                    ("y1", rect.y + rect.height),
                ]
            },
        ) {
            push_str(l, key);
            push_int(l, value.round() as i64);
            lua::lua_rawset(l, -3);
        }
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_nearest_word_from_position(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let x = arg_int(l, 2) as f32;
        let y = arg_int(l, 3) as f32;
        let direction = if lua::lua_isnoneornil(l, 4) != 0 {
            0
        } else {
            arg_int(l, 4).clamp(0, 4) as u32
        };
        let word = doc_ref(l).and_then(|doc| {
            let inner = doc.inner.as_ref()?;
            let page_count = inner.page_count();
            let start = inner.current_page();
            let pages = (start..=(start + doc.visible_page_count.max(1) as usize - 1))
                .filter(|page| *page >= 1 && *page <= page_count)
                .collect::<Vec<_>>();
            inner
                .nearest_word_at(
                    cre_lib::PagePosition { page: start, x, y },
                    &pages,
                    direction,
                )
                .ok()
                .flatten()
        });
        let Some(word) = word else {
            return 0;
        };
        lua::lua_createtable(l, 0, 3);
        push_str(l, "text");
        push_str(l, &word.text);
        lua::lua_rawset(l, -3);
        push_str(l, "pos0");
        push_str(l, &word.xpointer_range.start.to_xpointer());
        lua::lua_rawset(l, -3);
        push_str(l, "pos1");
        let end = word
            .xpointer_range
            .end
            .as_ref()
            .map_or_else(String::new, |position| position.to_xpointer());
        push_str(l, &end);
        lua::lua_rawset(l, -3);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_text_from_positions(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let x0 = arg_int(l, 2) as f32;
        let y0 = arg_int(l, 3) as f32;
        let x1 = arg_int(l, 4) as f32;
        let y1 = arg_int(l, 5) as f32;
        let draw_selection = if lua::lua_isboolean(l, 6) != 0 {
            arg_bool(l, 6)
        } else {
            true
        };
        let draw_segmented = if lua::lua_isboolean(l, 7) != 0 {
            arg_bool(l, 7)
        } else {
            true
        };
        let include_images = lua::lua_isboolean(l, 8) != 0 && arg_bool(l, 8);
        let grab_words = if lua::lua_isboolean(l, 9) != 0 {
            arg_bool(l, 9)
        } else {
            true
        };
        let is_single_point = (x0 - x1).abs() < 1.0 && (y0 - y1).abs() < 1.0;
        let (sx, sy, ex, ey) = if y1 < y0 || (y1 == y0 && x1 < x0) {
            (x1, y1, x0, y0)
        } else {
            (x0, y0, x1, y1)
        };
        let Some((text, pos0, pos1)) = doc_mut_synced(l).and_then(|doc| {
            doc.last_range = None;
            doc.last_boxes.clear();
            let mut result = {
                let inner = doc.inner.as_ref()?;
                let page = inner.current_page();
                let start = cre_lib::PagePosition { page, x: sx, y: sy };
                let end = cre_lib::PagePosition { page, x: ex, y: ey };
                if is_single_point {
                    let word = inner.word_at(start).ok().flatten()?;
                    let start_pos = word.xpointer_range.start.to_xpointer();
                    let end_pos = word.xpointer_range.end.as_ref()?.to_xpointer();
                    Some((
                        word.text,
                        start_pos.clone(),
                        end_pos.clone(),
                        (start_pos, end_pos),
                        word.rects,
                    ))
                } else {
                    let selection = inner.selection(start, end).ok().flatten()?;
                    let start_pos = selection.xpointer_range.start.to_xpointer();
                    let end_pos = selection
                        .xpointer_range
                        .end
                        .as_ref()
                        .map_or_else(String::new, |position| position.to_xpointer());
                    Some((
                        selection.text,
                        start_pos.clone(),
                        end_pos.clone(),
                        (start_pos, end_pos),
                        selection.rects,
                    ))
                }
            };
            if let Some((_, _, _, range, boxes)) = &result {
                doc.last_range = Some(range.clone());
                doc.last_boxes = boxes.clone();
                if draw_selection {
                    doc.highlight = Some(range.clone());
                }
            }
            if grab_words && !is_single_point {
                let extension = if let Some(inner) = doc.inner.as_ref() {
                    if let Some(start_word) = inner
                        .word_at(cre_lib::PagePosition {
                            page: inner.current_page(),
                            x: sx,
                            y: sy,
                        })
                        .ok()
                        .flatten()
                    {
                        if let Some(start_word_end) = start_word.xpointer_range.end.as_ref() {
                            let use_start = start_word.xpointer_range.start.to_xpointer();
                            let use_start_end = start_word_end.to_xpointer();
                            if use_start != use_start_end {
                                if let Some(end_word) = inner
                                    .word_at(cre_lib::PagePosition {
                                        page: inner.current_page(),
                                        x: ex,
                                        y: ey,
                                    })
                                    .ok()
                                    .flatten()
                                {
                                    if let Some(end_pos_ref) = end_word.xpointer_range.end.as_ref()
                                    {
                                        let use_end = end_pos_ref.to_xpointer();
                                        let new_text = inner
                                            .text_between_xpointers(&use_start, &use_end)
                                            .ok()
                                            .unwrap_or_default();
                                        if !new_text.trim().is_empty() {
                                            let new_boxes = inner
                                                .boxes_between_xpointers(&use_start, &use_end)
                                                .ok()
                                                .unwrap_or_default();
                                            if !new_boxes.is_empty() {
                                                let new_range =
                                                    (use_start.clone(), use_end.clone());
                                                Some((
                                                    new_text, use_start, use_end, new_range,
                                                    new_boxes,
                                                ))
                                            } else {
                                                None
                                            }
                                        } else {
                                            None
                                        }
                                    } else {
                                        None
                                    }
                                } else {
                                    None
                                }
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some((new_text, use_start, use_end, range, boxes)) = extension {
                    let range_for_highlight = range.clone();
                    let boxes_for_cache = boxes.clone();
                    result = Some((new_text, use_start, use_end, range, boxes));
                    doc.last_range = Some(range_for_highlight.clone());
                    doc.last_boxes = boxes_for_cache;
                    if draw_selection {
                        doc.highlight = Some(range_for_highlight.clone());
                    }
                }
            }
            let _ = draw_segmented;
            let _ = include_images;
            result.map(|(text, start_pos, end_pos, _, _)| (text, start_pos, end_pos))
        }) else {
            return 0;
        };

        lua::lua_createtable(l, 0, 3);
        push_str(l, "text");
        push_str(l, &text);
        lua::lua_rawset(l, -3);
        push_str(l, "pos0");
        push_str(l, &pos0);
        lua::lua_rawset(l, -3);
        push_str(l, "pos1");
        push_str(l, &pos1);
        lua::lua_rawset(l, -3);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_word_boxes_from_positions(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(start) = arg_str(l, 2) else {
            lua::lua_newtable(l);
            return 1;
        };
        let Some(end) = arg_str(l, 3) else {
            lua::lua_newtable(l);
            return 1;
        };
        let get_segments = lua::lua_isboolean(l, 4) != 0 && arg_bool(l, 4);
        let _include_images = lua::lua_isboolean(l, 5) != 0 && arg_bool(l, 5);
        let Some(doc) = doc_ref(l) else {
            lua::lua_newtable(l);
            return 1;
        };
        let Some(inner) = doc.inner.as_ref() else {
            lua::lua_newtable(l);
            return 1;
        };
        if let Some((last_start, last_end)) = doc.last_range.as_ref()
            && start == last_start.as_str()
            && end == last_end.as_str()
        {
            let cached_boxes = doc.last_boxes.clone();
            lua::lua_newtable(l);
            let mut cached_index = 0;
            for text_box in cached_boxes.iter() {
                if let Some((x0, y0, x1, y1)) =
                    window_rect_for_page_box(doc.visible_page_count, inner, text_box)
                {
                    cached_index += 1;
                    lua::lua_createtable(l, 0, 4);
                    for (key, value) in [("x0", x0), ("y0", y0), ("x1", x1), ("y1", y1)] {
                        push_str(l, key);
                        push_int(l, value.round() as i64);
                        lua::lua_rawset(l, -3);
                    }
                    lua::lua_rawseti_(l, -2, cached_index as c_int);
                }
            }
            return 1;
        }
        let use_start = if get_segments {
            start.clone()
        } else {
            expand_to_visible_word_start(inner, &start)
        };
        let use_end = if get_segments {
            end.clone()
        } else {
            expand_to_visible_word_end(inner, &end)
        };
        let Some(raw_boxes) = inner.boxes_between_xpointers(&use_start, &use_end).ok() else {
            return 0;
        };
        lua::lua_newtable(l);
        let mut index = 0;
        for text_box in raw_boxes.iter() {
            if let Some((x0, y0, x1, y1)) =
                window_rect_for_page_box(doc.visible_page_count, inner, text_box)
            {
                index += 1;
                lua::lua_createtable(l, 0, 4);
                for (key, value) in [("x0", x0), ("y0", y0), ("x1", x1), ("y1", y1)] {
                    push_str(l, key);
                    push_int(l, value.round() as i64);
                    lua::lua_rawset(l, -3);
                }
                lua::lua_rawseti_(l, -2, index as c_int);
            }
        }
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_text_from_xpointers(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(start) = arg_str(l, 2) else {
            return 0;
        };
        let Some(end) = arg_str(l, 3) else {
            return 0;
        };
        let draw_selection = lua::lua_isboolean(l, 4) != 0 && arg_bool(l, 4);
        let draw_segmented = if lua::lua_isboolean(l, 5) != 0 {
            arg_bool(l, 5)
        } else {
            draw_selection
        };
        let include_images = lua::lua_isboolean(l, 6) != 0 && arg_bool(l, 6);
        let text = doc_ref(l).and_then(|doc| {
            let inner = doc.inner.as_ref()?;
            inner.text_between_xpointers(&start, &end).ok()
        });
        if draw_selection && let Some(doc) = doc_mut_synced(l) {
            doc.highlight = Some((start.clone(), end.clone()));
            doc.last_range = Some((start.clone(), end.clone()));
            let _ = draw_segmented;
            let _ = include_images;
        }
        push_str(l, text.as_deref().unwrap_or_default());
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_link_from_position(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let x = arg_int(l, 2) as f32;
        let y = arg_int(l, 3) as f32;
        let hit = doc_ref(l).and_then(|doc| {
            let inner = doc.inner.as_ref()?;
            inner
                .hit_test(cre_lib::PagePosition {
                    page: inner.current_page(),
                    x,
                    y,
                })
                .ok()
                .flatten()
        });
        if let Some(hit) = hit {
            let Some(inner) = doc_ref(l).and_then(|doc| doc.inner.as_ref()) else {
                push_str(l, "");
                return 1;
            };
            let link = hit.link.unwrap_or_default();
            if !link.is_empty() {
                let target_xp = inner
                    .page_from_href(&link)
                    .ok()
                    .and_then(|page| inner.xpointer_from_page(page).ok());
                push_str(l, target_xp.unwrap_or(link).as_ref());
                let source_xp = inner.xpointer_from_position(&hit.text_position).ok();
                if let Some(source_xp) = source_xp {
                    push_str(l, source_xp.as_ref());
                } else {
                    push_str(l, "");
                }
                return 2;
            }
        }
        push_str(l, "");
    }
    1
}

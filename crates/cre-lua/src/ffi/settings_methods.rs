use std::ffi::c_int;
use std::hash::{Hash, Hasher};
use std::sync::atomic::Ordering;

use mlua::ffi as lua;
use mlua::lua_State;

use super::{REGEX_SEARCH_ERROR, REGEX_SEARCH_ERROR_INVALID_PATTERN, REGEX_SEARCH_ERROR_NONE};
use crate::*;

pub(crate) unsafe extern "C-unwind" fn doc_set_view_dimen(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        if let Some(doc) = doc_mut(l) {
            let width = arg_int(l, 2).max(1) as u32;
            let height = arg_int(l, 3).max(1) as u32;
            if (width, height) != (doc.width, doc.height) {
                doc.width = width;
                doc.height = height;
                if doc.inner.is_some() {
                    doc.relayout();
                }
            }
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_set_page_margins(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        if let Some(doc) = doc_mut(l) {
            let margins = (
                arg_int(l, 2) as i32,
                arg_int(l, 3) as i32,
                arg_int(l, 4) as i32,
                arg_int(l, 5) as i32,
            );
            if margins != doc.margins {
                doc.margins = margins;
                if doc.inner.is_some() {
                    doc.relayout();
                }
            }
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_set_font_face(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        if let Some(doc) = doc_mut(l) {
            let face = arg_str(l, 2).unwrap_or_default();
            doc.assign_font_face(face);
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_set_font_size(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        if let Some(doc) = doc_mut(l) {
            let font_size = arg_int(l, 2).clamp(1, 512) as i32;
            if font_size != doc.font_size {
                doc.font_size = font_size;
                if doc.inner.is_some() {
                    doc.relayout();
                }
            }
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_get_int_property(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(name) = arg_str(l, 2) else {
            return 0;
        };
        let Some(doc) = doc_lazy_ref(l) else {
            return 0;
        };
        let (left, top, right, bottom) = doc.margins;
        let value = match name.as_str() {
            "font.size" => i64::from(doc.font_size),
            "view.mode" => i64::from(doc.view_mode),
            "crengine.page.margin.left" => i64::from(left),
            "crengine.page.margin.top" => i64::from(top),
            "crengine.page.margin.right" => i64::from(right),
            "crengine.page.margin.bottom" => i64::from(bottom),
            "crengine.interline.space" => i64::from(doc.interline),
            "crengine.page.header.height" => i64::from(doc.header_height),
            "window.pages.two.visible.as.one.page.number" => {
                i64::from(doc.two_visible_pages_count_as_one())
            }
            "window.status.battery.percent" => i64::from(doc.battery),
            "crengine.render.dpi" => i64::from(doc.render_dpi),
            "crengine.render.scale.font.with.dpi" => {
                if doc.scale_font_with_dpi {
                    1_i64
                } else {
                    0_i64
                }
            }
            _ => doc
                .properties
                .get(&name)
                .and_then(|value| value.parse::<i64>().ok())
                .unwrap_or(0),
        };
        push_int(l, value);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_get_string_property(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(name) = arg_str(l, 2) else {
            return 0;
        };
        let Some(doc) = doc_lazy_ref(l) else {
            return 0;
        };
        let value = match name.as_str() {
            "font.face.default" | "font.face" => doc.font_face.clone(),
            "crengine.textlang.main.lang" => {
                let fallback = doc
                    .inner
                    .as_ref()
                    .and_then(|inner| inner.metadata().language.clone())
                    .unwrap_or_default();
                doc.properties
                    .get(&name)
                    .filter(|value| !value.is_empty())
                    .cloned()
                    .unwrap_or(fallback)
            }
            _ => doc.properties.get(&name).cloned().unwrap_or_default(),
        };
        push_str(l, &value);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_set_int_property(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(name) = arg_str(l, 2) else {
            return 0;
        };
        let value = arg_int(l, 3);
        let Some(doc) = doc_mut(l) else {
            return 0;
        };
        let relayout = doc.apply_int_property(&name, value);
        if relayout && doc.inner.is_some() {
            doc.relayout();
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_set_string_property(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(name) = arg_str(l, 2) else {
            return 0;
        };
        let value = arg_str(l, 3).unwrap_or_default();
        let Some(doc) = doc_mut(l) else {
            return 0;
        };
        let previous = doc.properties.get(&name).cloned().unwrap_or(String::new());
        doc.properties.insert(name.clone(), value.clone());
        match name.as_str() {
            "font.face.default" | "font.face" => {
                doc.assign_font_face(value.clone());
            }
            "crengine.highlight.selection.color" => {}
            "crengine.font.fallback.faces" | "crengine.font.family.faces"
                if previous != value && doc.inner.is_some() =>
            {
                doc.relayout();
            }
            "font.face.base.weight" | "font.face.weight.embolden"
                if previous != value && doc.inner.is_some() =>
            {
                doc.relayout();
            }
            _ => {}
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_request_render(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        if let Some(doc) = doc_mut(l) {
            doc.render_requested = true;
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_set_alt_prop(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(name) = arg_str(l, 2) else {
            return 0;
        };
        if let Some(doc) = doc_mut(l) {
            if let Some(value) = arg_str(l, 3) {
                doc.alt_properties.insert(name, value);
            } else {
                doc.alt_properties.remove(&name);
            }
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_can_partial_rerender(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe { push_bool(l, doc_ref(l).is_some_and(|doc| doc.inner.is_some())) };
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_is_partial_enabled(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe { push_bool(l, doc_ref(l).is_some_and(|doc| doc.partial_rerendering)) };
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_enable_partial(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let enabled = arg_bool(l, 2);
        if let Some(doc) = doc_mut(l) {
            doc.partial_rerendering = enabled;
        }
        push_bool(
            l,
            enabled && doc_ref(l).is_some_and(|doc| doc.inner.is_some()),
        );
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_partial_count(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state. Not synced, for the same reason as
    // doc_rerender_delayed.
    unsafe {
        let count = doc_lazy_ref(l).map_or(0, |doc| {
            doc.rerender_count as i64
                + doc
                    .inner
                    .as_ref()
                    .map_or(0, |inner| inner.background_installs())
        });
        push_int(l, count);
    }
    1
}

/// Whether the engine still has stale chunks to lay out for the current
/// settings (a relayout that is finishing in the background).
///
/// cre.cpp has no equivalent: crengine's background rerendering runs in a
/// subprocess and signals completion by reloading the document, which KOReader
/// sees as a new document. We lay the chunks out in this process, so KOReader
/// needs a pollable state to know when the page numbering is final (and to drop
/// its cached page total and ToC then).
pub(crate) unsafe extern "C-unwind" fn doc_has_pending_rerendering(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state. Not synced, for the same reason as
    // doc_partial_count: this is a state query, and syncing would apply a
    // pending settings change as a side effect of asking.
    unsafe {
        let pending = doc_lazy_ref(l)
            .and_then(|doc| doc.inner.as_ref())
            .is_some_and(|inner| inner.has_background_layout());
        push_bool(l, pending);
    }
    1
}

/// Installs the chunk layouts the background worker has finished and reports
/// whether the pass is still running.
///
/// This is the *poll*: the engine can only install a finished layout on the
/// thread that owns the document, so a host that wants the page numbers to
/// settle while it is otherwise idle has to give it a call to run on. Reading
/// the laid out document installs them too (every read goes through
/// `sync_layout`), but that is a side effect; a host should not have to know
/// that asking for a page number is what makes progress happen.
///
/// `hasPendingRerendering` stays a pure predicate: it does not install
/// anything, so a caller can watch the state without driving it.
pub(crate) unsafe extern "C-unwind" fn doc_poll_pending_rerendering(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state. Deliberately not `doc_ref_mut`:
    // polling must not apply a pending settings change, which is a much bigger
    // step than installing what the worker has already finished.
    unsafe {
        let pending = match doc_mut(l).and_then(|doc| doc.inner.as_mut()) {
            Some(inner) => {
                inner.drain_background_layouts();
                inner.has_background_layout()
            }
            None => false,
        };
        push_bool(l, pending);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_rerender_delayed(l: *mut lua_State) -> c_int {
    // Always false: answering true here does not mean "skip the render", it
    // starts ReaderRolling's background-rerendering automation (wait 3 s,
    // render the document in a subprocess, wait 5 s, then reload the whole
    // document). crengine can afford that because it really does partial
    // rerendering; for us each step is another full layout.
    // SAFETY: `l` is the active Lua state.
    unsafe { push_bool(l, false) };
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_set_view_mode(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        if let Some(doc) = doc_mut(l) {
            let scroll = arg_int(l, 2) == i64::from(SCROLL_VIEW_MODE);
            doc.view_mode = if scroll {
                SCROLL_VIEW_MODE
            } else {
                PAGE_VIEW_MODE
            };
            if let Some(inner) = doc.inner.as_mut() {
                inner.set_view_mode(scroll);
            }
        }
    }
    0
}
pub(crate) unsafe extern "C-unwind" fn doc_set_header_info(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let info = arg_int(l, 2);
        if let Some(doc) = doc_mut(l) {
            doc.properties
                .insert("header.info".to_string(), info.to_string());
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_set_page_info_override(_l: *mut lua_State) -> c_int {
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_set_header_font(_l: *mut lua_State) -> c_int {
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_set_header_progress(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        if let Some(doc) = doc_mut(l) {
            let pages = arg_int(l, 2).max(1);
            let mut bounds = vec![0];
            if lua::lua_istable(l, 3) != 0 {
                let len = lua::lua_objlen(l, 3);
                for index in 1..=len {
                    lua::lua_rawgeti(
                        l,
                        3,
                        lua::lua_Integer::try_from(index).unwrap_or(lua::lua_Integer::MAX),
                    );
                    if lua::lua_isnumber(l, -1) != 0 {
                        let page = arg_int(l, -1);
                        // The page comes from Lua and can be any integer, so
                        // the multiply runs in i128 to keep a huge value from
                        // overflowing (a panic in debug builds, a wrong mark
                        // in release ones).
                        let mark = i128::from(page.saturating_sub(1)) * 10_000 / i128::from(pages);
                        bounds.push(i64::try_from(mark).unwrap_or(if mark < 0 {
                            i64::MIN
                        } else {
                            i64::MAX
                        }));
                    }
                    lua::lua_pop(l, 1);
                }
            }
            bounds.push(10_000);
            doc.properties.insert(
                "header.progress.marks".to_string(),
                bounds
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(","),
            );
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_set_default_interline(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        if let Some(doc) = doc_mut(l) {
            let value = arg_int(l, 2).clamp(0, 1000) as i32;
            if value != doc.interline {
                doc.interline = value;
                doc.properties
                    .insert("crengine.interline.space".to_string(), value.to_string());
                if doc.inner.is_some() {
                    doc.relayout();
                }
            }
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_set_stylesheet(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(doc) = doc_mut(l) else {
            return 0;
        };
        let mut stylesheet = String::new();
        if let Some(path) = arg_str(l, 2)
            && let Ok(content) = std::fs::read_to_string(&path)
        {
            stylesheet.push_str(&content);
        }
        if let Some(content) = arg_str(l, 3) {
            if !stylesheet.is_empty() {
                stylesheet.push_str("\r\n");
            }
            stylesheet.push_str(&content);
        }
        let changed = stylesheet != doc.stylesheet;
        doc.stylesheet = stylesheet.clone();
        doc.properties.insert("stylesheet".to_string(), stylesheet);
        if changed && doc.inner.is_some() {
            doc.relayout();
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_set_embedded_stylesheet(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let enabled = arg_int(l, 2) != 0;
        let value = if enabled {
            "1".to_string()
        } else {
            "0".to_string()
        };
        if let Some(doc) = doc_mut(l) {
            let changed = doc.embedded_stylesheet_enabled != enabled;
            doc.embedded_stylesheet_enabled = enabled;
            doc.properties
                .insert("crengine.doc.embedded.styles.enabled".to_string(), value);
            if changed {
                doc.relayout();
            }
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_set_embedded_fonts(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let enabled = arg_int(l, 2) != 0;
        let value = if enabled {
            "1".to_string()
        } else {
            "0".to_string()
        };
        if let Some(doc) = doc_mut(l) {
            let changed = doc.embedded_fonts_enabled != enabled;
            doc.embedded_fonts_enabled = enabled;
            doc.properties
                .insert("crengine.doc.embedded.fonts.enabled".to_string(), value);
            if changed {
                doc.relayout();
            }
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_set_background_image(_l: *mut lua_State) -> c_int {
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_set_visible_page_count(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        if let Some(doc) = doc_mut(l) {
            let count = arg_int(l, 2);
            let only_if_sane = if lua::lua_isboolean(l, 3) != 0 {
                arg_bool(l, 3)
            } else {
                true
            };
            let next = count.clamp(1, 4) as i32;
            if count == i64::from(next) || !only_if_sane {
                doc.visible_page_count = next;
            }
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_adjust_font_sizes(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let dpi_value = arg_int(l, 2);
        if let Some(doc) = doc_mut(l) {
            doc.properties
                .insert("crengine.render.dpi".to_string(), dpi_value.to_string());
            let dpi = dpi_value.clamp(0, i64::from(u32::MAX)) as u32;
            if dpi != doc.render_dpi {
                doc.render_dpi = dpi;
                if doc.inner.is_some() {
                    doc.relayout();
                }
            }
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_set_battery_state(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let battery = arg_int(l, 2);
        if let Some(doc) = doc_mut(l) {
            doc.battery = battery as i32;
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_set_callback(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state. The Lua callback is stored in the
    // registry, matching `cre.cpp`'s `setCallback` behavior.
    unsafe {
        if lua::lua_isfunction(l, 2) != 0 {
            if let Some(doc) = doc_mut(l) {
                if let Some(previous) = doc.callback {
                    lua::luaL_unref(l, lua::LUA_REGISTRYINDEX, previous);
                }
                lua::lua_pushvalue(l, 2);
                doc.callback = Some(lua::luaL_ref(l, lua::LUA_REGISTRYINDEX));
            } else {
                let reference = lua::luaL_ref(l, lua::LUA_REGISTRYINDEX);
                lua::luaL_unref(l, lua::LUA_REGISTRYINDEX, reference);
            }
        } else {
            if let Some(doc) = doc_mut(l) {
                if let Some(previous) = doc.callback {
                    lua::luaL_unref(l, lua::LUA_REGISTRYINDEX, previous);
                }
                doc.callback = None;
            }
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_cache_false(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe { push_bool(l, false) };
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_cache_path(_l: *mut lua_State) -> c_int {
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_invalidate_cache(_l: *mut lua_State) -> c_int {
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_update_toc(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        if let Some(doc) = doc_mut_synced(l)
            && doc.inner.is_some()
        {
            doc.relayout();
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_statistics(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(inner) = doc_ref(l).and_then(|doc| doc.inner.as_ref()) else {
            push_str(l, "");
            return 1;
        };
        let mut characters = 0usize;
        let mut words = 0usize;
        for page in 1..=inner.page_count() {
            if let Ok(text) = inner.page_text(page) {
                characters += text.chars().count();
                words += text.split_whitespace().count();
            }
        }
        push_str(
            l,
            &format!(
                "characters: {characters}, words: {words}, pages: {}",
                inner.page_count()
            ),
        );
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_unknown_entities(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        push_str(l, "");
        push_str(l, "");
        push_str(l, "");
    }
    3
}

pub(crate) unsafe extern "C-unwind" fn doc_build_alternative_toc(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        if let Some(doc) = doc_mut_synced(l) {
            doc.properties
                .insert("toc.alternative".to_string(), "1".to_string());
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_is_alternative_toc(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let value = doc_ref(l)
            .and_then(|doc| doc.properties.get("toc.alternative"))
            .is_some_and(|value| value == "1");
        push_bool(l, value);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_get_page_flow(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let page = arg_int(l, 2);
        let value = doc_ref(l).and_then(|doc| {
            let inner = doc.inner.as_ref()?;
            let page_idx = usize::try_from(page).ok()?;
            if page < 1 || page_idx > inner.page_count() {
                return Some(-1);
            }
            Some(inner.page_flow(page_idx))
        });
        push_int(l, value.unwrap_or(-1));
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_get_page_offset_x(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let page = arg_int(l, 2);
        let offset = doc_ref(l).and_then(|doc| {
            let inner = doc.inner.as_ref()?;
            if page < 1 || usize::try_from(page).ok()? > inner.page_count() {
                return Some(0);
            }
            let count = i64::from(doc.visible_page_count.max(1));
            let width = i64::from(inner.page_width());
            Some((page - 1).rem_euclid(count) * width)
        });
        push_int(l, offset.unwrap_or(0));
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_get_header_height(_l: *mut lua_State) -> c_int {
    unsafe { push_int(_l, 0) };
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_get_embedded_font_list(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        // cre.cpp returns a `name -> in use` table (and the reader calls
        // `next()` on it, so it must never be nil). The names exist once the
        // book is parsed, which a lazy open defers until the first draw: go
        // through `doc_ref` so a pending layout is done instead of answering
        // "no embedded fonts".
        let names: Vec<String> = match doc_ref(l) {
            Some(doc) => doc
                .inner
                .as_ref()
                .map(|inner| inner.embedded_font_list().to_vec())
                .unwrap_or_default(),
            None => Vec::new(),
        };
        lua::lua_newtable(l);
        for name in names {
            let Ok(name) = std::ffi::CString::new(name) else {
                // A name with an interior NUL cannot be a CSS font family.
                continue;
            };
            // crengine reports whether the font was actually instantiated.
            // Blitz registers a font under its family only when a rule uses it,
            // but it does not expose that registry, so a listed name counts as
            // used. TODO(upstream): report `false` for declared-but-unused
            // fonts once Blitz exposes its font registry.
            push_bool(l, true);
            lua::lua_setfield(l, -2, name.as_ptr().cast());
        }
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_get_lang_tag(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let x = arg_int(l, 2) as f32;
        let y = arg_int(l, 3) as f32;
        // The text and word lookups below read the laid out page, so this
        // method needs the synced accessor, not the metadata-only one.
        let Some(doc) = doc_mut_synced(l) else {
            return 0;
        };
        let Some(inner) = doc.inner.as_mut() else {
            return 0;
        };
        let position = inner.page_position_from_viewport(x, y);
        let has_text =
            inner.text_at(position).ok().is_some() || inner.word_at(position).ok().is_some();
        let Some(language) = inner.metadata().language.clone() else {
            return 0;
        };
        if !has_text {
            return 0;
        }
        push_str(l, &language);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_get_document_file_content(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(path) = arg_str(l, 2) else {
            return 0;
        };
        let data = doc_ref(l)
            .and_then(|doc| doc.inner.as_ref())
            .and_then(|inner| inner.resource(&path));
        let Some(data) = data else {
            return 0;
        };
        push_bytes(l, &data);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_get_html_from_xpointer(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let html = arg_str(l, 2).and_then(|xpointer| {
            doc_ref(l)
                .and_then(|doc| doc.inner.as_ref())
                .and_then(|inner| inner.html_from_xpointer(&xpointer).ok().flatten())
        });
        let Some(html) = html else {
            return 0;
        };
        push_str(l, &html);
        lua::lua_newtable(l);
        push_str(l, "");
    }
    3
}

pub(crate) unsafe extern "C-unwind" fn doc_get_html_from_xpointers(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(start) = arg_str(l, 2) else {
            return 0;
        };
        let Some(end) = arg_str(l, 3) else {
            return 0;
        };
        let html = doc_ref(l).and_then(|doc| {
            doc.inner
                .as_ref()?
                .html_between_xpointers(&start, &end)
                .ok()
                .flatten()
        });
        let Some(html) = html else {
            return 0;
        };
        push_str(l, &html);
        lua::lua_newtable(l);
        push_str(l, "");
    }
    3
}

pub(crate) unsafe extern "C-unwind" fn doc_get_stylesheets_matching_rulesets(
    l: *mut lua_State,
) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(doc) = doc_ref(l) else {
            lua::lua_newtable(l);
            return 1;
        };
        let with_user_stylesheet = if lua::lua_isboolean(l, 3) != 0 {
            arg_bool(l, 3)
        } else {
            true
        };
        lua::lua_newtable(l);
        if with_user_stylesheet && !doc.stylesheet.is_empty() {
            push_str(l, &doc.stylesheet);
            lua::lua_rawseti_(l, -2, 1);
        }
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_extend_sentence(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(start) = arg_str(l, 2) else {
            return 0;
        };
        let Some(end) = arg_str(l, 3) else {
            return 0;
        };
        let extended = doc_ref(l).and_then(|doc| {
            doc.inner
                .as_ref()?
                .extend_to_sentence(&start, &end)
                .ok()
                .flatten()
        });
        let Some((text, start, end)) = extended else {
            return 0;
        };
        lua::lua_createtable(l, 0, 3);
        push_str(l, "text");
        push_str(l, &text);
        lua::lua_rawset(l, -3);
        push_str(l, "pos0");
        push_str(l, &start);
        lua::lua_rawset(l, -3);
        push_str(l, "pos1");
        push_str(l, &end);
        lua::lua_rawset(l, -3);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_is_link_to_footnote(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(source) = arg_str(l, 2) else {
            return 0;
        };
        let Some(target) = arg_str(l, 3) else {
            return 0;
        };
        let max_text_size = if arg_int(l, 5) > 0 {
            arg_int(l, 5) as usize
        } else {
            10_000
        };
        let Some(inner) = doc_ref(l).and_then(|doc| doc.inner.as_ref()) else {
            return 0;
        };
        let source_page = inner.page_from_xpointer(&source).ok();
        let target_page = inner.page_from_xpointer(&target).ok();
        let target_text = inner.text_from_xpointer(&target).unwrap_or_default();
        let is_footnote = target_page.is_some()
            && target_text.chars().count() <= max_text_size
            && source_page
                .zip(target_page)
                .is_some_and(|(source, target)| target.abs_diff(source) <= 1);
        push_bool(l, is_footnote);
        push_str(
            l,
            if is_footnote {
                "target is short and close to the source"
            } else {
                "target is not a short nearby text block"
            },
        );
    }
    2
}

pub(crate) unsafe extern "C-unwind" fn doc_highlight(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(doc) = doc_mut_synced(l) else {
            return 0;
        };
        let xpointer = arg_str(l, 2);
        let highlight = match xpointer {
            None => None,
            Some(xpointer) => {
                let range = doc.inner.as_ref().and_then(|inner| {
                    let page = inner.page_from_xpointer(&xpointer).ok()?;
                    let (x, y) = inner.point_from_xpointer(&xpointer).ok()??;
                    let word = inner
                        .word_at(cre_lib::PagePosition { page, x, y })
                        .ok()
                        .flatten()?;
                    let end = word
                        .xpointer_range
                        .end
                        .as_ref()
                        .map_or_else(String::new, |position| position.to_xpointer());
                    (!end.is_empty()).then(|| (word.xpointer_range.start.to_xpointer(), end))
                });
                Some(range.unwrap_or_else(|| (xpointer.clone(), xpointer)))
            }
        };
        doc.highlight = highlight;
        push_bool(l, true);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_get_cover_image_data(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let data = doc_ref(l)
            .and_then(|doc| doc.inner.as_ref())
            .and_then(|inner| inner.cover_image());
        let Some(data) = data else {
            return 0;
        };
        if !push_malloc_bytes(l, &data) {
            return 0;
        }
    }
    2
}

pub(crate) unsafe extern "C-unwind" fn doc_get_image_data(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let x = arg_int(l, 2) as f32;
        let y = arg_int(l, 3) as f32;
        let accept_cre_scalable_image = arg_bool(l, 4);
        let data = doc_mut_synced(l).and_then(|doc| {
            let inner = doc.inner.as_mut()?;
            let position = inner.page_position_from_viewport(x, y);
            inner.image_data_at(position).ok().flatten()
        });
        let Some(data) = data else {
            return 0;
        };
        if accept_cre_scalable_image && let Some(image) = CreImage::from_svg(&data) {
            push_bool(l, false);
            push_int(l, 0);
            push_image(l, image);
            return 3;
        }
        if !push_malloc_bytes(l, &data) {
            return 0;
        }
    }
    2
}

pub(crate) unsafe extern "C-unwind" fn doc_goto_link(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(link) = arg_str(l, 2) else {
            return 0;
        };
        if let Some(doc) = doc_mut_synced(l) {
            let moved = doc.inner.as_mut().is_some_and(|inner| {
                inner.go_to_xpointer(&link).is_ok() || inner.go_to_href(&link).is_ok()
            });
            if moved {
                doc.record_history();
            }
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_go_back(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        if let Some(doc) = doc_mut_synced(l)
            && doc.history_index > 0
            && doc.history_index < doc.history.len()
        {
            let target = doc.history[doc.history_index - 1].clone();
            if let Some(inner) = doc.inner.as_mut() {
                let _ = inner.go_to_xpointer(&target);
                doc.history_index -= 1;
            }
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_go_forward(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        if let Some(doc) = doc_mut_synced(l)
            && doc.history_index + 1 < doc.history.len()
        {
            let target = doc.history[doc.history_index + 1].clone();
            if let Some(inner) = doc.inner.as_mut() {
                let _ = inner.go_to_xpointer(&target);
                doc.history_index += 1;
            }
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_clear_selection(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        if let Some(doc) = doc_mut_synced(l) {
            doc.last_range = None;
            doc.last_boxes.clear();
            doc.highlight = None;
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_next_visible_word_start(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let value = arg_str(l, 2).and_then(|xp| {
            doc_ref(l)
                .and_then(|doc| doc.inner.as_ref())
                .and_then(|inner| inner.next_visible_word_start(&xp).ok().flatten())
        });
        let Some(value) = value else {
            return 0;
        };
        push_str(l, &value);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_next_visible_word_end(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let value = arg_str(l, 2).and_then(|xp| {
            doc_ref(l)
                .and_then(|doc| doc.inner.as_ref())
                .and_then(|inner| inner.next_visible_word_end(&xp).ok().flatten())
        });
        let Some(value) = value else {
            return 0;
        };
        push_str(l, &value);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_prev_visible_word_start(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let value = arg_str(l, 2).and_then(|xp| {
            doc_ref(l)
                .and_then(|doc| doc.inner.as_ref())
                .and_then(|inner| inner.prev_visible_word_start(&xp).ok().flatten())
        });
        let Some(value) = value else {
            return 0;
        };
        push_str(l, &value);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_prev_visible_word_end(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let value = arg_str(l, 2).and_then(|xp| {
            doc_ref(l)
                .and_then(|doc| doc.inner.as_ref())
                .and_then(|inner| inner.prev_visible_word_end(&xp).ok().flatten())
        });
        let Some(value) = value else {
            return 0;
        };
        push_str(l, &value);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_next_visible_char(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let value = arg_str(l, 2).and_then(|xp| {
            doc_ref(l)
                .and_then(|doc| doc.inner.as_ref())
                .and_then(|inner| inner.next_visible_char(&xp).ok().flatten())
        });
        let Some(value) = value else {
            return 0;
        };
        push_str(l, &value);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_prev_visible_char(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let value = arg_str(l, 2).and_then(|xp| {
            doc_ref(l)
                .and_then(|doc| doc.inner.as_ref())
                .and_then(|inner| inner.prev_visible_char(&xp).ok().flatten())
        });
        let Some(value) = value else {
            return 0;
        };
        push_str(l, &value);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_epub_cfi(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let cfi = doc_ref(l)
            .and_then(|doc| doc.inner.as_ref())
            .and_then(|inner| inner.xpointer_from_page(inner.current_page()).ok())
            .and_then(|xp| cre_lib::parse_text_position(&xp).ok())
            .map(|position| {
                cfi_for_position(&position, spine_index_for_position(l, position.spine_index))
            });
        let Some(cfi) = cfi else {
            return 0;
        };
        push_str(l, &cfi);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_page_epub_cfi(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let page = arg_int(l, 2).max(1) as usize;
        let cfi = doc_ref(l)
            .and_then(|doc| doc.inner.as_ref())
            .and_then(|inner| inner.xpointer_from_page(page).ok())
            .and_then(|xp| cre_lib::parse_text_position(&xp).ok())
            .map(|position| {
                cfi_for_position(&position, spine_index_for_position(l, position.spine_index))
            });
        let Some(cfi) = cfi else {
            return 0;
        };
        push_str(l, &cfi);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_epub_cfi_from_xpointer(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let cfi = arg_str(l, 2)
            .and_then(|xp| cre_lib::parse_text_position(&xp).ok())
            .map(|position| {
                cfi_for_position(&position, spine_index_for_position(l, position.spine_index))
            });
        let Some(cfi) = cfi else {
            return 0;
        };
        push_str(l, &cfi);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_epub_cfi_range(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(start) = arg_str(l, 2) else {
            return 0;
        };
        let Some(end) = arg_str(l, 3) else {
            return 0;
        };
        let (Ok(start), Ok(end)) = (
            cre_lib::parse_text_position(&start),
            cre_lib::parse_text_position(&end),
        ) else {
            return 0;
        };
        let spine = spine_index_for_position(l, start.spine_index);
        push_str(l, &cfi_range_for_positions(&start, &end, spine));
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_has_page_map_document_provided(
    l: *mut lua_State,
) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let value = doc_ref(l)
            .and_then(|doc| doc.inner.as_ref())
            .is_some_and(Document::has_document_page_map);
        push_bool(l, value);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_is_page_map_document_provided(
    l: *mut lua_State,
) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let value = doc_ref(l).is_some_and(|doc| {
            !doc.page_map.is_empty()
                && doc
                    .inner
                    .as_ref()
                    .is_some_and(Document::has_document_page_map)
                && doc.page_map_source != "synthetic"
        });
        push_bool(l, value);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_has_non_linear_flows(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let value = doc_lazy_ref(l)
            .and_then(|doc| doc.inner.as_ref())
            .is_some_and(Document::has_non_linear_flows);
        push_bool(l, value);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_build_synthetic_page_map(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let chars = arg_int(l, 2).max(1) as usize;
        if let Some(doc) = doc_mut_synced(l) {
            doc.build_synthetic_page_map(chars);
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_build_synthetic_if_none(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let chars = arg_int(l, 2).max(1) as usize;
        if let Some(doc) = doc_mut_synced(l)
            && doc.page_map.is_empty()
        {
            doc.build_synthetic_page_map(chars);
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_is_page_map_synthetic(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let synthetic = doc_ref(l)
            .is_some_and(|doc| !doc.page_map.is_empty() && doc.page_map_source == "synthetic");
        push_bool(l, synthetic);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_get_synthetic_chars(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let chars = doc_ref(l).map_or(0, |doc| doc.page_map_chars as i64);
        push_int(l, chars);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_has_page_map(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let has_map = doc_ref(l).is_some_and(|doc| !doc.page_map.is_empty());
        push_bool(l, has_map);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_get_page_map(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(doc) = doc_ref(l) else {
            return 0;
        };
        if doc.page_map.is_empty() {
            return 0;
        }
        lua::lua_createtable(l, doc.page_map.len() as c_int, 0);
        for (index, entry) in doc.page_map.iter().enumerate() {
            lua::lua_createtable(l, 0, 4);
            push_str(l, "page");
            push_int(l, entry.page as i64);
            lua::lua_rawset(l, -3);
            push_str(l, "xpointer");
            push_str(l, &entry.xpointer);
            lua::lua_rawset(l, -3);
            push_str(l, "doc_y");
            push_int(l, entry.doc_y);
            lua::lua_rawset(l, -3);
            push_str(l, "label");
            push_str(l, &entry.label);
            lua::lua_rawset(l, -3);
            lua::lua_rawseti_(l, -2, (index + 1) as c_int);
        }
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_get_page_map_source(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(doc) = doc_ref(l) else {
            return 0;
        };
        if doc.page_map_source.is_empty() {
            return 0;
        }
        push_str(l, &doc.page_map_source);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_get_page_map_first(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let label = doc_ref(l)
            .and_then(|doc| doc.page_map.first())
            .map(|entry| entry.label.clone());
        let Some(label) = label else {
            return 0;
        };
        push_str(l, &label);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_get_page_map_last(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let label = doc_ref(l)
            .and_then(|doc| doc.page_map.last())
            .map(|entry| entry.label.clone());
        let Some(label) = label else {
            return 0;
        };
        push_str(l, &label);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_get_page_map_current(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(doc) = doc_ref(l) else {
            return 0;
        };
        let Some(inner) = doc.inner.as_ref() else {
            return 0;
        };
        let max_y = current_document_pos(inner)
            + i64::from(inner.page_height()) * i64::from(doc.visible_page_count.max(1) as u32);
        let Some(index) = doc.page_map_index_for_doc_y_below(max_y) else {
            return 0;
        };
        push_str(l, &doc.page_map[index].label);
        push_int(l, (index + 1) as i64);
        push_int(l, doc.page_map.len() as i64);
    }
    3
}

pub(crate) unsafe extern "C-unwind" fn doc_get_page_map_xpointer(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(xpointer) = arg_str(l, 2) else {
            return 0;
        };
        let Some(doc) = doc_ref(l) else {
            return 0;
        };
        let Some(inner) = doc.inner.as_ref() else {
            return 0;
        };
        let page = match inner.page_from_xpointer(&xpointer) {
            Ok(page) => page,
            Err(_) => return 0,
        };
        let point = inner.point_from_xpointer(&xpointer).ok().flatten();
        let (x, y) = point.unwrap_or((0.0, 0.0));
        let _ = x;
        let xp_y = (inner.page_start_y(page) + y.round() as i64).max(0);
        let Some(index) = doc.page_map_index_for_doc_y_at_or_below(xp_y) else {
            return 0;
        };
        push_str(l, &doc.page_map[index].label);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_get_page_map_visible(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(doc) = doc_ref(l) else {
            return 0;
        };
        if doc.page_map.is_empty() {
            return 0;
        }
        let Some(inner) = doc.inner.as_ref() else {
            return 0;
        };
        let page_count = inner.page_count();
        let start_page = inner.current_page();
        let scroll_mode = inner.is_scroll_mode();
        let visible_count = if scroll_mode {
            1
        } else {
            doc.visible_page_count.max(1) as usize
        };
        let end_page = (start_page + visible_count).min(page_count + 1);
        let min_y = current_document_pos(inner);
        let max_y = min_y + i64::from(inner.page_height()) * i64::from(visible_count as u32);
        let offset_y = i64::from(doc.header_height.max(0)) + inner.page_margin_y();
        let start_index = doc
            .page_map_first_index_at_or_above(min_y)
            .unwrap_or(doc.page_map.len());
        let entries = doc
            .page_map
            .iter()
            .skip(start_index)
            .take_while(|entry| entry.doc_y < max_y)
            .filter(|entry| entry.page >= start_page && entry.page < end_page)
            .collect::<Vec<_>>();
        lua::lua_createtable(l, entries.len() as c_int, 0);
        for (index, entry) in entries.iter().enumerate() {
            lua::lua_createtable(l, 0, 6);
            push_str(l, "screen_page");
            push_int(l, (entry.page - start_page + 1) as i64);
            lua::lua_rawset(l, -3);
            push_str(l, "screen_y");
            let screen_base = if scroll_mode {
                min_y
            } else {
                inner.page_start_y(entry.page)
            };
            push_int(l, entry.doc_y - screen_base + offset_y);
            lua::lua_rawset(l, -3);
            push_str(l, "page");
            push_int(l, entry.page as i64);
            lua::lua_rawset(l, -3);
            push_str(l, "xpointer");
            push_str(l, &entry.xpointer);
            lua::lua_rawset(l, -3);
            push_str(l, "doc_y");
            push_int(l, entry.doc_y);
            lua::lua_rawset(l, -3);
            push_str(l, "label");
            push_str(l, &entry.label);
            lua::lua_rawset(l, -3);
            lua::lua_rawseti_(l, -2, (index + 1) as c_int);
        }
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_get_page_links(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let internal_only = arg_bool(l, 2);
        let links = doc_ref(l).and_then(|doc| {
            let inner = doc.inner.as_ref()?;
            inner.page_links(inner.current_page(), internal_only).ok()
        });
        let Some(links) = links else {
            lua::lua_newtable(l);
            return 1;
        };

        lua::lua_createtable(l, links.len() as c_int, 0);
        for (index, link) in links.iter().enumerate() {
            let start_x = link
                .rects
                .iter()
                .map(|rect| rect.x)
                .fold(f32::INFINITY, f32::min);
            let start_y = link
                .rects
                .iter()
                .map(|rect| rect.y)
                .fold(f32::INFINITY, f32::min);
            let end_x = link
                .rects
                .iter()
                .map(|rect| rect.x + rect.width)
                .fold(f32::NEG_INFINITY, f32::max);
            let end_y = link
                .rects
                .iter()
                .map(|rect| rect.y + rect.height)
                .fold(f32::NEG_INFINITY, f32::max);

            lua::lua_createtable(l, 0, 6);
            for (key, value) in [
                ("start_x", start_x),
                ("start_y", start_y),
                ("end_x", end_x),
                ("end_y", end_y),
            ] {
                push_str(l, key);
                push_int(l, value.round() as i64);
                lua::lua_rawset(l, -3);
            }
            push_str(l, if link.internal { "section" } else { "uri" });
            push_str(l, &link.href);
            lua::lua_rawset(l, -3);

            push_str(l, "segments");
            lua::lua_createtable(l, link.rects.len() as c_int, 0);
            for (segment_index, rect) in link.rects.iter().enumerate() {
                lua::lua_createtable(l, 0, 4);
                for (key, value) in [
                    ("x0", rect.x),
                    ("y0", rect.y),
                    ("x1", rect.x + rect.width),
                    ("y1", rect.y + rect.height),
                ] {
                    push_str(l, key);
                    push_int(l, value.round() as i64);
                    lua::lua_rawset(l, -3);
                }
                lua::lua_rawseti_(l, -2, (segment_index + 1) as c_int);
            }
            lua::lua_rawset(l, -3);
            lua::lua_rawseti_(l, -2, (index + 1) as c_int);
        }
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_get_text_from_xpointer(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let text = arg_str(l, 2).and_then(|xpointer| {
            doc_ref(l)
                .and_then(|doc| doc.inner.as_ref())
                .and_then(|inner| inner.text_from_xpointer(&xpointer).ok())
        });
        let Some(text) = text else {
            return 0;
        };
        push_str(l, &text);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_normalized_xpointer(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(xpointer) = arg_str(l, 2) else {
            push_bool(l, false);
            return 1;
        };
        let normalized =
            cre_lib::parse_text_position(&xpointer).map(|position| position.to_xpointer());
        if let Ok(normalized) = normalized {
            push_str(l, &normalized);
        } else {
            push_bool(l, false);
        }
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_compare_xpointers(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(left) = arg_str(l, 2) else {
            return 0;
        };
        let Some(right) = arg_str(l, 3) else {
            return 0;
        };
        let result = doc_ref(l)
            .and_then(|doc| doc.inner.as_ref())
            .and_then(|inner| inner.compare_xpointers(&left, &right).ok())
            .unwrap_or(0);
        push_int(l, i64::from(result));
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_visible_page_count(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let count = doc_lazy_ref(l).map_or(1, |doc| {
            if doc
                .inner
                .as_ref()
                .is_some_and(|inner| inner.is_scroll_mode())
            {
                1
            } else {
                i64::from(doc.visible_page_count.max(1))
            }
        });
        push_int(l, count);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_get_visible_page_number_count(
    l: *mut lua_State,
) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let count = doc_lazy_ref(l).map_or(1, |doc| doc.visible_page_number_count());
        push_int(l, count);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_render_hash(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        if let Some(doc) = doc_lazy_ref(l) {
            doc.width.hash(&mut hasher);
            doc.height.hash(&mut hasher);
            doc.font_size.hash(&mut hasher);
            doc.font_face.hash(&mut hasher);
            doc.margins.hash(&mut hasher);
            doc.view_mode.hash(&mut hasher);
            doc.embedded_stylesheet_enabled.hash(&mut hasher);
            doc.embedded_fonts_enabled.hash(&mut hasher);
            doc.stylesheet.hash(&mut hasher);
            doc.path.hash(&mut hasher);
            doc.layout_height.hash(&mut hasher);
            doc.font_path.hash(&mut hasher);
            doc.visible_page_count.hash(&mut hasher);
            doc.header_height.hash(&mut hasher);
            doc.interline.hash(&mut hasher);
            doc.background_color.hash(&mut hasher);
            doc.background_color_value.hash(&mut hasher);
            doc.background_image.hash(&mut hasher);
            doc.render_dpi.hash(&mut hasher);
            doc.scale_font_with_dpi.hash(&mut hasher);
            doc.effective_font_size().hash(&mut hasher);
            let mut selected_property_keys = doc
                .properties
                .keys()
                .filter(|name| {
                    name.starts_with("crengine.")
                        || name.starts_with("font.")
                        || name.starts_with("header.")
                        || name.starts_with("window.pages.")
                })
                .cloned()
                .collect::<Vec<String>>();
            selected_property_keys.sort();
            for key in selected_property_keys {
                let value = doc.properties.get(&key).cloned().unwrap_or_default();
                (key, value).hash(&mut hasher);
            }
        }
        push_int(l, hasher.finish() as i64);
    }
    1
}

fn hex_digit(value: u8) -> u32 {
    match value {
        b'0'..=b'9' => (value - b'0') as u32,
        b'a'..=b'f' => (value - b'a') as u32 + 10,
        b'A'..=b'F' => (value - b'A') as u32 + 10,
        _ => 0,
    }
}

fn parse_lua_color(text: String) -> u32 {
    let raw = text.trim();
    let digits = if let Some(stripped) = raw.strip_prefix("#") {
        stripped.to_string()
    } else if let Some(stripped) = raw.strip_prefix("0x") {
        stripped.to_string()
    } else if let Some(stripped) = raw.strip_prefix("0X") {
        stripped.to_string()
    } else {
        raw.to_string()
    };
    let digits = if let Some(stripped) = digits.strip_prefix("#") {
        stripped.to_string()
    } else {
        digits
    };
    let bytes = digits.as_bytes();
    if bytes.len() == 3 && bytes.iter().all(|byte| byte.is_ascii_hexdigit()) {
        let r = hex_digit(bytes[0]);
        let g = hex_digit(bytes[1]);
        let b = hex_digit(bytes[2]);
        return (((r * 0x11) << 16) | ((g * 0x11) << 8) | (b * 0x11)) & 0xFF_FFFF;
    }
    if bytes.len() == 6 && bytes.iter().all(|byte| byte.is_ascii_hexdigit()) {
        return bytes
            .iter()
            .fold(0_u32, |acc, byte| (acc << 4) | hex_digit(*byte))
            & 0xFF_FFFF;
    }
    0xFF_FFFF
}

fn arg_color(l: *mut lua_State, index: c_int) -> u32 {
    unsafe {
        if lua::lua_isnoneornil(l, index) != 0 {
            return 0xFF_FFFF;
        }
        if lua::lua_isstring(l, index) != 0 {
            return parse_lua_color(arg_str(l, index).unwrap_or_default());
        }
        (arg_int(l, index) & 0xFF_FFFFi64) as u32
    }
}

pub(crate) unsafe extern "C-unwind" fn doc_set_background_color(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        if let Some(doc) = doc_mut(l) {
            doc.background_color_value = arg_color(l, 2);
            if let Some(inner) = doc.inner.as_mut() {
                inner.set_background_color(doc.background_color_value);
            }
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_check_regex(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(pattern) = arg_str(l, 2) else {
            REGEX_SEARCH_ERROR.store(REGEX_SEARCH_ERROR_INVALID_PATTERN, Ordering::Relaxed);
            push_int(l, i64::from(REGEX_SEARCH_ERROR_INVALID_PATTERN));
            return 1;
        };
        let error = match regex::Regex::new(&pattern) {
            Ok(_) => REGEX_SEARCH_ERROR_NONE,
            Err(_) => REGEX_SEARCH_ERROR_INVALID_PATTERN,
        };
        REGEX_SEARCH_ERROR.store(error, Ordering::Relaxed);
        push_int(l, i64::from(error));
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_get_and_clear_regex_search_error(
    l: *mut lua_State,
) -> c_int {
    // SAFETY: `l` is the active Lua state.
    let error = REGEX_SEARCH_ERROR.swap(REGEX_SEARCH_ERROR_NONE, Ordering::Relaxed);
    unsafe { push_int(l, i64::from(error)) };
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_read_defaults(_l: *mut lua_State) -> c_int {
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_save_defaults(_l: *mut lua_State) -> c_int {
    0
}

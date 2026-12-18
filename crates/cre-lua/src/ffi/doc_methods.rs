use std::ffi::c_int;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::sync::atomic::Ordering;

use mlua::ffi as lua;
use mlua::lua_State;

use super::IMAGE_REPLACEMENT_CHAR;
use crate::*;

pub(crate) unsafe extern "C-unwind" fn image_render_scaled(l: *mut lua_State) -> c_int {
    let rendered = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `l` is the active Lua state; index 1 is checked below.
        unsafe {
            let image = image_mut(l, 1)?.image.as_ref()?.clone();
            let (data, width, height) = image;
            if width == 0 || height == 0 {
                return None;
            }
            let scale = if lua::lua_isnumber(l, 2) != 0 {
                lua::lua_tonumber(l, 2)
            } else {
                1.0
            };
            let scale = if scale <= 0.0 {
                let request_width = arg_int(l, 3).max(1) as f64;
                let request_height = arg_int(l, 4).max(1) as f64;
                (request_width / f64::from(width)).min(request_height / f64::from(height))
            } else {
                scale
            };
            if !scale.is_finite() || scale <= 0.0 {
                return None;
            }
            let target_width = (f64::from(width) * scale).clamp(1.0, f64::from(u32::MAX)) as u32;
            let target_height = (f64::from(height) * scale).clamp(1.0, f64::from(u32::MAX)) as u32;
            let (pixels, width, height) =
                cre_lib::render_svg_image(&data, Some(target_width), Some(target_height))?;
            let buffer = libc::malloc(pixels.len().max(1)).cast::<u8>();
            if buffer.is_null() {
                return None;
            }
            ptr::copy_nonoverlapping(pixels.as_ptr(), buffer, pixels.len());
            Some((buffer, width, height, scale))
        }
    }));
    match rendered {
        Ok(Some((buffer, width, height, scale))) => {
            // SAFETY: `l` is the active Lua state and the buffer is malloc-owned.
            unsafe {
                lua::lua_pushlightuserdata(l, buffer.cast());
                push_int(l, i64::from(width));
                push_int(l, i64::from(height));
                lua::lua_pushnumber(l, scale);
            }
            4
        }
        _ => 0,
    }
}

pub(crate) unsafe extern "C-unwind" fn image_free(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state; index 1 is checked below.
    unsafe {
        if let Some(image) = image_mut(l, 1) {
            image.free();
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn image_gc(l: *mut lua_State) -> c_int {
    // SAFETY: `__gc` receives a userdata initialized by `push_image`.
    unsafe {
        let ptr = lua::lua_touserdata(l, 1).cast::<CreImage>();
        if !ptr.is_null() {
            ptr::drop_in_place(ptr);
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn module_get_balanced_html(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(html) = arg_str(l, 1) else {
            return 0;
        };
        push_str(l, &html);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn module_smooth_scale(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state; the BlitBuffer comes from Lua cdata.
    unsafe {
        let bb = lua::lua_topointer(l, 1).cast::<BlitBuffer>();
        let dw = arg_int(l, 2).clamp(1, 16_384) as u32;
        let dh = arg_int(l, 3).clamp(1, 16_384) as u32;
        if bb.is_null() || (*bb).data.is_null() || (*bb).w == 0 || (*bb).h == 0 {
            return 0;
        }
        let bb = &*bb;
        let width = bb.w;
        let height = bb.h;
        let stride = bb.stride;
        let source = std::slice::from_raw_parts(bb.data, stride.saturating_mul(height as usize));
        let size = (dw as usize) * (dh as usize) * 4;
        let buffer = libc::malloc(size).cast::<u8>();
        if buffer.is_null() {
            return 0;
        }
        let output = std::slice::from_raw_parts_mut(buffer, size);
        for y in 0..dh {
            let src_y = if dh > 1 {
                (y as f64) * ((height - 1) as f64) / ((dh - 1) as f64)
            } else {
                0.0
            };
            for x in 0..dw {
                let src_x = if dw > 1 {
                    (x as f64) * ((width - 1) as f64) / ((dw - 1) as f64)
                } else {
                    0.0
                };
                let sample = |sx: u32, sy: u32| -> [u8; 4] {
                    let offset = sy as usize * stride + sx as usize * 4;
                    [
                        source.get(offset).copied().unwrap_or(255),
                        source.get(offset + 1).copied().unwrap_or(255),
                        source.get(offset + 2).copied().unwrap_or(255),
                        source.get(offset + 3).copied().unwrap_or(255),
                    ]
                };
                let x0 = src_x.floor() as u32;
                let y0 = src_y.floor() as u32;
                let x1 = (x0 + 1).min(width - 1);
                let y1 = (y0 + 1).min(height - 1);
                let fx = (src_x - x0 as f64) as f32;
                let fy = (src_y - y0 as f64) as f32;
                let a = sample(x0, y0);
                let b = sample(x1, y0);
                let c = sample(x0, y1);
                let d = sample(x1, y1);
                let offset = (y as usize * dw as usize + x as usize) * 4;
                for channel in 0..4 {
                    let top = a[channel] as f32 * (1.0 - fx) + b[channel] as f32 * fx;
                    let bottom = c[channel] as f32 * (1.0 - fx) + d[channel] as f32 * fx;
                    output[offset + channel] =
                        (top * (1.0 - fy) + bottom * fy).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
        lua::lua_pushlightuserdata(l, buffer.cast());
        push_int(l, size as i64);
    }
    2
}

pub(crate) unsafe extern "C-unwind" fn module_set_image_replacement_char(
    l: *mut lua_State,
) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let value = arg_int(l, 1).clamp(0, i64::from(u32::MAX)) as u32;
        IMAGE_REPLACEMENT_CHAR.store(value, Ordering::Relaxed);
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn module_noop(_l: *mut lua_State) -> c_int {
    0
}

pub(crate) unsafe extern "C-unwind" fn new_doc_view(l: *mut lua_State) -> c_int {
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `l` is the active Lua state.
        unsafe {
            let width = arg_int(l, 1).max(1) as u32;
            let height = arg_int(l, 2).max(1) as u32;
            let view_mode = arg_int(l, 3) as i32;
            let ptr = lua::lua_newuserdata(l, std::mem::size_of::<Doc>()).cast::<Doc>();
            ptr::write(ptr, Doc::new(width, height, view_mode));
            lua::luaL_getmetatable(l, CREDOC.as_ptr().cast());
            lua::lua_setmetatable(l, -2);
        }
        1
    }));
    result.unwrap_or_else(|_| {
        // SAFETY: push nil to signal failure.
        unsafe { lua::lua_pushnil(l) };
        1
    })
}

pub(crate) unsafe extern "C-unwind" fn doc_gc(l: *mut lua_State) -> c_int {
    // SAFETY: `__gc` receives a userdata initialized by `new_doc_view`.
    unsafe {
        let ptr = lua::lua_touserdata(l, 1).cast::<Doc>();
        if !ptr.is_null() {
            if let Some(reference) = (*ptr).callback {
                lua::luaL_unref(l, lua::LUA_REGISTRYINDEX, reference);
            }
            (*ptr).callback = None;
            ptr::drop_in_place(ptr);
        }
    }
    0
}

/// Runs a registered Lua callback with an event name and optional argument.
///
/// The registry reference is copied before Lua runs and no `Doc` borrow is
/// kept across the call: a callback may re-enter any document method (R3).
unsafe fn call_document_callback(
    l: *mut lua_State,
    event: &str,
    value: Option<&str>,
    int: Option<i64>,
) {
    // SAFETY: `l` is the active Lua state and the reference names our callback.
    unsafe {
        let Some(reference) = doc_lazy_ref(l).and_then(|doc| doc.callback) else {
            return;
        };
        lua::lua_rawgeti(l, lua::LUA_REGISTRYINDEX, lua::lua_Integer::from(reference));
        push_str(l, event);
        let arg_count = if let Some(value) = value {
            push_str(l, value);
            2
        } else if let Some(int) = int {
            push_int(l, int);
            2
        } else {
            1
        };
        if lua::lua_pcall(l, arg_count, 0, 0) != 0 {
            lua::lua_pop(l, 1);
        }
    }
}

unsafe fn call_document_callback_str(l: *mut lua_State, event: &str, value: &str) {
    // SAFETY: `l` is the active Lua state.
    unsafe { call_document_callback(l, event, Some(value), None) }
}

unsafe fn call_document_callback_int(l: *mut lua_State, event: &str, value: i64) {
    // SAFETY: `l` is the active Lua state.
    unsafe { call_document_callback(l, event, None, Some(value)) }
}

pub(crate) unsafe extern "C-unwind" fn doc_load(l: *mut lua_State) -> c_int {
    let loaded = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `l` is the active Lua state.
        unsafe {
            let Some(path) = arg_str(l, 2) else {
                return false;
            };
            call_document_callback_str(l, "OnLoadFileStart", &path);
            // R3: callbacks may re-enter document methods, so no `Doc` borrow
            // may be alive while Lua runs. Keep only the outcome/error here.
            let opened = doc_mut(l).and_then(|doc| doc.open(PathBuf::from(&path)).ok());
            if opened.is_some() {
                if let Some(doc) = doc_mut(l) {
                    doc.record_history();
                }
                let format = doc_lazy_ref(l)
                    .and_then(|doc| doc.inner.as_ref())
                    .map(|inner| format_name(inner.metadata().format))
                    .unwrap_or("TXT");
                call_document_callback_str(l, "OnLoadFileFormatDetected", format);
                call_document_callback_int(l, "OnLoadFileProgress", 100);
                call_document_callback(l, "OnLoadFileEnd", None, None);
                call_document_callback(l, "OnFormatStart", None, None);
                call_document_callback(l, "OnFormatEnd", None, None);
                call_document_callback(l, "OnDocumentReady", None, None);
                true
            } else {
                let message = doc_mut(l)
                    .and_then(|doc| doc.open_error.take())
                    .unwrap_or_else(|| "document load failed".to_string());
                call_document_callback_str(l, "OnLoadFileError", &message);
                false
            }
        }
    }))
    .unwrap_or(false);
    // SAFETY: `l` is the active Lua state.
    unsafe { push_bool(l, loaded) };
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_close(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        if let Some(doc) = doc_mut(l) {
            if let Some(reference) = doc.callback {
                lua::luaL_unref(l, lua::LUA_REGISTRYINDEX, reference);
            }
            doc.callback = None;
            doc.inner = None;
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_render(l: *mut lua_State) -> c_int {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `l` is the active Lua state.
        unsafe {
            if let Some(doc) = doc_mut_synced(l) {
                let hinting = doc.render_font_hinting();
                if let Some(inner) = doc.inner.as_mut() {
                    inner.set_font_hinting(hinting);
                    if inner.is_scroll_mode() {
                        let _ = inner.render_viewport_with_stats();
                    } else {
                        let _ = inner.render_current_page();
                    }
                }
            }
        }
    }));
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_format(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let name = doc_lazy_ref(l)
            .and_then(|doc| doc.inner.as_ref())
            .map(|inner| format_name(inner.metadata().format))
            .unwrap_or("TXT");
        push_str(l, name);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_props(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        lua::lua_createtable(l, 0, 7);
        let mut props = [
            ("title", ""),
            ("authors", ""),
            ("language", ""),
            ("series", ""),
            ("description", ""),
            ("keywords", ""),
            ("identifiers", ""),
        ];
        let meta = doc_lazy_ref(l)
            .and_then(|doc| doc.inner.as_ref())
            .map(|inner| inner.metadata());
        if let Some(meta) = meta.as_ref() {
            props[0].1 = meta.title.as_deref().unwrap_or("");
            props[1].1 = meta.creator.as_deref().unwrap_or("");
            props[2].1 = meta.language.as_deref().unwrap_or("");
            props[3].1 = meta.series.as_deref().unwrap_or("");
            props[4].1 = meta.description.as_deref().unwrap_or("");
            props[5].1 = meta.keywords.as_deref().unwrap_or("");
            props[6].1 = meta.identifiers.as_deref().unwrap_or("");
        }
        for (key, value) in props {
            push_str(l, key);
            push_str(l, value);
            lua::lua_rawset(l, -3);
        }
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_pages(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let pages = doc_ref(l).map_or(0, |doc| doc.page_count());
        push_int(l, pages as i64);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_current_page(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let page = doc_ref(l).map_or(1, |doc| doc.current_page());
        push_int(l, page as i64);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_goto_page(l: *mut lua_State) -> c_int {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `l` is the active Lua state.
        unsafe {
            let Some(doc) = doc_mut_synced(l) else {
                return;
            };
            let Some(inner) = doc.inner.as_mut() else {
                return;
            };
            let page = arg_int(l, 2).max(1) as usize;
            let _ = inner.go_to_page(page);
        }
    }));
    // SAFETY: `l` is the active Lua state.
    unsafe {
        if let Some(doc) = doc_mut_synced(l) {
            doc.record_history();
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_goto_percent(l: *mut lua_State) -> c_int {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `l` is the active Lua state.
        unsafe {
            let Some(doc) = doc_mut_synced(l) else {
                return;
            };
            let Some(inner) = doc.inner.as_mut() else {
                return;
            };
            if inner.page_count() == 0 {
                return;
            }
            let percent = arg_int(l, 2).clamp(0, 10_000);
            let full_height = i64::try_from(inner.full_height()).unwrap_or(i64::MAX);
            let pos = percent.saturating_mul(full_height) / 10_000;
            let _ = inner.set_pos(pos);
        }
    }));
    // SAFETY: `l` is the active Lua state.
    unsafe {
        if let Some(doc) = doc_mut_synced(l) {
            doc.record_history();
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_goto_pos(l: *mut lua_State) -> c_int {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `l` is the active Lua state.
        unsafe {
            let Some(doc) = doc_mut_synced(l) else {
                return;
            };
            let Some(inner) = doc.inner.as_mut() else {
                return;
            };
            if inner.page_count() == 0 {
                return;
            }
            let pos = arg_int(l, 2).max(0);
            let _ = inner.set_pos(pos);
        }
    }));
    // SAFETY: `l` is the active Lua state.
    unsafe {
        if let Some(doc) = doc_mut_synced(l) {
            doc.record_history();
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_goto_xpointer(l: *mut lua_State) -> c_int {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `l` is the active Lua state.
        unsafe {
            let Some(doc) = doc_mut_synced(l) else {
                return;
            };
            let Some(xpointer) = arg_str(l, 2) else {
                return;
            };
            if let Some(inner) = doc.inner.as_mut() {
                let _ = inner.go_to_xpointer(&xpointer);
            }
        }
    }));
    // SAFETY: `l` is the active Lua state.
    unsafe {
        if let Some(doc) = doc_mut_synced(l) {
            doc.record_history();
        }
    }
    0
}

pub(crate) unsafe extern "C-unwind" fn doc_xpointer(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let xpointer = doc_ref(l)
            .and_then(|doc| doc.inner.as_ref())
            .and_then(|inner| inner.xpointer_from_page(inner.current_page()).ok())
            .unwrap_or_default();
        push_str(l, &xpointer);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_page_xpointer(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let page = arg_int(l, 2).max(1) as usize;
        // A page in a chunk the background pass has not reached yet has no
        // XPointer yet. Callers store what they get (bookmarks, the last read
        // position), so lay that one chunk out instead of returning an empty
        // string.
        let xpointer = doc_ref_mut(l).and_then(|doc| {
            let inner = doc.inner.as_mut()?;
            let page = inner.ensure_page_layout(page).ok()?;
            inner.xpointer_from_page(page).ok()
        });
        push_str(l, xpointer.as_deref().unwrap_or_default());
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_page_from_xpointer(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        // Only the chunk the XPointer lands in has to be laid out to answer
        // this, which is what makes a jump right after a font change cheap.
        let page = arg_str(l, 2)
            .and_then(|xp| {
                let doc = doc_ref_mut(l)?;
                if let Some(inner) = doc.inner.as_mut() {
                    let _ = inner.ensure_xpointer_layout(&xp);
                }
                doc.inner
                    .as_ref()
                    .and_then(|inner| inner.page_from_xpointer(&xp).ok())
            })
            .unwrap_or(1);
        push_int(l, page as i64);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_xpointer_in_document(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let found = arg_str(l, 2).is_some_and(|xp| {
            doc_ref(l)
                .and_then(|doc| doc.inner.as_ref())
                .and_then(|inner| inner.page_from_xpointer(&xp).ok())
                .is_some()
        });
        push_bool(l, found);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_xpointer_in_current_page(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let found = arg_str(l, 2).is_some_and(|xp| {
            doc_mut_synced(l).is_some_and(|doc| {
                let Some(inner) = doc.inner.as_mut() else {
                    return false;
                };
                let Ok(page) = inner.page_from_xpointer(&xp) else {
                    return false;
                };
                if !inner.is_scroll_mode() {
                    return page == inner.current_page();
                }
                let Ok(Some((_, y))) = inner.point_from_xpointer(&xp) else {
                    return false;
                };
                let doc_y = inner.page_start_y(page) + y.round() as i64;
                let top = inner.viewport_top();
                doc_y >= top && doc_y < top + i64::from(inner.page_height())
            })
        });
        push_bool(l, found);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_pos_from_xpointer(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(xp) = arg_str(l, 2) else {
            push_int(l, 0);
            push_int(l, 0);
            push_int(l, 0);
            return 3;
        };
        let Some(doc) = doc_ref_mut(l) else {
            push_int(l, 0);
            push_int(l, 0);
            push_int(l, 0);
            return 3;
        };
        if let Some(inner) = doc.inner.as_mut() {
            let _ = inner.ensure_xpointer_layout(&xp);
        }
        let Some(inner) = doc.inner.as_ref() else {
            push_int(l, 0);
            push_int(l, 0);
            push_int(l, 0);
            return 3;
        };
        // An XPointer that does not resolve at all returns zeros, like
        // cre.cpp when createXPointer() comes back null.
        if inner.page_from_xpointer(&xp).is_err() {
            push_int(l, 0);
            push_int(l, 0);
            push_int(l, 0);
            return 3;
        }
        let Some((line_page, x, top, height)) = inner.line_box_from_xpointer(&xp).ok().flatten()
        else {
            // cre.cpp returns -1 for x when the position resolves but has no
            // rect (the node is not laid out, e.g. it is hidden).
            push_int(l, 0);
            push_int(l, -1);
            push_int(l, 0);
            return 3;
        };
        // The resolved line can sit on a later page than the original
        // XPointer when the walk skipped positions that are not visible.
        let start = inner.page_start_y(line_page);
        push_int(l, start + (top + height * 0.5).round() as i64);
        push_int(l, x.round() as i64);
        // Also return the rect bottom: KOReader uses it to tell whether part
        // of a highlight is inside the view (cre.cpp 09de958b).
        push_int(l, start + (top + height).round() as i64);
    }
    3
}

pub(crate) unsafe extern "C-unwind" fn doc_current_pos(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state. Deliberately not synced: KOReader
    // asks for the position once per setting, and an XPointer is a text
    // position that stays valid across a pending relayout. Forcing the rebuild
    // here is exactly what made applying settings freeze for seconds.
    unsafe {
        let pos = doc_lazy_ref(l)
            .and_then(|doc| doc.inner.as_ref())
            .map(current_document_pos)
            .unwrap_or(0);
        push_int(l, pos);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_current_percent(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let percent = doc_ref(l)
            .and_then(|doc| doc.inner.as_ref())
            .map_or(0, |inner| {
                let full_height = i64::try_from(inner.full_height()).unwrap_or(i64::MAX);
                if full_height == 0 {
                    0
                } else {
                    (current_document_pos(inner) * 10_000 / full_height).clamp(0, 9_999)
                }
            });
        push_int(l, percent);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_full_height(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let height = doc_ref(l)
            .and_then(|doc| doc.inner.as_ref().map(|inner| inner.full_height() as i64))
            .unwrap_or(0);
        push_int(l, height);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_page_start_y(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let page = arg_int(l, 2);
        let y = doc_ref(l)
            .and_then(|doc| doc.inner.as_ref())
            .map(|inner| inner.page_start_y_or_invalid(usize::try_from(page).unwrap_or(0)))
            .unwrap_or(-1);
        push_int(l, y);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_page_height(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let page = arg_int(l, 2);
        let height = doc_ref(l)
            .and_then(|doc| doc.inner.as_ref())
            .map(|inner| {
                let page_idx = usize::try_from(page).unwrap_or(0);
                if page_idx < 1 {
                    -1
                } else {
                    inner.page_render_height(page_idx)
                }
            })
            .unwrap_or(-1);
        push_int(l, height);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_font_size(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let size = doc_lazy_ref(l).map_or(22, |doc| doc.effective_font_size());
        push_int(l, i64::from(size));
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_font_face(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let face = doc_lazy_ref(l).map_or("", |doc| doc.font_face.as_str());
        push_str(l, face);
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_page_margins(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let (left, top, right, bottom) = doc_lazy_ref(l).map_or((0, 0, 0, 0), |doc| doc.margins);
        lua::lua_createtable(l, 0, 4);
        for (key, value) in [
            ("left", left),
            ("top", top),
            ("right", right),
            ("bottom", bottom),
        ] {
            push_str(l, key);
            push_int(l, i64::from(value));
            lua::lua_rawset(l, -3);
        }
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_toc(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(doc) = doc_mut_synced(l) else {
            lua::lua_newtable(l);
            return 1;
        };
        let Some(inner) = doc.inner.as_ref() else {
            lua::lua_newtable(l);
            return 1;
        };
        lua::lua_createtable(l, inner.toc().len() as c_int, 0);
        for (index, item) in inner.toc().iter().enumerate() {
            lua::lua_createtable(l, 0, 4);
            push_str(l, "page");
            push_int(l, item.page.unwrap_or(0) as i64);
            lua::lua_rawset(l, -3);
            push_str(l, "xpointer");
            // crengine always has an xpointer here; a picture-only page cannot
            // (there is no text to anchor to). Push `nil`, not `""`: KOReader
            // prefers the xpointer when it is truthy, and an empty string would
            // send it to `gotoXPointer("")`, which does nothing while the TOC
            // still shows the right page number.
            match item.xpointer.as_deref() {
                Some(xpointer) if !xpointer.is_empty() => push_str(l, xpointer),
                _ => {
                    lua::lua_pushnil(l);
                }
            }
            lua::lua_rawset(l, -3);
            push_str(l, "depth");
            push_int(l, item.depth as i64);
            lua::lua_rawset(l, -3);
            push_str(l, "title");
            push_str(l, &item.title);
            lua::lua_rawset(l, -3);
            lua::lua_rawseti_(l, -2, (index + 1) as c_int);
        }
    }
    1
}

pub(crate) unsafe extern "C-unwind" fn doc_draw_current_page(l: *mut lua_State) -> c_int {
    let image_stats = catch_unwind(AssertUnwindSafe(|| -> (usize, f64) {
        // SAFETY: `l` is the active Lua state. The BlitBuffer pointer is supplied by KOReader
        // through `lua_topointer`, matching cre.cpp.
        unsafe {
            let Some(doc) = doc_mut_synced(l) else {
                return (0, 0.0);
            };
            let gamma = doc.render_font_gamma();
            let hinting = doc.render_font_hinting();
            let Some(inner) = doc.inner.as_mut() else {
                return (0, 0.0);
            };
            let bb = lua::lua_topointer(l, 2).cast::<BlitBuffer>();
            if bb.is_null() || (*bb).data.is_null() {
                return (0, 0.0);
            }
            let color = arg_bool(l, 3);
            let highlight = doc.highlight.clone();
            inner.set_font_gamma(gamma);
            inner.set_font_hinting(hinting);
            if color {
                let rendered = if inner.is_scroll_mode() {
                    inner.render_viewport_color_with_stats()
                } else {
                    inner.render_current_page_color_with_stats()
                };
                let Ok((image_arc, image_count, image_surface)) = rendered else {
                    return (0, 0.0);
                };
                let total_pixels = image_arc.width.saturating_mul(image_arc.height).max(1);
                let stats = (image_count, image_surface as f64 / total_pixels as f64);
                let bb = &*bb;
                if let Some((start, end)) = highlight
                    && let Ok(boxes) = inner.boxes_between_xpointers(&start, &end)
                {
                    let mut bitmap = image_arc.as_ref().clone();
                    apply_color_text_highlight(
                        &mut bitmap,
                        &boxes,
                        &*inner,
                        doc.visible_page_count,
                    );
                    copy_color_page_bitmap_to_blit(&bitmap, bb);
                } else {
                    copy_color_page_bitmap_to_blit(image_arc.as_ref(), bb);
                }
                stats
            } else {
                let rendered = if inner.is_scroll_mode() {
                    inner.render_viewport_with_stats()
                } else {
                    inner.render_current_page_with_stats()
                };
                let Ok((bitmap_arc, image_count, image_surface)) = rendered else {
                    return (0, 0.0);
                };
                let total_pixels = bitmap_arc
                    .width
                    .saturating_mul(bitmap_arc.height)
                    .saturating_mul(1)
                    .max(1);
                let stats = (image_count, image_surface as f64 / total_pixels as f64);
                let bb = &*bb;
                if let Some((start, end)) = highlight
                    && let Ok(boxes) = inner.boxes_between_xpointers(&start, &end)
                {
                    let mut bitmap = bitmap_arc.as_ref().clone();
                    apply_text_highlight(&mut bitmap, &boxes, &*inner, doc.visible_page_count);
                    copy_page_bitmap_to_blit(&bitmap, false, bb);
                } else {
                    copy_page_bitmap_to_blit(bitmap_arc.as_ref(), false, bb);
                }
                stats
            }
        }
    }));
    let (image_count, image_fraction) = image_stats.unwrap_or((0, 0.0));
    // SAFETY: `l` is the active Lua state.
    unsafe {
        push_int(l, i64::min(i64::MAX, image_count as i64));
        lua::lua_pushnumber(l, image_fraction);
    }
    2
}

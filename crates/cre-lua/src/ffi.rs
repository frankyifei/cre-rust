//! Lua module state and `extern` adapters.
//!
//! Global registries, module-level handlers, the Lua function tables and
//! `luaopen_cre` live here; document-method adapters are in `doc_methods`.
//!
//! `lib.rs` owns `Doc` and the shared Lua-stack helpers; this module owns the
//! module-level registries, the Lua function tables and the `luaopen_cre`
//! entry point. This is a pure move: no symbol, argument or return value
//! changes and every handler body is byte-identical.

use std::collections::HashSet;
use std::ffi::{c_char, c_int};
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use cre_lib::fonts::{FontFace, FontRegistry};
use mlua::ffi as lua;
use mlua::lua_State;

use crate::*;

mod doc_methods;
mod settings_methods;
mod text_methods;

pub(crate) use doc_methods::*;
pub(crate) use settings_methods::*;
pub(crate) use text_methods::*;

unsafe extern "C-unwind" fn module_init_cache(_l: *mut lua_State) -> c_int {
    0
}

unsafe extern "C-unwind" fn stub(_l: *mut lua_State) -> c_int {
    0
}

static FONTS: OnceLock<Mutex<FontRegistry>> = OnceLock::new();
/// Approximate original crengine `gammatbl.h` table used by `setGammaIndex`.
const CRE_GAMMA_LEVELS: [f64; 57] = [
    0.300000, 0.350000, 0.400000, 0.450000, 0.500000, 0.550000, 0.600000, 0.650000, 0.700000,
    0.750000, 0.800000, 0.850000, 0.900000, 0.950000, 0.980000, 1.000000, 1.020000, 1.050000,
    1.100000, 1.150000, 1.200000, 1.250000, 1.300000, 1.350000, 1.400000, 1.450000, 1.500000,
    1.600000, 1.700000, 1.800000, 1.900000, 2.000000, 2.100000, 2.200000, 2.300000, 2.400000,
    2.500000, 2.600000, 2.700000, 2.800000, 2.900000, 3.000000, 3.500000, 4.000000, 4.500000,
    5.000000, 5.500000, 6.000000, 7.000000, 8.000000, 9.000000, 10.000000, 11.000000, 12.000000,
    13.000000, 14.000000, 15.000000,
];
pub(crate) static GAMMA_INDEX: AtomicI32 = AtomicI32::new(15);
pub(crate) fn gamma_level_for_index(index: i32) -> f64 {
    CRE_GAMMA_LEVELS[index.clamp(0, 56) as usize]
}

static IMAGE_REPLACEMENT_CHAR: AtomicU32 = AtomicU32::new(' ' as u32);
const REGEX_SEARCH_ERROR_NONE: i32 = 0;
const REGEX_SEARCH_ERROR_INVALID_PATTERN: i32 = 1;
static REGEX_SEARCH_ERROR: AtomicI32 = AtomicI32::new(REGEX_SEARCH_ERROR_NONE);

fn font_dir_state() -> &'static Mutex<String> {
    static STATE: OnceLock<Mutex<String>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(String::new()))
}

fn hyph_state() -> &'static Mutex<String> {
    static STATE: OnceLock<Mutex<String>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(String::new()))
}

fn user_hyph_state() -> &'static Mutex<HashSet<String>> {
    static STATE: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(HashSet::new()))
}

fn fonts() -> &'static Mutex<FontRegistry> {
    FONTS.get_or_init(|| Mutex::new(FontRegistry::default()))
}

pub(crate) fn find_font_face(name: &str, bold: bool, italic: bool) -> Option<FontFace> {
    fonts()
        .lock()
        .ok()
        .and_then(|registry| registry.resolve(name, bold, italic))
}

/// Every face file of the named family (see [`cre_lib::fonts::family_face_paths`]).
pub(crate) fn font_family_paths(name: &str) -> Vec<PathBuf> {
    fonts()
        .lock()
        .map(|registry| registry.family_face_paths(name))
        .unwrap_or_default()
}

/// The regular/bold upright/italic face files of the named family.
pub(crate) fn font_family_style_paths(name: &str) -> Vec<PathBuf> {
    fonts()
        .lock()
        .map(|registry| registry.family_style_paths(name))
        .unwrap_or_default()
}

fn font_families() -> Vec<String> {
    fonts()
        .lock()
        .map(|registry| registry.families())
        .unwrap_or_default()
}

unsafe extern "C-unwind" fn module_init_hyph_dict(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let path = arg_str(l, 1).unwrap_or_default();
        if let Ok(mut state) = font_dir_state().lock() {
            *state = path;
        }
    }
    0
}

unsafe extern "C-unwind" fn module_get_font_faces(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let families = font_families();
        lua::lua_createtable(l, families.len() as c_int, 0);
        for (index, family) in families.iter().enumerate() {
            push_str(l, family);
            lua::lua_rawseti_(l, -2, (index + 1) as c_int);
        }
    }
    1
}

unsafe extern "C-unwind" fn module_font_face_filename(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(name) = arg_str(l, 1) else {
            return 0;
        };
        let bold = lua::lua_isboolean(l, 2) != 0 && arg_bool(l, 2);
        let italic = lua::lua_isboolean(l, 3) != 0 && arg_bool(l, 3);
        let Some(face) = find_font_face(&name, bold, italic) else {
            return 0;
        };
        push_str(l, &face.path.to_string_lossy());
        push_int(l, i64::from(face.index));
        push_bool(l, face.monospace);
        push_bool(l, face.math);
        push_bool(l, face.color || face.bitmap);
    }
    5
}

unsafe extern "C-unwind" fn module_font_face_weights(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(name) = arg_str(l, 1) else {
            return 0;
        };
        let weights = fonts()
            .lock()
            .map(|registry| registry.weights(&name))
            .unwrap_or_default();
        lua::lua_createtable(l, weights.len() as c_int, 0);
        for (index, weight) in weights.into_iter().enumerate() {
            push_int(l, i64::from(weight));
            lua::lua_rawseti_(l, -2, (index + 1) as c_int);
        }
    }
    1
}

unsafe extern "C-unwind" fn module_get_gamma_level(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        lua::lua_pushnumber(
            l,
            gamma_level_for_index(GAMMA_INDEX.load(Ordering::Relaxed)),
        )
    };
    1
}

unsafe extern "C-unwind" fn module_get_gamma_index(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe { push_int(l, i64::from(GAMMA_INDEX.load(Ordering::Relaxed))) };
    1
}

unsafe extern "C-unwind" fn module_set_gamma_index(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let index = arg_int(l, 1).clamp(0, 56) as i32;
        GAMMA_INDEX.store(index, Ordering::Relaxed);
    }
    0
}

unsafe extern "C-unwind" fn module_register_font(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(path) = arg_str(l, 1) else {
            return 0;
        };
        let path = PathBuf::from(&path);
        if let Ok(mut registry) = fonts().lock() {
            registry.register_file(&path);
        }
    }
    0
}

fn regularize_registered_font_weights(print_updates: bool) {
    let updates = fonts()
        .lock()
        .map(|mut registry| registry.regularize_weights())
        .unwrap_or_default();
    if !print_updates {
        return;
    }
    for update in updates {
        let label = if update.new == 700 { "bold" } else { "regular" };
        println!(
            "CRE: font {} {}: updated weight from {} to {}",
            update.family, label, update.old, update.new,
        );
    }
}

unsafe extern "C-unwind" fn module_regularize_registered_font_weights(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let print_updates = lua::lua_isboolean(l, 1) != 0 && arg_bool(l, 1);
        regularize_registered_font_weights(print_updates);
    }
    0
}

unsafe extern "C-unwind" fn module_set_preferred_font(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(face) = arg_str(l, 1) else {
            return 0;
        };
        let bias = arg_int(l, 2).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        let clear_other_bias = if lua::lua_isboolean(l, 3) != 0 {
            arg_bool(l, 3)
        } else {
            true
        };
        if let Ok(mut registry) = fonts().lock() {
            registry.set_bias(&face, bias, clear_other_bias);
        }
    }
    0
}

unsafe extern "C-unwind" fn module_get_hyph_dict_list(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe { lua::lua_newtable(l) };
    1
}

unsafe extern "C-unwind" fn module_get_selected_hyph_dict(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let dict = hyph_state()
            .lock()
            .map(|state| state.clone())
            .unwrap_or_default();
        push_str(l, &dict);
        push_int(l, 2);
        push_int(l, 2);
    }
    3
}

unsafe extern "C-unwind" fn module_set_hyph_dict(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let dict = arg_str(l, 1).unwrap_or_default();
        if let Ok(mut state) = hyph_state().lock() {
            *state = dict;
        }
    }
    0
}

unsafe extern "C-unwind" fn module_get_text_lang_status(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let dict = hyph_state()
            .lock()
            .map(|state| state.clone())
            .unwrap_or_default();
        push_str(l, "en");
        push_str(l, &dict);
        lua::lua_createtable(l, 0, 1);
        push_str(l, "en");
        lua::lua_createtable(l, 0, 3);
        push_str(l, "hyph_dict_name");
        push_str(l, &dict);
        lua::lua_rawset(l, -3);
        push_str(l, "lang_tag");
        push_str(l, "en");
        lua::lua_rawset(l, -3);
        push_str(l, "hyph_left_min");
        push_int(l, 2);
        lua::lua_rawset(l, -3);
        lua::lua_rawset(l, -3);
    }
    3
}

unsafe extern "C-unwind" fn module_dom_version(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe { push_int(l, 1) };
    1
}

unsafe extern "C-unwind" fn module_set_user_hyph(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let Some(filename) = arg_str(l, 1) else {
            return 0;
        };
        let ok = Path::new(&filename).exists();
        if ok && let Ok(mut files) = user_hyph_state().lock() {
            files.insert(filename);
        }
        push_int(l, i64::from(ok));
    }
    1
}

unsafe extern "C-unwind" fn module_get_hyphenation(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let word = arg_str(l, 1).unwrap_or_default();
        push_str(l, &word);
    }
    1
}

fn soft_hyphenate(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text.split_inclusive(char::is_whitespace) {
        let chars = word.chars().collect::<Vec<_>>();
        let letters = chars.iter().filter(|ch| ch.is_alphabetic()).count();
        if letters < 6 {
            out.push_str(word);
            continue;
        }
        let mut letters_seen = 0usize;
        for ch in chars {
            out.push(ch);
            if ch.is_alphabetic() {
                letters_seen += 1;
                if letters_seen.is_multiple_of(3) && letters_seen + 2 < letters {
                    out.push('\u{00AD}');
                }
            }
        }
    }
    out
}

unsafe extern "C-unwind" fn module_soft_hyphenate(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state.
    unsafe {
        let text = arg_str(l, 2).unwrap_or_default();
        push_str(l, &soft_hyphenate(&text));
    }
    1
}

unsafe extern "C-unwind" fn module_render_image_data(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is the active Lua state; the image data comes from Lua and is
    // either a lightuserdata buffer with an explicit size or a string.
    unsafe {
        let data = if lua::lua_islightuserdata(l, 1) != 0 {
            let size = arg_int(l, 2).max(0) as usize;
            let ptr = lua::lua_touserdata(l, 1).cast::<u8>();
            if ptr.is_null() {
                return 0;
            }
            std::slice::from_raw_parts(ptr, size).to_vec()
        } else if let Some(bytes) = arg_bytes(l, 1) {
            bytes
        } else {
            return 0;
        };
        let target_width = (lua::lua_isnumber(l, 3) != 0).then(|| arg_int(l, 3).max(0) as u32);
        let target_height = (lua::lua_isnumber(l, 4) != 0).then(|| arg_int(l, 4).max(0) as u32);
        let Some((pixels, width, height)) =
            cre_lib::render_svg_image(&data, target_width, target_height)
        else {
            return 0;
        };
        let buffer = libc::malloc(pixels.len().max(1)).cast::<u8>();
        if buffer.is_null() {
            return 0;
        }
        ptr::copy_nonoverlapping(pixels.as_ptr(), buffer, pixels.len());
        lua::lua_pushlightuserdata(l, buffer.cast());
        push_int(l, i64::from(width));
        push_int(l, i64::from(height));
    }
    3
}

/// One panic boundary for every Lua method and module function.
///
/// A Rust panic must never unwind through LuaJIT's `setjmp`/`longjmp` frames.
/// The wrapper catches it, restores the stack to the entry height and returns
/// a single `nil`, the neutral result every registered entry understands (R1).
unsafe extern "C-unwind" fn guarded(
    l: *mut lua_State,
    func: unsafe extern "C-unwind" fn(*mut lua_State) -> c_int,
) -> c_int {
    // SAFETY: `l` is the active Lua state supplied by the caller.
    let top = unsafe { lua::lua_gettop(l) };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe { func(l) }));
    match result {
        Ok(count) => count,
        Err(_) => {
            // SAFETY: `l` is the active Lua state and `top` was read above.
            unsafe {
                lua::lua_settop(l, top);
                lua::lua_pushnil(l);
            }
            1
        }
    }
}

macro_rules! reg {
    ($name:literal, $func:path) => {{
        unsafe extern "C-unwind" fn entry(l: *mut lua_State) -> c_int {
            unsafe { guarded(l, $func) }
        }
        lua::luaL_Reg {
            name: concat!($name, "\0").as_ptr().cast::<c_char>(),
            func: entry,
        }
    }};
}

macro_rules! regs {
    ($(($name:literal, $func:path)),* $(,)?) => {
        [
            $(reg!($name, $func),)*
            lua::luaL_Reg {
                name: ptr::null(),
                func: stub,
            },
        ]
    };
}

const IMAGE_METHODS: &[lua::luaL_Reg] = &regs![
    ("renderScaled", image_render_scaled),
    ("free", image_free),
    ("__gc", image_gc),
];

const DOC_METHODS: &[lua::luaL_Reg] = &regs![
    ("loadDocument", doc_load),
    ("renderDocument", doc_render),
    ("requestRender", doc_request_render),
    ("getIntProperty", doc_get_int_property),
    ("getStringProperty", doc_get_string_property),
    ("getDocumentFormat", doc_format),
    ("getDocumentProps", doc_props),
    ("setAltDocumentProp", doc_set_alt_prop),
    ("getDocumentRenderingHash", doc_render_hash),
    ("canBePartiallyRerendered", doc_can_partial_rerender),
    ("isPartialRerenderingEnabled", doc_is_partial_enabled),
    ("enablePartialRerendering", doc_enable_partial),
    ("getPartialRerenderingsCount", doc_partial_count),
    ("hasPendingRerendering", doc_has_pending_rerendering),
    ("pollPendingRerendering", doc_poll_pending_rerendering),
    ("isRerenderingDelayed", doc_rerender_delayed),
    ("getPages", doc_pages),
    ("getCurrentPage", doc_current_page),
    ("getPageFlow", doc_get_page_flow),
    ("getPageFromXPointer", doc_page_from_xpointer),
    ("getPosFromXPointer", doc_pos_from_xpointer),
    ("getCurrentPos", doc_current_pos),
    ("getCurrentPercent", doc_current_percent),
    ("getXPointer", doc_xpointer),
    ("getPageXPointer", doc_page_xpointer),
    ("getEPubCFI", doc_epub_cfi),
    ("getPageEPubCFI", doc_page_epub_cfi),
    ("getEPubCFIFromXPointer", doc_epub_cfi_from_xpointer),
    ("getEPubCFIRangeFromXPointers", doc_epub_cfi_range),
    ("getPageOffsetX", doc_get_page_offset_x),
    ("getPageStartY", doc_page_start_y),
    ("getPageHeight", doc_page_height),
    ("getFullHeight", doc_full_height),
    ("getFontSize", doc_font_size),
    ("getFontFace", doc_font_face),
    ("getEmbeddedFontList", doc_get_embedded_font_list),
    ("getPageMargins", doc_page_margins),
    ("getHeaderHeight", doc_get_header_height),
    ("getToc", doc_toc),
    ("getVisiblePageCount", doc_visible_page_count),
    (
        "getVisiblePageNumberCount",
        doc_get_visible_page_number_count
    ),
    ("getNextVisibleWordStart", doc_next_visible_word_start),
    ("getNextVisibleWordEnd", doc_next_visible_word_end),
    ("getPrevVisibleWordStart", doc_prev_visible_word_start),
    ("getPrevVisibleWordEnd", doc_prev_visible_word_end),
    ("getPrevVisibleChar", doc_prev_visible_char),
    ("getNextVisibleChar", doc_next_visible_char),
    ("getTextFromXPointers", doc_text_from_xpointers),
    ("compareXPointers", doc_compare_xpointers),
    ("setIntProperty", doc_set_int_property),
    ("setStringProperty", doc_set_string_property),
    ("setViewMode", doc_set_view_mode),
    ("setViewDimen", doc_set_view_dimen),
    ("setHeaderInfo", doc_set_header_info),
    ("setPageInfoOverride", doc_set_page_info_override),
    ("setHeaderFont", doc_set_header_font),
    ("setHeaderProgressMarks", doc_set_header_progress),
    ("setFontFace", doc_set_font_face),
    ("setFontSize", doc_set_font_size),
    ("setDefaultInterlineSpace", doc_set_default_interline),
    ("setStyleSheet", doc_set_stylesheet),
    ("setEmbeddedStyleSheet", doc_set_embedded_stylesheet),
    ("setEmbeddedFonts", doc_set_embedded_fonts),
    ("setBackgroundColor", doc_set_background_color),
    ("setBackgroundImage", doc_set_background_image),
    ("setPageMargins", doc_set_page_margins),
    ("setVisiblePageCount", doc_set_visible_page_count),
    ("adjustFontSizes", doc_adjust_font_sizes),
    ("setBatteryState", doc_set_battery_state),
    ("setCallback", doc_set_callback),
    ("isBuiltDomStale", doc_cache_false),
    ("hasCacheFile", doc_cache_false),
    ("isCacheFileStale", doc_cache_false),
    ("invalidateCacheFile", doc_invalidate_cache),
    ("getCacheFilePath", doc_cache_path),
    ("updateTocAndPageMap", doc_update_toc),
    ("getStatistics", doc_statistics),
    ("getUnknownEntities", doc_unknown_entities),
    ("buildAlternativeToc", doc_build_alternative_toc),
    ("isTocAlternativeToc", doc_is_alternative_toc),
    ("gotoPage", doc_goto_page),
    ("gotoPercent", doc_goto_percent),
    ("gotoPos", doc_goto_pos),
    ("gotoXPointer", doc_goto_xpointer),
    ("zoomFont", doc_font_size),
    ("drawCurrentPage", doc_draw_current_page),
    ("findText", doc_find_text),
    ("findAllText", doc_find_all_text),
    ("isXPointerInCurrentPage", doc_xpointer_in_current_page),
    ("isXPointerInDocument", doc_xpointer_in_document),
    ("getLinkFromPosition", doc_link_from_position),
    ("getWordFromPosition", doc_word_from_position),
    ("getTextFromPositions", doc_text_from_positions),
    ("extendXPointersToSentenceSegment", doc_extend_sentence),
    ("getWordBoxesFromPositions", doc_word_boxes_from_positions),
    ("getImageDataFromPosition", doc_get_image_data),
    ("getNearestWordFromPosition", doc_nearest_word_from_position),
    ("getLangTagForTextFromPosition", doc_get_lang_tag),
    ("getDocumentFileContent", doc_get_document_file_content),
    ("getTextFromXPointer", doc_get_text_from_xpointer),
    ("getHTMLFromXPointer", doc_get_html_from_xpointer),
    ("getHTMLFromXPointers", doc_get_html_from_xpointers),
    (
        "getStylesheetsMatchingRulesets",
        doc_get_stylesheets_matching_rulesets
    ),
    ("getPageLinks", doc_get_page_links),
    ("isLinkToFootnote", doc_is_link_to_footnote),
    ("highlightXPointer", doc_highlight),
    ("getNormalizedXPointer", doc_normalized_xpointer),
    ("getCoverPageImageData", doc_get_cover_image_data),
    ("gotoLink", doc_goto_link),
    ("goBack", doc_go_back),
    ("goForward", doc_go_forward),
    ("clearSelection", doc_clear_selection),
    ("hasPageMap", doc_has_page_map),
    ("getPageMap", doc_get_page_map),
    ("getPageMapSource", doc_get_page_map_source),
    ("getPageMapFirstPageLabel", doc_get_page_map_first),
    ("getPageMapLastPageLabel", doc_get_page_map_last),
    ("getPageMapCurrentPageLabel", doc_get_page_map_current),
    ("getPageMapXPointerPageLabel", doc_get_page_map_xpointer),
    ("getPageMapVisiblePageLabels", doc_get_page_map_visible),
    (
        "buildSyntheticPageMapIfNoneDocumentProvided",
        doc_build_synthetic_if_none
    ),
    ("isPageMapSynthetic", doc_is_page_map_synthetic),
    ("buildSyntheticPageMap", doc_build_synthetic_page_map),
    ("getSyntheticPageMapCharsPerPage", doc_get_synthetic_chars),
    (
        "hasPageMapDocumentProvided",
        doc_has_page_map_document_provided
    ),
    (
        "isPageMapDocumentProvided",
        doc_is_page_map_document_provided
    ),
    ("hasNonLinearFlows", doc_has_non_linear_flows),
    ("checkRegex", doc_check_regex),
    (
        "getAndClearRegexSearchError",
        doc_get_and_clear_regex_search_error
    ),
    ("readDefaults", doc_read_defaults),
    ("saveDefaults", doc_save_defaults),
    ("close", doc_close),
    ("__gc", doc_gc),
];

const MODULE_FUNCS: &[lua::luaL_Reg] = &regs![
    ("initCache", module_init_cache),
    ("initHyphDict", module_init_hyph_dict),
    ("newDocView", new_doc_view),
    ("getFontFaces", module_get_font_faces),
    ("getFontFaceFilenameAndFaceIndex", module_font_face_filename),
    ("getFontFaceAvailableWeights", module_font_face_weights),
    ("getGammaLevel", module_get_gamma_level),
    ("getGammaIndex", module_get_gamma_index),
    ("setGammaIndex", module_set_gamma_index),
    ("registerFont", module_register_font),
    (
        "regularizeRegisteredFontsWeights",
        module_regularize_registered_font_weights
    ),
    ("setAsPreferredFontWithBias", module_set_preferred_font),
    ("getHyphDictList", module_get_hyph_dict_list),
    ("getSelectedHyphDict", module_get_selected_hyph_dict),
    ("setHyphDictionary", module_set_hyph_dict),
    ("getTextLangStatus", module_get_text_lang_status),
    ("getLatestDomVersion", module_dom_version),
    ("getDomVersionWithNormalizedXPointers", module_dom_version),
    ("setUserHyphenationDict", module_set_user_hyph),
    ("getHyphenationForWord", module_get_hyphenation),
    ("softHyphenateText", module_soft_hyphenate),
    ("renderImageData", module_render_image_data),
    ("getBalancedHTML", module_get_balanced_html),
    ("smoothScaleBlitBuffer", module_smooth_scale),
    ("setImageReplacementChar", module_set_image_replacement_char),
    ("setSkipTearDown", module_noop),
];

/// Opens the `libkoreader-cre` Lua module.
///
/// # Safety
///
/// `l` must be a valid `lua_State` supplied by the LuaJIT module loader.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn luaopen_cre(l: *mut lua_State) -> c_int {
    // SAFETY: `l` is a valid Lua state supplied by the LuaJIT module loader.
    unsafe {
        lua::luaL_newmetatable_(l, CREDOC.as_ptr().cast());
        lua::lua_pushvalue(l, -1);
        lua::lua_setfield(l, -2, INDEX.as_ptr().cast());
        lua::luaL_register(l, ptr::null(), DOC_METHODS.as_ptr());
        lua::lua_pop(l, 1);

        lua::luaL_newmetatable_(l, CREIMAGE.as_ptr().cast());
        lua::lua_pushvalue(l, -1);
        lua::lua_setfield(l, -2, INDEX.as_ptr().cast());
        lua::luaL_register(l, ptr::null(), IMAGE_METHODS.as_ptr());
        lua::lua_pop(l, 1);

        lua::lua_newtable(l);
        lua::luaL_register(l, ptr::null(), MODULE_FUNCS.as_ptr());
        install_call_trace(l);
    }
    1
}

/// Optional call tracer: with `CRE_LUA_TRACE_PATH=<file>` every exported
/// doc/image/module function appends `HH:MM:SS tag name` to the file, and
/// calls slower than 20 ms also record their duration.
///
/// KOReader logs nothing while it applies settings after opening a book, so a
/// silent window in `crash.log` cannot be attributed. The last lines here name
/// what our module was doing (or that it was not called at all).
pub(crate) fn install_call_trace(l: *mut lua_State) {
    unsafe {
        let Ok(path) = std::env::var("CRE_LUA_TRACE_PATH") else {
            return;
        };
        const SHIM: &str = r##"
local path, cre, doc_mt, img_mt = ...
local function write(line)
  local fh = io.open(path, "a")
  if fh then fh:write(line .. string.char(10)); fh:close() end
end
local function pack(...) return { n = select("#", ...), ... } end
local function replay(packed, index)
  if index > packed.n then return end
  return packed[index], replay(packed, index + 1)
end
local function wrap(tbl, tag)
  if type(tbl) ~= "table" then return end
  local names = {}
  for k, v in pairs(tbl) do
    if type(k) == "string" and type(v) == "function" and k:sub(1, 2) ~= "__" then
      names[#names + 1] = k
    end
  end
  for _, k in ipairs(names) do
    local inner = tbl[k]
    tbl[k] = function(...)
      local started = os.clock()
      local packed = pack(inner(...))
      local elapsed = (os.clock() - started) * 1000
      if elapsed >= 20 then
        write(string.format("%s slow %s %s %.0fms", os.date("%H:%M:%S"), tag, k, elapsed))
      else
        write(string.format("%s %s %s", os.date("%H:%M:%S"), tag, k))
      end
      return replay(packed, 1)
    end
  end
end
wrap(cre, "cre")
wrap(doc_mt, "doc")
wrap(img_mt, "img")
"##;
        let Ok(chunk) = std::ffi::CString::new(SHIM) else {
            return;
        };
        eprintln!("cre-lua: trace installing -> {path}");
        let module_index = lua::lua_gettop(l);
        if lua::luaL_loadstring(l, chunk.as_ptr()) != 0 {
            let mut len = 0usize;
            let msg = lua::lua_tolstring(l, -1, &mut len);
            let text = if msg.is_null() {
                "?".to_string()
            } else {
                std::ffi::CStr::from_ptr(msg).to_string_lossy().into_owned()
            };
            eprintln!("cre-lua: trace chunk error: {text}");
            lua::lua_pop(l, 1);
            return;
        }
        push_str(l, &path);
        lua::lua_pushvalue(l, module_index);
        lua::luaL_getmetatable(l, CREDOC.as_ptr().cast());
        lua::luaL_getmetatable(l, CREIMAGE.as_ptr().cast());
        if lua::lua_pcall(l, 4, 0, 0) != 0 {
            let mut len = 0usize;
            let msg = lua::lua_tolstring(l, -1, &mut len);
            let text = if msg.is_null() {
                "?".to_string()
            } else {
                std::ffi::CStr::from_ptr(msg).to_string_lossy().into_owned()
            };
            eprintln!("cre-lua: trace install failed: {text}");
            lua::lua_pop(l, 1);
        }
    }
}

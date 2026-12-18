//! Integration tests, grouped by the area they cover.
//!
//! Each included file gets its own module, so fixture helpers and documented
//! test files keep the private names they had when they were separate targets.

#[path = "api/api.rs"]
mod api;

#[path = "fonts/embedded_fonts.rs"]
mod embedded_fonts;
#[path = "fonts/embedded_styles_disabled.rs"]
mod embedded_styles_disabled;
#[path = "fonts/font_collection.rs"]
mod font_collection;

#[path = "formats/html_document.rs"]
mod html_document;
#[path = "formats/image_placeholder.rs"]
mod image_placeholder;
#[path = "formats/mobi_kf8.rs"]
mod mobi_kf8;
#[path = "formats/registered_formats.rs"]
mod registered_formats;

#[path = "layout/image_pagination.rs"]
mod image_pagination;
#[path = "layout/page_first_line_selection.rs"]
mod page_first_line_selection;
#[path = "layout/pagination_decorations.rs"]
mod pagination_decorations;
#[path = "layout/relayout.rs"]
mod relayout;

#[path = "render/cjk_font_render.rs"]
mod cjk_font_render;
#[path = "render/color_gamma.rs"]
mod color_gamma;
#[path = "render/font_ink_selection.rs"]
mod font_ink_selection;
#[path = "render/font_kerning.rs"]
mod font_kerning;
#[path = "render/glyph_hinting.rs"]
mod glyph_hinting;
#[path = "render/highlight.rs"]
mod highlight;
#[path = "render/render_fixes.rs"]
mod render_fixes;
#[path = "render/svg_text.rs"]
mod svg_text;
#[path = "render/table_compat.rs"]
mod table_compat;

#[path = "fixtures_data/xpointer.rs"]
mod xpointer;

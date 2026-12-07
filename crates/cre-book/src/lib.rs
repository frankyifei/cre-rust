//! Format-independent book layer shared by every format crate.

pub mod chunk;
pub mod css;
pub mod fonts;
pub mod html;
pub mod images;
pub mod memory;
pub mod plate;
pub mod preprocess;
pub mod resources;
pub mod ruby;
pub mod text;

pub use chunk::*;
pub use fonts::{font_face_declarations, font_faces_in, loadable_font_faces, strip_font_faces};
pub use html::{FixedLayout, base64_encode, normalize_path, parse_fixed_layout, resolve_href};
pub use images::{
    ImageProbe, estimated_decoded_from_size, image_dimensions, image_header, image_sources_in,
    is_image_bytes, probe_image,
};
pub use resources::{
    GeneratedResources, MapResources, ResourceProvider, ResourceSource, generated_resource,
    normalize_key,
};
pub use ruby::rewrite_ruby;

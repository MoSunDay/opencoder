//! Image attachment validation for the web session endpoints.
//!
//! Re-exports the single source of truth from `opencoder_core::image_input` so
//! both the standalone web server and the fleet control plane enforce identical
//! limits and magic-number checks before persisting any session state.

pub use opencoder_core::image_input::{
    validate_images, IMAGE_BODY_LIMIT, MAX_IMAGES, MAX_IMAGE_BYTES, MAX_URL_CHARS,
};

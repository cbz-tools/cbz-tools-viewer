use std::sync::Arc;

use crate::domain::bgra8::Bgra8Pixels;

#[derive(Clone, Debug)]
pub struct Thumbnail {
    pub width: u16,
    pub height: u16,
    pub pixels: Arc<Bgra8Pixels>,
}

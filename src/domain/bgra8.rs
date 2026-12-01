use std::ops::{Deref, DerefMut};
use std::sync::Arc;

/// Tightly packed straight-alpha BGRA8 pixels.
///
/// The type makes the in-memory channel order explicit at decoder, cache,
/// worker, and renderer boundaries. Construct it with `from_bgra` or
/// `from_rgba` so a raw byte buffer cannot silently acquire the wrong layout.
/// Clones share the immutable allocation; mutation uses copy-on-write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bgra8Pixels(Arc<Vec<u8>>);

impl Bgra8Pixels {
    pub fn from_bgra(bytes: Vec<u8>) -> Result<Self, &'static str> {
        if !bytes.len().is_multiple_of(4) {
            return Err("BGRA8 byte length must be a multiple of four");
        }
        Ok(Self(Arc::new(bytes)))
    }

    pub fn from_rgba(mut bytes: Vec<u8>) -> Result<Self, &'static str> {
        if !bytes.len().is_multiple_of(4) {
            return Err("RGBA8 byte length must be a multiple of four");
        }
        for pixel in bytes.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        Ok(Self(Arc::new(bytes)))
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.0
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        Arc::make_mut(&mut self.0).as_mut_slice()
    }

    pub fn into_vec(self) -> Vec<u8> {
        Arc::try_unwrap(self.0).unwrap_or_else(|shared| shared.as_ref().clone())
    }

    pub fn is_unique(&self) -> bool {
        Arc::strong_count(&self.0) == 1
    }
}

impl AsRef<[u8]> for Bgra8Pixels {
    fn as_ref(&self) -> &[u8] {
        self.as_slice()
    }
}

impl Deref for Bgra8Pixels {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        self.as_slice()
    }
}

impl DerefMut for Bgra8Pixels {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.as_mut_slice()
    }
}

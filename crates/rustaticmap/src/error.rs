// SPDX-License-Identifier: AGPL-3.0-only

use std::error::Error as StdError;
use std::fmt;

use crate::style::UnknownStyle;

/// Errors returned by this service.
#[derive(Debug)]
pub enum Error {
    /// Render options are out of the supported range.
    InvalidOptions(String),

    /// The style ID is not a known OpenFreeMap style.
    UnknownStyle(UnknownStyle),

    /// The render queue is full.
    QueueFull,

    /// MapLibre failed to load the style.
    StyleLoad(maplibre_native::StyleLoadError),

    /// MapLibre failed to render the image.
    Render(maplibre_native::RenderingError),

    /// Image decoding or encoding failed.
    Image(image::ImageError),

    /// An unexpected server-side failure.
    Internal(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidOptions(message) => write!(f, "invalid render options: {message}"),
            Self::UnknownStyle(error) => write!(f, "{error}"),
            Self::QueueFull => write!(f, "render queue is full; try again shortly"),
            Self::StyleLoad(error) => write!(f, "style load failed: {error}"),
            Self::Render(error) => write!(f, "rendering failed: {error}"),
            Self::Image(error) => write!(f, "image error: {error}"),
            Self::Internal(message) => write!(f, "internal error: {message}"),
        }
    }
}

impl StdError for Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::InvalidOptions(_) | Self::QueueFull | Self::Internal(_) => None,
            Self::UnknownStyle(error) => error.source(),
            Self::StyleLoad(error) => Some(error),
            Self::Render(error) => Some(error),
            Self::Image(error) => Some(error),
        }
    }
}

impl From<UnknownStyle> for Error {
    fn from(error: UnknownStyle) -> Self {
        Self::UnknownStyle(error)
    }
}

impl From<maplibre_native::StyleLoadError> for Error {
    fn from(error: maplibre_native::StyleLoadError) -> Self {
        Self::StyleLoad(error)
    }
}

impl From<maplibre_native::RenderingError> for Error {
    fn from(error: maplibre_native::RenderingError) -> Self {
        Self::Render(error)
    }
}

impl From<image::ImageError> for Error {
    fn from(error: image::ImageError) -> Self {
        Self::Image(error)
    }
}

/// Result type used by this service.
pub type Result<T> = std::result::Result<T, Error>;

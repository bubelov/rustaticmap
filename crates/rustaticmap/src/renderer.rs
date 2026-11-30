// SPDX-License-Identifier: AGPL-3.0-only

use std::num::NonZeroU32;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder, RgbaImage};
use maplibre_native::{CameraUpdate, ImageRendererBuilder, LatLng};

use crate::error::{Error, Result};
use crate::style::OpenFreeMapStyle;

/// Largest accepted output dimension, in pixels.
const MAX_SIZE: u32 = 4096;
/// Largest accepted MapLibre zoom level.
const MAX_ZOOM: f64 = 22.0;

/// Everything needed to render one static map snapshot.
#[derive(Debug, Clone)]
pub struct RenderOptions {
    /// Style to render.
    pub style: OpenFreeMapStyle,
    /// Latitude of the map center.
    pub lat: f64,
    /// Longitude of the map center.
    pub lon: f64,
    /// MapLibre zoom level.
    pub zoom: f64,
    /// Map rotation in degrees.
    pub bearing: f64,
    /// Map tilt in degrees.
    pub pitch: f64,
    /// Output width in pixels.
    pub width: u32,
    /// Output height in pixels.
    pub height: u32,
}

impl RenderOptions {
    /// Validates the options against the supported ranges.
    ///
    /// Called before rendering so HTTP requests with bad parameters fail fast.
    pub fn validate(&self) -> Result<()> {
        if !(1..=MAX_SIZE).contains(&self.width) {
            return Err(Error::InvalidOptions(format!(
                "width must be between 1 and {MAX_SIZE}, got {}",
                self.width
            )));
        }
        if !(1..=MAX_SIZE).contains(&self.height) {
            return Err(Error::InvalidOptions(format!(
                "height must be between 1 and {MAX_SIZE}, got {}",
                self.height
            )));
        }
        if !(0.0..=MAX_ZOOM).contains(&self.zoom) {
            return Err(Error::InvalidOptions(format!(
                "zoom must be between 0 and {MAX_ZOOM}, got {}",
                self.zoom
            )));
        }
        if !(-90.0..=90.0).contains(&self.lat) {
            return Err(Error::InvalidOptions(format!(
                "latitude must be between -90 and 90, got {}",
                self.lat
            )));
        }
        if !(-180.0..=180.0).contains(&self.lon) {
            return Err(Error::InvalidOptions(format!(
                "longitude must be between -180 and 180, got {}",
                self.lon
            )));
        }
        if !self.bearing.is_finite() {
            return Err(Error::InvalidOptions(format!(
                "bearing must be a finite number, got {}",
                self.bearing
            )));
        }
        if !(0.0..=85.0).contains(&self.pitch) {
            return Err(Error::InvalidOptions(format!(
                "pitch must be between 0 and 85, got {}",
                self.pitch
            )));
        }
        Ok(())
    }
}

/// Output encoding of a rendered image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    /// Lossless PNG with an alpha channel.
    Png,
    /// Lossy JPEG on an opaque background.
    Jpeg {
        /// Encoder quality, 1–100.
        quality: u8,
    },
}

/// Renders one static map snapshot.
///
/// The MapLibre renderer is created and dropped on the calling thread. The
/// returned image is plain Rust data and can be sent anywhere.
pub fn render_blocking(options: &RenderOptions) -> Result<RgbaImage> {
    options.validate()?;

    let width = NonZeroU32::new(options.width)
        .ok_or_else(|| Error::InvalidOptions("width must be greater than zero".into()))?;
    let height = NonZeroU32::new(options.height)
        .ok_or_else(|| Error::InvalidOptions("height must be greater than zero".into()))?;

    let mut renderer = ImageRendererBuilder::new()
        .with_size(width, height)
        .build_static_renderer();

    renderer.load_style_from_url(&options.style.url()).wait()?;

    let camera = CameraUpdate::new()
        .center(LatLng {
            lat: options.lat,
            lng: options.lon,
        })
        .zoom(options.zoom)
        .bearing(options.bearing)
        .pitch(options.pitch);

    let image = renderer.render_static(&camera)?;
    Ok(image.as_image().clone())
}

/// Encodes a rendered image as PNG or JPEG.
pub fn encode(image: RgbaImage, format: OutputFormat) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    match format {
        OutputFormat::Png => {
            PngEncoder::new(&mut data).write_image(
                image.as_raw(),
                image.width(),
                image.height(),
                ExtendedColorType::Rgba8,
            )?;
        }
        OutputFormat::Jpeg { quality } => {
            let quality = quality.clamp(1, 100);
            // Consuming the RGBA image avoids a full-frame clone.
            let rgb = image::DynamicImage::ImageRgba8(image).to_rgb8();
            JpegEncoder::new_with_quality(&mut data, quality).write_image(
                rgb.as_raw(),
                rgb.width(),
                rgb.height(),
                ExtendedColorType::Rgb8,
            )?;
        }
    }
    Ok(data)
}

#[cfg(test)]
mod test {
    use super::*;

    fn options() -> RenderOptions {
        RenderOptions {
            style: OpenFreeMapStyle::Liberty,
            lat: 0.0,
            lon: 0.0,
            zoom: 0.0,
            bearing: 0.0,
            pitch: 0.0,
            width: 512,
            height: 512,
        }
    }

    fn image() -> RgbaImage {
        RgbaImage::from_pixel(2, 2, image::Rgba([10, 20, 30, 255]))
    }

    #[test]
    fn accepts_boundary_values() {
        let mut valid = options();
        valid.width = 1;
        valid.height = MAX_SIZE;
        valid.zoom = MAX_ZOOM;
        valid.lat = 90.0;
        valid.lon = -180.0;
        valid.pitch = 85.0;
        assert!(valid.validate().is_ok());
    }

    #[test]
    fn rejects_invalid_options() {
        assert!(options().validate().is_ok());

        let mut bad = options();
        bad.width = 0;
        assert!(bad.validate().is_err());

        let mut bad = options();
        bad.width = MAX_SIZE + 1;
        assert!(bad.validate().is_err());

        let mut bad = options();
        bad.height = 0;
        assert!(bad.validate().is_err());

        let mut bad = options();
        bad.height = MAX_SIZE + 1;
        assert!(bad.validate().is_err());

        let mut bad = options();
        bad.zoom = -1.0;
        assert!(bad.validate().is_err());

        let mut bad = options();
        bad.zoom = MAX_ZOOM + 1.0;
        assert!(bad.validate().is_err());

        let mut bad = options();
        bad.lat = 91.0;
        assert!(bad.validate().is_err());

        let mut bad = options();
        bad.lon = -181.0;
        assert!(bad.validate().is_err());

        let mut bad = options();
        bad.pitch = -1.0;
        assert!(bad.validate().is_err());

        let mut bad = options();
        bad.pitch = 86.0;
        assert!(bad.validate().is_err());

        let mut bad = options();
        bad.bearing = f64::NAN;
        assert!(bad.validate().is_err());

        let mut bad = options();
        bad.bearing = f64::INFINITY;
        assert!(bad.validate().is_err());
    }

    #[test]
    fn encodes_image_formats() {
        let png = encode(image(), OutputFormat::Png).unwrap();
        assert_eq!(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a], &png[..8]);
        let decoded = image::load_from_memory(&png).unwrap();
        assert_eq!((2, 2), (decoded.width(), decoded.height()));

        let jpeg = encode(image(), OutputFormat::Jpeg { quality: 90 }).unwrap();
        assert_eq!(&[0xff, 0xd8, 0xff], &jpeg[..3]);
        let decoded = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((2, 2), (decoded.width(), decoded.height()));
    }
}

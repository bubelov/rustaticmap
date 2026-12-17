// SPDX-License-Identifier: AGPL-3.0-only

use std::sync::{Arc, Condvar, Mutex, OnceLock};

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder, RgbaImage};
use mln_rs::mln_engine::MapMode;
use mln_rs::mln_engine::camera::CameraOptions;
use mln_rs::mln_engine::map::MapEvent;
use mln_rs::mln_style::bitmap::PremultipliedImage;
use mln_rs::mln_style::geo::LatLng;
use mln_rs::mln_style::size::Size;
use mln_rs::{Context, ContextOptions, Map, MapOptions, MapTarget};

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
/// The map is created and dropped on the calling thread, sharing a process-wide
/// `Context`. The returned image is plain Rust data and can be sent anywhere.
pub fn render_blocking(options: &RenderOptions) -> Result<RgbaImage> {
    options.validate()?;

    let size = Size::new(options.width, options.height);
    let mut map = context()?.create_map(MapOptions {
        map_mode: MapMode::Static,
        size,
        pixel_ratio: 1.0,
        ..MapOptions::default()
    })?;
    map.set_target(MapTarget::Offscreen { size, device: None })?;

    load_style(&mut map, options.style.url().as_str())?;

    let camera = CameraOptions {
        center: Some(LatLng::new(options.lat, options.lon)?),
        zoom: Some(options.zoom),
        bearing: Some(options.bearing),
        pitch: Some(options.pitch),
        ..CameraOptions::default()
    };
    map.jump_to(&camera);

    let image = map.render_still()?;
    to_rgba(image)
}

/// Shared renderer context, reused across renders for its worker pool and
/// glyph cache.
fn context() -> Result<&'static Context> {
    static CONTEXT: OnceLock<std::result::Result<Context, mln_rs::Error>> = OnceLock::new();
    match CONTEXT.get_or_init(|| mln_rs::context(&ContextOptions::default())) {
        Ok(context) => Ok(context),
        Err(error) => Err(Error::Render(error.clone())),
    }
}

/// Starts loading `url` and waits until the style has loaded or failed.
fn load_style(map: &mut Map, url: &str) -> Result<()> {
    let signal = Arc::new((Mutex::new(false), Condvar::new()));
    let wake_signal = Arc::clone(&signal);
    let waker: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        *wake_signal
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = true;
        wake_signal.1.notify_one();
    });
    map.set_waker(Some(waker));
    map.set_style_url(url);

    let (lock, condvar) = &*signal;
    loop {
        for event in map.drain_events() {
            match event {
                MapEvent::StyleLoaded => {
                    map.set_waker(None);
                    return Ok(());
                }
                MapEvent::LoadingFailed(error) => {
                    map.set_waker(None);
                    return Err(Error::StyleLoad(error));
                }
                _ => {}
            }
        }
        let mut woken = lock.lock().unwrap_or_else(|error| error.into_inner());
        if !*woken && !map.has_reports() {
            woken = condvar
                .wait(woken)
                .unwrap_or_else(|error| error.into_inner());
        }
        *woken = false;
    }
}

/// Converts premultiplied RGBA pixels into straight-alpha RGBA.
fn to_rgba(image: PremultipliedImage) -> Result<RgbaImage> {
    let width = image.size.width;
    let height = image.size.height;
    let mut data = image.data;
    for pixel in data.as_chunks_mut::<4>().0 {
        let alpha = pixel[3];
        if alpha == 0 {
            pixel[..3].fill(0);
        } else if alpha != 255 {
            for channel in &mut pixel[..3] {
                let value = (u16::from(*channel) * 255 + u16::from(alpha) / 2) / u16::from(alpha);
                *channel = value.min(255) as u8;
            }
        }
    }
    RgbaImage::from_raw(width, height, data).ok_or_else(|| {
        Error::Internal(format!(
            "rendered image has unexpected dimensions {width}x{height}"
        ))
    })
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
    fn converts_premultiplied_pixels_to_straight_alpha() {
        let premultiplied =
            PremultipliedImage::from_vec(Size::new(2, 1), vec![64, 0, 0, 128, 10, 20, 30, 0]);
        let image = to_rgba(premultiplied).unwrap();
        assert_eq!(image.width(), 2);
        assert_eq!(image.height(), 1);
        assert_eq!(image.as_raw()[..4], [128, 0, 0, 128]);
        assert_eq!(image.as_raw()[4..], [0, 0, 0, 0]);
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

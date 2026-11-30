// SPDX-License-Identifier: AGPL-3.0-only

//! Render request parameters, mirroring the HTTP query parameters.

use serde::Deserialize;

use crate::error::{Error, Result};
use crate::renderer::{OutputFormat, RenderOptions};
use crate::style::OpenFreeMapStyle;

/// Default output width of a centered map.
const DEFAULT_WIDTH: u32 = 1200;
/// Default output height of a centered map.
const DEFAULT_HEIGHT: u32 = 630;
/// Default zoom of a centered map.
const DEFAULT_ZOOM: f64 = 10.0;
/// MapLibre's world is this many pixels wide at zoom 0.
const TILE_SIZE: f64 = 512.0;

/// One render request, with the same fields and defaults as the HTTP API.
///
/// Every field has a default, so `Request::default()` renders the whole world.
/// Pass `..Default::default()` or start from [`Request::at`] when only a few
/// fields matter.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Request {
    /// Latitude of the map center. Omitting both `lat` and `lon` renders the
    /// whole world centered on 0°, 0°.
    pub lat: Option<f64>,
    /// Longitude of the map center. Must be supplied together with [`lat`](Self::lat).
    pub lon: Option<f64>,
    /// MapLibre zoom. Centered maps default to `10`; whole-world maps default
    /// to the zoom that fits 360° into [`width`](Self::width).
    pub zoom: Option<f64>,
    /// Output width in pixels. Defaults to `1200`.
    pub width: Option<u32>,
    /// Output height in pixels. Defaults to `630`.
    pub height: Option<u32>,
    /// Map rotation in degrees clockwise from north.
    pub bearing: f64,
    /// Camera tilt in degrees, `0`–`85`.
    pub pitch: f64,
    /// OpenFreeMap style name: `liberty`, `bright`, `positron`, `dark`, or `fiord`.
    pub style: String,
    /// Output format: `png`, `jpg`, or `jpeg`.
    pub format: String,
    /// JPEG quality, 1–100.
    pub quality: Option<u8>,
}

impl Default for Request {
    fn default() -> Self {
        Self {
            lat: None,
            lon: None,
            zoom: None,
            width: None,
            height: None,
            bearing: 0.0,
            pitch: 0.0,
            style: "liberty".to_owned(),
            format: "png".to_owned(),
            quality: None,
        }
    }
}

impl Request {
    /// A request centered on `lat` and `lon` with the standard defaults.
    pub fn at(lat: f64, lon: f64) -> Self {
        Self {
            lat: Some(lat),
            lon: Some(lon),
            ..Self::default()
        }
    }

    /// Applies the defaults, validates the request, and resolves the encoding.
    pub fn prepare(self) -> Result<(RenderOptions, OutputFormat)> {
        // A request without a center renders the whole world: centered on
        // 0°, 0°, with the zoom chosen so 360 degrees span the requested width.
        // Output defaults are the same in both modes.
        let world = match (self.lat, self.lon) {
            (None, None) => true,
            (Some(_), Some(_)) => false,
            _ => {
                return Err(Error::InvalidOptions(
                    "lat and lon must be supplied together".to_owned(),
                ));
            }
        };

        let width = self.width.unwrap_or(DEFAULT_WIDTH);
        let height = self.height.unwrap_or(DEFAULT_HEIGHT);

        let zoom = self.zoom.unwrap_or(if world {
            world_zoom(width)
        } else {
            DEFAULT_ZOOM
        });

        let style = OpenFreeMapStyle::from_id(&self.style)?;
        let format = parse_format(&self.format, self.quality)?;
        let options = RenderOptions {
            style,
            lat: self.lat.unwrap_or(0.0),
            lon: self.lon.unwrap_or(0.0),
            zoom,
            bearing: self.bearing,
            pitch: self.pitch,
            width,
            height,
        };
        options.validate()?;

        Ok((options, format))
    }
}

/// The zoom at which the whole longitude range spans `width` pixels.
///
/// MapLibre's world is 512 px wide at zoom 0, so this is
/// `log2(width / 512)`. Below 512 px the world cannot shrink further (MapLibre
/// does not zoom out below 0), so the zoom is clamped.
fn world_zoom(width: u32) -> f64 {
    (f64::from(width) / TILE_SIZE).log2().max(0.0)
}

fn parse_format(name: &str, quality: Option<u8>) -> Result<OutputFormat> {
    match name.to_ascii_lowercase().as_str() {
        "png" => Ok(OutputFormat::Png),
        "jpg" | "jpeg" => {
            let quality = quality.unwrap_or(85);
            if !(1..=100).contains(&quality) {
                return Err(Error::InvalidOptions(format!(
                    "quality must be between 1 and 100, got {quality}"
                )));
            }
            Ok(OutputFormat::Jpeg { quality })
        }
        other => Err(Error::InvalidOptions(format!(
            "unknown format {other:?}; expected png or jpeg"
        ))),
    }
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn defaults_to_a_world_map() {
        let (options, format) = Request::default().prepare().unwrap();
        assert_eq!(format, OutputFormat::Png);
        assert_eq!(options.lat, 0.0);
        assert_eq!(options.lon, 0.0);
        assert_eq!(options.width, DEFAULT_WIDTH);
        assert_eq!(options.height, DEFAULT_HEIGHT);
        assert!((options.zoom - (1200.0f64 / 512.0).log2()).abs() < 1e-9);
        assert_eq!(options.style, OpenFreeMapStyle::Liberty);
        assert_eq!(options.bearing, 0.0);
        assert_eq!(options.pitch, 0.0);
    }

    #[test]
    fn fits_the_world_to_the_requested_width() {
        let (options, _) = Request {
            width: Some(1024),
            ..Request::default()
        }
        .prepare()
        .unwrap();
        assert_eq!(options.width, 1024);
        assert_eq!(options.height, DEFAULT_HEIGHT);
        assert_eq!(options.zoom, 1.0);
    }

    #[test]
    fn keeps_centered_map_defaults() {
        let (options, _) = Request::at(7.95, 98.35).prepare().unwrap();
        assert_eq!(options.zoom, 10.0);
        assert_eq!(options.width, DEFAULT_WIDTH);
        assert_eq!(options.height, DEFAULT_HEIGHT);
    }

    #[test]
    fn rejects_a_partial_center() {
        for request in [
            Request {
                lon: Some(98.35),
                ..Request::default()
            },
            Request {
                lat: Some(7.95),
                ..Request::default()
            },
        ] {
            assert!(request.prepare().is_err());
        }
    }

    #[test]
    fn honours_explicit_dimensions_and_zoom() {
        let (options, _) = Request {
            width: Some(2048),
            height: Some(1024),
            zoom: Some(0.0),
            ..Request::default()
        }
        .prepare()
        .unwrap();
        assert_eq!(options.width, 2048);
        assert_eq!(options.height, 1024);
        assert_eq!(options.zoom, 0.0);
    }

    #[test]
    fn rejects_images_larger_than_the_renderer() {
        let request = Request {
            width: Some(4097),
            ..Request::default()
        };
        assert!(request.prepare().is_err());
    }

    #[test]
    fn rejects_unknown_styles() {
        let request = Request {
            style: "osm".to_owned(),
            ..Request::at(7.95, 98.35)
        };
        assert!(request.prepare().is_err());
    }

    #[test]
    fn parses_formats() {
        let jpeg = Request {
            format: "jpeg".to_owned(),
            quality: Some(90),
            ..Request::at(7.95, 98.35)
        };
        assert_eq!(
            jpeg.prepare().unwrap().1,
            OutputFormat::Jpeg { quality: 90 }
        );

        let png = Request {
            format: "PNG".to_owned(),
            ..Request::at(7.95, 98.35)
        };
        assert_eq!(png.prepare().unwrap().1, OutputFormat::Png);

        for (format, quality) in [("jpeg", Some(0)), ("jpeg", Some(101)), ("webp", None)] {
            let request = Request {
                format: format.to_owned(),
                quality,
                ..Request::at(7.95, 98.35)
            };
            assert!(request.prepare().is_err());
        }
    }
}

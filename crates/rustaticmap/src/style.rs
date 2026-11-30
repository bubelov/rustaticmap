// SPDX-License-Identifier: AGPL-3.0-only

use std::fmt;
use std::str::FromStr;

use url::Url;

/// Base URL for OpenFreeMap styles.
const OPENFREEMAP_STYLES_URL: &str = "https://tiles.openfreemap.org/styles";

/// A map style hosted by [OpenFreeMap](https://openfreemap.org/).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OpenFreeMapStyle {
    /// Liberty, a colorful general-purpose style.
    Liberty,
    /// Bright, a high-contrast style.
    Bright,
    /// Positron, a light style suited to data overlays.
    Positron,
    /// Dark, a dark style.
    Dark,
    /// Fiord, a muted blue-green style.
    Fiord,
}

/// Supported styles and their request names.
const STYLES: [(&str, OpenFreeMapStyle); 5] = [
    ("liberty", OpenFreeMapStyle::Liberty),
    ("bright", OpenFreeMapStyle::Bright),
    ("positron", OpenFreeMapStyle::Positron),
    ("dark", OpenFreeMapStyle::Dark),
    ("fiord", OpenFreeMapStyle::Fiord),
];

impl OpenFreeMapStyle {
    /// The style's path segment and name.
    const fn id(self) -> &'static str {
        match self {
            Self::Liberty => "liberty",
            Self::Bright => "bright",
            Self::Positron => "positron",
            Self::Dark => "dark",
            Self::Fiord => "fiord",
        }
    }

    /// The style's MapLibre style JSON URL.
    pub(crate) fn url(self) -> Url {
        format!("{OPENFREEMAP_STYLES_URL}/{}", self.id())
            .parse()
            .expect("OpenFreeMap style URLs are valid")
    }

    /// Parses a style by name.
    pub fn from_id(id: &str) -> Result<Self, UnknownStyle> {
        id.parse()
    }
}

impl fmt::Display for OpenFreeMapStyle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.id())
    }
}

impl FromStr for OpenFreeMapStyle {
    type Err = UnknownStyle;

    fn from_str(id: &str) -> Result<Self, Self::Err> {
        let normalized = id.to_ascii_lowercase();
        STYLES
            .iter()
            .find_map(|(name, style)| (*name == normalized).then_some(*style))
            .ok_or_else(|| UnknownStyle(id.to_owned()))
    }
}

/// Error returned when a style name is not a known OpenFreeMap style.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownStyle(String);

impl fmt::Display for UnknownStyle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "unknown OpenFreeMap style {:?}; expected one of: ",
            self.0
        )?;
        for (index, (id, _)) in STYLES.iter().enumerate() {
            if index > 0 {
                f.write_str(", ")?;
            }
            f.write_str(id)?;
        }
        Ok(())
    }
}

impl std::error::Error for UnknownStyle {}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn builds_openfreemap_urls() {
        assert_eq!(
            "https://tiles.openfreemap.org/styles/liberty",
            OpenFreeMapStyle::Liberty.url().as_str()
        );
        assert_eq!(
            "https://tiles.openfreemap.org/styles/positron",
            OpenFreeMapStyle::Positron.url().as_str()
        );
    }

    #[test]
    fn parses_style_names() {
        for (name, style) in STYLES {
            assert_eq!(style, name.parse::<OpenFreeMapStyle>().unwrap());
            assert_eq!(style, style.id().parse::<OpenFreeMapStyle>().unwrap());
            assert_eq!(
                style,
                name.to_uppercase().parse::<OpenFreeMapStyle>().unwrap()
            );
        }
        assert!("osm".parse::<OpenFreeMapStyle>().is_err());
    }
}

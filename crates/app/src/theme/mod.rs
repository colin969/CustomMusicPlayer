//! Theme layer: named style tokens loaded from JSON theme files.
//!
//! Colors are plain 24-bit RGB values (`Rgb(0xRRGGBB)`) so callers can map
//! them directly to `gpui::rgb(token.0)` without this module depending on
//! GPUI.

use std::fmt;
use std::path::Path;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A 24-bit RGB color stored as `0xRRGGBB`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Rgb(u32);

/// Error returned when parsing a color from a hex string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbParseError(String);

impl fmt::Display for RgbParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RgbParseError {}

impl Rgb {
    pub const fn new(rgb: u32) -> Self {
        Self(rgb & 0x00ff_ffff)
    }

    /// The `0xRRGGBB` value, ready for `gpui::rgb`.
    pub const fn value(self) -> u32 {
        self.0
    }

    /// Parse `#RRGGBB`, `RRGGBB`, `0xRRGGBB` or `#RGB`.
    pub fn parse(input: &str) -> Result<Self, RgbParseError> {
        let trimmed = input.trim();
        let hex = trimmed
            .strip_prefix('#')
            .or_else(|| trimmed.strip_prefix("0x"))
            .or_else(|| trimmed.strip_prefix("0X"))
            .unwrap_or(trimmed);
        let value = match hex.len() {
            6 => u32::from_str_radix(hex, 16)
                .map_err(|_| RgbParseError(format!("invalid hex color: {input:?}")))?,
            3 => {
                let mut expanded = String::with_capacity(6);
                for ch in hex.chars() {
                    expanded.push(ch);
                    expanded.push(ch);
                }
                u32::from_str_radix(&expanded, 16)
                    .map_err(|_| RgbParseError(format!("invalid hex color: {input:?}")))?
            }
            _ => return Err(RgbParseError(format!("invalid hex color: {input:?}"))),
        };
        Ok(Self::new(value))
    }
}

impl FromStr for Rgb {
    type Err = RgbParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:06x}", self.0)
    }
}

impl Serialize for Rgb {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Rgb {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct RgbVisitor;

        impl<'de> serde::de::Visitor<'de> for RgbVisitor {
            type Value = Rgb;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a hex color string like \"#f0f0f0\" or an integer 0xRRGGBB")
            }

            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Rgb::parse(v).map_err(E::custom)
            }

            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Self::Value, E> {
                if v > 0x00ff_ffff {
                    return Err(E::custom(format!("color out of RGB range: {v:#x}")));
                }
                Ok(Rgb::new(v as u32))
            }

            fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Self::Value, E> {
                if !(0..=0x00ff_ffff).contains(&v) {
                    return Err(E::custom(format!("color out of RGB range: {v:#x}")));
                }
                Ok(Rgb::new(v as u32))
            }
        }

        deserializer.deserialize_any(RgbVisitor)
    }
}

fn default_chrome_bg() -> Rgb {
    Rgb::new(0xf0f0f0)
}

fn default_list_bg() -> Rgb {
    Rgb::new(0xffffff)
}

fn default_gridline() -> Rgb {
    Rgb::new(0xe0e0e0)
}

fn default_text() -> Rgb {
    Rgb::new(0x1a1a1a)
}

fn default_accent() -> Rgb {
    Rgb::new(0x0078d7)
}

fn default_selection() -> Rgb {
    Rgb::new(0xcce4f7)
}

fn default_hover() -> Rgb {
    Rgb::new(0xe4e4e4)
}

fn default_row_height() -> f32 {
    22.0
}

fn default_base_font_size() -> f32 {
    12.0
}

/// Named style tokens for the whole UI. Colors are plain RGB; sizes are in px.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Theme {
    /// Window chrome, toolbars, status bar.
    #[serde(default = "default_chrome_bg")]
    pub chrome_bg: Rgb,
    /// Tracklist / list backgrounds.
    #[serde(default = "default_list_bg")]
    pub list_bg: Rgb,
    /// Table gridlines and separators.
    #[serde(default = "default_gridline")]
    pub gridline: Rgb,
    /// Primary text color.
    #[serde(default = "default_text")]
    pub text: Rgb,
    /// Accent color for highlights and focus.
    #[serde(default = "default_accent")]
    pub accent: Rgb,
    /// Selected row / item background.
    #[serde(default = "default_selection")]
    pub selection: Rgb,
    /// Background of the item under the pointer. Distinct from `selection`.
    #[serde(default = "default_hover")]
    pub hover: Rgb,
    /// Tracklist row height in px.
    #[serde(default = "default_row_height")]
    pub row_height: f32,
    /// Base font size in px (9pt ≈ 12px at 96 DPI).
    #[serde(default = "default_base_font_size")]
    pub base_font_size: f32,
}

/// Error returned when loading a theme from a file.
#[derive(Debug)]
pub enum ThemeLoadError {
    Io(std::io::Error),
    Parse(serde_json::Error),
}

impl fmt::Display for ThemeLoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ThemeLoadError::Io(err) => write!(f, "failed to read theme file: {err}"),
            ThemeLoadError::Parse(err) => write!(f, "failed to parse theme JSON: {err}"),
        }
    }
}

impl std::error::Error for ThemeLoadError {}

impl From<std::io::Error> for ThemeLoadError {
    fn from(err: std::io::Error) -> Self {
        ThemeLoadError::Io(err)
    }
}

impl From<serde_json::Error> for ThemeLoadError {
    fn from(err: serde_json::Error) -> Self {
        ThemeLoadError::Parse(err)
    }
}

/// The active theme, for views in every window.
impl gpui::Global for Theme {}

impl Theme {
    /// Parse a theme from a JSON string. Any missing field falls back to its
    /// default (the light foobar palette).
    pub fn from_json_str(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }

    /// Load a theme from a JSON file.
    pub fn from_json_file(path: impl AsRef<Path>) -> Result<Self, ThemeLoadError> {
        let json = std::fs::read_to_string(path)?;
        Ok(Self::from_json_str(&json)?)
    }

    /// Load a theme from a file, falling back to [`Theme::default`] when the
    /// file is missing or unreadable/invalid.
    pub fn load_or_default(path: impl AsRef<Path>) -> Self {
        Self::from_json_file(path).unwrap_or_default()
    }

    /// The bundled light theme (foobar palette).
    pub fn light() -> Self {
        Self::from_json_str(include_str!("../../assets/themes/light.json"))
            .expect("bundled light theme must be valid")
    }

    /// The bundled dark theme.
    pub fn dark() -> Self {
        Self::from_json_str(include_str!("../../assets/themes/dark.json"))
            .expect("bundled dark theme must be valid")
    }
}

impl Default for Theme {
    /// The light foobar palette: `#f0f0f0` chrome, white lists, `#e0e0e0`
    /// gridlines, 22px rows, 12px base font.
    fn default() -> Self {
        Self {
            chrome_bg: default_chrome_bg(),
            list_bg: default_list_bg(),
            gridline: default_gridline(),
            text: default_text(),
            accent: default_accent(),
            selection: default_selection(),
            hover: default_hover(),
            row_height: default_row_height(),
            base_font_size: default_base_font_size(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_light_foobar_palette() {
        let theme = Theme::default();
        assert_eq!(theme.chrome_bg, Rgb::new(0xf0f0f0));
        assert_eq!(theme.list_bg, Rgb::new(0xffffff));
        assert_eq!(theme.gridline, Rgb::new(0xe0e0e0));
        assert_eq!(theme.row_height, 22.0);
        assert_eq!(theme.base_font_size, 12.0);
    }

    #[test]
    fn parses_hex_colors() {
        assert_eq!(Rgb::parse("#f0f0f0").unwrap(), Rgb::new(0xf0f0f0));
        assert_eq!(Rgb::parse("f0F0f0").unwrap(), Rgb::new(0xf0f0f0));
        assert_eq!(Rgb::parse("0x00ff88").unwrap(), Rgb::new(0x00ff88));
        assert_eq!(Rgb::parse("#abc").unwrap(), Rgb::new(0xaabbcc));
        assert!(Rgb::parse("#12345").is_err());
        assert!(Rgb::parse("zzzzzz").is_err());
    }

    #[test]
    fn valid_json_loads_all_tokens() {
        let json = r##"{
            "chrome_bg": "#101112",
            "list_bg": "#202122",
            "gridline": "#303132",
            "text": "#d0d1d2",
            "accent": "#ff8800",
            "selection": "#445566",
            "hover": "#556677",
            "row_height": 30.5,
            "base_font_size": 14.0
        }"##;
        let theme = Theme::from_json_str(json).unwrap();
        let expected = Theme {
            chrome_bg: Rgb::new(0x101112),
            list_bg: Rgb::new(0x202122),
            gridline: Rgb::new(0x303132),
            text: Rgb::new(0xd0d1d2),
            accent: Rgb::new(0xff8800),
            selection: Rgb::new(0x445566),
            hover: Rgb::new(0x556677),
            row_height: 30.5,
            base_font_size: 14.0,
        };
        assert_eq!(theme, expected);
        assert_eq!(theme.accent.value(), 0xff8800);
        assert_eq!(theme.row_height, 30.5);
    }

    #[test]
    fn partial_json_falls_back_to_defaults() {
        let theme = Theme::from_json_str(r##"{ "text": "#000000" }"##).unwrap();
        let expected = Theme {
            text: Rgb::new(0x000000),
            ..Theme::default()
        };
        assert_eq!(theme, expected);
        // Every field other than `text` matches the default.
        let default = Theme::default();
        assert_eq!(theme.chrome_bg, default.chrome_bg);
        assert_eq!(theme.list_bg, default.list_bg);
        assert_eq!(theme.gridline, default.gridline);
        assert_eq!(theme.accent, default.accent);
        assert_eq!(theme.selection, default.selection);
        assert_eq!(theme.row_height, default.row_height);
        assert_eq!(theme.base_font_size, default.base_font_size);
    }

    #[test]
    fn empty_json_object_is_default() {
        let theme = Theme::from_json_str("{}").unwrap();
        assert_eq!(theme, Theme::default());
    }

    #[test]
    fn invalid_json_is_an_error() {
        assert!(Theme::from_json_str(r##"{ "text": "not-a-color" }"##).is_err());
        assert!(Theme::from_json_str("not json").is_err());
    }

    #[test]
    fn missing_theme_file_falls_back_to_default() {
        let theme = Theme::load_or_default("/nonexistent/path/theme.json");
        assert_eq!(theme, Theme::default());
    }

    #[test]
    fn bundled_light_theme_matches_foobar_palette() {
        let light = Theme::light();
        assert_eq!(light, Theme::default());
        assert_eq!(light.chrome_bg, Rgb::new(0xf0f0f0));
        assert_eq!(light.list_bg, Rgb::new(0xffffff));
        assert_eq!(light.gridline, Rgb::new(0xe0e0e0));
    }

    #[test]
    fn light_and_dark_themes_differ() {
        let light = Theme::light();
        let dark = Theme::dark();
        assert_ne!(light.chrome_bg, dark.chrome_bg);
        assert_ne!(light.list_bg, dark.list_bg);
        for theme in [&light, &dark] {
            for background in [theme.selection, theme.list_bg, theme.chrome_bg] {
                assert_ne!(theme.hover, background);
            }
        }
        // Dark backgrounds are actually darker than light ones.
        let luminance = |c: Rgb| {
            let v = c.value();
            ((v >> 16) & 0xff) + ((v >> 8) & 0xff) + (v & 0xff)
        };
        assert!(luminance(dark.chrome_bg) < luminance(light.chrome_bg));
        assert!(luminance(dark.list_bg) < luminance(light.list_bg));
        assert!(luminance(dark.text) > luminance(light.text));
    }
}

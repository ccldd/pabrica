//! A resolved theme. The file format, loading and `extends` live in pabrica-config;
//! the type lives here because the protocol carries it.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// `#rrggbb` or `#rrggbbaa`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Color(pub String);

impl Color {
    /// The colour as `0xRRGGBBAA`, or `None` if malformed.
    pub fn rgba(&self) -> Option<u32> {
        let hex = self.0.strip_prefix('#')?;
        let v = u32::from_str_radix(hex, 16).ok()?;
        match hex.len() {
            6 => Some((v << 8) | 0xff),
            8 => Some(v),
            _ => None,
        }
    }
}

impl From<&str> for Color {
    fn from(s: &str) -> Self {
        Self(s.to_owned())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Appearance {
    Dark,
    Light,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Theme {
    pub name: String,
    pub appearance: Appearance,
    #[serde(default)]
    pub extends: Option<String>,
    pub font: FontSpec,
    pub colors: BaseColors,
    pub status: StatusColors,
    pub pr: PrColors,
    pub terminal: TerminalColors,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FontSpec {
    pub ui: String,
    pub mono: String,
    pub size: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BaseColors {
    pub background: Color,
    pub surface: Color,
    pub border: Color,
    pub text: Color,
    pub text_muted: Color,
    pub accent: Color,
    pub selection: Color,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StatusColors {
    pub waiting: Color,
    pub in_progress: Color,
    /// The red for "needs you".
    pub blocked: Color,
    pub closed: Color,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrColors {
    pub draft: Color,
    pub open: Color,
    pub approved: Color,
    pub changes_requested: Color,
    pub merged: Color,
    pub checks_failed: Color,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TerminalColors {
    pub foreground: Color,
    pub background: Color,
    /// The 16 ANSI colours.
    pub ansi: Vec<Color>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThemeInfo {
    pub name: String,
    pub appearance: Appearance,
    pub source: ThemeSource,
    /// Set when the file does not parse; such a theme cannot be selected.
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "path", rename_all = "snake_case")]
pub enum ThemeSource {
    BuiltIn,
    File(PathBuf),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_parsing() {
        assert_eq!(Color::from("#ff5c5c").rgba(), Some(0xff5c5cff));
        assert_eq!(Color::from("#ff5c5c80").rgba(), Some(0xff5c5c80));
        assert_eq!(Color::from("ff5c5c").rgba(), None);
        assert_eq!(Color::from("#fff").rgba(), None);
    }
}

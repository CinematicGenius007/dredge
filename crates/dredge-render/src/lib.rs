//! Pure terminal rendering: no I/O, no terminal queries, no async.
//!
//! The human view of every command lives in [`human`]. This module holds what it shares with
//! the TUI: the fixed color of each kind of data ([`Ink`]), color tiers, and [`sanitize`], which
//! keeps control characters from file names out of the terminal.

#![forbid(unsafe_code)]

use std::fmt;

use dredge_core::categories::Category;

pub mod human;

/// Color capability of the output terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorTier {
    TrueColor,
    Ansi256,
    Ansi16,
    /// Plain text: no escape codes.
    None,
}

/// Which characters lines and bars may use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyphs {
    /// Box drawing and symbols such as `━`, `◆` and `✓`.
    Unicode,
    /// ASCII only, for `TERM=dumb`.
    Ascii,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caps {
    pub color: ColorTier,
    pub glyphs: Glyphs,
}

impl Caps {
    /// Plain ASCII, no escapes.
    pub const PLAIN: Caps = Caps {
        color: ColorTier::None,
        glyphs: Glyphs::Ascii,
    };
}

/// The fixed color of one kind of data. Kinds keep their color everywhere they appear.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    Apps,
    Developer,
    Photos,
    Movies,
    Documents,
    Music,
    System,
    Caches,
    Trash,
    Other,
}

impl Ink {
    pub fn from_category(c: Category) -> Ink {
        match c {
            Category::Apps => Ink::Apps,
            Category::Developer => Ink::Developer,
            Category::Photos => Ink::Photos,
            Category::Movies => Ink::Movies,
            Category::Music => Ink::Music,
            Category::Documents => Ink::Documents,
            Category::Caches => Ink::Caches,
            Category::Trash => Ink::Trash,
            Category::System => Ink::System,
            Category::Other => Ink::Other,
        }
    }

    /// Lowercase name as used in JSON and on the command line, e.g. `developer`.
    pub fn name(self) -> &'static str {
        match self {
            Ink::Apps => "apps",
            Ink::Developer => "developer",
            Ink::Photos => "photos",
            Ink::Movies => "movies",
            Ink::Documents => "documents",
            Ink::Music => "music",
            Ink::System => "system",
            Ink::Caches => "caches",
            Ink::Trash => "trash",
            Ink::Other => "other",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Ink::Apps => "Apps",
            Ink::Developer => "Developer",
            Ink::Photos => "Photos",
            Ink::Movies => "Movies",
            Ink::Documents => "Documents",
            Ink::Music => "Music",
            Ink::System => "System",
            Ink::Caches => "Caches",
            Ink::Trash => "Trash",
            Ink::Other => "Other",
        }
    }

    /// The character that stands for this kind in plain (colorless) output.
    pub fn plain_glyph(self) -> char {
        match self {
            Ink::Apps => '#',
            Ink::Developer => '=',
            Ink::Photos => '+',
            Ink::Movies => '%',
            Ink::Documents => '*',
            Ink::Music => '@',
            Ink::System => '&',
            Ink::Caches => ':',
            Ink::Trash => ';',
            Ink::Other => '!',
        }
    }

    /// True-color value.
    pub fn rgb(self) -> (u8, u8, u8) {
        match self {
            Ink::Apps => (37, 99, 235),       // blue
            Ink::Developer => (22, 163, 74),  // green
            Ink::Photos => (219, 39, 119),    // pink
            Ink::Movies => (147, 51, 234),    // purple
            Ink::Documents => (13, 148, 136), // teal
            Ink::Music => (217, 119, 6),      // amber
            Ink::System => (107, 114, 128),   // grey
            Ink::Caches => (234, 88, 12),     // orange
            Ink::Trash => (220, 38, 38),      // red
            Ink::Other => (71, 85, 105),      // slate
        }
    }

    /// Nearest xterm 256-color palette index.
    pub fn xterm256(self) -> u8 {
        let (r, g, b) = self.rgb();
        16 + 36 * cube(r) + 6 * cube(g) + cube(b)
    }

    /// Foreground SGR code for the 16-color tier.
    fn sgr16(self) -> u8 {
        match self {
            Ink::Apps => 34,
            Ink::Developer => 32,
            Ink::Photos => 95,
            Ink::Movies => 35,
            Ink::Documents => 36,
            Ink::Music => 33,
            Ink::System => 90,
            Ink::Caches => 91,
            Ink::Trash => 31,
            Ink::Other => 37,
        }
    }
}

/// One output line: pre-rendered text, with escape codes only when the tier allows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line(pub String);

impl Line {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

// ---------------------------------------------------------------------------------------------
// Colors

fn cube(v: u8) -> u8 {
    // xterm cube levels are 0, 95, 135, 175, 215, 255.
    [0_u8, 95, 135, 175, 215, 255]
        .iter()
        .enumerate()
        .min_by_key(|(_, level)| v.abs_diff(**level))
        .map_or(0, |(i, _)| i as u8)
}

/// The SGR parameters that set `ink` as the foreground in `tier`, or `None` without color.
fn ink_sgr(tier: ColorTier, ink: Ink) -> Option<String> {
    let (r, g, b) = ink.rgb();
    match tier {
        ColorTier::TrueColor => Some(format!("38;2;{r};{g};{b}")),
        ColorTier::Ansi256 => Some(format!("38;5;{}", ink.xterm256())),
        ColorTier::Ansi16 => Some(ink.sgr16().to_string()),
        ColorTier::None => None,
    }
}

// ---------------------------------------------------------------------------------------------
// Sanitizing

/// True for characters that must never reach a terminal as-is: Unicode `Cc` (C0, DEL, C1),
/// line/paragraph separators and bidi override/isolate controls.
pub fn is_unsafe_char(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Replaces every unsafe character with a visible `\u{..}` escape (lowercase hex). All
/// caller-supplied text (paths, labels, commands) goes through this before it is placed in a
/// [`Line`], so the only escape bytes in the output are the renderer's own SGR sequences.
pub fn sanitize(s: &str) -> String {
    if !s.chars().any(is_unsafe_char) {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        if is_unsafe_char(c) {
            out.push_str(&format!("\\u{{{:x}}}", u32::from(c)));
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_cube_uses_xterm_levels() {
        assert_eq!(
            [0, 47, 48, 94, 95, 114, 115, 134, 135, 255].map(cube),
            [0, 0, 1, 1, 1, 1, 1, 2, 2, 5]
        );
        assert_eq!(
            ink_sgr(ColorTier::Ansi16, Ink::Photos).as_deref(),
            Some("95")
        );
        assert_eq!(
            ink_sgr(ColorTier::TrueColor, Ink::Developer).as_deref(),
            Some("38;2;22;163;74")
        );
        assert_eq!(ink_sgr(ColorTier::None, Ink::Apps), None);
    }

    #[test]
    fn sanitize_escapes_controls_and_bidi() {
        assert_eq!(sanitize("a\x1bb"), "a\\u{1b}b");
        assert_eq!(sanitize("\u{202e}x\u{85}"), "\\u{202e}x\\u{85}");
        assert_eq!(sanitize("café 名前"), "café 名前");
    }

    #[test]
    fn plain_glyphs_are_distinct() {
        let all = [
            Ink::Apps,
            Ink::Developer,
            Ink::Photos,
            Ink::Movies,
            Ink::Documents,
            Ink::Music,
            Ink::System,
            Ink::Caches,
            Ink::Trash,
            Ink::Other,
        ];
        let mut glyphs: Vec<char> = all.iter().map(|i| i.plain_glyph()).collect();
        glyphs.sort_unstable();
        glyphs.dedup();
        assert_eq!(glyphs.len(), all.len());
    }
}

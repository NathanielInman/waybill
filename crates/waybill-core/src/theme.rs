//! Waybill's colors. One palette feeds the board's charts, which draw with
//! cairo and cannot read CSS, the few colors the stylesheet adds to the
//! shared tokens, and the phone, which gets it as JSON. Its colors are the
//! drawers' shared palette (`bar_anchor::palette`), so Waybill looks like
//! the rest of the suite; the drop reasons' hues are Waybill's own.

use crate::config::Config;
use crate::model::Outcome;
use bar_anchor::palette::{self as shared, Rgb};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba(pub f64, pub f64, pub f64, pub f64);

impl Rgba {
    pub fn css(self) -> String {
        format!(
            "rgba({}, {}, {}, {:.3})",
            (self.0 * 255.0).round() as u8,
            (self.1 * 255.0).round() as u8,
            (self.2 * 255.0).round() as u8,
            self.3
        )
    }

    /// `#rrggbb`, for Pango markup.
    pub fn hex(self) -> String {
        format!(
            "#{:02x}{:02x}{:02x}",
            (self.0 * 255.0).round() as u8,
            (self.1 * 255.0).round() as u8,
            (self.2 * 255.0).round() as u8
        )
    }

    pub fn mix(self, o: Rgba, t: f64) -> Rgba {
        Rgba(
            self.0 + (o.0 - self.0) * t,
            self.1 + (o.1 - self.1) * t,
            self.2 + (o.2 - self.2) * t,
            self.3 + (o.3 - self.3) * t,
        )
    }

    pub fn with_alpha(self, a: f64) -> Rgba {
        Rgba(self.0, self.1, self.2, a)
    }
}

/// `#rrggbbaa`, which every screen can read.
impl Serialize for Rgba {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&format!(
            "{}{:02x}",
            self.hex(),
            (self.3 * 255.0).round() as u8
        ))
    }
}

const fn rgb(hex: u32) -> Rgba {
    Rgba(
        ((hex >> 16) & 0xff) as f64 / 255.0,
        ((hex >> 8) & 0xff) as f64 / 255.0,
        (hex & 0xff) as f64 / 255.0,
        1.0,
    )
}

/// A shared color, opaque.
const fn solid(c: Rgb) -> Rgba {
    let (r, g, b) = shared::unit(c);
    Rgba(r, g, b, 1.0)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Palette {
    /// The window, opaque.
    pub panel: Rgba,
    /// Sunken areas: lanes, chart wells.
    pub well: Rgba,
    pub tile: Rgba,
    pub tile_hover: Rgba,
    pub border: Rgba,
    pub fg: Rgba,
    pub bright: Rgba,
    pub dim: Rgba,
    /// Agents' work, links, the selected tab.
    pub accent: Rgba,
    /// Running and finished: the shared `go`.
    pub ok: Rgba,
    /// The user's own work: the shared `caution`.
    pub warn: Rgba,
    /// High priority and failures: the shared `stop`.
    pub bad: Rgba,
    /// Decisions.
    pub violet: Rgba,
    /// Waybill's own hues, for the drop reasons and projects.
    pub orange: Rgba,
    pub blue: Rgba,
    pub teal: Rgba,
    pub font: String,
}

impl Default for Palette {
    fn default() -> Self {
        Palette {
            panel: solid(shared::PANEL),
            well: solid(shared::WELL),
            tile: solid(shared::TILE),
            tile_hover: solid(shared::TILE_HOVER),
            border: solid(shared::BORDER),
            fg: solid(shared::FG),
            bright: solid(shared::BRIGHT),
            dim: solid(shared::DIM),
            accent: solid(shared::ACCENT),
            ok: solid(shared::GO),
            warn: solid(shared::CAUTION),
            bad: solid(shared::STOP),
            violet: solid(shared::VIOLET),
            orange: rgb(0xd08770),
            blue: rgb(0x81a1c1),
            teal: rgb(0x8fbcbb),
            font: "monospace".into(),
        }
    }
}

impl Palette {
    /// The shared palette, in the font `theme.font` names (the charts draw
    /// their text in it too).
    pub fn from_config(cfg: &Config) -> Palette {
        let mut p = Palette::default();
        if let Some(f) = cfg.theme.font.as_deref().map(|f| f.replace('"', ""))
            && !f.trim().is_empty()
        {
            p.font = f.trim().to_string();
        }
        p
    }

    /// The colors the stylesheet adds to the shared `@ba_` tokens: the
    /// board's opaque window and the drop reasons.
    pub fn css(&self) -> String {
        let mut out = String::new();
        for (name, c) in [
            ("wb_window", self.panel),
            ("wb_wont", self.outcome(Outcome::Wont)),
            ("wb_invalid", self.outcome(Outcome::Invalid)),
            ("wb_duplicate", self.outcome(Outcome::Duplicate)),
        ] {
            out.push_str(&format!("@define-color {name} {};\n", c.css()));
        }
        out
    }

    /// How each outcome is drawn everywhere: finished in the running color,
    /// each drop reason in its own hue, a drop with no reason dim.
    pub fn outcome(&self, o: Outcome) -> Rgba {
        match o {
            Outcome::Done => self.ok,
            Outcome::Wont => self.blue,
            Outcome::Invalid => self.orange,
            Outcome::Duplicate => self.teal,
            Outcome::Dropped => self.dim,
        }
    }

    /// A project's color: the same one every time, shared by `plos.db` and
    /// `plos.origins` because they are one family.
    pub fn project(&self, name: &str) -> Rgba {
        let family = name.split('.').next().unwrap_or(name);
        let hash = family.bytes().fold(0x811c_9dc5u32, |h, b| {
            (h ^ b as u32).wrapping_mul(0x0100_0193)
        });
        [
            self.accent,
            self.violet,
            self.teal,
            self.orange,
            self.blue,
            self.ok,
        ][(hash % 6) as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shared_palette() {
        let p = Palette::default();
        assert_eq!(p.accent.hex(), shared::hex(shared::ACCENT));
        assert_eq!(p.bad.hex(), shared::hex(shared::STOP));
        assert_eq!(p.panel.3, 1.0, "the board's window is opaque");
        assert!(
            p.css()
                .contains("@define-color wb_wont rgba(129, 161, 193, 1.000);")
        );
    }

    #[test]
    fn the_font_is_the_configs() {
        let mut cfg = Config::default();
        assert_eq!(Palette::from_config(&cfg).font, "monospace");
        cfg.theme.font = Some("\"PragmataPro Liga\"".into());
        assert_eq!(Palette::from_config(&cfg).font, "PragmataPro Liga");
        cfg.theme.font = Some("  ".into());
        assert_eq!(Palette::from_config(&cfg).font, "monospace");
    }

    #[test]
    fn a_project_family_shares_a_color() {
        let p = Palette::default();
        assert_eq!(p.project("plos.db"), p.project("plos.origins"));
        assert_eq!(p.project("atlas"), p.project("atlas"));
    }
}

//! handplot — handwritten lectures for a GRBL pen plotter.

pub mod doc;
pub mod docx;
pub mod figure;
pub mod font;
pub mod gcode;
pub mod geom;
pub mod grbl;
pub mod grbl_sim;
pub mod import;
pub mod layout;
pub mod math;
pub mod render;
pub mod rng;
pub mod svg;
pub mod template;
pub mod text;

use serde::{Deserialize, Serialize};

/// Everything the user can tune, saved as JSON next to the app.
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Settings {
    pub style: text::HandStyle,
    pub page: layout::PageSpec,
    pub machine: gcode::Machine,
    pub seed: u64,
    pub port: Option<String>,
    pub font_path: Option<String>,
    /// Page corners touched with the pen (machine XY), kept between runs.
    /// Valid while the plotter stays on and the carriage is not pushed by hand.
    pub corners: Vec<geom::P>,
    pub page_top: gcode::PageTop,
    /// Version of the handwriting defaults the saved style was made with;
    /// older saved styles are replaced by the new defaults once.
    pub style_rev: u32,
}

/// Bump when the default handwriting changes enough that old saved
/// sliders should be dropped.
pub const STYLE_REV: u32 = 2;

impl Settings {
    pub fn path() -> std::path::PathBuf {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        std::path::Path::new(&home).join("Library/Application Support/handplot/settings.json")
    }
    /// Folder where AI agents (or `handplot queue`) drop lectures; the open
    /// window picks new files up by itself.
    pub fn inbox() -> std::path::PathBuf {
        Self::path().parent().unwrap().join("inbox")
    }
    pub fn load() -> Settings {
        let mut s: Settings = std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| Settings { seed: 7, style_rev: STYLE_REV, ..Default::default() });
        if s.style_rev < STYLE_REV {
            // the saved sliders belong to an older handwriting: start from the new one
            s.style = text::HandStyle::default();
            s.style_rev = STYLE_REV;
        }
        s
    }
    pub fn save(&self) {
        let p = Self::path();
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        let _ = std::fs::write(p, serde_json::to_string_pretty(self).unwrap());
    }
    pub fn font(&self) -> font::HandFont {
        if let Some(fp) = &self.font_path {
            if let Ok(s) = std::fs::read_to_string(fp) {
                if let Ok(mut f) = font::HandFont::from_json(&s) {
                    f.fill_from(&font::builtin());
                    return f;
                }
            }
        }
        font::builtin()
    }
}

/// Convenience: markup → pages.
pub fn compose(src: &str, font: &font::HandFont, s: &Settings) -> Vec<layout::Page> {
    let d = doc::parse(src);
    let comp = layout::Composer { font, style: s.style.clone(), page: s.page.clone() };
    layout::layout(&d, &comp, s.seed)
}

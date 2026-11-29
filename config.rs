//! Strongly typed crosshair schema (serde), validation and on-disk persistence.
use serde::{Deserialize, Serialize};
use std::{fs, io, path::{Path, PathBuf}};

/// RGBA, alpha == opacity.
pub type Rgba = [u8; 4];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShapeMode { #[default] Cross, Diagonal, Circle, Dot, Custom }

impl ShapeMode {
    pub const ALL: [ShapeMode; 5] = [Self::Cross, Self::Diagonal, Self::Circle, Self::Dot, Self::Custom];
    pub fn label(self) -> &'static str {
        match self {
            Self::Cross => "Crosshair (+)", Self::Diagonal => "Diagonal (X)",
            Self::Circle => "Circle", Self::Dot => "Dot", Self::Custom => "Custom / Combined",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArmStyle { #[default] Plus, Diagonal }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Arm {
    pub enabled: bool,
    /// Distance from the center to the start of the arm (px).
    pub gap: f32,
    pub length: f32,
    pub thickness: f32,
}
impl Default for Arm {
    fn default() -> Self { Self { enabled: true, gap: 4.0, length: 8.0, thickness: 2.0 } }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ArmsConfig {
    pub style: ArmStyle,
    /// UI convenience: edit all arms together.
    pub linked: bool,
    /// For `Diagonal`: top = up-right, right = down-right, bottom = down-left, left = up-left.
    pub top: Arm,
    pub bottom: Arm,
    pub left: Arm,
    pub right: Arm,
    pub color: Rgba,
    pub outline_thickness: f32,
    pub outline_color: Rgba,
}
impl Default for ArmsConfig {
    fn default() -> Self {
        Self {
            style: ArmStyle::Plus, linked: true,
            top: Arm::default(), bottom: Arm::default(), left: Arm::default(), right: Arm::default(),
            color: [0, 255, 0, 255], outline_thickness: 1.0, outline_color: [0, 0, 0, 255],
        }
    }
}
impl ArmsConfig {
    pub fn arms(&self) -> [&Arm; 4] { [&self.top, &self.bottom, &self.left, &self.right] }
    pub fn arms_mut(&mut self) -> [&mut Arm; 4] {
        [&mut self.top, &mut self.bottom, &mut self.left, &mut self.right]
    }
    pub fn set_all(&mut self, on: bool) { for a in self.arms_mut() { a.enabled = on; } }
    pub fn set_geometry(&mut self, gap: f32, length: f32, thickness: f32) {
        for a in self.arms_mut() { a.gap = gap; a.length = length; a.thickness = thickness; }
    }
    pub fn sync_from_top(&mut self) {
        let t = self.top.clone();
        for a in self.arms_mut() { a.gap = t.gap; a.length = t.length; a.thickness = t.thickness; }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DotConfig {
    pub enabled: bool,
    pub radius: f32,
    pub outline_thickness: f32,
    pub color: Rgba,
    pub outline_color: Rgba,
}
impl Default for DotConfig {
    fn default() -> Self {
        Self { enabled: false, radius: 2.0, outline_thickness: 1.0, color: [0, 255, 0, 255], outline_color: [0, 0, 0, 255] }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RingConfig {
    pub enabled: bool,
    pub radius: f32,
    pub thickness: f32,
    pub filled: bool,
    pub color: Rgba,
}
impl Default for RingConfig {
    fn default() -> Self { Self { enabled: false, radius: 12.0, thickness: 2.0, filled: false, color: [0, 255, 0, 255] } }
}

/// Everything that defines a crosshair. Missing JSON fields fall back to defaults.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CrosshairConfig {
    pub name: String,
    pub shape: ShapeMode,
    pub offset_x: f32,
    pub offset_y: f32,
    pub dot: DotConfig,
    pub arms: ArmsConfig,
    pub ring: RingConfig,
}
impl Default for CrosshairConfig {
    fn default() -> Self {
        Self {
            name: "Custom Crosshair".into(), shape: ShapeMode::Cross, offset_x: 0.0, offset_y: 0.0,
            dot: DotConfig::default(), arms: ArmsConfig::default(), ring: RingConfig::default(),
        }
    }
}

fn clamp(v: &mut f32, lo: f32, hi: f32) { *v = if v.is_finite() { v.clamp(lo, hi) } else { lo }; }

impl CrosshairConfig {
    /// Shape mode is a quick layout: it flips which parts are enabled. `Custom` changes nothing.
    pub fn apply_shape(&mut self) {
        match self.shape {
            ShapeMode::Cross => { self.arms.style = ArmStyle::Plus; self.arms.set_all(true); self.ring.enabled = false; }
            ShapeMode::Diagonal => { self.arms.style = ArmStyle::Diagonal; self.arms.set_all(true); self.ring.enabled = false; }
            ShapeMode::Circle => { self.arms.set_all(false); self.dot.enabled = false; self.ring.enabled = true; }
            ShapeMode::Dot => { self.arms.set_all(false); self.ring.enabled = false; self.dot.enabled = true; }
            ShapeMode::Custom => {}
        }
    }

    /// Same visuals, ignoring name and offset (used to highlight the active preset).
    pub fn same_look(&self, o: &Self) -> bool {
        self.shape == o.shape && self.arms == o.arms && self.dot == o.dot && self.ring == o.ring
    }

    /// Clamp every value into a sane range (also protects against NaN/huge imports).
    pub fn sanitize(&mut self) {
        clamp(&mut self.offset_x, -2000.0, 2000.0);
        clamp(&mut self.offset_y, -2000.0, 2000.0);
        for a in self.arms.arms_mut() {
            clamp(&mut a.gap, 0.0, 200.0); clamp(&mut a.length, 0.0, 300.0); clamp(&mut a.thickness, 1.0, 50.0);
        }
        clamp(&mut self.arms.outline_thickness, 0.0, 20.0);
        clamp(&mut self.dot.radius, 0.5, 100.0);
        clamp(&mut self.dot.outline_thickness, 0.0, 20.0);
        clamp(&mut self.ring.radius, 1.0, 500.0);
        clamp(&mut self.ring.thickness, 0.5, 50.0);
        if self.name.trim().is_empty() { self.name = "Imported".into(); }
    }
}

/// Parse a single crosshair object or an array of them, with readable errors.
pub fn parse_import(text: &str) -> Result<Vec<CrosshairConfig>, String> {
    let err = |e: serde_json::Error| format!("Malformed crosshair file: {e} (line {}, column {})", e.line(), e.column());
    let mut list: Vec<CrosshairConfig> = if text.trim_start().starts_with('[') {
        serde_json::from_str(text).map_err(err)?
    } else {
        vec![serde_json::from_str(text).map_err(err)?]
    };
    if list.is_empty() { return Err("The file contains no crosshairs.".into()); }
    list.iter_mut().for_each(CrosshairConfig::sanitize);
    Ok(list)
}

/// One "when this program runs, use this crosshair" rule. The crosshair is a snapshot,
/// so the rule keeps working even if the preset is later renamed or deleted.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rule {
    pub enabled: bool,
    /// Executable name, e.g. "valorant.exe" (matched case-insensitively).
    pub exe: String,
    pub crosshair: CrosshairConfig,
}
impl Default for Rule {
    fn default() -> Self { Self { enabled: true, exe: String::new(), crosshair: CrosshairConfig::default() } }
}

#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoConfig {
    pub enabled: bool,
    /// Only show while the program's window is the foreground window.
    pub only_when_focused: bool,
    pub rules: Vec<Rule>,
}

// ---------------------------------------------------------------- persistence

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub active: CrosshairConfig,
    pub visible: bool,
    pub hotkey: String,
    /// `None` = primary monitor.
    pub monitor: Option<usize>,
    pub click_through: bool,
    pub auto: AutoConfig,
}
impl Default for Settings {
    fn default() -> Self {
        Self { active: CrosshairConfig::default(), visible: true, hotkey: "F7".into(), monitor: None, click_through: true, auto: AutoConfig::default() }
    }
}

pub fn data_dir() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("CrosshairOverlay")
}

fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, path)
}

pub fn load_settings() -> Settings {
    let mut s: Settings = fs::read_to_string(data_dir().join("settings.json"))
        .ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    s.active.sanitize();
    s
}
pub fn save_settings(s: &Settings) -> io::Result<()> {
    write_atomic(&data_dir().join("settings.json"), &serde_json::to_string_pretty(s).map_err(io::Error::other)?)
}
pub fn load_custom() -> Vec<CrosshairConfig> {
    let mut v: Vec<CrosshairConfig> = fs::read_to_string(data_dir().join("custom_presets.json"))
        .ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    v.iter_mut().for_each(CrosshairConfig::sanitize);
    v
}
pub fn save_custom(v: &[CrosshairConfig]) -> io::Result<()> {
    write_atomic(&data_dir().join("custom_presets.json"), &serde_json::to_string_pretty(v).map_err(io::Error::other)?)
}

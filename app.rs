//! Application state and the settings-window update loop.
use crate::{auto::{self, AutoShared}, procs, config::{self, CrosshairConfig, Settings, ShapeMode}, hotkey::Hotkeys, overlay::{self, OverlayHandle}, presets};
use eframe::egui;
use std::{
    sync::{atomic::{AtomicBool, Ordering::Relaxed}, Arc},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab { Presets, Customize, Settings }

pub struct App {
    pub cfg: CrosshairConfig,
    pub custom: Vec<CrosshairConfig>,
    pub groups: Vec<presets::Group>,
    pub visible: Arc<AtomicBool>,
    pub hotkey: String,
    pub hotkey_text: String,
    pub monitor: Option<usize>,
    pub monitors: Vec<overlay::MonitorInfo>,
    pub click_through: bool,
    pub tab: Tab,
    /// (is_ok, message) shown in the status bar.
    pub status: Option<(bool, String)>,
    /// Per-program auto profiles (shared with the background watcher thread).
    pub auto: Arc<AutoShared>,
    pub new_exe: String,
    pub proc_list: Vec<String>,
    hotkeys: Option<Hotkeys>,
    saved: Settings,
    dirty_since: Option<Instant>,
    overlay: OverlayHandle,
    last_params: Option<overlay::Params>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let s = config::load_settings();
        let visible = Arc::new(AtomicBool::new(s.visible));
        let monitors = overlay::monitors();
        let idx = s.monitor.filter(|i| *i < monitors.len()).or_else(|| monitors.iter().position(|m| m.primary)).unwrap_or(0);
        let params = overlay::Params { cfg: s.active.clone(), monitor: monitors[idx].clone(), click_through: s.click_through };
        let overlay = OverlayHandle::spawn(visible.clone(), params);
        let auto = AutoShared::new(s.auto.clone());
        let mut app = App {
            cfg: s.active.clone(),
            custom: config::load_custom(),
            groups: presets::builtin(),
            visible: visible.clone(),
            hotkey: s.hotkey.clone(),
            hotkey_text: s.hotkey.clone(),
            monitor: s.monitor,
            monitors,
            click_through: s.click_through,
            tab: Tab::Presets,
            status: None,
            auto: auto.clone(),
            new_exe: String::new(),
            proc_list: Vec::new(),
            hotkeys: None,
            saved: s,
            dirty_since: None,
            overlay: overlay.clone(),
            last_params: None,
        };
        app.refresh_procs();
        auto::spawn(auto, visible.clone(), overlay.clone(), cc.egui_ctx.clone());
        match Hotkeys::new(cc.egui_ctx.clone(), visible, overlay) {
            Ok(h) => app.hotkeys = Some(h),
            Err(e) => app.status = Some((false, e)),
        }
        app.apply_hotkey();
        app
    }

    pub fn apply_hotkey(&mut self) {
        let spec = self.hotkey_text.trim().to_string();
        let Some(h) = self.hotkeys.as_mut() else { return };
        match h.set(&spec) {
            Ok(()) => { self.hotkey = spec.clone(); self.status = Some((true, format!("Toggle hotkey: {spec}"))); }
            Err(e) => {
                self.status = Some((false, e));
                // Fall back to the last known-good hotkey.
                let old = self.hotkey.clone();
                if let Some(h) = self.hotkeys.as_mut() { let _ = h.set(&old); }
            }
        }
    }

    pub fn monitor_index(&self) -> usize {
        self.monitor.filter(|i| *i < self.monitors.len())
            .or_else(|| self.monitors.iter().position(|m| m.primary))
            .unwrap_or(0)
    }

    fn unique_name(&self, base: &str) -> String {
        let taken = |n: &str| self.custom.iter().any(|c| c.name == n);
        if !taken(base) { return base.to_string(); }
        (2..).map(|i| format!("{base} ({i})")).find(|n| !taken(n)).unwrap()
    }

    pub fn apply_preset(&mut self, mut p: CrosshairConfig) {
        p.offset_x = self.cfg.offset_x; // keep the user's position tweaks
        p.offset_y = self.cfg.offset_y;
        self.cfg = p;
    }

    pub fn persist_custom(&mut self) {
        if let Err(e) = config::save_custom(&self.custom) {
            self.status = Some((false, format!("Could not save presets: {e}")));
        }
    }

    pub fn save_current_as_preset(&mut self) {
        let mut c = self.cfg.clone();
        c.offset_x = 0.0; c.offset_y = 0.0;
        c.name = self.unique_name(&c.name);
        self.status = Some((true, format!("Saved preset '{}'", c.name)));
        self.custom.push(c);
        self.persist_custom();
    }

    /// File picker for .json and .png crosshairs (multi-select).
    pub fn import_files(&mut self) {
        let Some(paths) = rfd::FileDialog::new()
            .add_filter("Crosshair (.json / .png)", &["json", "png"])
            .set_title("Import crosshair")
            .pick_files() else { return };
        self.import_paths(paths);
    }

    /// Shared by the file picker and drag & drop. Adds each crosshair to "My / Imported"
    /// and selects the last one that loaded.
    pub fn import_paths(&mut self, paths: Vec<std::path::PathBuf>) {
        let mut loaded: Vec<CrosshairConfig> = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        for path in &paths {
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
            let res = std::fs::read(path)
                .map_err(|e| format!("Could not read {}: {e}", path.display()))
                .and_then(|bytes| match ext.as_str() {
                    "png" => {
                        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("PNG crosshair");
                        config::png_crosshair(stem, &bytes).map(|c| vec![c])
                    }
                    "json" => config::parse_import(&String::from_utf8_lossy(&bytes)),
                    _ => Err(format!("Unsupported file type: {} (use .json or .png)", path.display())),
                });
            match res {
                Ok(list) => loaded.extend(list),
                Err(e) => errors.push(e),
            }
        }
        let n = loaded.len();
        for mut c in loaded {
            c.name = self.unique_name(&c.name);
            self.custom.push(c);
        }
        if n > 0 {
            if let Some(last) = self.custom.last().cloned() { self.apply_preset(last); }
            self.persist_custom();
        }
        self.status = Some(match (n, errors.first()) {
            (0, Some(e)) => (false, e.clone()),
            (0, None) => (false, "Nothing to import.".into()),
            (_, Some(e)) => (false, format!("Imported {n}, but {} file(s) failed: {e}", errors.len())),
            (_, None) => (true, format!("Imported {n} crosshair(s)")),
        });
    }

    /// Loads a PNG into the crosshair being edited (keeps its other layers).
    pub fn load_png_into_current(&mut self) {
        let Some(path) = rfd::FileDialog::new().add_filter("PNG image", &["png"]).set_title("Load PNG").pick_file() else { return };
        let res = std::fs::read(&path).map_err(|e| format!("Could not read {}: {e}", path.display()))
            .and_then(|b| config::png_crosshair("tmp", &b));
        match res {
            Ok(c) => {
                self.cfg.image = c.image;
                self.cfg.shape = ShapeMode::Custom;
                self.status = Some((true, format!("Loaded {}", path.display())));
            }
            Err(e) => self.status = Some((false, e)),
        }
    }

    pub fn export_json(&mut self) {
        let safe: String = self.cfg.name.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
        let Some(path) = rfd::FileDialog::new().add_filter("Crosshair JSON", &["json"]).set_file_name(format!("{safe}.json")).save_file() else { return };
        let res = serde_json::to_string_pretty(&self.cfg).map_err(|e| e.to_string())
            .and_then(|t| std::fs::write(&path, t).map_err(|e| e.to_string()));
        self.status = Some(match res {
            Ok(()) => (true, format!("Exported to {}", path.display())),
            Err(e) => (false, format!("Export failed: {e}")),
        });
    }

    fn snapshot(&self) -> Settings {
        Settings {
            active: self.cfg.clone(), visible: self.visible.load(Relaxed), hotkey: self.hotkey.clone(),
            monitor: self.monitor, click_through: self.click_through,
            auto: self.auto.cfg.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        }
    }

    /// Cheap change check (no cloning), run every frame.
    fn is_dirty(&self) -> bool {
        let s = &self.saved;
        s.active != self.cfg
            || s.visible != self.visible.load(Relaxed)
            || s.hotkey != self.hotkey
            || s.monitor != self.monitor
            || s.click_through != self.click_through
            || s.auto != *self.auto.cfg.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Debounced auto-save of the active config + settings.
    fn autosave(&mut self, ctx: &egui::Context) {
        if !self.is_dirty() { self.dirty_since = None; return; }
        let since = *self.dirty_since.get_or_insert_with(Instant::now);
        if since.elapsed() > Duration::from_millis(500) {
            let snap = self.snapshot();
            let _ = config::save_settings(&snap);
            self.saved = snap;
            self.dirty_since = None;
        } else {
            ctx.request_repaint_after(Duration::from_millis(550));
        }
    }

    /// Sorted, de-duplicated list of running executable names.
    pub fn scan_procs() -> Vec<String> {
        let mut v: Vec<String> = procs::running().into_iter().map(|p| p.exe).collect();
        v.sort_by_key(|s| s.to_lowercase());
        v.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        v
    }

    pub fn refresh_procs(&mut self) { self.proc_list = Self::scan_procs(); }

    pub fn set_visible(&mut self, on: bool) {
        self.visible.store(on, Relaxed);
        self.overlay.wake();
    }

    /// Send the current crosshair/monitor settings to the overlay thread when they change.
    fn push_overlay_params(&mut self) {
        let mon = &self.monitors[self.monitor_index()];
        let unchanged = matches!(&self.last_params,
            Some(p) if p.cfg == self.cfg && p.monitor == *mon && p.click_through == self.click_through);
        if unchanged { return; }
        let params = overlay::Params { cfg: self.cfg.clone(), monitor: mon.clone(), click_through: self.click_through };
        self.overlay.update(params.clone());
        self.last_params = Some(params);
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _f: &mut eframe::Frame) {
        // A program just started/closed: adopt the crosshair the watcher thread selected.
        let pending = self.auto.pending.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(c) = pending { self.cfg = c; }
        // Drag & drop .json / .png files onto the window to import them.
        let dropped: Vec<std::path::PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        if !dropped.is_empty() { self.import_paths(dropped); }
        self.push_overlay_params();
        crate::ui::show_settings(self, ctx);
        self.autosave(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        let _ = config::save_settings(&self.snapshot());
    }
}

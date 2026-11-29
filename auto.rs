//! Per-program crosshair switching.
//!
//! A small background thread checks the list of running programs once per second
//! (names only, via `procs`). When a rule's program starts, that rule's crosshair is
//! selected and shown; when it closes (and no other rule matches) the crosshair is
//! hidden. Only *changes* trigger an action, so the hotkey and manual edits keep
//! working in between. The thread talks to the overlay directly, so it keeps working
//! while the settings window is minimized.
use crate::{config::{AutoConfig, CrosshairConfig}, overlay::OverlayHandle, procs};
use std::{
    sync::{atomic::{AtomicBool, Ordering::Relaxed}, Arc, Mutex, MutexGuard},
    time::Duration,
};

pub struct AutoShared {
    /// Rules + switches, edited by the UI, read by the watcher.
    pub cfg: Mutex<AutoConfig>,
    /// Crosshair chosen by the watcher that the UI should adopt as "current".
    pub pending: Mutex<Option<CrosshairConfig>>,
    /// Executable of the currently matched program (for display).
    pub active: Mutex<Option<String>>,
}

impl AutoShared {
    pub fn new(cfg: AutoConfig) -> Arc<Self> {
        Arc::new(Self { cfg: Mutex::new(cfg), pending: Mutex::new(None), active: Mutex::new(None) })
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(|e| e.into_inner()) }

pub fn spawn(shared: Arc<AutoShared>, visible: Arc<AtomicBool>, overlay: OverlayHandle, ctx: eframe::egui::Context) {
    std::thread::Builder::new()
        .name("auto-profile".into())
        .spawn(move || {
            // Outer None = "not evaluated yet", so the first pass always applies its result.
            let mut last: Option<Option<(String, CrosshairConfig)>> = None;
            loop {
                let a = lock(&shared.cfg).clone();
                if !a.enabled {
                    last = None;
                    *lock(&shared.active) = None;
                } else {
                    let procs = procs::running();
                    let fg = if a.only_when_focused { procs::foreground_pid() } else { None };
                    let found = a.rules.iter().find(|r| {
                        let exe = r.exe.trim();
                        r.enabled && !exe.is_empty()
                            && procs.iter().any(|p| p.exe.eq_ignore_ascii_case(exe) && (!a.only_when_focused || Some(p.pid) == fg))
                    });
                    let key = found.map(|r| (r.exe.trim().to_lowercase(), r.crosshair.clone()));
                    if last.as_ref() != Some(&key) {
                        match &key {
                            Some((exe, cfg)) => {
                                visible.store(true, Relaxed);
                                *lock(&shared.pending) = Some(cfg.clone());
                                *lock(&shared.active) = Some(exe.clone());
                                overlay.update_cfg(cfg.clone()); // also wakes the overlay
                            }
                            None => {
                                visible.store(false, Relaxed);
                                *lock(&shared.active) = None;
                                overlay.wake();
                            }
                        }
                        ctx.request_repaint();
                        last = Some(key);
                    }
                }
                std::thread::sleep(Duration::from_millis(1000));
            }
        })
        .ok();
}

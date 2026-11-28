//! Global toggle hotkey.
//!
//! How it works: `global-hotkey` calls the Win32 `RegisterHotKey` API, so the OS
//! delivers the key press to us even when another app (a game) has focus. Nothing
//! is injected into, or read from, any other process. The handler flips an
//! `AtomicBool` and posts a wake-up message to the overlay thread, which then
//! shows or hides the crosshair window (works even if settings is minimized).
use crate::overlay::OverlayHandle;
use global_hotkey::{hotkey::HotKey, GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::sync::{
    atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
    Arc,
};

pub struct Hotkeys {
    manager: GlobalHotKeyManager,
    current: Option<HotKey>,
    id: Arc<AtomicU32>,
}

impl Hotkeys {
    /// Must be created on the main thread while the event loop is running.
    pub fn new(ctx: eframe::egui::Context, visible: Arc<AtomicBool>, overlay: OverlayHandle) -> Result<Self, String> {
        let manager = GlobalHotKeyManager::new().map_err(|e| format!("Global hotkeys unavailable: {e}"))?;
        let id = Arc::new(AtomicU32::new(0));
        let id_for_handler = id.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |ev: GlobalHotKeyEvent| {
            if ev.state == HotKeyState::Pressed && ev.id == id_for_handler.load(Relaxed) {
                visible.fetch_xor(true, Relaxed);
                overlay.wake();
                ctx.request_repaint();
            }
        }));
        Ok(Self { manager, current: None, id })
    }

    /// Accepts strings like "F7", "Ctrl+Shift+X", "Alt+F1". The new key is
    /// registered before the old one is released, so a failure keeps the old hotkey.
    pub fn set(&mut self, spec: &str) -> Result<(), String> {
        let hk: HotKey = spec.parse().map_err(|e| format!("Invalid hotkey '{spec}': {e}"))?;
        if self.current.map(|c| c.id()) == Some(hk.id()) { return Ok(()); }
        self.manager.register(hk).map_err(|e| format!("Could not register '{spec}' (in use by another app?): {e}"))?;
        if let Some(old) = self.current.take() { let _ = self.manager.unregister(old); }
        self.id.store(hk.id(), Relaxed);
        self.current = Some(hk);
        Ok(())
    }
}

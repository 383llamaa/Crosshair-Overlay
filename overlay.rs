//! Crosshair drawing + the native overlay window.
//!
//! How the transparent click-through overlay works (Windows):
//!  * A dedicated thread creates a plain Win32 popup window with the extended styles
//!    WS_EX_LAYERED (per-pixel alpha), WS_EX_TRANSPARENT (mouse clicks fall through to
//!    the game), WS_EX_TOPMOST, WS_EX_NOACTIVATE (never steals focus) and
//!    WS_EX_TOOLWINDOW (no taskbar button).
//!  * The crosshair is rasterized on the CPU (tiny-skia) into a small premultiplied
//!    bitmap and pushed with UpdateLayeredWindow. The window is only as big as the
//!    crosshair and is redrawn only when the settings change => ~0% CPU/GPU.
//!  * Hide/show uses ShowWindow. The thread sleeps in GetMessage until the UI or the
//!    global hotkey posts a wake-up message. A 2s timer re-asserts TOPMOST.
//!  * Works over windowed / borderless-fullscreen games, not exclusive fullscreen.
use crate::config::*;
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use eframe::egui::{pos2, Color32, ColorImage, Id, Painter, Pos2, Rect, Stroke, TextureHandle, TextureOptions};
use std::{
    collections::{hash_map::DefaultHasher, HashMap},
    f32::consts::FRAC_1_SQRT_2,
    hash::{Hash, Hasher},
    sync::{atomic::{AtomicBool, AtomicIsize, Ordering}, Arc, Mutex},
};

#[derive(Clone, Debug, PartialEq)]
pub struct MonitorInfo { pub x: i32, pub y: i32, pub w: i32, pub h: i32, pub primary: bool }

impl MonitorInfo {
    pub fn label(&self, idx: usize) -> String {
        format!("Monitor {} ({}x{}){}", idx + 1, self.w, self.h, if self.primary { " - primary" } else { "" })
    }
}

/// Everything the overlay thread needs (visibility is a separate atomic).
#[derive(Clone, Debug, PartialEq)]
pub struct Params { pub cfg: CrosshairConfig, pub monitor: MonitorInfo, pub click_through: bool }

/// Window size (even number of px so the center falls exactly on a pixel boundary).
pub fn window_size_px(cfg: &CrosshairConfig) -> u32 {
    let a = &cfg.arms;
    let o = a.outline_thickness.max(0.0);
    let mut e: f32 = 0.0;
    for arm in a.arms() {
        if arm.enabled { e = e.max(arm.gap + arm.length + arm.thickness + o + 2.0); }
    }
    if cfg.ring.enabled { e = e.max(cfg.ring.radius + cfg.ring.thickness + 2.0); }
    if cfg.dot.enabled { e = e.max(cfg.dot.radius + cfg.dot.outline_thickness + 2.0); }
    if let Some(pm) = decoded(&cfg.image) {
        e = e.max(pm.width().max(pm.height()) as f32 * cfg.image.scale / 2.0 + 2.0);
    }
    let s = (e * 2.0 + 8.0).ceil().clamp(16.0, 2048.0) as u32;
    (s + 1) & !1
}

// ------------------------------------------------------------------ PNG support

/// Validates PNG bytes and returns (width, height).
pub fn png_size(bytes: &[u8]) -> Result<(u32, u32), String> {
    tiny_skia::Pixmap::decode_png(bytes).map(|p| (p.width(), p.height())).map_err(|e| format!("Not a valid PNG: {e}"))
}

fn image_key(img: &ImageConfig) -> u64 {
    let mut h = DefaultHasher::new();
    img.png.hash(&mut h);
    h.finish()
}

/// Decoded PNG, cached by content hash so previews / thumbnails / the overlay never re-decode.
fn decoded(img: &ImageConfig) -> Option<Arc<tiny_skia::Pixmap>> {
    if !img.enabled || img.png.is_empty() { return None; }
    static CACHE: Mutex<Option<HashMap<u64, Option<Arc<tiny_skia::Pixmap>>>>> = Mutex::new(None);
    let key = image_key(img);
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let map = g.get_or_insert_with(HashMap::new);
    if let Some(v) = map.get(&key) { return v.clone(); }
    if map.len() >= 32 { map.clear(); }
    let pm = B64.decode(img.png.trim()).ok().and_then(|b| tiny_skia::Pixmap::decode_png(&b).ok()).map(Arc::new);
    map.insert(key, pm.clone());
    pm
}

// ------------------------------------------------------------------ drawing

/// Minimal drawing surface so the exact same crosshair code renders both in egui
/// (previews/thumbnails) and in the native overlay (tiny-skia). Units: physical px.
pub trait Canvas {
    fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, c: Rgba);
    fn circle_fill(&mut self, cx: f32, cy: f32, r: f32, c: Rgba);
    fn circle_stroke(&mut self, cx: f32, cy: f32, r: f32, w: f32, c: Rgba);
    fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, w: f32, c: Rgba);
    /// Draws a decoded PNG centered at (cx, cy), scaled by `img.scale`.
    fn image(&mut self, cx: f32, cy: f32, img: &ImageConfig, src: &tiny_skia::Pixmap);
}

/// Draws the crosshair centered at (cx, cy), snapped to the pixel grid.
pub fn draw_crosshair(cv: &mut dyn Canvas, cx: f32, cy: f32, cfg: &CrosshairConfig) {
    // PNG image (underneath everything else)
    if cfg.image.opacity > 0.0 {
        if let Some(src) = decoded(&cfg.image) { cv.image(cx, cy, &cfg.image, &src); }
    }

    // Ring (underneath everything else)
    let r = &cfg.ring;
    if r.enabled && r.color[3] > 0 {
        if r.filled { cv.circle_fill(cx, cy, r.radius, r.color); }
        else { cv.circle_stroke(cx, cy, r.radius, r.thickness, r.color); }
    }

    // Arms: pass 0 = outline, pass 1 = fill
    let a = &cfg.arms;
    let o = a.outline_thickness.round().max(0.0);
    for pass in 0..2 {
        let (color, grow) = if pass == 0 { (a.outline_color, o) } else { (a.color, 0.0) };
        if (pass == 0 && o <= 0.0) || color[3] == 0 { continue; }
        for (i, arm) in a.arms().into_iter().enumerate() {
            if !arm.enabled { continue; }
            let t = arm.thickness.round().max(1.0);
            let half = (t / 2.0).floor();
            let (g, l) = (arm.gap, arm.length);
            match a.style {
                ArmStyle::Plus => {
                    let (x0, y0, x1, y1) = match i {
                        0 => (cx - half, cy - g - l, cx - half + t, cy - g),
                        1 => (cx - half, cy + g, cx - half + t, cy + g + l),
                        2 => (cx - g - l, cy - half, cx - g, cy - half + t),
                        _ => (cx + g, cy - half, cx + g + l, cy - half + t),
                    };
                    cv.rect(x0 - grow, y0 - grow, x1 + grow, y1 + grow, color);
                }
                ArmStyle::Diagonal => {
                    let (sx, sy) = [(1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, 1.0)][i];
                    let d0 = (g - grow).max(0.0) * FRAC_1_SQRT_2;
                    let d1 = (g + l + grow) * FRAC_1_SQRT_2;
                    cv.line(cx + sx * d0, cy + sy * d0, cx + sx * d1, cy + sy * d1, t + 2.0 * grow, color);
                }
            }
        }
    }

    // Center dot (on top)
    let d = &cfg.dot;
    if d.enabled {
        let ol = d.outline_thickness.round().max(0.0);
        if ol > 0.0 && d.outline_color[3] > 0 { cv.circle_fill(cx, cy, d.radius + ol, d.outline_color); }
        cv.circle_fill(cx, cy, d.radius, d.color);
    }
}

fn col(c: Rgba) -> Color32 { Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]) }

struct EguiCanvas<'a> { p: &'a Painter, ppp: f32 }
impl Canvas for EguiCanvas<'_> {
    fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, c: Rgba) {
        let s = self.ppp;
        self.p.rect_filled(Rect::from_min_max(pos2(x0 / s, y0 / s), pos2(x1 / s, y1 / s)), 0.0, col(c));
    }
    fn circle_fill(&mut self, cx: f32, cy: f32, r: f32, c: Rgba) {
        self.p.circle_filled(pos2(cx / self.ppp, cy / self.ppp), r / self.ppp, col(c));
    }
    fn circle_stroke(&mut self, cx: f32, cy: f32, r: f32, w: f32, c: Rgba) {
        self.p.circle_stroke(pos2(cx / self.ppp, cy / self.ppp), r / self.ppp, Stroke::new(w / self.ppp, col(c)));
    }
    fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, w: f32, c: Rgba) {
        let s = self.ppp;
        self.p.line_segment([pos2(x0 / s, y0 / s), pos2(x1 / s, y1 / s)], Stroke::new(w / s, col(c)));
    }
    fn image(&mut self, cx: f32, cy: f32, img: &ImageConfig, src: &tiny_skia::Pixmap) {
        let ctx = self.p.ctx();
        let id = Id::new(("crosshair_png", image_key(img)));
        let cached: Option<TextureHandle> = ctx.data(|d| d.get_temp(id));
        let tex = match cached {
            Some(t) => t,
            None => {
                let mut px = Vec::with_capacity(src.pixels().len() * 4);
                for p in src.pixels() {
                    let c = p.demultiply();
                    px.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
                }
                let ci = ColorImage::from_rgba_unmultiplied([src.width() as usize, src.height() as usize], &px);
                let t = ctx.load_texture("crosshair_png", ci, TextureOptions::LINEAR);
                ctx.data_mut(|d| d.insert_temp(id, t.clone()));
                t
            }
        };
        let s = self.ppp;
        let (hw, hh) = (src.width() as f32 * img.scale / 2.0, src.height() as f32 * img.scale / 2.0);
        let rect = Rect::from_min_max(pos2((cx - hw) / s, (cy - hh) / s), pos2((cx + hw) / s, (cy + hh) / s));
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        let a = (img.opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
        self.p.image(tex.id(), rect, uv, Color32::from_white_alpha(a));
    }
}

/// egui version, used for the live preview and preset thumbnails.
/// `center` is in egui points; sizes in the config are physical pixels.
pub fn draw(p: &Painter, center: Pos2, ppp: f32, cfg: &CrosshairConfig) {
    let mut cv = EguiCanvas { p, ppp };
    draw_crosshair(&mut cv, (center.x * ppp).round(), (center.y * ppp).round(), cfg);
}

struct SkiaCanvas { pm: tiny_skia::Pixmap }
impl SkiaCanvas {
    fn paint(c: Rgba, aa: bool) -> tiny_skia::Paint<'static> {
        let mut p = tiny_skia::Paint::default();
        p.set_color_rgba8(c[0], c[1], c[2], c[3]);
        p.anti_alias = aa;
        p
    }
}
impl Canvas for SkiaCanvas {
    fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, c: Rgba) {
        if let Some(r) = tiny_skia::Rect::from_ltrb(x0, y0, x1, y1) {
            self.pm.fill_rect(r, &Self::paint(c, false), tiny_skia::Transform::identity(), None);
        }
    }
    fn circle_fill(&mut self, cx: f32, cy: f32, r: f32, c: Rgba) {
        if let Some(path) = tiny_skia::PathBuilder::from_circle(cx, cy, r) {
            self.pm.fill_path(&path, &Self::paint(c, true), tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), None);
        }
    }
    fn circle_stroke(&mut self, cx: f32, cy: f32, r: f32, w: f32, c: Rgba) {
        if let Some(path) = tiny_skia::PathBuilder::from_circle(cx, cy, r) {
            let st = tiny_skia::Stroke { width: w, ..Default::default() };
            self.pm.stroke_path(&path, &Self::paint(c, true), &st, tiny_skia::Transform::identity(), None);
        }
    }
    fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, w: f32, c: Rgba) {
        let mut pb = tiny_skia::PathBuilder::new();
        pb.move_to(x0, y0);
        pb.line_to(x1, y1);
        if let Some(path) = pb.finish() {
            let st = tiny_skia::Stroke { width: w, ..Default::default() };
            self.pm.stroke_path(&path, &Self::paint(c, true), &st, tiny_skia::Transform::identity(), None);
        }
    }
    fn image(&mut self, cx: f32, cy: f32, img: &ImageConfig, src: &tiny_skia::Pixmap) {
        let s = img.scale;
        let tx = (cx - src.width() as f32 * s / 2.0).round();
        let ty = (cy - src.height() as f32 * s / 2.0).round();
        let paint = tiny_skia::PixmapPaint {
            opacity: img.opacity.clamp(0.0, 1.0),
            quality: if (s - 1.0).abs() < 1e-3 { tiny_skia::FilterQuality::Nearest } else { tiny_skia::FilterQuality::Bilinear },
            ..Default::default()
        };
        let t = tiny_skia::Transform::from_translate(tx, ty).pre_scale(s, s);
        self.pm.draw_pixmap(0, 0, src.as_ref(), &paint, t, None);
    }
}

/// Renders the crosshair to a `size`x`size` premultiplied RGBA buffer.
pub fn render_rgba(cfg: &CrosshairConfig, size: u32) -> Option<Vec<u8>> {
    let mut cv = SkiaCanvas { pm: tiny_skia::Pixmap::new(size, size)? };
    let c = size as f32 / 2.0;
    draw_crosshair(&mut cv, c, c, cfg);
    Some(cv.pm.data().to_vec())
}

// ------------------------------------------------------------ overlay handle

struct Shared { params: Mutex<Params>, hwnd: AtomicIsize }

/// Cheap, cloneable handle to the overlay thread.
#[derive(Clone)]
pub struct OverlayHandle { shared: Arc<Shared> }

impl OverlayHandle {
    pub fn spawn(visible: Arc<AtomicBool>, params: Params) -> Self {
        let shared = Arc::new(Shared { params: Mutex::new(params), hwnd: AtomicIsize::new(0) });
        platform::spawn(shared.clone(), visible);
        Self { shared }
    }
    pub fn update(&self, p: Params) {
        *self.shared.params.lock().unwrap_or_else(|e| e.into_inner()) = p;
        self.wake();
    }
    /// Replace only the crosshair (used by the auto-profile thread).
    pub fn update_cfg(&self, cfg: CrosshairConfig) {
        self.shared.params.lock().unwrap_or_else(|e| e.into_inner()).cfg = cfg;
        self.wake();
    }
    /// Thread-safe: asks the overlay thread to re-read visibility/params.
    pub fn wake(&self) { platform::wake(self.shared.hwnd.load(Ordering::SeqCst)); }
}

// ------------------------------------------------------------------- Windows

#[cfg(windows)]
mod platform {
    use super::*;
    use std::{ffi::{c_void, OsStr}, mem::{size_of, zeroed}, os::windows::ffi::OsStrExt, ptr::{null, null_mut}};
    use windows_sys::Win32::Foundation::{BOOL, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, EnumDisplayMonitors, GetDC, GetMonitorInfoW,
        ReleaseDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION,
        DIB_RGB_COLORS, HDC, HMONITOR, MONITORINFO,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    fn wide(s: &str) -> Vec<u16> { OsStr::new(s).encode_wide().chain(Some(0)).collect() }

    unsafe extern "system" fn enum_proc(hmon: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let list = &mut *(data as *mut Vec<MonitorInfo>);
        let mut mi: MONITORINFO = zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(hmon, &mut mi) != 0 {
            let r = mi.rcMonitor;
            list.push(MonitorInfo { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top, primary: mi.dwFlags & 1 != 0 });
        }
        1
    }

    pub fn monitors() -> Vec<MonitorInfo> {
        let mut out: Vec<MonitorInfo> = Vec::new();
        unsafe { EnumDisplayMonitors(0, null(), Some(enum_proc), &mut out as *mut _ as LPARAM); }
        if out.is_empty() { out.push(MonitorInfo { x: 0, y: 0, w: 1920, h: 1080, primary: true }); }
        out
    }

    pub fn wake(hwnd: isize) {
        if hwnd != 0 { unsafe { PostMessageW(hwnd, WM_APP, 0, 0); } }
    }

    unsafe extern "system" fn wndproc(h: isize, m: u32, w: WPARAM, l: LPARAM) -> LRESULT { DefWindowProcW(h, m, w, l) }

    pub fn spawn(shared: Arc<Shared>, visible: Arc<AtomicBool>) {
        std::thread::Builder::new().name("overlay".into()).spawn(move || unsafe { run(shared, visible) }).ok();
    }

    unsafe fn run(shared: Arc<Shared>, visible: Arc<AtomicBool>) {
        let hinst = GetModuleHandleW(null());
        let class = wide("CrosshairOverlayWindow");
        let mut wc: WNDCLASSW = zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = hinst;
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            class.as_ptr(), class.as_ptr(), WS_POPUP, 0, 0, 1, 1, 0, 0, hinst, null(),
        );
        if hwnd == 0 { return; }
        shared.hwnd.store(hwnd, Ordering::SeqCst);
        SetTimer(hwnd, 1, 2000, None);

        let mut last: Option<(Params, bool)> = None;
        paint(hwnd, &shared, &visible, &mut last);
        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, 0, 0, 0) > 0 {
            if msg.hwnd == hwnd {
                if msg.message == WM_APP { paint(hwnd, &shared, &visible, &mut last); }
                else if msg.message == WM_TIMER && visible.load(Ordering::Relaxed) {
                    SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                }
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    unsafe fn paint(hwnd: isize, shared: &Shared, visible: &AtomicBool, last: &mut Option<(Params, bool)>) {
        let p = shared.params.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let vis = visible.load(Ordering::Relaxed);
        if matches!(last, Some((lp, lv)) if *lp == p && *lv == vis) { return; }
        *last = Some((p.clone(), vis));
        if !vis { ShowWindow(hwnd, SW_HIDE); return; }

        let size = window_size_px(&p.cfg) as i32;
        let x = p.monitor.x + p.monitor.w / 2 + p.cfg.offset_x.round() as i32 - size / 2;
        let y = p.monitor.y + p.monitor.h / 2 + p.cfg.offset_y.round() as i32 - size / 2;
        let Some(rgba) = render_rgba(&p.cfg, size as u32) else { return };

        // Top-down 32-bit DIB holding premultiplied BGRA.
        let screen = GetDC(0);
        let mem = CreateCompatibleDC(screen);
        let mut bmi: BITMAPINFO = zeroed();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: size, biHeight: -size, biPlanes: 1,
            biBitCount: 32, biCompression: BI_RGB, biSizeImage: 0, biXPelsPerMeter: 0, biYPelsPerMeter: 0,
            biClrUsed: 0, biClrImportant: 0,
        };
        let mut bits: *mut c_void = null_mut();
        let bmp = CreateDIBSection(screen, &bmi, DIB_RGB_COLORS, &mut bits, 0, 0);
        if bmp != 0 && !bits.is_null() {
            let n = (size * size) as usize;
            let dst = std::slice::from_raw_parts_mut(bits as *mut u8, n * 4);
            for i in 0..n {
                dst[i * 4] = rgba[i * 4 + 2];
                dst[i * 4 + 1] = rgba[i * 4 + 1];
                dst[i * 4 + 2] = rgba[i * 4];
                dst[i * 4 + 3] = rgba[i * 4 + 3];
            }
            let old = SelectObject(mem, bmp);
            let pt_dst = POINT { x, y };
            let sz = SIZE { cx: size, cy: size };
            let pt_src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            UpdateLayeredWindow(hwnd, screen, &pt_dst, &sz, mem, &pt_src, 0, &blend, ULW_ALPHA);
            SelectObject(mem, old);
        }
        if bmp != 0 { DeleteObject(bmp); }
        DeleteDC(mem);
        ReleaseDC(0, screen);

        // Click-through toggle.
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let want = if p.click_through { ex | WS_EX_TRANSPARENT as isize } else { ex & !(WS_EX_TRANSPARENT as isize) };
        if ex != want { SetWindowLongPtrW(hwnd, GWL_EXSTYLE, want); }

        SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
}
#[cfg(windows)]
pub use platform::monitors;

// Non-Windows stubs so the crate still type-checks elsewhere (the overlay is Windows-only).
#[cfg(not(windows))]
mod platform {
    use super::*;
    pub fn monitors() -> Vec<MonitorInfo> { vec![MonitorInfo { x: 0, y: 0, w: 1920, h: 1080, primary: true }] }
    pub fn spawn(_: Arc<Shared>, _: Arc<AtomicBool>) {}
    pub fn wake(_: isize) {}
}
#[cfg(not(windows))]
pub use platform::monitors;

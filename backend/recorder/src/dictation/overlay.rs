//! The dictation overlay (a waveform, and above it the text heard so far): small always-on-top, click-through windows at the
//! bottom of the screen the cursor is on. They never take focus (so the field
//! being dictated into keeps it) and are drawn with `UpdateLayeredWindow` from
//! the software-rendered `overlay_scene`. Plain Win32: the tray process never
//! loads the GUI stack. Lives on the tray's thread, which pumps its messages.

use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, SIZE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, GdiFlush, GetDC, GetDeviceCaps, GetMonitorInfoW,
    GetTextExtentPoint32W, MonitorFromPoint, ReleaseDC, SelectObject, SetBkMode, SetTextColor, TextOutW, AC_SRC_ALPHA,
    AC_SRC_OVER, ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, CLIP_DEFAULT_PRECIS,
    DEFAULT_CHARSET, DIB_RGB_COLORS, FW_NORMAL, HBITMAP, HDC, HFONT, HGDIOBJ, LOGPIXELSX, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, OUT_DEFAULT_PRECIS, TRANSPARENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetCursorPos, SetWindowPos, ShowWindow, UpdateLayeredWindow, HWND_TOPMOST,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOWNA, ULW_ALPHA, WINDOW_EX_STYLE, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use super::overlay_scene::{self as scene, Phase, Scene, Smoother, Wave};

const FADE_IN: Duration = Duration::from_millis(120);
const FADE_OUT: Duration = Duration::from_millis(160);
/// Gap between the overlay and the bottom of the work area, in design pixels.
const BOTTOM_GAP: f32 = 20.0;
/// How long the voice takes to turn into the calm wave after release (and back).
const CALM: Duration = Duration::from_millis(300);

/// The text card, in design pixels: the widest text, how much of it is shown, and its measures.
const TEXT_WIDTH: f32 = 520.0;
const TEXT_LINES: usize = 3;
const TEXT_SIZE: f32 = 17.0;
const LINE_HEIGHT: f32 = 25.0;
const PAD_X: f32 = 18.0;
const PAD_Y: f32 = 11.0;

/// A click-through window drawn pixel by pixel, and the bitmap it is drawn from.
struct Layer {
    hwnd: HWND,
    mem_dc: HDC,
    bitmap: HBITMAP,
    bits: *mut u32,
    size: (usize, usize),
    shown: bool,
}

impl Layer {
    /// Creates the (hidden) window.
    fn new() -> Result<Layer> {
        let ex = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT;
        // "STATIC" is a built-in class: no window class of our own to register.
        let hwnd = unsafe { CreateWindowExW(WINDOW_EX_STYLE(ex.0), w!("STATIC"), w!("AudCap dictation"), WS_POPUP, 0, 0, 1, 1, None, None, None, None)? };
        let mem_dc = unsafe { CreateCompatibleDC(None) };
        if mem_dc.is_invalid() {
            unsafe { DestroyWindow(hwnd).ok() };
            bail!("could not create a drawing surface for the overlay");
        }
        Ok(Layer { hwnd, mem_dc, bitmap: HBITMAP::default(), bits: std::ptr::null_mut(), size: (0, 0), shown: false })
    }

    fn set_shown(&mut self, shown: bool) {
        if self.shown != shown {
            self.shown = shown;
            unsafe {
                if shown {
                    let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE);
                }
                let _ = ShowWindow(self.hwnd, if shown { SW_SHOWNA } else { SW_HIDE });
            }
        }
    }

    /// The pixels to draw into; empty when there is no surface.
    fn pixels(&mut self) -> &mut [u32] {
        if self.bits.is_null() {
            return &mut [];
        }
        // The DIB section is `w * h` u32s, owned by `self.bitmap`.
        unsafe { std::slice::from_raw_parts_mut(self.bits, self.size.0 * self.size.1) }
    }

    /// Puts the pixels on screen with their top-left corner at `origin`.
    fn present(&self, origin: POINT, alpha: f32) -> Result<()> {
        if self.bits.is_null() {
            bail!("no drawing surface");
        }
        let size = SIZE { cx: self.size.0 as i32, cy: self.size.1 as i32 };
        let source = POINT::default();
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: (alpha.clamp(0.0, 1.0) * 255.0) as u8, AlphaFormat: AC_SRC_ALPHA as u8 };
        unsafe {
            let screen = GetDC(None);
            let result = UpdateLayeredWindow(self.hwnd, Some(screen), Some(&origin), Some(&size), Some(self.mem_dc), Some(&source), COLORREF(0), Some(&blend), ULW_ALPHA);
            ReleaseDC(None, screen);
            result?;
        }
        Ok(())
    }

    /// (Re)creates the 32-bit top-down DIB the scene is drawn into.
    fn ensure_surface(&mut self, w: usize, h: usize) {
        if self.size == (w, h) && !self.bits.is_null() {
            return;
        }
        unsafe {
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
                self.bitmap = HBITMAP::default();
                self.bits = std::ptr::null_mut();
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    biHeight: -(h as i32), // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            match CreateDIBSection(Some(self.mem_dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(bitmap) if !bits.is_null() => {
                    SelectObject(self.mem_dc, HGDIOBJ(bitmap.0));
                    self.bitmap = bitmap;
                    self.bits = bits as *mut u32;
                    self.size = (w, h);
                }
                _ => tracing::warn!("overlay: could not create the drawing surface"),
            }
        }
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            let _ = DeleteDC(self.mem_dc);
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            }
        }
    }
}

/// The card with the text heard so far.
struct Caption {
    layer: Layer,
    /// Made for this display scale.
    font: Option<(f32, HFONT)>,
    settled: String,
    fresh: String,
    /// The text on the card is not the one above.
    stale: bool,
    fade: f32,
    drawn_fade: f32,
}

impl Caption {
    fn new() -> Result<Caption> {
        Ok(Caption { layer: Layer::new()?, font: None, settled: String::new(), fresh: String::new(), stale: false, fade: 0.0, drawn_fade: 0.0 })
    }

    fn has_text(&self) -> bool {
        !(self.settled.is_empty() && self.fresh.is_empty())
    }

    fn set(&mut self, settled: &str, fresh: &str) {
        if (self.settled.as_str(), self.fresh.as_str()) != (settled, fresh) {
            (self.settled, self.fresh) = (settled.into(), fresh.into());
            // Without text it fades out with the last text still on it.
            self.stale = self.has_text();
        }
    }

    /// `pill` = where the waveform is; the card sits centred above it.
    fn tick(&mut self, wanted: bool, dt: f32, pill: (POINT, (usize, usize)), scale: f32, dark: bool) -> Result<()> {
        let wanted = wanted && self.has_text();
        let step = dt / if wanted { FADE_IN } else { FADE_OUT }.as_secs_f32();
        self.fade = (self.fade + if wanted { step } else { -step }).clamp(0.0, 1.0);
        if self.fade <= 0.0 {
            self.layer.set_shown(false);
            return Ok(());
        }
        let redraw = std::mem::take(&mut self.stale);
        if redraw {
            self.draw(scale, dark);
        }
        if redraw || self.fade != self.drawn_fade {
            self.drawn_fade = self.fade;
            let (w, h) = (self.layer.size.0 as i32, self.layer.size.1 as i32);
            let (at, (pill_w, _)) = pill;
            // The two shadows overlap; the glass of the two stays a few pixels apart.
            let y = at.y - h + (2.0 * scene::SPREAD * scale * 0.75) as i32;
            self.layer.present(POINT { x: at.x + (pill_w as i32 - w) / 2, y }, self.fade)?;
        }
        self.layer.set_shown(true);
        Ok(())
    }

    fn draw(&mut self, scale: f32, dark: bool) {
        let px = |v: f32| (v * scale).round() as i32;
        let dc = self.layer.mem_dc;
        if self.font.is_none_or(|(s, _)| s != scale) {
            let font = unsafe {
                CreateFontW(-px(TEXT_SIZE), 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, w!("Segoe UI Variable Text"))
            };
            unsafe { SelectObject(dc, HGDIOBJ(font.0)) };
            if let Some((_, old)) = self.font.replace((scale, font)) {
                let _ = unsafe { DeleteObject(HGDIOBJ(old.0)) };
            }
        }
        let utf16 = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        let measure = |s: &str| {
            let mut size = SIZE::default();
            let _ = unsafe { GetTextExtentPoint32W(dc, &utf16(s), &mut size) };
            size.cx
        };
        let (words, lines, width) = scene::wrap(&self.settled, &self.fresh, px(TEXT_WIDTH), TEXT_LINES, measure);
        let (left, top) = (px(scene::SPREAD + PAD_X), px(scene::SPREAD + PAD_Y));
        let (w, h) = ((width + 2 * left) as usize, (lines as i32 * px(LINE_HEIGHT) + 2 * top) as usize);
        self.layer.ensure_surface(w, h);
        self.layer.pixels().fill(0);
        unsafe {
            SetBkMode(dc, TRANSPARENT);
            for word in &words {
                // See `scene::caption`: red = settled, green = fresh (COLORREF is 0x00BBGGRR).
                SetTextColor(dc, COLORREF(if word.settled { 0x0000FF } else { 0x00FF00 }));
                let _ = TextOutW(dc, left + word.x, top + word.line as i32 * px(LINE_HEIGHT), &utf16(&word.text));
            }
            let _ = GdiFlush();
        }
        scene::caption(w, h, scale, dark, self.layer.pixels());
    }
}

impl Drop for Caption {
    fn drop(&mut self) {
        if let Some((_, font)) = self.font {
            // `layer` (whose DC holds the font) is dropped after this: free the DC's hold first.
            unsafe {
                SelectObject(self.layer.mem_dc, windows::Win32::Graphics::Gdi::GetStockObject(windows::Win32::Graphics::Gdi::SYSTEM_FONT));
                let _ = DeleteObject(HGDIOBJ(font.0));
            }
        }
    }
}

pub struct Overlay {
    pill: Layer,
    caption: Caption,
    /// Top-left of the pill's window on screen.
    origin: POINT,
    scale: f32,
    phase: Phase,
    smoother: Smoother,
    wave: Wave,
    calm: f32,
    level: f32,
    dark: bool,
    /// Wanted on screen (false = fading out).
    wanted: bool,
    /// The window is shown (it stays shown while it fades out).
    shown: bool,
    fade: f32,
    shown_at: Instant,
    last_tick: Instant,
}

impl Overlay {
    /// Creates the (hidden) windows.
    pub fn new() -> Result<Overlay> {
        let now = Instant::now();
        Ok(Overlay {
            pill: Layer::new()?,
            caption: Caption::new()?,
            origin: POINT::default(),
            scale: 1.0,
            phase: Phase::Listening,
            smoother: Smoother::default(),
            wave: Wave::default(),
            calm: 0.0,
            level: 0.0,
            dark: true,
            wanted: false,
            shown: false,
            fade: 0.0,
            shown_at: now,
            last_tick: now,
        })
    }

    /// Shows the overlay (or switches its phase while it is up).
    pub fn show(&mut self, phase: Phase) {
        self.phase = phase;
        self.wanted = true;
        if !self.shown {
            self.shown = true;
            self.fade = 0.0;
            self.calm = if phase == Phase::Listening { 0.0 } else { 1.0 };
            self.shown_at = Instant::now();
            self.last_tick = self.shown_at;
            self.dark = system_uses_dark_theme();
            self.caption.stale = self.caption.has_text();
            self.place();
        }
    }

    /// The raw mic level, 0..1.
    pub fn set_level(&mut self, level: f32) {
        self.level = level;
    }

    /// The text heard so far that is not in the field yet: `settled` words, then the newest guess.
    pub fn set_text(&mut self, settled: &str, fresh: &str) {
        self.caption.set(settled, fresh);
    }

    /// Starts fading out; the windows hide themselves when done.
    pub fn hide(&mut self) {
        self.wanted = false;
    }

    /// True while anything is on screen: the app loop should then wake at ~60 fps.
    pub fn is_animating(&self) -> bool {
        self.shown
    }

    /// Advances the animation and redraws. Cheap when hidden.
    pub fn tick(&mut self) {
        if !self.shown {
            return;
        }
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f32();
        self.last_tick = now;
        let step = dt / if self.wanted { FADE_IN } else { FADE_OUT }.as_secs_f32();
        self.fade = (self.fade + if self.wanted { step } else { -step }).clamp(0.0, 1.0);
        if !self.wanted && self.fade <= 0.0 {
            self.close();
            return;
        }
        let step = dt / CALM.as_secs_f32();
        self.calm = (self.calm + if self.phase == Phase::Listening { -step } else { step }).clamp(0.0, 1.0);
        let level = self.smoother.push(self.level, dt);
        self.wave.push(self.level, dt);
        let (bars, scroll) = self.wave.bars();
        let s = Scene { phase: self.phase, level, bars, scroll, calm: self.calm, t: now.duration_since(self.shown_at).as_secs_f32(), dark: self.dark, fade: self.fade };
        let (w, h) = self.pill.size;
        scene::render(&s, w, h, self.pill.pixels());
        let drawn = self.pill.present(self.origin, 1.0).and_then(|()| {
            self.pill.set_shown(true);
            self.caption.tick(self.wanted, dt, (self.origin, (w, h)), self.scale, self.dark)
        });
        if let Err(e) = drawn {
            tracing::warn!("overlay: {e:#}");
            self.close();
        }
    }

    fn close(&mut self) {
        self.shown = false;
        self.smoother = Smoother::default();
        self.wave = Wave::default();
        self.caption.fade = 0.0;
        self.caption.layer.set_shown(false);
        self.pill.set_shown(false);
    }

    /// Bottom centre of the work area of the monitor under the cursor.
    fn place(&mut self) {
        unsafe {
            let mut cursor = POINT::default();
            let _ = GetCursorPos(&mut cursor);
            let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            if !GetMonitorInfoW(monitor, &mut info).as_bool() {
                return;
            }
            self.scale = display_scale();
            let (w, h) = ((scene::W as f32 * self.scale).round() as i32, (scene::H as f32 * self.scale).round() as i32);
            let work = info.rcWork;
            self.origin = POINT { x: work.left + (work.right - work.left - w) / 2, y: work.bottom - h - (BOTTOM_GAP * self.scale).round() as i32 };
            self.pill.ensure_surface(w as usize, h as usize);
        }
    }
}

/// Display scale of the primary screen (1.0 at 96 dpi).
fn display_scale() -> f32 {
    unsafe {
        let dc = GetDC(None);
        let dpi = GetDeviceCaps(Some(dc), LOGPIXELSX);
        ReleaseDC(None, dc);
        if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 }
    }
}

/// Apps follow the user's "app mode" setting. Also the settings window's colour before its page paints.
pub(crate) fn system_uses_dark_theme() -> bool {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|k| k.get_value::<u32, _>("AppsUseLightTheme"))
        .map(|light| light == 0)
        .unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plays every phase for two seconds each so it can be looked at (screenshots).
    /// Prints `PHASE <name>` as each starts.
    #[test]
    #[ignore = "puts a window on the screen for ~10 s"]
    fn demo_every_phase() {
        let mut overlay = Overlay::new().unwrap();
        let start = Instant::now();
        let said = ["Okay, so the overlay now", "shows what it hears while you talk, corrects the words of the sentence", "and types them once the sentence is finished. Older lines move up as more is said, and only the last three stay on the card."];
        for (name, phase) in [("listening", Phase::Listening), ("starting", Phase::Starting), ("transcribing", Phase::Transcribing), ("error", Phase::Error)] {
            println!("PHASE {name}");
            overlay.show(phase);
            let phase_start = Instant::now();
            while phase_start.elapsed() < Duration::from_secs(2) {
                // A voice-like level that swells and pauses.
                let t = start.elapsed().as_secs_f32();
                overlay.set_level(((t * 3.0).sin() * 0.5 + 0.5) * if (t * 0.9).sin() > -0.3 { 1.0 } else { 0.1 });
                let n = ((phase_start.elapsed().as_millis() / 700) as usize).min(2);
                overlay.set_text(&said[..n].join(" "), said[n]);
                overlay.tick();
                pump();
                std::thread::sleep(Duration::from_millis(16));
            }
        }
        overlay.hide();
        for _ in 0..30 {
            overlay.tick();
            pump();
            std::thread::sleep(Duration::from_millis(16));
        }
        assert!(!overlay.is_animating(), "it hides itself after fading out");
    }

    fn pump() {
        use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE};
        let mut msg = MSG::default();
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

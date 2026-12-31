//! What the dictation overlay looks like, as pure pixel maths: a pill of dark or light glass with
//! a waveform of the voice, and a card of the same glass for the text heard so far (`caption`).
//! Listening: the last 1.4 s of the real mic level, scrolling in from the right (warm red).
//! Starting / transcribing: a calm wave with a light passing through it (amber / indigo).
//! Error: red, pulsing. Software-rendered premultiplied BGRA (`0xAARRGGBB`), no dependencies.

use std::f32::consts::{PI, TAU};

/// Size in pixels at 100% display scale; `render` works at any size with the same proportions.
pub const W: usize = 196;
pub const H: usize = 80;

/// Half the width and height of the pill, in design pixels; the rest of the window is its shadow and glow.
const PILL_HALF_W: f32 = 78.0;
const PILL_HALF_H: f32 = 21.0;
/// How far shadow and glow reach beyond the glass.
pub const SPREAD: f32 = 18.0;

/// Bars in the waveform, how far apart, half their width, and the half-height of the tallest.
pub const BARS: usize = 25;
const BAR_GAP: f32 = 5.4;
const BAR_HALF_W: f32 = 1.5;
const BAR_MAX: f32 = 14.0;
/// Seconds of voice per bar.
const BAR_SECS: f32 = 0.055;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The mic is live; the waveform is the voice.
    Listening,
    /// The speech service is starting or its model is loading.
    Starting,
    /// Recording finished; the text is on its way.
    Transcribing,
    Error,
}

#[derive(Clone, Debug)]
pub struct Scene {
    pub phase: Phase,
    /// Smoothed mic level, 0..1.
    pub level: f32,
    /// The voice so far: `Wave::bars`, and how far they have scrolled towards the next one (0..1).
    pub bars: [f32; BARS + 1],
    pub scroll: f32,
    /// 0..1: how far the voice has turned into the calm wave of the other phases.
    pub calm: f32,
    /// Seconds since the overlay was shown; drives the animation.
    pub t: f32,
    pub dark: bool,
    /// 0..1 multiplier for fading in and out.
    pub fade: f32,
}

/// The recent mic levels, one bar per `BAR_SECS`, oldest first.
pub struct Wave {
    bars: [f32; BARS + 1],
    /// The loudest level of the bar being collected.
    peak: f32,
    collected: f32,
}

impl Default for Wave {
    fn default() -> Self {
        Self { bars: [0.0; BARS + 1], peak: 0.0, collected: 0.0 }
    }
}

impl Wave {
    /// `level` on `segmenter::level_of`'s scale; `dt` is the seconds since the last call.
    pub fn push(&mut self, level: f32, dt: f32) {
        if level.is_finite() {
            self.peak = self.peak.max(loudness(level));
        }
        self.collected += if dt.is_finite() { dt.clamp(0.0, 0.25) } else { 0.0 };
        while self.collected >= BAR_SECS {
            self.collected -= BAR_SECS;
            self.bars.rotate_left(1);
            self.bars[BARS] = self.peak;
            self.peak = 0.0;
        }
    }

    pub fn bars(&self) -> ([f32; BARS + 1], f32) {
        (self.bars, self.collected / BAR_SECS)
    }
}

/// A mic level as a bar height: speech (about 0.15 to 0.65) fills the range, room noise stays flat.
fn loudness(level: f32) -> f32 {
    ((level - 0.12) / 0.5).clamp(0.0, 1.0)
}

type Rgb = [f32; 3];
/// Premultiplied: r, g, b, a.
type Px = [f32; 4];

const fn hex(h: u32) -> Rgb {
    [(h >> 16 & 0xFF) as f32 / 255.0, (h >> 8 & 0xFF) as f32 / 255.0, (h & 0xFF) as f32 / 255.0]
}

/// Left and right colour of the waveform. Listening is around the logo red
/// (`tray::IconKind::Recording`); the rest around the app's tokens (`frontend/src/app.css`).
fn colours(phase: Phase, dark: bool) -> (Rgb, Rgb) {
    match (phase, dark) {
        (Phase::Listening, true) => (hex(0xf0506e), hex(0xff8a5c)),
        (Phase::Listening, false) => (hex(0xd61f4c), hex(0xf0642d)),
        (Phase::Transcribing, true) => (hex(0x8b7cf7), hex(0x62b6ff)),
        (Phase::Transcribing, false) => (hex(0x5b4bd5), hex(0x2f86e0)),
        (Phase::Starting, true) => (hex(0xe69a3f), hex(0xf5cf6b)),
        (Phase::Starting, false) => (hex(0xb7701f), hex(0xcf9520)),
        (Phase::Error, true) => (hex(0xf07171), hex(0xf07171)),
        (Phase::Error, false) => (hex(0xd23b3b), hex(0xd23b3b)),
    }
}

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

/// `src` over `dst`, both premultiplied.
fn over(dst: Px, src: Px) -> Px {
    let k = 1.0 - src[3];
    [src[0] + dst[0] * k, src[1] + dst[1] * k, src[2] + dst[2] * k, src[3] + dst[3] * k]
}

fn px(colour: Rgb, alpha: f32) -> Px {
    [colour[0] * alpha, colour[1] * alpha, colour[2] * alpha, alpha]
}

fn pack(p: Px, fade: f32) -> u32 {
    let u8 = |v: f32| (v * fade * 255.0).round().clamp(0.0, 255.0) as u32;
    u8(p[3]) << 24 | u8(p[0]) << 16 | u8(p[1]) << 8 | u8(p[2])
}

/// Signed distance to a rounded rectangle centred at the origin; negative inside.
fn sd_round_rect(x: f32, y: f32, half_w: f32, half_h: f32, radius: f32) -> f32 {
    let qx = x.abs() - (half_w - radius);
    let qy = y.abs() - (half_h - radius);
    (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - radius
}

/// The glass both parts are made of, at (x, y) from its centre: a soft shadow below, a body a
/// little lighter at the top, and a rim that catches the light from above. `u` = pixels per design pixel.
fn glass(x: f32, y: f32, half_w: f32, half_h: f32, radius: f32, dark: bool, u: f32) -> Px {
    let sd = sd_round_rect(x, y, half_w, half_h, radius);
    let mut p: Px = [0.0; 4];
    let shade = sd_round_rect(x, y - 4.0, half_w, half_h, radius);
    if shade < SPREAD - 4.0 {
        let s = 1.0 - (shade / (SPREAD - 4.0)).max(0.0);
        p = over(p, px([0.0; 3], s * s * if dark { 0.38 } else { 0.20 }));
    }
    let cover = (0.5 - sd * u).clamp(0.0, 1.0);
    if cover > 0.0 {
        let down = ((y / half_h + 1.0) / 2.0).clamp(0.0, 1.0);
        let body = if dark { mix(hex(0x2a2c36), hex(0x15161c), down) } else { mix(hex(0xffffff), hex(0xf1f2f6), down) };
        p = over(p, px(body, cover * 0.96));
        let rim = ((0.5 - (sd + 0.5).abs()) * u + 0.5).clamp(0.0, 1.0) * cover;
        p = over(p, if dark { px([1.0; 3], rim * (0.26 - 0.19 * down)) } else { px([0.0; 3], rim * (0.05 + 0.08 * down)) });
    }
    p
}

/// Half-height (design pixels) and brightness of what is drawn at bar slot `i`, and its centre.
fn bar(s: &Scene, i: usize) -> (f32, f32, f32) {
    let x = (i as f32 - s.scroll * (1.0 - s.calm) - (BARS - 1) as f32 / 2.0) * BAR_GAP;
    let edge = 1.0 - (x.abs() / ((BARS as f32 / 2.0) * BAR_GAP)).powi(4).min(1.0); // melts in and out at the ends
    // A quiet mic breathes a little, so it is plainly alive.
    let breath = 0.05 + 0.04 * (s.t * 2.4 - x * 0.09).sin();
    let voice = s.bars[i].max(breath);
    let calm = 0.30 + 0.16 * (s.t * 4.2 - x * 0.11).sin();
    let h = voice + (calm - voice) * s.calm;
    // A light passing through, once every 1.3 s.
    let light = ((x / PILL_HALF_W + 1.0) / 2.0 - (s.t / 1.3).fract() * 1.6 + 0.3).abs();
    let shine = s.calm * (1.0 - light / 0.22).max(0.0);
    (x, BAR_HALF_W + (BAR_MAX - BAR_HALF_W) * h * edge, edge * (0.92 - 0.42 * s.calm + 0.5 * shine))
}

/// Draws `scene` into `out` (`w * h` premultiplied BGRA pixels). A buffer of the
/// wrong size is left untouched.
pub fn render(scene: &Scene, w: usize, h: usize, out: &mut [u32]) {
    if out.len() != w * h || w == 0 || h == 0 {
        return;
    }
    let u = h as f32 / H as f32; // one design pixel
    let level = if scene.level.is_finite() { loudness(scene.level) } else { 0.0 };
    let fade = scene.fade.clamp(0.0, 1.0);
    let (left, right) = colours(scene.phase, scene.dark);
    let bars: [(f32, f32, f32); BARS + 1] = std::array::from_fn(|i| bar(scene, i));
    let glow = match scene.phase {
        Phase::Listening => 0.06 + 0.38 * level,
        Phase::Error => 0.30 + 0.20 * (scene.t * 8.0).sin(),
        _ => 0.14 + 0.05 * (scene.t * TAU / 1.3).sin(),
    };
    for y in 0..h {
        for x in 0..w {
            // Design pixels from the centre of the pill.
            let (dx, dy) = ((x as f32 + 0.5 - w as f32 / 2.0) / u, (y as f32 + 0.5 - h as f32 / 2.0) / u);
            let across = ((dx / PILL_HALF_W + 1.0) / 2.0).clamp(0.0, 1.0);
            let colour = mix(left, right, across);
            let sd = sd_round_rect(dx, dy, PILL_HALF_W, PILL_HALF_H, PILL_HALF_H);
            let mut p: Px = [0.0; 4];
            if sd > 0.0 && sd < SPREAD {
                p = px(colour, (1.0 - sd / SPREAD).powi(3) * glow);
            }
            p = over(p, glass(dx, dy, PILL_HALF_W, PILL_HALF_H, PILL_HALF_H, scene.dark, u));
            if sd < 0.0 {
                // Light of the voice on the glass itself.
                p = over(p, px(colour, glow * 0.22 * (1.0 - (dy / PILL_HALF_H).powi(2)) * (across * PI).sin()));
                // Bars never overlap: only the nearest one counts.
                let shift = bars[0].0;
                let i = ((dx - shift) / BAR_GAP).round().clamp(0.0, BARS as f32) as usize;
                let (bx, half, bright) = bars[i];
                let cover = (0.5 - sd_round_rect(dx - bx, dy, BAR_HALF_W, half, BAR_HALF_W) * u).clamp(0.0, 1.0);
                p = over(p, px(mix(colour, [1.0; 3], if scene.dark { 0.12 } else { 0.0 }), cover * bright.clamp(0.0, 1.0)));
            }
            out[y * w + x] = pack(p, fade);
        }
    }
}

/// Where a word of the caption goes, in pixels from the text's top-left corner.
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    pub text: String,
    pub x: i32,
    pub line: usize,
    /// Read again with its whole sentence (bright), or the newest guess (dim).
    pub settled: bool,
}

/// The text broken into lines of at most `width`; only the last `lines` are kept. Returns the
/// words, how many lines there are, and how wide the widest is. `measure` = a text's width.
pub fn wrap(settled: &str, fresh: &str, width: i32, lines: usize, measure: impl Fn(&str) -> i32) -> (Vec<Placed>, usize, i32) {
    let space = measure(" ");
    let (mut out, mut x, mut line, mut widest) = (Vec::<Placed>::new(), 0, 0, 0);
    let words = settled.split_whitespace().map(|w| (w, true)).chain(fresh.split_whitespace().map(|w| (w, false)));
    for (word, settled) in words {
        let w = measure(word);
        if x > 0 && x + w > width {
            line += 1;
            x = 0;
        }
        out.push(Placed { text: word.into(), x, line, settled });
        widest = widest.max(x + w);
        x += w + space;
    }
    if out.is_empty() {
        return (out, 0, 0);
    }
    let skip = (line + 1).saturating_sub(lines);
    out.retain(|p| p.line >= skip);
    out.iter_mut().for_each(|p| p.line -= skip);
    (out, line + 1 - skip, widest)
}

/// Draws the caption card. `out` holds the text as GDI drew it on black: settled words in the red
/// channel, fresh words in the green one; it is replaced by the finished pixels. `u` = pixels per design pixel.
pub fn caption(w: usize, h: usize, u: f32, dark: bool, out: &mut [u32]) {
    if out.len() != w * h || u <= 0.0 {
        return;
    }
    let (half_w, half_h) = (w as f32 / 2.0 / u - SPREAD, h as f32 / 2.0 / u - SPREAD);
    let ink = if dark { hex(0xf4f5f8) } else { hex(0x1b1d24) };
    for y in 0..h {
        for x in 0..w {
            let o = &mut out[y * w + x];
            let (settled, fresh) = ((*o >> 16 & 0xFF) as f32 / 255.0, (*o >> 8 & 0xFF) as f32 / 255.0);
            let (dx, dy) = ((x as f32 + 0.5) / u - half_w - SPREAD, (y as f32 + 0.5) / u - half_h - SPREAD);
            let p = glass(dx, dy, half_w, half_h, 14.0f32.min(half_h), dark, u);
            *o = pack(over(p, px(ink, (settled * 0.96).max(fresh * 0.50))), 1.0);
        }
    }
}

/// Smooths the raw mic level for display: quick to rise, slow to fall.
#[derive(Default)]
pub struct Smoother {
    value: f32,
}

impl Smoother {
    /// `dt` is the seconds since the last call.
    pub fn push(&mut self, level: f32, dt: f32) -> f32 {
        let target = if level.is_finite() { level.clamp(0.0, 1.0) } else { 0.0 };
        let dt = if dt.is_finite() { dt.clamp(0.0, 0.25) } else { 0.0 };
        let tau = if target > self.value { 0.015 } else { 0.25 };
        self.value += (target - self.value) * (1.0 - (-dt / tau).exp());
        self.value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(scene: &Scene) -> Vec<u32> {
        let mut out = vec![0u32; W * H];
        render(scene, W, H, &mut out);
        out
    }

    /// A steady voice at `level`.
    fn listening(level: f32, t: f32) -> Scene {
        Scene { phase: Phase::Listening, level, bars: [loudness(level); BARS + 1], scroll: 0.0, calm: 0.0, t, dark: true, fade: 1.0 }
    }

    fn phase(phase: Phase, t: f32) -> Scene {
        Scene { phase, calm: 1.0, ..listening(0.0, t) }
    }

    fn alpha(p: u32) -> u32 {
        p >> 24
    }

    fn channels(p: u32) -> (u32, u32, u32) {
        ((p >> 16) & 0xFF, (p >> 8) & 0xFF, p & 0xFF)
    }

    fn at(buf: &[u32], x: usize, y: usize) -> u32 {
        buf[y * W + x]
    }

    fn bright(buf: &[u32], x: usize, y: usize) -> u32 {
        let (r, g, b) = channels(at(buf, x, y));
        r + g + b
    }

    const PHASES: [Phase; 4] = [Phase::Listening, Phase::Starting, Phase::Transcribing, Phase::Error];

    #[test]
    fn it_is_a_pill_that_fades_out_before_the_window_ends() {
        for p in PHASES {
            let f = frame(&Scene { level: 1.0, bars: [1.0; BARS + 1], ..phase(p, 0.3) });
            for (x, y) in [(0, 0), (W - 1, 0), (0, H - 1), (W - 1, H - 1), (0, H / 2), (W - 1, H / 2), (W / 2, 0)] {
                assert!(alpha(at(&f, x, y)) < 6, "{p:?} edge {x},{y}: {:#x}", at(&f, x, y));
            }
            assert!(alpha(at(&f, W / 2, H / 2)) > 240 && alpha(at(&f, W / 2 - 70, H / 2)) > 240);
            assert!(alpha(at(&f, W / 2 - 75, H / 2 - 18)) < 200, "round ends");
        }
    }

    #[test]
    fn every_pixel_is_valid_premultiplied() {
        for p in PHASES {
            for dark in [true, false] {
                for (i, p) in frame(&Scene { dark, fade: 0.8, ..phase(p, 1.7) }).iter().enumerate() {
                    let (r, g, b) = channels(*p);
                    assert!(r <= alpha(*p) && g <= alpha(*p) && b <= alpha(*p), "pixel {i}: {p:#010x}");
                }
            }
        }
    }

    #[test]
    fn bars_are_as_tall_as_the_voice_was() {
        let (cx, cy) = (W / 2, H / 2);
        let (quiet, loud) = (frame(&listening(0.0, 0.4)), frame(&listening(0.7, 0.4)));
        assert!(bright(&quiet, cx, cy) > 300, "a dot is always there");
        assert!(bright(&quiet, cx, cy - 9) < 200 && bright(&loud, cx, cy - 9) > 300);
        assert!(alpha(at(&loud, cx, cy - 27)) > alpha(at(&quiet, cx, cy - 27)), "the glow follows the voice");
        // One loud moment is one tall bar, where it was in time.
        let mut s = listening(0.0, 0.4);
        s.bars[BARS / 2 + 4] = 1.0;
        let x = cx + (4.0 * BAR_GAP) as usize;
        let f = frame(&s);
        assert!(bright(&f, x, cy - 9) > 300 && bright(&f, cx, cy - 9) < 200);
    }

    #[test]
    fn the_voice_scrolls_in_from_the_right() {
        let mut w = Wave::default();
        w.push(0.9, BAR_SECS);
        assert_eq!(w.bars().0[BARS], 1.0);
        w.push(0.0, BAR_SECS * 1.5);
        let (bars, scroll) = w.bars();
        assert_eq!((bars[BARS - 1], bars[BARS]), (1.0, 0.0));
        assert!((scroll - 0.5).abs() < 0.01, "{scroll}");
        // The loudest moment of a bar counts, however many frames it had.
        w.push(0.9, 0.001);
        w.push(0.0, BAR_SECS);
        assert_eq!(w.bars().0[BARS], 1.0);
        w.push(f32::NAN, f32::NAN);
        assert!(w.bars().0.iter().all(|b| b.is_finite()));
    }

    #[test]
    fn everything_moves() {
        for p in PHASES {
            assert_ne!(frame(&phase(p, 0.1)), frame(&phase(p, 0.4)), "{p:?}");
        }
        assert_ne!(frame(&listening(0.0, 0.0)), frame(&listening(0.0, 0.6)), "a quiet mic breathes");
    }

    #[test]
    fn each_phase_has_its_colour() {
        let mid = |p| {
            let (r, g, b) = channels(at(&frame(&Scene { bars: [1.0; BARS + 1], calm: 0.0, ..phase(p, 0.9) }), W / 2, H / 2));
            (r as i32, g as i32, b as i32)
        };
        let (r, g, b) = mid(Phase::Listening);
        assert!(r > g + 80 && r > b + 80, "red: {r} {g} {b}");
        let (r, g, b) = mid(Phase::Starting);
        assert!(r > b + 60 && g > b + 40, "amber: {r} {g} {b}");
        let (r, g, b) = mid(Phase::Transcribing);
        assert!(b > g && b > r + 40, "indigo: {r} {g} {b}");
        let (r, g, b) = mid(Phase::Error);
        assert!(r > g + 60 && r > b + 60, "red: {r} {g} {b}");
    }

    #[test]
    fn light_and_dark_differ() {
        let glass = |dark| bright(&frame(&Scene { dark, ..listening(0.0, 0.0) }), W / 2, H / 2 - 15);
        assert!(glass(false) > glass(true) + 300);
    }

    #[test]
    fn fade_scales_everything() {
        assert!(frame(&Scene { fade: 0.0, ..listening(0.5, 0.2) }).iter().all(|p| *p == 0));
        let a = |fade| alpha(at(&frame(&Scene { fade, ..listening(0.5, 0.2) }), W / 2, H / 2)) as i32;
        assert!((a(0.5) * 2 - a(1.0)).abs() <= 2);
    }

    #[test]
    fn it_renders_at_any_size() {
        let (w, h) = (W * 2, H * 2);
        let mut out = vec![0u32; w * h];
        render(&listening(0.6, 0.1), w, h, &mut out);
        assert!(alpha(out[(h / 2) * w + w / 2]) > 100);
        // A buffer that does not match the size is left alone rather than overrun.
        let mut small = vec![7u32; 10];
        render(&listening(0.6, 0.1), w, h, &mut small);
        caption(w, h, 1.0, true, &mut small);
        assert!(small.iter().all(|p| *p == 7));
    }

    #[test]
    fn the_caption_wraps_and_keeps_its_last_lines() {
        let measure = |s: &str| s.chars().count() as i32 * 10;
        let (p, lines, width) = wrap("one two", "three", 1000, 3, measure);
        assert_eq!(p.iter().map(|p| (p.text.as_str(), p.x, p.settled)).collect::<Vec<_>>(), [("one", 0, true), ("two", 40, true), ("three", 80, false)]);
        assert_eq!((lines, width), (1, 130));
        let (p, lines, _) = wrap("aaaa bbbb cccc dddd", "", 90, 1, measure);
        assert_eq!((p[0].text.as_str(), p[0].x, p[0].line, p.len(), lines), ("cccc", 0, 0, 2, 1));
        let (p, lines, _) = wrap("wwwwwwwwwwwwwwww x", "", 90, 3, measure);
        assert_eq!((p[0].line, p[1].line, lines), (0, 1, 2), "a word wider than the card still goes somewhere");
        assert_eq!(wrap(" ", "", 90, 3, measure), (vec![], 0, 0));
    }

    #[test]
    fn the_caption_is_glass_with_settled_words_brighter_than_fresh_ones() {
        let (w, h) = (200, 80);
        let mut out = vec![0u32; w * h];
        (out[40 * w + 80], out[40 * w + 120]) = (0x00FF0000, 0x0000FF00);
        caption(w, h, 1.0, true, &mut out);
        let sum = |i: usize| { let (r, g, b) = channels(out[i]); r + g + b };
        let (settled, fresh, glass) = (sum(40 * w + 80), sum(40 * w + 120), sum(40 * w + 100));
        assert!(settled > fresh + 100 && fresh > glass + 100, "{settled} {fresh} {glass}");
        assert!(alpha(out[0]) < 6 && alpha(out[40 * w + 100]) > 240);
    }

    #[test]
    fn the_smoother_attacks_fast_and_releases_slowly() {
        let mut s = Smoother::default();
        let up = s.push(1.0, 0.016);
        assert!(up >= 0.6, "{up}");
        let down = s.push(0.0, 0.016);
        assert!(down >= 0.5 && down < up, "{down}");
        for _ in 0..120 {
            s.push(0.0, 0.016);
        }
        assert!(s.push(0.0, 0.016) < 0.05, "it does settle");
    }

    #[test]
    fn the_smoother_ignores_nonsense() {
        let mut s = Smoother::default();
        assert_eq!(s.push(f32::NAN, 0.016), 0.0);
        assert!(s.push(7.0, 0.016) <= 1.0);
        assert!(s.push(-3.0, 0.016) >= 0.0);
    }
}

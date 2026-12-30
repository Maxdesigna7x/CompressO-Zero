use crate::config::Theme;
use crate::media::PreviewBitmap;
use randy_wayland::paint::{Canvas, Rect, mix};

pub const PRIMARY: u32 = 0xff8400; // CompressO --color-primary: 255 132 0
pub const PRIMARY_HOVER: u32 = 0xff9b29;
pub const SUCCESS: u32 = 0x22c55e;
pub const DANGER: u32 = 0xef4444;

/// Embedded HiDPI SVG-rasterized icons & artwork (zero runtime SVG parser overhead!)
pub struct Icons {
    pub app: Option<PreviewBitmap>,
    pub dropzone_hero: Option<PreviewBitmap>,
    pub moon: Option<PreviewBitmap>,
    pub sun: Option<PreviewBitmap>,
    pub history: Option<PreviewBitmap>,
    pub settings: Option<PreviewBitmap>,
    pub folder: Option<PreviewBitmap>,
    pub video: Option<PreviewBitmap>,
    pub audio: Option<PreviewBitmap>,
    pub others: Option<PreviewBitmap>,
    pub image: Option<PreviewBitmap>,
    pub play: Option<PreviewBitmap>,
    pub play_outline: Option<PreviewBitmap>,
    pub pause: Option<PreviewBitmap>,
    pub volume: Option<PreviewBitmap>,
    pub mute: Option<PreviewBitmap>,
    pub fullscreen: Option<PreviewBitmap>,
    pub info: Option<PreviewBitmap>,
    pub reset: Option<PreviewBitmap>,
    pub close_circle: Option<PreviewBitmap>,
    pub plus: Option<PreviewBitmap>,
}

impl Icons {
    pub fn load() -> Self {
        let dec = |bytes: &[u8], max_w: u32, max_h: u32| {
            image::load_from_memory(bytes)
                .ok()
                .map(|im| PreviewBitmap::from_dynamic_image(&im, max_w, max_h))
        };
        Self {
            app: dec(include_bytes!("../assets/icon-48.png"), 64, 64),
            dropzone_hero: dec(include_bytes!("../assets/dropzone-hero.png"), 420, 356),
            moon: dec(include_bytes!("../assets/icons/moon.png"), 48, 48),
            sun: dec(include_bytes!("../assets/icons/sun.png"), 48, 48),
            history: dec(include_bytes!("../assets/icons/history.png"), 48, 48),
            settings: dec(include_bytes!("../assets/icons/settings.png"), 48, 48),
            folder: dec(include_bytes!("../assets/icons/folder.png"), 48, 48),
            video: dec(include_bytes!("../assets/icons/video.png"), 48, 48),
            audio: dec(include_bytes!("../assets/icons/audio.png"), 48, 48),
            others: dec(include_bytes!("../assets/icons/others.png"), 48, 48),
            image: dec(include_bytes!("../assets/icons/image.png"), 48, 48),
            play: dec(include_bytes!("../assets/icons/play.png"), 48, 48),
            play_outline: dec(include_bytes!("../assets/icons/play_outline.png"), 48, 48),
            pause: dec(include_bytes!("../assets/icons/pause.png"), 48, 48),
            volume: dec(include_bytes!("../assets/icons/volume.png"), 48, 48),
            mute: dec(include_bytes!("../assets/icons/mute.png"), 48, 48),
            fullscreen: dec(include_bytes!("../assets/icons/fullscreen.png"), 48, 48),
            info: dec(include_bytes!("../assets/icons/info.png"), 48, 48),
            reset: dec(include_bytes!("../assets/icons/reset.png"), 48, 48),
            close_circle: dec(include_bytes!("../assets/icons/close_circle.png"), 48, 48),
            plus: dec(include_bytes!("../assets/icons/plus.png"), 48, 48),
        }
    }
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: u32,
    pub surface: u32,
    pub surface_alt: u32,
    pub border: u32,
    pub border_hover: u32,
    pub text: u32,
    pub muted: u32,
    pub dim: u32,
    pub pill_bg: u32,
    pub pill_hover: u32,
    pub track: u32,
}

impl Palette {
    pub fn for_theme(theme: Theme) -> Self {
        match theme {
            Theme::Dark => Self {
                bg: 0x050507,
                surface: 0x0b0b0d,
                surface_alt: 0x16161a,
                border: 0x222228,
                border_hover: 0x383842,
                text: 0xffffff,
                muted: 0xa1a1aa,
                dim: 0x71717a,
                pill_bg: 0x141418,
                pill_hover: 0x222228,
                track: 0x27272d,
            },
            Theme::Light => Self {
                bg: 0xffffff,
                surface: 0xfafafa,
                surface_alt: 0xf4f4f5,
                border: 0xe4e4e7,
                border_hover: 0xd4d4d8,
                text: 0x09090b,
                muted: 0x52525b,
                dim: 0x71717a,
                pill_bg: 0xf4f4f5,
                pill_hover: 0xe4e4e7,
                track: 0xe4e4e7,
            },
        }
    }
}

#[inline]
pub fn lerp_color(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let r = (((a >> 16) & 0xff) as f32 * (1.0 - t) + ((b >> 16) & 0xff) as f32 * t) as u32;
    let g = (((a >> 8) & 0xff) as f32 * (1.0 - t) + ((b >> 8) & 0xff) as f32 * t) as u32;
    let bl = ((a & 0xff) as f32 * (1.0 - t) + (b & 0xff) as f32 * t) as u32;
    (r << 16) | (g << 8) | bl
}

pub fn rounded_border(c: &mut Canvas, r: Rect, rad: i32, fill: u32, border: u32, thick: i32) {
    c.rounded(r, rad, border);
    if r.2 > thick * 2 && r.3 > thick * 2 {
        c.rounded(r.inset(thick), (rad - thick).max(0), fill);
    }
}

pub fn dashed_rect(c: &mut Canvas, r: Rect, col: u32) {
    let dash = 10;
    let gap = 7;
    let step = dash + gap;
    let mut x = r.0 + 16;
    while x < r.0 + r.2 - 16 {
        let x2 = (x + dash).min(r.0 + r.2 - 16);
        c.line(x, r.1, x2, r.1, 2.0, col);
        c.line(x, r.1 + r.3, x2, r.1 + r.3, 2.0, col);
        x += step;
    }
    let mut y = r.1 + 16;
    while y < r.1 + r.3 - 16 {
        let y2 = (y + dash).min(r.1 + r.3 - 16);
        c.line(r.0, y, r.0, y2, 2.0, col);
        c.line(r.0 + r.2, y, r.0 + r.2, y2, 2.0, col);
        y += step;
    }
    let cr = 14;
    for &(cx, cy, sx, sy) in &[
        (r.0 + cr, r.1 + cr, -1.0f32, -1.0f32),
        (r.0 + r.2 - cr, r.1 + cr, 1.0, -1.0),
        (r.0 + cr, r.1 + r.3 - cr, -1.0, 1.0),
        (r.0 + r.2 - cr, r.1 + r.3 - cr, 1.0, 1.0),
    ] {
        let steps = 8;
        for i in 0..steps {
            let a0 = (i as f32 / steps as f32) * std::f32::consts::FRAC_PI_2;
            let a1 = ((i + 1) as f32 / steps as f32) * std::f32::consts::FRAC_PI_2;
            let x0 = cx as f32 + sx * (cr as f32) * a0.cos();
            let y0 = cy as f32 + sy * (cr as f32) * a0.sin();
            let x1 = cx as f32 + sx * (cr as f32) * a1.cos();
            let y1 = cy as f32 + sy * (cr as f32) * a1.sin();
            c.line(x0 as i32, y0 as i32, x1 as i32, y1 as i32, 2.0, col);
        }
    }
}

pub fn circle(c: &mut Canvas, cx: i32, cy: i32, rad: i32, col: u32) {
    let k = c.k;
    let (px, py, pr) = (cx * k, cy * k, (rad * k) as f32);
    let pad = pr.ceil() as i32 + 1;
    for j in py - pad..=py + pad {
        for i in px - pad..=px + pad {
            let d = (((i - px) * (i - px) + (j - py) * (j - py)) as f32).sqrt();
            let cov = (pr + 0.5 - d).clamp(0.0, 1.0);
            if cov > 0.0 {
                c.dot(i, j, col, (cov * 256.0) as u32);
            }
        }
    }
}

pub fn circle_f(c: &mut Canvas, cx: f32, cy: f32, rad: f32, col: u32) {
    let k = c.k as f32;
    let (px, py, pr) = (cx * k, cy * k, rad * k);
    let x0 = (px - pr - 1.0).floor() as i32;
    let x1 = (px + pr + 1.0).ceil() as i32;
    let y0 = (py - pr - 1.0).floor() as i32;
    let y1 = (py + pr + 1.0).ceil() as i32;
    for j in y0..=y1 {
        for i in x0..=x1 {
            let dx = i as f32 - px;
            let dy = j as f32 - py;
            let cov = (pr + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0);
            if cov > 0.0 {
                c.dot(i, j, col, (cov * 256.0) as u32);
            }
        }
    }
}

pub fn dim_overlay(c: &mut Canvas, alpha: u32) {
    for p in c.p.iter_mut() {
        *p = mix(*p, 0x000000, alpha);
    }
}

/// Bilinearly sample premultiplied ARGB8888 bitmap at normalized float coordinates (fx, fy).
#[inline]
fn sample_bilinear(bmp: &PreviewBitmap, fx: f32, fy: f32) -> u32 {
    let max_x = (bmp.width - 1).max(0);
    let max_y = (bmp.height - 1).max(0);
    let x0 = (fx.floor() as i32).clamp(0, max_x);
    let y0 = (fy.floor() as i32).clamp(0, max_y);
    let x1 = (x0 + 1).min(max_x);
    let y1 = (y0 + 1).min(max_y);
    let tx = (fx - x0 as f32).clamp(0.0, 1.0);
    let ty = (fy - y0 as f32).clamp(0.0, 1.0);

    let w = bmp.width as usize;
    let p00 = bmp.pixels[y0 as usize * w + x0 as usize];
    let p10 = bmp.pixels[y0 as usize * w + x1 as usize];
    let p01 = bmp.pixels[y1 as usize * w + x0 as usize];
    let p11 = bmp.pixels[y1 as usize * w + x1 as usize];

    let wx1 = (tx * 256.0) as u32;
    let wx0 = 256 - wx1;
    let wy1 = (ty * 256.0) as u32;
    let wy0 = 256 - wy1;

    let lerp_ch = |shift: u32| -> u32 {
        let c00 = (p00 >> shift) & 0xff;
        let c10 = (p10 >> shift) & 0xff;
        let c01 = (p01 >> shift) & 0xff;
        let c11 = (p11 >> shift) & 0xff;
        let top = (c00 * wx0 + c10 * wx1) >> 8;
        let bot = (c01 * wx0 + c11 * wx1) >> 8;
        (top * wy0 + bot * wy1) >> 8
    };

    (lerp_ch(24) << 24) | (lerp_ch(16) << 16) | (lerp_ch(8) << 8) | lerp_ch(0)
}

/// Blit a PreviewBitmap centered and aspect-fitted inside `dst` with **bilinear filtering** and smooth rounded corners!
pub fn blit_fit_rounded(
    c: &mut Canvas,
    dst: Rect,
    bmp: &PreviewBitmap,
    radius_logical: i32,
    clip_left_logical: Option<i32>,
    clip_right_logical: Option<i32>,
) -> Rect {
    if bmp.width <= 0 || bmp.height <= 0 || dst.2 <= 4 || dst.3 <= 4 {
        return dst;
    }
    let sx = dst.2 as f32 / bmp.width as f32;
    let sy = dst.3 as f32 / bmp.height as f32;
    let scale = sx.min(sy);
    let draw_w = ((bmp.width as f32 * scale).round() as i32).max(1);
    let draw_h = ((bmp.height as f32 * scale).round() as i32).max(1);
    let ox = dst.0 + (dst.2 - draw_w) / 2;
    let oy = dst.1 + (dst.3 - draw_h) / 2;

    let k = c.k;
    let stride = c.stride();
    let max_h = c.h * k;
    let px0 = ox * k;
    let py0 = oy * k;
    let pw = draw_w * k;
    let ph = draw_h * k;
    let rad = (radius_logical * k).min(pw / 2).min(ph / 2).max(0);

    let min_x = clip_left_logical.map(|v| v * k).unwrap_or(0).max(px0).max(0);
    let max_x = clip_right_logical
        .map(|v| v * k)
        .unwrap_or(stride)
        .min(px0 + pw)
        .min(stride);

    if max_x <= min_x {
        return Rect(ox, oy, draw_w, draw_h);
    }

    let inv_pw = (bmp.width as f32 - 1.0).max(0.0) / (pw as f32 - 1.0).max(1.0);
    let inv_ph = (bmp.height as f32 - 1.0).max(0.0) / (ph as f32 - 1.0).max(1.0);

    for y in py0.max(0)..(py0 + ph).min(max_h) {
        let dy = rad - (y - py0).min(py0 + ph - 1 - y);
        let inset = if dy > 0 {
            (rad as f32 - ((rad * rad) as f32 - (dy as f32 - 0.5).powi(2)).sqrt()).ceil() as i32
        } else {
            0
        };
        let rx_min = min_x.max(px0 + inset);
        let rx_max = max_x.min(px0 + pw - inset);
        if rx_max <= rx_min {
            continue;
        }
        let fy = (y - py0) as f32 * inv_ph;
        let row_dst = (y * stride) as usize;
        for x in rx_min..rx_max {
            let fx = (x - px0) as f32 * inv_pw;
            let sp = sample_bilinear(bmp, fx, fy);
            let a = sp >> 24;
            if a == 255 {
                c.p[row_dst + x as usize] = sp;
            } else if a > 0 {
                c.p[row_dst + x as usize] = mix(c.p[row_dst + x as usize], sp, a);
            }
        }
    }
    Rect(ox, oy, draw_w, draw_h)
}

/// Blit a HiDPI white-alpha icon PNG centered in `dst`, tinted with `color` using smooth bilinear filtering!
pub fn blit_icon_tinted(c: &mut Canvas, dst: Rect, icon: Option<&PreviewBitmap>, color: u32) {
    let Some(bmp) = icon else { return };
    if bmp.width <= 0 || bmp.height <= 0 || dst.2 <= 1 || dst.3 <= 1 {
        return;
    }
    let k = c.k;
    let stride = c.stride();
    let max_h = c.h * k;
    let px0 = dst.0 * k;
    let py0 = dst.1 * k;
    let pw = dst.2 * k;
    let ph = dst.3 * k;
    let inv_pw = (bmp.width as f32 - 1.0).max(0.0) / (pw as f32 - 1.0).max(1.0);
    let inv_ph = (bmp.height as f32 - 1.0).max(0.0) / (ph as f32 - 1.0).max(1.0);

    for y in py0.max(0)..(py0 + ph).min(max_h) {
        let fy = (y - py0) as f32 * inv_ph;
        let row_dst = (y * stride) as usize;
        for x in px0.max(0)..(px0 + pw).min(stride) {
            let fx = (x - px0) as f32 * inv_pw;
            let sp = sample_bilinear(bmp, fx, fy);
            let a = sp >> 24;
            if a > 0 {
                c.p[row_dst + x as usize] = mix(c.p[row_dst + x as usize], color, a);
            }
        }
    }
}

pub fn draw_logo(c: &mut Canvas, x: i32, y: i32, text_col: u32, icon: Option<&PreviewBitmap>) {
    if let Some(bmp) = icon {
        let _ = blit_fit_rounded(c, Rect(x, y, 28, 28), bmp, 0, None, None);
    }
    c.left(Rect(x + 35, y, 108, 28), "CompressO", 217, text_col);
    let w = c.width("CompressO", 217);
    c.left(Rect(x + 35 + w + 5, y, 54, 28), "Zero", 216, PRIMARY);
}

pub fn draw_chevron_down(c: &mut Canvas, cx: i32, cy: i32, col: u32) {
    c.line(cx - 4, cy - 2, cx, cy + 2, 1.5, col);
    c.line(cx, cy + 2, cx + 4, cy - 2, 1.5, col);
}

pub fn draw_curved_arrow(c: &mut Canvas, x0: i32, x1: i32, y: i32, col: u32) {
    let steps = 12;
    for i in 0..steps {
        let t0 = i as f32 / steps as f32;
        let t1 = (i + 1) as f32 / steps as f32;
        let px0 = x0 as f32 + (x1 - x0) as f32 * t0;
        let py0 = y as f32 - 12.0 * (std::f32::consts::PI * t0).sin();
        let px1 = x0 as f32 + (x1 - x0) as f32 * t1;
        let py1 = y as f32 - 12.0 * (std::f32::consts::PI * t1).sin();
        c.line(px0 as i32, py0 as i32, px1 as i32, py1 as i32, 2.2, col);
    }
    c.line(x1 - 7, y - 6, x1, y, 2.2, col);
    c.line(x1 - 7, y + 5, x1, y, 2.2, col);
}

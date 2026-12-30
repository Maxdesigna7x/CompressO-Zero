use crate::config::Theme;
use crate::media::PreviewBitmap;
use randy_wayland::paint::{Canvas, Rect, mix};

pub const PRIMARY: u32 = 0xff8400; // CompressO --color-primary: 255 132 0
pub const PRIMARY_HOVER: u32 = 0xff9b29;
pub const SECONDARY: u32 = 0xff6ae7; // CompressO --color-secondary: 255 106 231
pub const SUCCESS: u32 = 0x22c55e;
pub const DANGER: u32 = 0xef4444;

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
                bg: 0x000000,          // CompressO OLED black1
                surface: 0x000000,     // Pure black cards like original CompressO
                surface_alt: 0x161618, // Subtle zinc surface for pills/tabs
                border: 0x222226,      // Crisp subtle border
                border_hover: 0x38383f,
                text: 0xffffff,
                muted: 0x9ca3af,
                dim: 0x6b7280,
                pill_bg: 0x18181b,
                pill_hover: 0x27272a,
                track: 0x27272a,
            },
            Theme::Light => Self {
                bg: 0xffffff,
                surface: 0xffffff,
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
    let mut x = r.0 + 14;
    while x < r.0 + r.2 - 14 {
        let x2 = (x + dash).min(r.0 + r.2 - 14);
        c.line(x, r.1, x2, r.1, 2.0, col);
        c.line(x, r.1 + r.3, x2, r.1 + r.3, 2.0, col);
        x += step;
    }
    let mut y = r.1 + 14;
    while y < r.1 + r.3 - 14 {
        let y2 = (y + dash).min(r.1 + r.3 - 14);
        c.line(r.0, y, r.0, y2, 2.0, col);
        c.line(r.0 + r.2, y, r.0 + r.2, y2, 2.0, col);
        y += step;
    }
    // Corner arcs approximated with smooth short strokes
    let cr = 12;
    for &(cx, cy, sx, sy) in &[
        (r.0 + cr, r.1 + cr, -1.0f32, -1.0f32),
        (r.0 + r.2 - cr, r.1 + cr, 1.0, -1.0),
        (r.0 + cr, r.1 + r.3 - cr, -1.0, 1.0),
        (r.0 + r.2 - cr, r.1 + r.3 - cr, 1.0, 1.0),
    ] {
        let steps = 6;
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

pub fn ring(c: &mut Canvas, cx: i32, cy: i32, rad: i32, thick: f32, col: u32) {
    let k = c.k;
    let (px, py) = (cx * k, cy * k);
    let r = (rad * k) as f32;
    let half = thick * (k as f32) * 0.5;
    let pad = (r + half + 2.0).ceil() as i32;
    for j in py - pad..=py + pad {
        for i in px - pad..=px + pad {
            let d = (((i - px) * (i - px) + (j - py) * (j - py)) as f32).sqrt();
            let dist = (d - r).abs();
            let cov = (half + 0.5 - dist).clamp(0.0, 1.0);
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

/// Blit a PreviewBitmap centered and aspect-fitted inside `dst`, with optional rounded corners!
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
        let src_y = (((y - py0) as i64 * bmp.height as i64) / ph as i64)
            .clamp(0, bmp.height as i64 - 1) as i32;
        let row_src = (src_y * bmp.width) as usize;
        let row_dst = (y * stride) as usize;
        for x in rx_min..rx_max {
            let src_x = (((x - px0) as i64 * bmp.width as i64) / pw as i64)
                .clamp(0, bmp.width as i64 - 1) as i32;
            let sp = bmp.pixels[row_src + src_x as usize];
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

pub fn draw_folder_icon(c: &mut Canvas, cx: i32, cy: i32, col: u32) {
    // Crisp mini folder outline
    c.line(cx - 7, cy - 4, cx - 2, cy - 4, 1.4, col);
    c.line(cx - 2, cy - 4, cx, cy - 2, 1.4, col);
    c.line(cx, cy - 2, cx + 7, cy - 2, 1.4, col);
    c.line(cx + 7, cy - 2, cx + 7, cy + 5, 1.4, col);
    c.line(cx + 7, cy + 5, cx - 7, cy + 5, 1.4, col);
    c.line(cx - 7, cy + 5, cx - 7, cy - 4, 1.4, col);
}

pub fn draw_chevron_down(c: &mut Canvas, cx: i32, cy: i32, col: u32) {
    c.line(cx - 4, cy - 2, cx, cy + 2, 1.5, col);
    c.line(cx, cy + 2, cx + 4, cy - 2, 1.5, col);
}

pub fn draw_close_circle(c: &mut Canvas, cx: i32, cy: i32, col: u32) {
    ring(c, cx, cy, 8, 1.4, col);
    c.line(cx - 3, cy - 3, cx + 3, cy + 3, 1.4, col);
    c.line(cx + 3, cy - 3, cx - 3, cy + 3, 1.4, col);
}

pub fn draw_info_circle(c: &mut Canvas, cx: i32, cy: i32, col: u32) {
    ring(c, cx, cy, 8, 1.4, col);
    c.line(cx, cy - 3, cx, cy - 3, 1.8, col);
    c.line(cx, cy - 1, cx, cy + 4, 1.5, col);
}

pub fn draw_zoom_icon(c: &mut Canvas, cx: i32, cy: i32, col: u32) {
    ring(c, cx - 1, cy - 1, 5, 1.4, col);
    c.line(cx + 3, cy + 3, cx + 6, cy + 6, 1.6, col);
}

pub fn draw_logo(c: &mut Canvas, x: i32, y: i32, text_col: u32, icon: Option<&PreviewBitmap>) {
    if let Some(bmp) = icon {
        let _ = blit_fit_rounded(c, Rect(x, y + 1, 26, 26), bmp, 6, None, None);
    } else {
        ring(c, x + 13, y + 14, 10, 2.5, PRIMARY);
    }
    c.left(Rect(x + 33, y, 102, 28), "Compress", 217, text_col);
    let w = c.width("Compress", 217);
    c.left(Rect(x + 33 + w, y, 22, 28), "O", 218, PRIMARY);
    c.left(Rect(x + 33 + w + 18, y + 1, 50, 28), "Zero", 113, SECONDARY);
}

pub fn draw_reset_icon(c: &mut Canvas, cx: i32, cy: i32, col: u32) {
    ring(c, cx, cy, 6, 1.4, col);
    // Tiny arrow head on top-left
    c.line(cx - 7, cy - 3, cx - 4, cy - 6, 1.4, col);
    c.line(cx - 7, cy - 3, cx - 3, cy - 2, 1.4, col);
}

pub fn draw_updown_chevrons(c: &mut Canvas, cx: i32, cy: i32, col: u32) {
    // Up chevron
    c.line(cx - 3, cy - 3, cx, cy - 6, 1.3, col);
    c.line(cx, cy - 6, cx + 3, cy - 3, 1.3, col);
    // Down chevron
    c.line(cx - 3, cy + 3, cx, cy + 6, 1.3, col);
    c.line(cx, cy + 6, cx + 3, cy + 3, 1.3, col);
}

pub fn draw_drop_icon(c: &mut Canvas, cx: i32, cy: i32, col: u32) {
    // Rounded box + upward/inward arrow
    ring(c, cx, cy, 28, 2.0, col);
    c.line(cx, cy - 11, cx, cy + 11, 2.4, col);
    c.line(cx - 8, cy - 3, cx, cy - 11, 2.4, col);
    c.line(cx + 8, cy - 3, cx, cy - 11, 2.4, col);
    c.line(cx - 10, cy + 13, cx + 10, cy + 13, 2.2, col);
}

pub fn draw_curved_arrow(c: &mut Canvas, x0: i32, x1: i32, y: i32, col: u32) {
    let mid_x = (x0 + x1) / 2;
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
    let _ = mid_x;
    c.line(x1 - 7, y - 6, x1, y, 2.2, col);
    c.line(x1 - 7, y + 5, x1, y, 2.2, col);
}

use crate::config::Theme;
use crate::media::{MediaKind, PreviewBitmap};
use image::{
    GrayImage,
    imageops::{FilterType, resize},
};
use randy_wayland::paint::{Canvas, Rect, mix};
use std::{cell::RefCell, rc::Rc};

pub const PRIMARY: u32 = 0x74beff;
pub const SUCCESS: u32 = 0x22c55e;
pub const DANGER: u32 = 0xef4444;

/// Embedded HiDPI SVG-rasterized icons & artwork (zero runtime SVG parser overhead!)
pub struct Icons {
    pub app: Option<PreviewBitmap>,
    pub dropzone_hero: Option<PreviewBitmap>,
    pub moon: Option<Icon>,
    pub sun: Option<Icon>,
    pub history: Option<Icon>,
    pub settings: Option<Icon>,
    pub folder: Option<Icon>,
    pub video: Option<Icon>,
    pub audio: Option<Icon>,
    pub others: Option<Icon>,
    pub image: Option<Icon>,
    pub play: Option<Icon>,
    pub play_outline: Option<Icon>,
    pub pause: Option<Icon>,
    pub volume: Option<Icon>,
    pub mute: Option<Icon>,
    pub fullscreen: Option<Icon>,
    pub info: Option<Icon>,
    pub reset: Option<Icon>,
    pub close_circle: Option<Icon>,
    pub plus: Option<Icon>,
}

// The two masks cover the tab and larger preview of the same symbol.
// Neither is decoded until it is visible. Tint changes reuse the same data.
pub type Icon = Rc<Symbol>;
pub struct Symbol {
    png: &'static [u8],
    masks: RefCell<[GrayImage; 2]>,
}

impl Symbol {
    fn rasterize(&self, size: (u32, u32)) -> Option<GrayImage> {
        let rgba = image::load_from_memory(self.png).ok()?.to_rgba8();
        let alpha = GrayImage::from_fn(rgba.width(), rgba.height(), |x, y| {
            image::Luma([rgba.get_pixel(x, y)[3]])
        });
        Some(resize(&alpha, size.0, size.1, FilterType::Lanczos3))
    }
}

impl Icons {
    pub fn media(&self, kind: MediaKind, pal: &Palette) -> (Option<&Icon>, u32) {
        match kind {
            MediaKind::Video => (self.video.as_ref(), pal.video),
            MediaKind::Image => (self.image.as_ref(), pal.image),
            MediaKind::Audio => (self.audio.as_ref(), pal.audio),
        }
    }

    pub fn load() -> Self {
        let dec = |bytes: &[u8], max_w: u32, max_h: u32| {
            image::load_from_memory(bytes)
                .ok()
                .map(|im| PreviewBitmap::from_dynamic_image(&im, max_w, max_h))
        };
        let symbol = |png: &'static [u8]| {
            Some(Rc::new(Symbol {
                png,
                masks: RefCell::default(),
            }))
        };
        Self {
            app: dec(include_bytes!("../assets/icon-48.png"), 64, 64),
            dropzone_hero: dec(include_bytes!("../assets/dropzone-hero.png"), 420, 356),
            moon: symbol(include_bytes!("../assets/icons/moon.png")),
            sun: symbol(include_bytes!("../assets/icons/sun.png")),
            history: symbol(include_bytes!("../assets/icons/history.png")),
            settings: symbol(include_bytes!("../assets/icons/settings.png")),
            folder: symbol(include_bytes!("../assets/icons/folder.png")),
            video: symbol(include_bytes!("../assets/icons/video.png")),
            audio: symbol(include_bytes!("../assets/icons/audio.png")),
            others: symbol(include_bytes!("../assets/icons/others.png")),
            image: symbol(include_bytes!("../assets/icons/image.png")),
            play: symbol(include_bytes!("../assets/icons/play.png")),
            play_outline: symbol(include_bytes!("../assets/icons/play_outline.png")),
            pause: symbol(include_bytes!("../assets/icons/pause.png")),
            volume: symbol(include_bytes!("../assets/icons/volume.png")),
            mute: symbol(include_bytes!("../assets/icons/mute.png")),
            fullscreen: symbol(include_bytes!("../assets/icons/fullscreen.png")),
            info: symbol(include_bytes!("../assets/icons/info.png")),
            reset: symbol(include_bytes!("../assets/icons/reset.png")),
            close_circle: symbol(include_bytes!("../assets/icons/close_circle.png")),
            plus: symbol(include_bytes!("../assets/icons/plus.png")),
        }
    }
}

// Surface colours follow OpenXplorer. Emphasis is reserved for actions,
// selection, and the media type. All colours are sRGB without alpha.
#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: u32,
    pub sidebar: u32,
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
    pub card_bg: u32,
    pub card_alt: u32,
    pub input_bg: u32,
    pub modal_bg: u32,
    pub active_btn: u32,
    pub toggle_off: u32,
    pub drop_hover: u32,
    pub tab_active: u32,
    pub selection_hover: u32,
    pub accent: u32,
    pub on_accent: u32,
    pub accent_hover: u32,
    pub accent_press: u32,
    pub divider: u32,
    pub video: u32,
    pub audio: u32,
    pub image: u32,
    pub folder: u32,
    pub danger: u32,
    pub success: u32,
}

impl Palette {
    pub fn for_theme(theme: Theme) -> Self {
        match theme {
            Theme::Dark => Self {
                bg: 0x121212,
                sidebar: 0x141414,
                surface: 0x1a1a1a,
                surface_alt: 0x161616,
                border: 0x373737,
                border_hover: 0x5a5a5a,
                text: 0xf1f1f1,
                muted: 0xc3c3c3,
                dim: 0xaaaaaa,
                pill_bg: 0x1f1f1f,
                pill_hover: 0x2d2d2d,
                track: 0x3d3d3d,
                card_bg: 0x1a1a1a,
                card_alt: 0x141414,
                input_bg: 0x1a1a1a,
                modal_bg: 0x1f1f1f,
                active_btn: 0x3d3d3d,
                toggle_off: 0x858585,
                drop_hover: 0x19232d,
                tab_active: 0x1b3451,
                selection_hover: 0x192d42,
                accent: PRIMARY,
                on_accent: 0x0d2234,
                accent_hover: 0x94ceff,
                accent_press: 0x57a7eb,
                divider: 0x373737,
                video: 0xe4aa52,
                audio: 0xec80b5,
                image: 0xb695ec,
                folder: 0xffd461,
                danger: 0xff928b,
                success: 0x70d6a4,
            },
            Theme::Light => Self {
                bg: 0xf3f3f3,
                sidebar: 0xfafafa,
                surface: 0xffffff,
                surface_alt: 0xf6f6f6,
                border: 0xdcdcdc,
                border_hover: 0xababab,
                text: 0x191919,
                muted: 0x424242,
                dim: 0x626262,
                pill_bg: 0xffffff,
                pill_hover: 0xececec,
                track: 0xc6c6c6,
                card_bg: 0xffffff,
                card_alt: 0xf2f2f2,
                input_bg: 0xffffff,
                modal_bg: 0xffffff,
                active_btn: 0xdedede,
                toggle_off: 0x777777,
                drop_hover: 0xf2f8ff,
                tab_active: 0xdceeff,
                selection_hover: 0xeaf4ff,
                accent: 0x0067b3,
                on_accent: 0xffffff,
                accent_hover: 0x00599c,
                accent_press: 0x004e8a,
                divider: 0xe4e4e4,
                video: 0x925b00,
                audio: 0xa13168,
                image: 0x7747af,
                folder: 0x956300,
                danger: 0xb32319,
                success: 0x097242,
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
    let dash = 8;
    let gap = 6;
    let step = dash + gap;
    let mut x = r.0 + 16;
    while x < r.0 + r.2 - 16 {
        let x2 = (x + dash).min(r.0 + r.2 - 16);
        c.line(x, r.1, x2, r.1, 1.2, col);
        c.line(x, r.1 + r.3, x2, r.1 + r.3, 1.2, col);
        x += step;
    }
    let mut y = r.1 + 16;
    while y < r.1 + r.3 - 16 {
        let y2 = (y + dash).min(r.1 + r.3 - 16);
        c.line(r.0, y, r.0, y2, 1.2, col);
        c.line(r.0 + r.2, y, r.0 + r.2, y2, 1.2, col);
        y += step;
    }
    let k = c.k;
    let radius = 16 * k;
    let Rect(x, y, w, h) = r.scale(k);
    for j in 0..=radius + k {
        for i in 0..=radius + k {
            let d = ((i * i + j * j) as f32).sqrt();
            let coverage = (k as f32 * 0.6 + 0.5 - (d - radius as f32).abs()).clamp(0., 1.);
            if coverage > 0. {
                for px in [x + radius - i, x + w - radius + i] {
                    for py in [y + radius - j, y + h - radius + j] {
                        c.dot(px, py, col, (coverage * 256.) as u32);
                    }
                }
            }
        }
    }
}

pub fn circle(c: &mut Canvas, cx: i32, cy: i32, rad: i32, col: u32) {
    circle_f(c, cx as f32, cy as f32, rad as f32, col);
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
            let dx = i as f32 + 0.5 - px;
            let dy = j as f32 + 0.5 - py;
            let cov = (pr + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0);
            if cov > 0.0 {
                c.dot(i, j, col, (cov * 256.0) as u32);
            }
        }
    }
}

pub fn dim_overlay(c: &mut Canvas, alpha: u32) {
    for p in c.p.iter_mut() {
        // Preserve the transparent window corners when a dialog dims the UI.
        *p = (*p & 0xff000000) | (mix(*p, 0, alpha) & 0x00ffffff);
    }
}

/// Paint the straight spans in one pass. Only the four corner squares need
/// fractional coverage, including the inside edge of the one-unit stroke.
pub fn draw_window_bg(c: &mut Canvas, w: i32, h: i32, rad: i32, fill: u32, border: u32) {
    let k = c.k;
    let (pw, ph) = (w * k, h * k);
    let stride = c.stride() as usize;
    let r = (rad * k).min(pw / 2).min(ph / 2).max(0);
    let fill = fill | 0xff000000;
    let border = border | 0xff000000;
    let width = pw as usize;
    let stroke = k.min(pw / 2) as usize;
    for j in 0..ph {
        let offset = j as usize * stride;
        let row = &mut c.p[offset..offset + width];
        let y = j.min(ph - 1 - j);
        if y < k {
            row.fill(border);
        } else {
            row[..stroke].fill(border);
            row[stroke..width - stroke].fill(fill);
            row[width - stroke..].fill(border);
        }
        if y < r {
            let dy = (r - y) as f32 - 0.5;
            for i in 0..r as usize {
                let dx = r as f32 - i as f32 - 0.5;
                let depth = r as f32 + 0.5 - (dx * dx + dy * dy).sqrt();
                let pixel = if depth < 1. {
                    mix(0, border, (depth.max(0.) * 256.) as u32)
                } else {
                    mix(
                        border,
                        fill,
                        ((depth - k as f32).clamp(0., 1.) * 256.) as u32,
                    )
                };
                row[i] = pixel;
                row[width - 1 - i] = pixel;
            }
        }
    }
}

/// SWAR packed bilinear blend of two pixels `a` and `b` with weight `w1` (0..=256).
#[inline(always)]
fn swar_lerp(a: u32, b: u32, w1: u32) -> u32 {
    let w0 = 256 - w1;
    let rb = (((a & 0x00ff00ff) * w0 + (b & 0x00ff00ff) * w1) >> 8) & 0x00ff00ff;
    let ag = (((a >> 8) & 0x00ff00ff) * w0 + ((b >> 8) & 0x00ff00ff) * w1) & 0xff00ff00;
    rb | ag
}

/// Porter-Duff Source-Over for premultiplied ARGB8888 `src` over opaque/premul `dst`.
/// Fixes double-premultiplication dark halos on transparent PNGs and logos!
#[inline(always)]
pub fn blend_premul(dst: u32, src: u32) -> u32 {
    let a = src >> 24;
    if a == 255 {
        return src;
    }
    if a == 0 {
        return dst;
    }
    let inv = 255 - a;
    let dr = (dst >> 16) & 0xff;
    let dg = (dst >> 8) & 0xff;
    let db = dst & 0xff;
    let da = dst >> 24;
    let sr = (src >> 16) & 0xff;
    let sg = (src >> 8) & 0xff;
    let sb = src & 0xff;
    let r = (sr + (dr * inv + 127) / 255).min(255);
    let g = (sg + (dg * inv + 127) / 255).min(255);
    let b = (sb + (db * inv + 127) / 255).min(255);
    let out_a = (a + (da * inv + 127) / 255).min(255);
    (out_a << 24) | (r << 16) | (g << 8) | b
}

/// Blit a PreviewBitmap centered and aspect-fitted inside `dst` with:
/// - a row copy for opaque 1:1 content
/// - SWAR 16.16 fixed-point bilinear interpolation for scaling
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
    let mut draw_w = ((bmp.width as f32 * scale).round() as i32).max(1);
    let mut draw_h = ((bmp.height as f32 * scale).round() as i32).max(1);
    // The player rounds its buffer down to even pixel sizes. Centre the last
    // pixel of padding rather than bilinearly stretching an already fitted frame.
    if clip_left_logical.is_none()
        && clip_right_logical.is_none()
        && bmp.width % c.k == 0
        && bmp.height % c.k == 0
        && (0..=2).contains(&(draw_w * c.k - bmp.width))
        && (0..=2).contains(&(draw_h * c.k - bmp.height))
    {
        draw_w = bmp.width / c.k;
        draw_h = bmp.height / c.k;
    }
    let ox = dst.0 + (dst.2 - draw_w) / 2;
    let oy = dst.1 + (dst.3 - draw_h) / 2;

    let k = c.k;
    let stride = c.stride();
    let clip = c.clip_px();
    let px0 = ox * k;
    let py0 = oy * k;
    let pw = draw_w * k;
    let ph = draw_h * k;
    let rad = (radius_logical * k).min(pw / 2).min(ph / 2).max(0);

    let min_x = clip_left_logical
        .map(|v| v * k)
        .unwrap_or(0)
        .max(px0)
        .max(clip.0);
    let max_x = clip_right_logical
        .map(|v| v * k)
        .unwrap_or(stride)
        .min(px0 + pw)
        .min(clip.0 + clip.2);

    if max_x <= min_x {
        return Rect(ox, oy, draw_w, draw_h);
    }

    let bw = bmp.width as usize;
    let bh = bmp.height;
    let exact_1to1 = bmp.width == pw && bmp.height == ph;

    // 16.16 fixed-point step sizes (only used if not 1:1)
    let step_x: i64 = if pw > 1 {
        (((bmp.width - 1) as i64) << 16) / (pw - 1) as i64
    } else {
        0
    };
    let step_y: i64 = if ph > 1 {
        (((bh - 1) as i64) << 16) / (ph - 1) as i64
    } else {
        0
    };
    let max_sx = (bmp.width - 1).max(0) as usize;
    let max_sy = (bh - 1).max(0) as usize;

    for y in py0.max(clip.1)..(py0 + ph).min(clip.1 + clip.3) {
        // Inner spans stay unfiltered. Integrate only the fractional edge
        // of each curved scanline, using the same mask on either side.
        let dy = rad - (y - py0).min(py0 + ph - 1 - y);
        let edge = if dy > 0 {
            rad as f32 - ((rad * rad) as f32 - (dy as f32 - 0.5).powi(2)).sqrt()
        } else {
            0.
        };
        let inset = edge.floor() as i32;
        let left = px0 + inset;
        let right = px0 + pw - inset;
        let rx_min = min_x.max(left);
        let rx_max = max_x.min(right);
        if rx_max <= rx_min {
            continue;
        }
        let row_dst = (y * stride) as usize;
        let a = row_dst + rx_min as usize;
        let b = row_dst + rx_max as usize - 1;
        let back = if dy > 0 { (c.p[a], c.p[b]) } else { (0, 0) };

        if exact_1to1 {
            let src_y = (y - py0) as usize;
            let src_x0 = (rx_min - px0) as usize;
            let len = (rx_max - rx_min) as usize;
            let src_slice = &bmp.pixels[src_y * bw + src_x0..src_y * bw + src_x0 + len];
            let dst_slice = &mut c.p[row_dst + rx_min as usize..row_dst + rx_max as usize];
            if bmp.opaque {
                dst_slice.copy_from_slice(src_slice);
            } else {
                for (d, &sp) in dst_slice.iter_mut().zip(src_slice.iter()) {
                    let a = sp >> 24;
                    if a == 255 {
                        *d = sp;
                    } else if a > 0 {
                        *d = blend_premul(*d, sp);
                    }
                }
            }
        } else {
            // Fast SWAR 16.16 fixed-point bilinear path (zero floats!)
            let fy = (y - py0) as i64 * step_y;
            let y0 = ((fy >> 16) as usize).min(max_sy);
            let y1 = (y0 + 1).min(max_sy);
            let wy = ((fy & 0xffff) >> 8) as u32;
            let row0 = y0 * bw;
            let row1 = y1 * bw;

            let mut fx = (rx_min - px0) as i64 * step_x;
            for x in rx_min..rx_max {
                let x0 = ((fx >> 16) as usize).min(max_sx);
                let x1 = (x0 + 1).min(max_sx);
                let wx = ((fx & 0xffff) >> 8) as u32;
                fx += step_x;

                let top = swar_lerp(bmp.pixels[row0 + x0], bmp.pixels[row0 + x1], wx);
                let bot = swar_lerp(bmp.pixels[row1 + x0], bmp.pixels[row1 + x1], wx);
                let sp = swar_lerp(top, bot, wy);
                let a = sp >> 24;
                if a == 255 {
                    c.p[row_dst + x as usize] = sp;
                } else if a > 0 {
                    c.p[row_dst + x as usize] = blend_premul(c.p[row_dst + x as usize], sp);
                }
            }
        }
        if dy > 0 {
            let coverage = ((1. - edge.fract()) * 256.).round() as u32;
            if rx_min == left {
                c.p[a] = mix(back.0, c.p[a], coverage);
            }
            if rx_max == right && (b != a || rx_min != left) {
                c.p[b] = mix(back.1, c.p[b], coverage);
            }
        }
    }
    Rect(ox, oy, draw_w, draw_h)
}

pub fn blit_icon_tinted(c: &mut Canvas, dst: Rect, icon: Option<&Icon>, color: u32) {
    let Some(symbol) = icon else { return };
    let bounds = dst.scale(c.k);
    let visible = bounds.intersect(c.clip_px());
    if visible.2 <= 0 || visible.3 <= 0 {
        return;
    }
    let size = (bounds.2 as u32, bounds.3 as u32);
    let mut masks = symbol.masks.borrow_mut();
    if masks[0].dimensions() != size {
        if masks[1].dimensions() != size {
            let Some(mask) = symbol.rasterize(size) else {
                return;
            };
            masks[1] = mask;
        }
        masks.swap(0, 1);
    }
    let mask = &masks[0];
    let stride = c.stride();
    for y in visible.1..visible.1 + visible.3 {
        let d = (y * stride + visible.0) as usize;
        let s = ((y - bounds.1) * bounds.2 + visible.0 - bounds.0) as usize;
        let row = &mut c.p[d..d + visible.2 as usize];
        for (pixel, &a) in row.iter_mut().zip(&mask.as_raw()[s..]) {
            if a > 0 {
                *pixel = mix(*pixel, color, a as u32 + (a as u32 >> 7));
            }
        }
    }
}

pub fn draw_logo(c: &mut Canvas, bar: Rect, pal: &Palette, icon: Option<&PreviewBitmap>) {
    const ICON: i32 = 36;
    const STYLE: i32 = 220;
    let name = c.width("CompressO", STYLE);
    let space = c.width(" ", STYLE);
    let suffix = c.width("Zero", STYLE);
    let mark = if icon.is_some() { ICON + 8 } else { 0 };
    let width = mark + name + space + suffix;
    let x = bar.0 + (bar.2 - width) / 2;
    if let Some(bmp) = icon {
        let r = Rect(x, bar.1 + (bar.3 - ICON) / 2, ICON, ICON);
        blit_fit_rounded(c, r, bmp, 0, None, None);
    }
    c.left(
        Rect(x + mark, bar.1, name, bar.3),
        "CompressO",
        STYLE,
        pal.text,
    );
    c.left(
        Rect(x + mark + name + space, bar.1, suffix, bar.3),
        "Zero",
        STYLE,
        pal.accent,
    );
}

pub fn chevron(c: &mut Canvas, cx: i32, cy: i32, up: bool, col: u32) {
    let offset = if up { -2 } else { 2 };
    c.line(cx - 4, cy - offset, cx, cy + offset, 1.5, col);
    c.line(cx, cy + offset, cx + 4, cy - offset, 1.5, col);
}

/// Only shade the ends that have scrollable content beyond the viewport.
pub fn scroll_edges(c: &mut Canvas, area: Rect, top: bool, bottom: bool, bg: u32) {
    let Rect(x, y, w, h) = area.scale(c.k).intersect(c.clip_px());
    let depth = (12 * c.k).min(h / 2);
    let stride = c.stride();
    for (visible, start, step) in [(top, y, 1), (bottom, y + h - 1, -1)] {
        if !visible {
            continue;
        }
        for i in 0..depth {
            let a = ((start + i * step) * stride + x) as usize;
            let alpha = 256 * (depth - i) * (depth - i) / (depth * depth);
            for px in &mut c.p[a..a + w as usize] {
                *px = mix(*px, bg, alpha as u32);
            }
        }
    }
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

/// The two arrows match the separate upper and lower hit areas.
pub fn stepper(c: &mut Canvas, r: Rect, color: u32) {
    let x = r.0 + r.2 - 13;
    let y = r.1 + r.3 / 2;
    for dir in [-1, 1] {
        c.line(x - 3, y + dir * 4, x, y + dir * 7, 1.4, color);
        c.line(x, y + dir * 7, x + 3, y + dir * 4, 1.4, color);
    }
}

pub fn progress_track(c: &mut Canvas, pal: &Palette, r: Rect, fraction: f32) {
    let width = (r.2 as f32 * fraction.clamp(0., 1.)).round() as i32;
    c.rounded(r, r.3 / 2, pal.track);
    c.rounded(Rect(r.0, r.1, width, r.3), r.3 / 2, pal.accent);
}

/// The same thumb is used for scrubbing and for the quality controls.
pub fn slider_thumb(c: &mut Canvas, pal: &Palette, x: i32, y: i32, radius: f32, hover: f32) {
    let r = radius + 1.5 * hover;
    circle_f(c, x as f32, y as f32, r + 1., pal.border_hover);
    circle_f(c, x as f32, y as f32, r, pal.modal_bg);
    circle_f(c, x as f32, y as f32, r - 3. + hover, pal.accent);
}

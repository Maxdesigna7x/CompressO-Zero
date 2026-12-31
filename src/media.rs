use image::{DynamicImage, GenericImageView, ImageDecoder, ImageReader, metadata::Orientation};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Video,
    Image,
    Audio,
}

impl MediaKind {
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "mp4" | "mkv" | "mov" | "webm" | "avi" | "m4v" | "ts" | "mts" | "m2ts" | "flv"
            | "wmv" => Some(Self::Video),
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "avif" | "bmp" | "tiff" | "tif" => {
                Some(Self::Image)
            }
            "mp3" | "wav" | "flac" | "ogg" | "opus" | "aac" | "m4a" | "aiff" | "wma" => {
                Some(Self::Audio)
            }
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Video => "Video",
            Self::Image => "Image",
            Self::Audio => "Audio",
        }
    }
}

/// Safely pass a filesystem path to FFmpeg/ffprobe even if it starts with `-` or contains `:` / `%`.
pub fn ffmpeg_safe_path(path: &Path) -> OsString {
    let s = path.as_os_str();
    if path.is_relative() {
        let lossy = s.to_string_lossy();
        if lossy.starts_with('-') || lossy.contains(':') {
            let mut prefixed = OsString::from("./");
            prefixed.push(s);
            return prefixed;
        }
    }
    s.to_os_string()
}

/// Open an image with EXIF orientation applied so portrait mobile photos are never sideways.
pub fn open_image_oriented(path: &Path) -> Option<DynamicImage> {
    let mut decoder = ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder).ok()?;
    img.apply_orientation(orientation);
    Some(img)
}

/// Composite RGBA onto pure white `(255, 255, 255)` for JPEG encoding.
pub fn flatten_on_white(img: &DynamicImage) -> image::RgbImage {
    if let Some(rgb) = img.as_rgb8() {
        return rgb.clone();
    }
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut out = Vec::with_capacity((w * h * 3) as usize);
    for px in rgba.pixels() {
        let [r, g, b, a] = px.0;
        if a == 255 {
            out.extend_from_slice(&[r, g, b]);
        } else if a == 0 {
            out.extend_from_slice(&[255, 255, 255]);
        } else {
            let af = a as u16;
            let inv = 255 - af;
            out.push(((r as u16 * af + 255 * inv + 127) / 255) as u8);
            out.push(((g as u16 * af + 255 * inv + 127) / 255) as u8);
            out.push(((b as u16 * af + 255 * inv + 127) / 255) as u8);
        }
    }
    image::RgbImage::from_raw(w, h, out).expect("flattened RGB dimensions")
}

/// Zero-copy cloneable preview bitmap (`Arc<[u32]>` drops frame cloning from 12.4 MB to 8 bytes!).
#[derive(Clone)]
pub struct PreviewBitmap {
    pub width: i32,
    pub height: i32,
    /// Premultiplied ARGB8888 pixels matching zero-engine's Canvas format.
    pub pixels: Arc<[u32]>,
    /// True only when EVERY pixel has alpha == 255 (prevents Wayland transparency holes!).
    pub opaque: bool,
}

impl PreviewBitmap {
    pub fn from_dynamic_image(img: &DynamicImage, max_w: u32, max_h: u32) -> Self {
        let (w, h) = img.dimensions();
        let resized = if w > max_w || h > max_h {
            img.thumbnail(max_w, max_h)
        } else {
            img.clone()
        };
        let rgba = resized.to_rgba8();
        let (rw, rh) = rgba.dimensions();
        let mut pixels = Vec::with_capacity((rw * rh) as usize);
        let mut opaque = true;
        for px in rgba.pixels() {
            let [r, g, b, a] = px.0;
            if a == 255 {
                pixels.push(0xff000000 | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32));
            } else {
                opaque = false;
                let af = a as u32;
                let pr = (r as u32 * af + 127) / 255;
                let pg = (g as u32 * af + 127) / 255;
                let pb = (b as u32 * af + 127) / 255;
                pixels.push((af << 24) | (pr << 16) | (pg << 8) | pb);
            }
        }
        Self {
            width: rw as i32,
            height: rh as i32,
            pixels: Arc::from(pixels),
            opaque,
        }
    }

    pub fn from_opaque_vec(width: i32, height: i32, pixels: Vec<u32>) -> Self {
        Self {
            width,
            height,
            pixels: Arc::from(pixels),
            opaque: true,
        }
    }
}

#[derive(Clone, Debug)]
pub enum ItemStatus {
    Idle,
    Compressing {
        progress: f32,
        speed: String,
    },
    Done {
        output_path: PathBuf,
        output_size: u64,
        saved_path: Option<PathBuf>,
    },
    Error(String),
}

#[derive(Clone)]
pub struct MediaItem {
    pub clips: Vec<(f64, f64)>,
    pub waveform: Option<Vec<u8>>,
    pub id: u64,
    pub path: PathBuf,
    pub name: String,
    pub kind: MediaKind,
    pub original_size: u64,
    pub width: u32,
    pub height: u32,
    pub display_width: u32,
    pub display_height: u32,
    pub duration_secs: f64,
    pub fps: f64,
    pub codec: String,
    pub extension: String,
    pub bitrate: u64,
    pub audio_codec: String,
    pub audio_bitrate: u64,
    pub is_animated: bool,
    pub preview: Option<PreviewBitmap>,
    pub thumb: Option<PreviewBitmap>,
    pub compressed_preview: Option<PreviewBitmap>,
    pub status: ItemStatus,
}

impl MediaItem {
    pub fn info_summary(&self) -> String {
        let mut parts = Vec::new();
        if self.width > 0 && self.height > 0 {
            parts.push(format!("{}×{}", self.width, self.height));
        }
        if !self.codec.is_empty() {
            parts.push(self.codec.to_uppercase());
        }
        if self.fps > 0.1 {
            parts.push(format!("{:.0} fps", self.fps));
        }
        if self.duration_secs > 0.05 {
            parts.push(format_duration(self.duration_secs));
        }
        parts.push(format_bytes(self.original_size));
        parts.join("  ·  ")
    }
}

#[derive(Clone, Debug, Default)]
pub struct HwEncoders {
    pub h264_nvenc: bool,
    pub hevc_nvenc: bool,
    pub av1_nvenc: bool,
    pub h264_vaapi: bool,
    pub hevc_vaapi: bool,
    pub av1_vaapi: bool,
    pub h264_qsv: bool,
    pub hevc_qsv: bool,
    pub vaapi_device: Option<String>,
}

fn find_vaapi_devices() -> Vec<String> {
    (128..136)
        .map(|n| format!("/dev/dri/renderD{n}"))
        .filter(|dev| Path::new(dev).exists())
        .collect()
}

fn probe_encoder_real(args: &[&str]) -> bool {
    Command::new("ffmpeg")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

impl HwEncoders {
    /// Actually probe each GPU encoder with a 1-frame encode to `-f null -` in parallel threads!
    /// Never assumes NVIDIA/VAAPI works merely because FFmpeg was compiled with the flag.
    pub fn detect() -> Self {
        let Ok(out) = Command::new("ffmpeg")
            .args(["-hide_banner", "-encoders"])
            .output()
        else {
            return Self::default();
        };
        let text = String::from_utf8_lossy(&out.stdout);
        let vaapi_devs = find_vaapi_devices();

        let has_nv_h264 = text.contains("h264_nvenc");
        let has_nv_hevc = text.contains("hevc_nvenc");
        let has_nv_av1 = text.contains("av1_nvenc");
        let has_va_h264 = text.contains("h264_vaapi") && !vaapi_devs.is_empty();
        let has_va_hevc = text.contains("hevc_vaapi") && !vaapi_devs.is_empty();
        let has_va_av1 = text.contains("av1_vaapi") && !vaapi_devs.is_empty();
        let has_qsv_h264 = text.contains("h264_qsv");
        let has_qsv_hevc = text.contains("hevc_qsv");

        let mut res = Self::default();

        std::thread::scope(|s| {
            let t_nv264 = has_nv_h264.then(|| {
                s.spawn(|| {
                    probe_encoder_real(&[
                        "-hide_banner",
                        "-loglevel",
                        "error",
                        "-f",
                        "lavfi",
                        "-i",
                        "color=c=black:s=256x256:d=0.04",
                        "-frames:v",
                        "1",
                        "-c:v",
                        "h264_nvenc",
                        "-f",
                        "null",
                        "-",
                    ])
                })
            });
            let t_nv265 = has_nv_hevc.then(|| {
                s.spawn(|| {
                    probe_encoder_real(&[
                        "-hide_banner",
                        "-loglevel",
                        "error",
                        "-f",
                        "lavfi",
                        "-i",
                        "color=c=black:s=256x256:d=0.04",
                        "-frames:v",
                        "1",
                        "-c:v",
                        "hevc_nvenc",
                        "-f",
                        "null",
                        "-",
                    ])
                })
            });
            let t_nvav1 = has_nv_av1.then(|| {
                s.spawn(|| {
                    probe_encoder_real(&[
                        "-hide_banner",
                        "-loglevel",
                        "error",
                        "-f",
                        "lavfi",
                        "-i",
                        "color=c=black:s=256x256:d=0.04",
                        "-frames:v",
                        "1",
                        "-c:v",
                        "av1_nvenc",
                        "-f",
                        "null",
                        "-",
                    ])
                })
            });
            // Probe all existing /dev/dri/renderD* nodes so dual-GPU laptops find the VAAPI-capable iGPU.
            let t_vaapi = (has_va_h264 || has_va_hevc || has_va_av1).then(|| {
                let devs = vaapi_devs.clone();
                s.spawn(move || {
                    for dev in devs {
                        let ok264 = has_va_h264
                            && probe_encoder_real(&[
                                "-hide_banner",
                                "-loglevel",
                                "error",
                                "-vaapi_device",
                                &dev,
                                "-f",
                                "lavfi",
                                "-i",
                                "color=c=black:s=256x256:d=0.04",
                                "-frames:v",
                                "1",
                                "-vf",
                                "format=nv12,hwupload",
                                "-c:v",
                                "h264_vaapi",
                                "-f",
                                "null",
                                "-",
                            ]);
                        let ok265 = has_va_hevc
                            && probe_encoder_real(&[
                                "-hide_banner",
                                "-loglevel",
                                "error",
                                "-vaapi_device",
                                &dev,
                                "-f",
                                "lavfi",
                                "-i",
                                "color=c=black:s=256x256:d=0.04",
                                "-frames:v",
                                "1",
                                "-vf",
                                "format=nv12,hwupload",
                                "-c:v",
                                "hevc_vaapi",
                                "-f",
                                "null",
                                "-",
                            ]);
                        let okav1 = has_va_av1
                            && probe_encoder_real(&[
                                "-hide_banner",
                                "-loglevel",
                                "error",
                                "-vaapi_device",
                                &dev,
                                "-f",
                                "lavfi",
                                "-i",
                                "color=c=black:s=256x256:d=0.04",
                                "-frames:v",
                                "1",
                                "-vf",
                                "format=nv12,hwupload",
                                "-c:v",
                                "av1_vaapi",
                                "-f",
                                "null",
                                "-",
                            ]);
                        if ok264 || ok265 || okav1 {
                            return (Some(dev), ok264, ok265, okav1);
                        }
                    }
                    (None, false, false, false)
                })
            });
            let t_qsv264 = has_qsv_h264.then(|| {
                s.spawn(|| {
                    probe_encoder_real(&[
                        "-hide_banner",
                        "-loglevel",
                        "error",
                        "-f",
                        "lavfi",
                        "-i",
                        "color=c=black:s=256x256:d=0.04",
                        "-frames:v",
                        "1",
                        "-c:v",
                        "h264_qsv",
                        "-f",
                        "null",
                        "-",
                    ])
                })
            });
            let t_qsv265 = has_qsv_hevc.then(|| {
                s.spawn(|| {
                    probe_encoder_real(&[
                        "-hide_banner",
                        "-loglevel",
                        "error",
                        "-f",
                        "lavfi",
                        "-i",
                        "color=c=black:s=256x256:d=0.04",
                        "-frames:v",
                        "1",
                        "-c:v",
                        "hevc_qsv",
                        "-f",
                        "null",
                        "-",
                    ])
                })
            });

            res.h264_nvenc = t_nv264.and_then(|h| h.join().ok()).unwrap_or(false);
            res.hevc_nvenc = t_nv265.and_then(|h| h.join().ok()).unwrap_or(false);
            res.av1_nvenc = t_nvav1.and_then(|h| h.join().ok()).unwrap_or(false);
            if let Some((dev, ok264, ok265, okav1)) = t_vaapi.and_then(|h| h.join().ok()) {
                res.vaapi_device = dev;
                res.h264_vaapi = ok264;
                res.hevc_vaapi = ok265;
                res.av1_vaapi = okav1;
            }
            res.h264_qsv = t_qsv264.and_then(|h| h.join().ok()).unwrap_or(false);
            res.hevc_qsv = t_qsv265.and_then(|h| h.join().ok()).unwrap_or(false);
        });
        res
    }

    pub fn any(&self) -> bool {
        self.h264_nvenc
            || self.hevc_nvenc
            || self.av1_nvenc
            || self.h264_vaapi
            || self.hevc_vaapi
            || self.av1_vaapi
            || self.h264_qsv
            || self.hevc_qsv
    }

    pub fn summary(&self) -> &'static str {
        if self.h264_nvenc || self.hevc_nvenc || self.av1_nvenc {
            "GPU NVENC Ready"
        } else if self.h264_vaapi || self.hevc_vaapi || self.av1_vaapi {
            "GPU VAAPI Ready"
        } else if self.h264_qsv || self.hevc_qsv {
            "GPU QSV Ready"
        } else {
            "CPU Optimized"
        }
    }
}

/// Recursively collect supported media files from mixed file/folder lists.
pub fn collect_media_paths(inputs: Vec<PathBuf>) -> Vec<PathBuf> {
    fn walk(p: &Path, out: &mut Vec<PathBuf>, depth: usize) {
        if depth == 0 {
            return;
        }
        if p.is_file() {
            if MediaKind::from_path(p).is_some() {
                out.push(p.to_path_buf());
            }
        } else if p.is_dir()
            && let Ok(entries) = std::fs::read_dir(p)
        {
            let mut sub: Vec<PathBuf> = entries
                .flatten()
                .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
                .map(|e| e.path())
                .collect();
            sub.sort();
            for child in sub {
                walk(&child, out, depth - 1);
            }
        }
    }
    let mut out = Vec::new();
    for p in inputs {
        walk(&p, &mut out, 8);
    }
    out
}

fn parse_fraction(s: &str) -> Option<f64> {
    let (num, den) = s.split_once('/')?;
    let n: f64 = num.parse().ok()?;
    let d: f64 = den.parse().ok()?;
    if d > 0.0 && n > 0.0 {
        let v = n / d;
        if v.is_finite() && v <= 1000.0 {
            return Some(v);
        }
    }
    None
}

fn detect_animated_image(path: &Path, ext: &str) -> bool {
    if ext == "gif" {
        if let Ok(file) = std::fs::File::open(path)
            && let Ok(dec) = image::codecs::gif::GifDecoder::new(std::io::BufReader::new(file))
        {
            use image::AnimationDecoder;
            let mut frames = dec.into_frames();
            return frames.next().is_some() && frames.next().is_some();
        }
    } else if ext == "webp"
        && let Ok(file) = std::fs::File::open(path)
        && let Ok(dec) = image::codecs::webp::WebPDecoder::new(std::io::BufReader::new(file))
    {
        return dec.has_animation();
    }
    false
}

pub fn probe_media(id: u64, path: PathBuf) -> Option<MediaItem> {
    let kind = MediaKind::from_path(&path)?;
    let meta = std::fs::metadata(&path).ok()?;
    let original_size = meta.len();
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let mut item = MediaItem {
        clips: Vec::new(),
        waveform: None,
        id,
        path: path.clone(),
        name,
        kind,
        original_size,
        width: 0,
        height: 0,
        display_width: 0,
        display_height: 0,
        duration_secs: 0.0,
        fps: 0.0,
        codec: String::new(),
        extension: ext.clone(),
        bitrate: 0,
        audio_codec: String::new(),
        audio_bitrate: 0,
        is_animated: false,
        preview: None,
        thumb: None,
        compressed_preview: None,
        status: ItemStatus::Idle,
    };

    match kind {
        MediaKind::Image => {
            item.is_animated = detect_animated_image(&path, &ext);
            if let Some(img) = open_image_oriented(&path) {
                let (w, h) = img.dimensions();
                item.width = w;
                item.height = h;
                item.display_width = w;
                item.display_height = h;
                item.codec = item.extension.clone();
                item.thumb = Some(PreviewBitmap::from_dynamic_image(&img, 96, 96));
                item.preview = Some(PreviewBitmap::from_dynamic_image(&img, 1440, 1080));
            } else {
                probe_with_ffprobe(&mut item);
                if let Some(bmp) = extract_video_thumbnail(&path) {
                    item.preview = Some(bmp);
                }
            }
        }
        MediaKind::Video => {
            probe_with_ffprobe(&mut item);
            item.preview = extract_video_thumbnail(&path);
            // NEVER overwrite 4K display_width/display_height with the 1440x810 thumbnail size!
            // Only fall back to thumbnail dimensions if ffprobe failed to report them.
            if (item.display_width == 0 || item.display_height == 0)
                && let Some(bmp) = &item.preview
                && bmp.width > 0
                && bmp.height > 0
            {
                item.display_width = bmp.width as u32;
                item.display_height = bmp.height as u32;
            }
        }
        MediaKind::Audio => {
            probe_with_ffprobe(&mut item);
        }
    }
    Some(item)
}

fn probe_with_ffprobe(item: &mut MediaItem) {
    let Ok(out) = Command::new("ffprobe")
        .args([
            "-v",
            "quiet",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(ffmpeg_safe_path(&item.path))
        .output()
    else {
        return;
    };
    let Ok(val) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else {
        return;
    };
    if let Some(dur) = val
        .pointer("/format/duration")
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<f64>().ok())
        && dur.is_finite()
    {
        item.duration_secs = dur;
    }
    if let Some(br) = val
        .pointer("/format/bit_rate")
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<u64>().ok())
    {
        item.bitrate = br;
    }
    let mut got_primary_video = false;
    if let Some(streams) = val.get("streams").and_then(|s| s.as_array()) {
        for s in streams {
            let stype = s.get("codec_type").and_then(|v| v.as_str()).unwrap_or("");
            // Skip embedded cover art streams (`attached_pic == 1`)!
            if s.pointer("/disposition/attached_pic")
                .and_then(|v| v.as_i64())
                == Some(1)
            {
                continue;
            }
            if stype == "audio" && item.audio_codec.is_empty() {
                if let Some(c) = s.get("codec_name").and_then(|v| v.as_str()) {
                    item.audio_codec = c.to_string();
                }
                if let Some(abr) = s
                    .get("bit_rate")
                    .and_then(|v| v.as_str())
                    .and_then(|b| b.parse::<u64>().ok())
                {
                    item.audio_bitrate = abr;
                }
            }
            if ((item.kind == MediaKind::Video || item.kind == MediaKind::Image)
                && stype == "video"
                && !got_primary_video)
                || (item.kind == MediaKind::Audio && stype == "audio" && item.codec.is_empty())
            {
                if stype == "video" {
                    got_primary_video = true;
                }
                if let Some(w) = s.get("width").and_then(|v| v.as_u64()) {
                    item.width = w as u32;
                }
                if let Some(h) = s.get("height").and_then(|v| v.as_u64()) {
                    item.height = h as u32;
                }
                let mut dw = item.width as f64;
                let mut dh = item.height as f64;
                let mut got_dar = false;
                if let Some(dar) = s.get("display_aspect_ratio").and_then(|v| v.as_str())
                    && let Some((a, b)) = dar.split_once(':')
                    && let (Ok(n), Ok(d)) = (a.parse::<f64>(), b.parse::<f64>())
                    && n > 0.0
                    && d > 0.0
                {
                    dw = dh * (n / d);
                    got_dar = true;
                }
                if !got_dar
                    && let Some(sar) = s.get("sample_aspect_ratio").and_then(|v| v.as_str())
                    && let Some((a, b)) = sar.split_once(':')
                    && let (Ok(n), Ok(d)) = (a.parse::<f64>(), b.parse::<f64>())
                    && n > 0.0
                    && d > 0.0
                {
                    dw = (item.width as f64) * n / d;
                }
                let mut rot = s
                    .pointer("/tags/rotate")
                    .and_then(|v| v.as_str())
                    .and_then(|r| r.parse::<i32>().ok())
                    .unwrap_or(0);
                if rot == 0
                    && let Some(sd) = s.get("side_data_list").and_then(|v| v.as_array())
                {
                    for entry in sd {
                        if let Some(r) = entry.get("rotation").and_then(|v| v.as_i64()) {
                            rot = r as i32;
                            break;
                        }
                    }
                }
                if rot.abs() % 180 == 90 {
                    std::mem::swap(&mut dw, &mut dh);
                }
                if dw > 0.0 && dh > 0.0 {
                    item.display_width = dw.round().max(1.0) as u32;
                    item.display_height = dh.round().max(1.0) as u32;
                }
                if let Some(c) = s.get("codec_name").and_then(|v| v.as_str()) {
                    item.codec = c.to_string();
                }
                // Prefer avg_frame_rate over r_frame_rate (fixes 90,000 fps VFR/WebM bug!).
                let fps = s
                    .get("avg_frame_rate")
                    .and_then(|v| v.as_str())
                    .and_then(parse_fraction)
                    .or_else(|| {
                        s.get("r_frame_rate")
                            .and_then(|v| v.as_str())
                            .and_then(parse_fraction)
                    });
                if let Some(f) = fps {
                    item.fps = f;
                }
            }
        }
    }
}

/// Parse an uncompressed binary PPM (`P6`) frame straight into a `PreviewBitmap` (~10x faster than PNG!).
fn parse_ppm_p6(data: &[u8]) -> Option<PreviewBitmap> {
    if !data.starts_with(b"P6") {
        return None;
    }
    let mut i = 2usize;
    let mut nums = [0usize; 3];
    let mut count = 0usize;
    while count < 3 && i < data.len() {
        while i < data.len() && data[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < data.len() && data[i] == b'#' {
            while i < data.len() && data[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        let start = i;
        while i < data.len() && data[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return None;
        }
        nums[count] = std::str::from_utf8(&data[start..i]).ok()?.parse().ok()?;
        count += 1;
    }
    if count != 3 || nums[2] != 255 || i >= data.len() {
        return None;
    }
    // Single whitespace byte separates maxval from raw RGB bytes.
    i += 1;
    let (w, h) = (nums[0], nums[1]);
    let expected = w.checked_mul(h)?.checked_mul(3)?;
    let raw = data.get(i..i + expected)?;
    let mut pixels = Vec::with_capacity(w * h);
    for px in raw.as_chunks::<3>().0 {
        pixels.push(0xff000000 | ((px[0] as u32) << 16) | ((px[1] as u32) << 8) | (px[2] as u32));
    }
    Some(PreviewBitmap::from_opaque_vec(w as i32, h as i32, pixels))
}

pub fn extract_video_thumbnail(path: &Path) -> Option<PreviewBitmap> {
    extract_video_frame_at(path, 0.5).or_else(|| extract_video_frame_at(path, 0.0))
}

pub fn extract_video_frame_at(path: &Path, secs: f64) -> Option<PreviewBitmap> {
    let vf = "scale=trunc(iw*sar/2)*2:ih:flags=lanczos,setsar=1,scale='min(1440,iw)':'min(1080,ih)':force_original_aspect_ratio=decrease:flags=lanczos";
    let target = secs.max(0.0);
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error"]);
    let safe_path = ffmpeg_safe_path(path);
    if target > 2.0 {
        let fast = format!("{:.3}", target - 1.5);
        cmd.args(["-ss", &fast, "-i"])
            .arg(&safe_path)
            .args(["-ss", "1.500"]);
    } else {
        let exact = format!("{:.3}", target);
        cmd.arg("-i").arg(&safe_path).args(["-ss", &exact]);
    }
    // Use raw uncompressed PPM (`-vcodec ppm`) to eliminate PNG encode+decode CPU cost!
    let out = cmd
        .args([
            "-frames:v",
            "1",
            "-vf",
            vf,
            "-f",
            "image2pipe",
            "-vcodec",
            "ppm",
            "-",
        ])
        .output()
        .ok()?;
    if !out.status.success() || out.stdout.is_empty() {
        return None;
    }
    parse_ppm_p6(&out.stdout)
}

pub fn load_preview_image(path: &Path) -> Option<PreviewBitmap> {
    if let Some(img) = open_image_oriented(path) {
        return Some(PreviewBitmap::from_dynamic_image(&img, 1440, 1080));
    }
    extract_video_thumbnail(path)
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub fn format_duration(secs: f64) -> String {
    let total_cs = (secs.max(0.0) * 100.0).round() as u64;
    let cs = total_cs % 100;
    let total = total_cs / 100;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}.{cs:02}")
    }
}

pub fn parse_drop_uris(uris: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for line in uris.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Ok(url) = url::Url::parse(trimmed)
            && let Ok(p) = url.to_file_path()
        {
            out.push(p);
            continue;
        }
        let p = PathBuf::from(trimmed);
        if p.exists() {
            out.push(p);
        }
    }
    out
}

use image::GenericImageView;
use std::path::{Path, PathBuf};
use std::process::Command;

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

#[derive(Clone)]
pub struct PreviewBitmap {
    pub width: i32,
    pub height: i32,
    /// Premultiplied ARGB8888 pixels matching zero-engine's Canvas format.
    pub pixels: Vec<u32>,
}

impl PreviewBitmap {
    pub fn from_dynamic_image(img: &image::DynamicImage, max_w: u32, max_h: u32) -> Self {
        let (w, h) = img.dimensions();
        let resized = if w > max_w || h > max_h {
            img.thumbnail(max_w, max_h)
        } else {
            img.clone()
        };
        let rgba = resized.to_rgba8();
        let (rw, rh) = rgba.dimensions();
        let mut pixels = Vec::with_capacity((rw * rh) as usize);
        for px in rgba.pixels() {
            let [r, g, b, a] = px.0;
            let af = a as u32;
            let pr = (r as u32 * af) / 255;
            let pg = (g as u32 * af) / 255;
            let pb = (b as u32 * af) / 255;
            pixels.push((af << 24) | (pr << 16) | (pg << 8) | pb);
        }
        Self {
            width: rw as i32,
            height: rh as i32,
            pixels,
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
    pub preview: Option<PreviewBitmap>,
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
}

impl HwEncoders {
    pub fn detect() -> Self {
        let Ok(out) = Command::new("ffmpeg")
            .args(["-hide_banner", "-encoders"])
            .output()
        else {
            return Self::default();
        };
        let text = String::from_utf8_lossy(&out.stdout);
        Self {
            h264_nvenc: text.contains("h264_nvenc"),
            hevc_nvenc: text.contains("hevc_nvenc"),
            av1_nvenc: text.contains("av1_nvenc"),
            h264_vaapi: text.contains("h264_vaapi"),
            hevc_vaapi: text.contains("hevc_vaapi"),
        }
    }

    pub fn any(&self) -> bool {
        self.h264_nvenc || self.hevc_nvenc || self.av1_nvenc || self.h264_vaapi || self.hevc_vaapi
    }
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
        extension: ext,
        bitrate: 0,
        audio_codec: String::new(),
        preview: None,
        compressed_preview: None,
        status: ItemStatus::Idle,
    };

    match kind {
        MediaKind::Image => {
            if let Ok(img) = image::open(&path) {
                let (w, h) = img.dimensions();
                item.width = w;
                item.height = h;
                item.display_width = w;
                item.display_height = h;
                item.codec = item.extension.clone();
                item.preview = Some(PreviewBitmap::from_dynamic_image(&img, 1440, 1080));
            } else {
                probe_with_ffprobe(&mut item);
            }
        }
        MediaKind::Video => {
            probe_with_ffprobe(&mut item);
            item.preview = extract_video_thumbnail(&path);
            // Ground-truth display aspect ratio from ffmpeg's auto-rotated + SAR-corrected frame!
            if let Some(bmp) = &item.preview {
                if bmp.width > 0 && bmp.height > 0 {
                    item.display_width = bmp.width as u32;
                    item.display_height = bmp.height as u32;
                }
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
        .arg(&item.path)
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
    if let Some(streams) = val.get("streams").and_then(|s| s.as_array()) {
        for s in streams {
            let stype = s.get("codec_type").and_then(|v| v.as_str()).unwrap_or("");
            if stype == "audio" && item.audio_codec.is_empty() {
                if let Some(c) = s.get("codec_name").and_then(|v| v.as_str()) {
                    item.audio_codec = c.to_string();
                }
            }
            if ((item.kind == MediaKind::Video || item.kind == MediaKind::Image) && stype == "video")
                || (item.kind == MediaKind::Audio && stype == "audio")
            {
                if let Some(w) = s.get("width").and_then(|v| v.as_u64()) {
                    item.width = w as u32;
                }
                if let Some(h) = s.get("height").and_then(|v| v.as_u64()) {
                    item.height = h as u32;
                }
                // Compute true square-pixel display dimensions from DAR, SAR, and rotation metadata
                let mut dw = item.width as f64;
                let mut dh = item.height as f64;
                let mut got_dar = false;
                if let Some(dar) = s.get("display_aspect_ratio").and_then(|v| v.as_str()) {
                    if let Some((a, b)) = dar.split_once(':') {
                        if let (Ok(n), Ok(d)) = (a.parse::<f64>(), b.parse::<f64>()) {
                            if n > 0.0 && d > 0.0 {
                                dw = dh * (n / d);
                                got_dar = true;
                            }
                        }
                    }
                }
                if !got_dar {
                    if let Some(sar) = s.get("sample_aspect_ratio").and_then(|v| v.as_str()) {
                        if let Some((a, b)) = sar.split_once(':') {
                            if let (Ok(n), Ok(d)) = (a.parse::<f64>(), b.parse::<f64>()) {
                                if n > 0.0 && d > 0.0 {
                                    dw = (item.width as f64) * n / d;
                                }
                            }
                        }
                    }
                }
                // Check rotation in tags or side_data_list
                let mut rot = s
                    .pointer("/tags/rotate")
                    .and_then(|v| v.as_str())
                    .and_then(|r| r.parse::<i32>().ok())
                    .unwrap_or(0);
                if rot == 0 {
                    if let Some(sd) = s.get("side_data_list").and_then(|v| v.as_array()) {
                        for entry in sd {
                            if let Some(r) = entry.get("rotation").and_then(|v| v.as_i64()) {
                                rot = r as i32;
                                break;
                            }
                        }
                    }
                }
                if rot.abs() % 180 == 90 {
                    std::mem::swap(&mut dw, &mut dh);
                }
                item.display_width = dw.round().max(1.0) as u32;
                item.display_height = dh.round().max(1.0) as u32;
                if let Some(c) = s.get("codec_name").and_then(|v| v.as_str()) {
                    item.codec = c.to_string();
                }
                if let Some(rate) = s.get("r_frame_rate").and_then(|v| v.as_str()) {
                    if let Some((num, den)) = rate.split_once('/') {
                        if let (Ok(n), Ok(d)) = (num.parse::<f64>(), den.parse::<f64>()) {
                            if d > 0.0 {
                                item.fps = n / d;
                            }
                        }
                    }
                }
            }
        }
    }
}

pub fn extract_video_thumbnail(path: &Path) -> Option<PreviewBitmap> {
    extract_video_frame_at(path, 0.5).or_else(|| extract_video_frame_at(path, 0.0))
}

pub fn extract_video_frame_at(path: &Path, secs: f64) -> Option<PreviewBitmap> {
    // High-resolution SAR-corrected square-pixel extraction with hybrid frame-accurate seek!
    let vf = "scale=trunc(iw*sar/2)*2:ih:flags=lanczos,setsar=1,scale='min(1440,iw)':'min(1080,ih)':force_original_aspect_ratio=decrease:flags=lanczos";
    let target = secs.max(0.0);
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error"]);
    if target > 2.0 {
        let fast = format!("{:.3}", target - 1.5);
        cmd.args(["-ss", &fast, "-i"]).arg(path).args(["-ss", "1.500"]);
    } else {
        let exact = format!("{:.3}", target);
        cmd.arg("-i").arg(path).args(["-ss", &exact]);
    }
    let out = cmd
        .args([
            "-frames:v",
            "1",
            "-vf",
            vf,
            "-f",
            "image2pipe",
            "-vcodec",
            "png",
            "-",
        ])
        .output()
        .ok()?;
    if !out.status.success() || out.stdout.is_empty() {
        return None;
    }
    let img = image::load_from_memory(&out.stdout).ok()?;
    Some(PreviewBitmap::from_dynamic_image(&img, 1440, 1080))
}

pub fn load_preview_image(path: &Path) -> Option<PreviewBitmap> {
    if let Ok(img) = image::open(path) {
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
        if let Ok(url) = url::Url::parse(trimmed) {
            if let Ok(p) = url.to_file_path() {
                out.push(p);
                continue;
            }
        }
        let p = PathBuf::from(trimmed);
        if p.exists() {
            out.push(p);
        }
    }
    out
}

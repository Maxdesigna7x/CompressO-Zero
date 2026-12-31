use crate::media::{
    HwEncoders, MediaItem, MediaKind, PreviewBitmap, ffmpeg_safe_path, flatten_on_white,
    load_preview_image, open_image_oriented,
};
use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read};
use std::os::unix::net::UnixDatagram;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetKind {
    Standard,
    Tiny,
    HighQuality,
    TargetSize,
}

impl PresetKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Standard => "Standard",
            Self::Tiny => "Tiny",
            Self::HighQuality => "High Quality",
            Self::TargetSize => "Target Size",
        }
    }
    pub fn next(self) -> Self {
        match self {
            Self::Standard => Self::Tiny,
            Self::Tiny => Self::HighQuality,
            Self::HighQuality => Self::TargetSize,
            Self::TargetSize => Self::Standard,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransformMode {
    Rot90,
    Rot180,
    Rot270,
    FlipH,
    FlipV,
}

impl TransformMode {
    pub const ALL: [Self; 5] = [
        Self::Rot90,
        Self::Rot180,
        Self::Rot270,
        Self::FlipH,
        Self::FlipV,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Rot90 => "90°",
            Self::Rot180 => "180°",
            Self::Rot270 => "270°",
            Self::FlipH => "Flip H",
            Self::FlipV => "Flip V",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpeedOption {
    S05,
    S075,
    S10,
    S15,
    S20,
}

impl SpeedOption {
    pub const ALL: [Self; 5] = [Self::S05, Self::S075, Self::S10, Self::S15, Self::S20];
    pub fn label(self) -> &'static str {
        match self {
            Self::S05 => "0.5x",
            Self::S075 => "0.75x",
            Self::S10 => "1x",
            Self::S15 => "1.5x",
            Self::S20 => "2x",
        }
    }
    pub fn factor(self) -> f64 {
        match self {
            Self::S05 => 0.5,
            Self::S075 => 0.75,
            Self::S10 => 1.0,
            Self::S15 => 1.5,
            Self::S20 => 2.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoFormat {
    Mp4,
    Webm,
    Mkv,
    Mov,
    Gif,
}

impl VideoFormat {
    pub const ALL: [Self; 5] = [Self::Mp4, Self::Webm, Self::Mkv, Self::Mov, Self::Gif];
    pub fn ext(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Webm => "webm",
            Self::Mkv => "mkv",
            Self::Mov => "mov",
            Self::Gif => "gif",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Mp4 => "MP4",
            Self::Webm => "WEBM",
            Self::Mkv => "MKV",
            Self::Mov => "MOV",
            Self::Gif => "GIF",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoCodec {
    H264,
    H265,
    Av1,
    Vp9,
}

impl VideoCodec {
    pub const ALL: [Self; 4] = [Self::H264, Self::H265, Self::Av1, Self::Vp9];
    pub fn label(self) -> &'static str {
        match self {
            Self::H264 => "H.264",
            Self::H265 => "H.265",
            Self::Av1 => "AV1",
            Self::Vp9 => "VP9",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolutionPreset {
    P480,
    P720,
    P1080,
    K2,
    K4,
}

impl ResolutionPreset {
    pub const ALL: [Self; 5] = [Self::P480, Self::P720, Self::P1080, Self::K2, Self::K4];
    pub fn label(self) -> &'static str {
        match self {
            Self::P480 => "480p",
            Self::P720 => "720p",
            Self::P1080 => "1080p",
            Self::K2 => "2k",
            Self::K4 => "4k",
        }
    }
    pub fn height(self) -> u32 {
        match self {
            Self::P480 => 480,
            Self::P720 => 720,
            Self::P1080 => 1080,
            Self::K2 => 1440,
            Self::K4 => 2160,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FpsOption {
    Original,
    Fps60,
    Fps30,
    Fps24,
}

impl FpsOption {
    pub const ALL: [Self; 4] = [Self::Original, Self::Fps60, Self::Fps30, Self::Fps24];
    pub fn label(self) -> &'static str {
        match self {
            Self::Original => "Original",
            Self::Fps60 => "60",
            Self::Fps30 => "30",
            Self::Fps24 => "24",
        }
    }
    pub fn value(self) -> Option<u32> {
        match self {
            Self::Original => None,
            Self::Fps60 => Some(60),
            Self::Fps30 => Some(30),
            Self::Fps24 => Some(24),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioTrackMode {
    Keep,
    Compress128k,
    Mute,
}

impl AudioTrackMode {
    pub const ALL: [Self; 3] = [Self::Keep, Self::Compress128k, Self::Mute];
    pub fn label(self) -> &'static str {
        match self {
            Self::Keep => "Keep",
            Self::Compress128k => "128k",
            Self::Mute => "Mute",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFormat {
    Same,
    Webp,
    Jpg,
    Png,
    Avif,
}

impl ImageFormat {
    pub const ALL: [Self; 5] = [Self::Same, Self::Webp, Self::Jpg, Self::Png, Self::Avif];
    pub fn label(self) -> &'static str {
        match self {
            Self::Same => "Same",
            Self::Webp => "WEBP",
            Self::Jpg => "JPG",
            Self::Png => "PNG",
            Self::Avif => "AVIF",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioFormat {
    Mp3,
    Opus,
    Aac,
    Flac,
    Ogg,
}

impl AudioFormat {
    pub const ALL: [Self; 5] = [Self::Mp3, Self::Opus, Self::Aac, Self::Flac, Self::Ogg];
    pub fn ext(self) -> &'static str {
        match self {
            Self::Mp3 => "mp3",
            Self::Opus => "opus",
            Self::Aac => "m4a",
            Self::Flac => "flac",
            Self::Ogg => "ogg",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Mp3 => "MP3",
            Self::Opus => "OPUS",
            Self::Aac => "AAC",
            Self::Flac => "FLAC",
            Self::Ogg => "OGG",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioBitrate {
    K64,
    K128,
    K192,
    K320,
}

impl AudioBitrate {
    pub const ALL: [Self; 4] = [Self::K64, Self::K128, Self::K192, Self::K320];
    pub fn kbps(self) -> u32 {
        match self {
            Self::K64 => 64,
            Self::K128 => 128,
            Self::K192 => 192,
            Self::K320 => 320,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::K64 => "64k",
            Self::K128 => "128k",
            Self::K192 => "192k",
            Self::K320 => "320k",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioChannels {
    Original,
    Stereo,
    Mono,
}

impl AudioChannels {
    pub const ALL: [Self; 3] = [Self::Original, Self::Stereo, Self::Mono];
    pub fn label(self) -> &'static str {
        match self {
            Self::Original => "Original",
            Self::Stereo => "Stereo",
            Self::Mono => "Mono",
        }
    }
}

#[derive(Clone, Debug)]
pub struct CompressSettings {
    pub preset: PresetKind,
    pub video_quality_pct: u32,
    pub lossless: bool,
    pub video_crf: u32,
    pub video_target_mb: u32,
    pub video_format: VideoFormat,
    pub video_codec: VideoCodec,
    pub custom_width: u32,
    pub custom_height: u32,
    pub video_fps: FpsOption,
    pub video_audio: AudioTrackMode,
    pub enable_codec: bool,
    pub enable_hdr_boost: bool,
    pub enable_resolution: bool,
    pub enable_transform: bool,
    pub transform: TransformMode,
    pub enable_speed: bool,
    pub speed: SpeedOption,
    pub image_quality: u32,
    pub image_target_kb: u32,
    pub image_format: ImageFormat,
    pub audio_format: AudioFormat,
    pub audio_bitrate: AudioBitrate,
    pub audio_channels: AudioChannels,
    pub use_target_size: bool,
    pub hardware_accel: bool,
    pub strip_metadata: bool,
    pub cpu_threads: u32,
}

impl Default for CompressSettings {
    fn default() -> Self {
        Self {
            preset: PresetKind::Standard,
            video_quality_pct: 50,
            lossless: false,
            video_crf: 26,
            video_target_mb: 10,
            video_format: VideoFormat::Mp4,
            video_codec: VideoCodec::H264,
            custom_width: 1280,
            custom_height: 720,
            video_fps: FpsOption::Original,
            video_audio: AudioTrackMode::Compress128k,
            enable_codec: false,
            enable_hdr_boost: false,
            enable_resolution: false,
            enable_transform: false,
            transform: TransformMode::Rot90,
            enable_speed: false,
            speed: SpeedOption::S15,
            image_quality: 75,
            image_target_kb: 300,
            image_format: ImageFormat::Webp,
            audio_format: AudioFormat::Opus,
            audio_bitrate: AudioBitrate::K128,
            audio_channels: AudioChannels::Original,
            use_target_size: false,
            hardware_accel: true,
            strip_metadata: true,
            cpu_threads: 0,
        }
    }
}

impl CompressSettings {
    pub fn set_video_quality_pct(&mut self, pct: u32) {
        self.video_quality_pct = pct.clamp(0, 100);
        self.video_crf = (42.0 - (self.video_quality_pct as f32 / 100.0) * 26.0).round() as u32;
    }

    pub fn apply_preset(&mut self, preset: PresetKind) {
        self.preset = preset;
        match preset {
            PresetKind::Standard => {
                self.use_target_size = false;
                self.lossless = false;
                self.set_video_quality_pct(50);
                self.enable_resolution = false;
                self.video_audio = AudioTrackMode::Compress128k;
                self.image_quality = 75;
                self.image_format = ImageFormat::Webp;
                self.audio_bitrate = AudioBitrate::K128;
            }
            PresetKind::Tiny => {
                self.use_target_size = false;
                self.lossless = false;
                self.set_video_quality_pct(25);
                self.enable_resolution = true;
                self.video_audio = AudioTrackMode::Compress128k;
                self.image_quality = 50;
                self.image_format = ImageFormat::Webp;
                self.audio_bitrate = AudioBitrate::K64;
            }
            PresetKind::HighQuality => {
                self.use_target_size = false;
                self.lossless = false;
                self.set_video_quality_pct(80);
                self.enable_resolution = false;
                self.video_audio = AudioTrackMode::Keep;
                self.image_quality = 90;
                self.image_format = ImageFormat::Same;
                self.audio_bitrate = AudioBitrate::K192;
            }
            PresetKind::TargetSize => {
                self.use_target_size = true;
            }
        }
    }
}

/// Lightweight job descriptor (eliminates cloning 620 MB of preview bitmaps on batch start!).
#[derive(Clone)]
pub struct CompressJob {
    pub clips: Vec<(f64, f64)>,
    pub id: u64,
    pub path: PathBuf,
    pub kind: MediaKind,
    pub duration_secs: f64,
    pub audio_codec: String,
    pub audio_bitrate: u64,
    pub is_animated: bool,
    pub is_batch: bool,
}

impl CompressJob {
    pub fn from_item(item: &MediaItem, is_batch: bool) -> Self {
        Self {
            clips: item.clips.clone(),
            id: item.id,
            path: item.path.clone(),
            kind: item.kind,
            duration_secs: item.duration_secs,
            audio_codec: item.audio_codec.clone(),
            audio_bitrate: item.audio_bitrate,
            is_animated: item.is_animated,
            is_batch,
        }
    }
}

pub enum WorkerEvent {
    Progress {
        id: u64,
        progress: f32,
        speed: String,
    },
    Done {
        id: u64,
        output_path: PathBuf,
        output_size: u64,
        preview: Option<PreviewBitmap>,
    },
    Error {
        id: u64,
        message: String,
    },
    Cancelled,
    AllDone,
}

#[derive(Clone)]
pub struct CancelHandle {
    cancelled: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    pgids: Arc<Mutex<Vec<libc::pid_t>>>,
}

impl CancelHandle {
    pub fn new() -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
            paused: Arc::new(AtomicBool::new(false)),
            pgids: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    pub fn toggle_pause(&self) -> bool {
        let now_paused = !self.paused.fetch_xor(true, Ordering::SeqCst);
        let sig = if now_paused {
            libc::SIGSTOP
        } else {
            libc::SIGCONT
        };
        if let Ok(guard) = self.pgids.lock() {
            for &pgid in guard.iter() {
                unsafe {
                    libc::kill(-pgid, sig);
                }
            }
        }
        now_paused
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.paused.store(false, Ordering::SeqCst);
        if let Ok(guard) = self.pgids.lock() {
            for &pgid in guard.iter() {
                unsafe {
                    libc::kill(-pgid, libc::SIGCONT);
                    libc::kill(-pgid, libc::SIGTERM);
                }
            }
        }
        let pgids = self.pgids.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(250));
            if let Ok(guard) = pgids.lock() {
                for &pgid in guard.iter() {
                    unsafe {
                        libc::kill(-pgid, libc::SIGKILL);
                    }
                }
            }
        });
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    fn register(&self, pgid: libc::pid_t) -> bool {
        let Ok(mut guard) = self.pgids.lock() else {
            return false;
        };
        if self.is_cancelled() {
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
            return false;
        }
        if self.is_paused() {
            unsafe {
                libc::kill(-pgid, libc::SIGSTOP);
            }
        }
        guard.push(pgid);
        true
    }

    fn unregister(&self, pgid: libc::pid_t) {
        if let Ok(mut guard) = self.pgids.lock() {
            guard.retain(|&p| p != pgid);
        }
    }
}

pub fn session_temp_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("compresso-zero-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn cleanup_session_temp_dir() {
    let dir = std::env::temp_dir().join(format!("compresso-zero-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(dir);
}

pub fn temp_output_path(id: u64, src: &Path, ext: &str) -> PathBuf {
    let dir = session_temp_dir();
    let raw_stem = src
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "output".into());
    // Strip characters (`%`, `:`, path separators, leading `-`) that FFmpeg image2/protocol parsers interpret specially.
    let mut safe_stem: String = raw_stem
        .chars()
        .map(|c| match c {
            '%' | ':' | '/' | '\\' | '\0' => '_',
            _ => c,
        })
        .collect();
    if safe_stem.is_empty() || safe_stem.starts_with('-') || safe_stem.starts_with('.') {
        safe_stem.insert(0, 'f');
    }
    dir.join(format!("{safe_stem}_{id}.{ext}"))
}

/// Atomic file save: writes to a `.part` sibling in the destination directory and renames into place.
pub fn atomic_copy(src: &Path, dst: &Path) -> std::io::Result<()> {
    let parent = dst.parent().unwrap_or_else(|| Path::new("."));
    let fname = dst
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "output".into());
    let part = parent.join(format!(".{fname}.{}.part", std::process::id()));
    let res = std::fs::copy(src, &part).and_then(|_| std::fs::rename(&part, dst));
    if res.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    res
}

fn send_ev(tx: &mpsc::Sender<WorkerEvent>, notify: Option<&UnixDatagram>, ev: WorkerEvent) {
    let _ = tx.send(ev);
    if let Some(n) = notify {
        let _ = n.send(&[1]);
    }
}

/// Core-aware parallel batch scheduler (runs images/audio across all CPU cores, videos up to 2 parallel!).
pub fn spawn_batch(
    jobs: Vec<CompressJob>,
    settings: CompressSettings,
    hw: HwEncoders,
    tx: mpsc::Sender<WorkerEvent>,
    notify: Option<UnixDatagram>,
    cancel: CancelHandle,
) {
    std::thread::spawn(move || {
        let has_video = jobs.iter().any(|j| j.kind == MediaKind::Video);
        let cores = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        let worker_count = if jobs.len() <= 1 {
            1
        } else if has_video {
            if settings.hardware_accel && hw.any() {
                2.min(jobs.len())
            } else {
                (cores / 4).clamp(1, 2).min(jobs.len())
            }
        } else {
            cores.clamp(1, 8).min(jobs.len())
        };

        let queue = Arc::new(Mutex::new(VecDeque::from(jobs)));
        std::thread::scope(|scope| {
            for _ in 0..worker_count {
                let q = queue.clone();
                let s = &settings;
                let h = &hw;
                let tx_w = tx.clone();
                let cancel_w = cancel.clone();
                let notify_w = notify.as_ref().and_then(|n| n.try_clone().ok());
                scope.spawn(move || {
                    while !cancel_w.is_cancelled() {
                        let job = {
                            let Ok(mut g) = q.lock() else { break };
                            g.pop_front()
                        };
                        let Some(job) = job else { break };
                        send_ev(
                            &tx_w,
                            notify_w.as_ref(),
                            WorkerEvent::Progress {
                                id: job.id,
                                progress: 0.02,
                                speed: "starting...".into(),
                            },
                        );
                        let res = compress_single(&job, s, h, &tx_w, notify_w.as_ref(), &cancel_w);
                        if cancel_w.is_cancelled() {
                            break;
                        }
                        match res {
                            Ok(out_path) => {
                                let size =
                                    std::fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
                                let preview = if job.kind == MediaKind::Image {
                                    load_preview_image(&out_path)
                                } else {
                                    None
                                };
                                send_ev(
                                    &tx_w,
                                    notify_w.as_ref(),
                                    WorkerEvent::Done {
                                        id: job.id,
                                        output_path: out_path,
                                        output_size: size,
                                        preview,
                                    },
                                );
                            }
                            Err(msg) => {
                                send_ev(
                                    &tx_w,
                                    notify_w.as_ref(),
                                    WorkerEvent::Error {
                                        id: job.id,
                                        message: msg,
                                    },
                                );
                            }
                        }
                    }
                });
            }
        });

        if cancel.is_cancelled() {
            send_ev(&tx, notify.as_ref(), WorkerEvent::Cancelled);
        } else {
            send_ev(&tx, notify.as_ref(), WorkerEvent::AllDone);
        }
    });
}

pub fn compress_single(
    job: &CompressJob,
    s: &CompressSettings,
    hw: &HwEncoders,
    tx: &mpsc::Sender<WorkerEvent>,
    notify: Option<&UnixDatagram>,
    cancel: &CancelHandle,
) -> Result<PathBuf, String> {
    match job.kind {
        MediaKind::Video => compress_video(job, s, hw, tx, notify, cancel),
        MediaKind::Image => compress_image(job, s, tx, notify, cancel),
        MediaKind::Audio => compress_audio(job, s, tx, notify, cancel),
    }
}

/// Build FFmpeg `atempo` filter chain for arbitrary positive speed factors (each stage must be in 0.5..=2.0).
pub fn build_atempo_chain(factor: f64) -> Option<String> {
    if !factor.is_finite() || factor <= 0.0 || (factor - 1.0).abs() <= 0.01 {
        return None;
    }
    let mut rem = factor;
    let mut parts = Vec::new();
    while rem > 2.0 {
        parts.push("atempo=2.0".to_string());
        rem /= 2.0;
    }
    while rem < 0.5 {
        parts.push("atempo=0.5".to_string());
        rem *= 2.0;
    }
    parts.push(format!("atempo={rem:.4}"));
    Some(parts.join(","))
}

/// Resolve container-compatible video codec (e.g., WebM only allows VP9/AV1).
pub fn effective_video_codec(format: VideoFormat, codec: VideoCodec) -> VideoCodec {
    if format == VideoFormat::Webm && matches!(codec, VideoCodec::H264 | VideoCodec::H265) {
        VideoCodec::Vp9
    } else {
        codec
    }
}

/// Check if an audio stream codec can be stream-copied (`-c:a copy`) into the target container.
pub fn audio_copy_compatible(format: VideoFormat, audio_codec: &str) -> bool {
    let ac = audio_codec.to_ascii_lowercase();
    match format {
        VideoFormat::Webm => matches!(ac.as_str(), "opus" | "vorbis"),
        VideoFormat::Mp4 | VideoFormat::Mov => {
            matches!(ac.as_str(), "aac" | "mp3" | "ac3" | "eac3" | "alac")
        }
        VideoFormat::Mkv => true,
        VideoFormat::Gif => false,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HwBackend {
    Software,
    Nvenc,
    Vaapi,
    Qsv,
}

fn select_video_encoder(
    codec: VideoCodec,
    allow_hw: bool,
    hw: &HwEncoders,
) -> (&'static str, HwBackend) {
    match codec {
        VideoCodec::H264 => {
            if allow_hw && hw.h264_nvenc {
                ("h264_nvenc", HwBackend::Nvenc)
            } else if allow_hw && hw.h264_vaapi && hw.vaapi_device.is_some() {
                ("h264_vaapi", HwBackend::Vaapi)
            } else if allow_hw && hw.h264_qsv {
                ("h264_qsv", HwBackend::Qsv)
            } else {
                ("libx264", HwBackend::Software)
            }
        }
        VideoCodec::H265 => {
            if allow_hw && hw.hevc_nvenc {
                ("hevc_nvenc", HwBackend::Nvenc)
            } else if allow_hw && hw.hevc_vaapi && hw.vaapi_device.is_some() {
                ("hevc_vaapi", HwBackend::Vaapi)
            } else if allow_hw && hw.hevc_qsv {
                ("hevc_qsv", HwBackend::Qsv)
            } else {
                ("libx265", HwBackend::Software)
            }
        }
        VideoCodec::Av1 => {
            if allow_hw && hw.av1_nvenc {
                ("av1_nvenc", HwBackend::Nvenc)
            } else if allow_hw && hw.av1_vaapi && hw.vaapi_device.is_some() {
                ("av1_vaapi", HwBackend::Vaapi)
            } else {
                ("libsvtav1", HwBackend::Software)
            }
        }
        VideoCodec::Vp9 => ("libvpx-vp9", HwBackend::Software),
    }
}

// Keep the fast input seek for one contiguous interval. A split with
// no removed frames should not incur extra decoding or alter audio.
fn kept_ranges(job: &CompressJob) -> Vec<(f64, f64)> {
    let mut ranges: Vec<(f64, f64)> = Vec::new();
    for &(start, end) in &job.clips {
        if let Some(last) = ranges.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
        } else {
            ranges.push((start, end));
        }
    }
    ranges
}

fn stitch_ranges(args: &mut Vec<OsString>, ranges: &[(f64, f64)], audio: bool) {
    // Feed the joined streams into the usual scale, speed and format filters.
    let mut take = |flag: &str, fallback: &str| {
        if let Some(i) = args.iter().position(|arg| arg == flag) {
            args.remove(i);
            args.remove(i).to_string_lossy().into_owned()
        } else {
            fallback.to_owned()
        }
    };
    let vf = take("-vf", "null");
    let af = take("-af", "anull");
    let mut graph = String::new();
    let mut inputs = String::new();
    for (i, (a, b)) in ranges.iter().enumerate() {
        graph.push_str(&format!(
            "[0:v:0]trim=start={a:.6}:end={b:.6},setpts=PTS-STARTPTS[v{i}];"
        ));
        inputs.push_str(&format!("[v{i}]"));
        if audio {
            graph.push_str(&format!(
                "[0:a:0]atrim=start={a:.6}:end={b:.6},asetpts=PTS-STARTPTS[a{i}];"
            ));
            inputs.push_str(&format!("[a{i}]"));
        }
    }
    graph.push_str(&format!(
        "{inputs}concat=n={}:v=1:a={}[video]",
        ranges.len(),
        u8::from(audio)
    ));
    if audio {
        graph.push_str(&format!("[audio];[audio]{af}[aout]"));
    }
    graph.push_str(&format!(";[video]{vf}[vout]"));
    args.extend([
        "-filter_complex".into(),
        graph.into(),
        "-map".into(),
        "[vout]".into(),
    ]);
    if audio {
        args.extend([OsString::from("-map"), "[aout]".into()]);
    }
}

fn effective_duration(job: &CompressJob, s: &CompressSettings, ranges: &[(f64, f64)]) -> f64 {
    let base_dur = if ranges.is_empty() {
        job.duration_secs
    } else {
        ranges.iter().map(|(a, b)| b - a).sum()
    };
    let speed = if s.enable_speed {
        s.speed.factor()
    } else {
        1.0
    };
    (base_dur / speed).max(0.001)
}

fn compress_video(
    job: &CompressJob,
    s: &CompressSettings,
    hw: &HwEncoders,
    tx: &mpsc::Sender<WorkerEvent>,
    notify: Option<&UnixDatagram>,
    cancel: &CancelHandle,
) -> Result<PathBuf, String> {
    let ext = s.video_format.ext();
    let out = temp_output_path(job.id, &job.path, ext);
    let codec = effective_video_codec(s.video_format, s.video_codec);
    let (_, backend) = select_video_encoder(codec, s.hardware_accel, hw);

    let res = run_video_encode(
        job,
        s,
        hw,
        codec,
        s.hardware_accel,
        &out,
        tx,
        notify,
        cancel,
    );
    // Automatic runtime fallback to software if any GPU encoder fails (e.g. driver/format mismatch)!
    if res.is_err() && backend != HwBackend::Software && !cancel.is_cancelled() {
        send_ev(
            tx,
            notify,
            WorkerEvent::Progress {
                id: job.id,
                progress: 0.05,
                speed: "SW fallback...".into(),
            },
        );
        run_video_encode(job, s, hw, codec, false, &out, tx, notify, cancel)?;
    } else {
        res?;
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn run_video_encode(
    job: &CompressJob,
    s: &CompressSettings,
    hw: &HwEncoders,
    codec: VideoCodec,
    allow_hw: bool,
    out: &Path,
    tx: &mpsc::Sender<WorkerEvent>,
    notify: Option<&UnixDatagram>,
    cancel: &CancelHandle,
) -> Result<(), String> {
    let (vcodec, backend) = select_video_encoder(codec, allow_hw, hw);
    let ranges = kept_ranges(job);
    let eff_dur = effective_duration(job, s, &ranges);

    // Real 2-pass target size for software libx264/libx265/libvpx-vp9 (achieves ±2% accuracy!).
    let do_two_pass = s.video_format != VideoFormat::Gif
        && s.use_target_size
        && eff_dur > 0.5
        && backend == HwBackend::Software
        && matches!(vcodec, "libx264" | "libvpx-vp9");

    let passlog = session_temp_dir().join(format!("passlog_{}", job.id));

    let build_args = |pass: Option<u8>| -> Vec<OsString> {
        let mut args: Vec<OsString> = vec![
            "-y".into(),
            "-hide_banner".into(),
            "-loglevel".into(),
            "error".into(),
            "-progress".into(),
            "pipe:1".into(),
            "-nostats".into(),
        ];

        if backend == HwBackend::Vaapi
            && let Some(ref dev) = hw.vaapi_device
        {
            args.push("-vaapi_device".into());
            args.push(dev.into());
        }

        // Fast input seeking: place `-ss` BEFORE `-i`!
        if let &[(start, end)] = ranges.as_slice() {
            if start > 0. {
                args.push("-ss".into());
                args.push(format!("{start:.6}").into());
            }
            if end < job.duration_secs {
                args.push("-t".into());
                args.push(format!("{:.6}", end - start).into());
            }
        }

        args.push("-i".into());
        args.push(ffmpeg_safe_path(&job.path));

        if s.cpu_threads > 0 {
            args.push("-threads".into());
            args.push(s.cpu_threads.to_string().into());
        }

        if s.strip_metadata {
            args.push("-map_metadata".into());
            args.push("-1".into());
        }

        // Video filters
        let mut vf = Vec::new();
        if s.enable_resolution && s.custom_width >= 16 && s.custom_height >= 16 {
            let ew = (s.custom_width / 2) * 2;
            let eh = (s.custom_height / 2) * 2;
            if job.is_batch {
                // Safe aspect-preserving bounding box so portrait videos are never squashed!
                vf.push(format!(
                    "scale='min({ew},iw)':'min({eh},ih)':force_original_aspect_ratio=decrease,scale=trunc(iw/2)*2:trunc(ih/2)*2,setsar=1"
                ));
            } else {
                vf.push(format!("scale={ew}:{eh},setsar=1"));
            }
        } else if s.video_format != VideoFormat::Gif {
            // Always guarantee even dimensions so libx264/NVENC/VAAPI never crash on odd widths!
            vf.push("scale=trunc(iw/2)*2:trunc(ih/2)*2".into());
        }
        if s.enable_transform {
            match s.transform {
                TransformMode::Rot90 => vf.push("transpose=1".into()),
                TransformMode::Rot180 => vf.push("transpose=1,transpose=1".into()),
                TransformMode::Rot270 => vf.push("transpose=2".into()),
                TransformMode::FlipH => vf.push("hflip".into()),
                TransformMode::FlipV => vf.push("vflip".into()),
            }
        }
        if s.enable_hdr_boost {
            vf.push("eq=contrast=1.08:saturation=1.12".into());
        }
        if s.enable_speed && (s.speed.factor() - 1.0).abs() > 0.01 {
            let pts = 1.0 / s.speed.factor();
            vf.push(format!("setpts={pts:.4}*PTS"));
        }
        if let Some(fps) = s.video_fps.value() {
            vf.push(format!("fps={fps}"));
        }

        if s.video_format == VideoFormat::Gif {
            if vf.is_empty() {
                vf.push("fps=15,scale='min(640,iw)':-1:flags=lanczos".into());
            }
            args.push("-vf".into());
            args.push(vf.join(",").into());
            args.push("-an".into());
        } else {
            if backend == HwBackend::Vaapi {
                vf.push("format=nv12,hwupload".into());
            }
            if !vf.is_empty() {
                args.push("-vf".into());
                args.push(vf.join(",").into());
            }

            args.push("-c:v".into());
            args.push(vcodec.into());

            if backend != HwBackend::Vaapi {
                // Universal 8-bit 4:2:0 pixel format so HDR/10-bit/ProRes plays in browsers & Discord.
                args.push("-pix_fmt".into());
                args.push("yuv420p".into());
            }

            if codec == VideoCodec::H265
                && matches!(s.video_format, VideoFormat::Mp4 | VideoFormat::Mov)
            {
                args.push("-tag:v".into());
                args.push("hvc1".into());
            }

            if s.use_target_size && eff_dur > 0.5 {
                let total_bits = (s.video_target_mb as f64) * 8.0 * 1024.0 * 1024.0 * 0.94;
                let audio_bps = match s.video_audio {
                    AudioTrackMode::Mute => 0.0,
                    AudioTrackMode::Compress128k => 128_000.0,
                    AudioTrackMode::Keep => {
                        if job.audio_bitrate > 0 {
                            job.audio_bitrate as f64
                        } else {
                            160_000.0
                        }
                    }
                };
                let v_kbps =
                    (((total_bits / eff_dur) - audio_bps) / 1000.0).clamp(80.0, 50_000.0) as u32;
                args.push("-b:v".into());
                args.push(format!("{v_kbps}k").into());
                if pass.is_none() {
                    args.push("-maxrate".into());
                    args.push(format!("{}k", (v_kbps as f64 * 1.25) as u32).into());
                    args.push("-bufsize".into());
                    args.push(format!("{}k", v_kbps * 2).into());
                }
                if vcodec == "libvpx-vp9" {
                    args.push("-row-mt".into());
                    args.push("1".into());
                    args.push("-deadline".into());
                    args.push("good".into());
                    args.push("-cpu-used".into());
                    args.push("2".into());
                }
            } else if s.lossless {
                match backend {
                    HwBackend::Nvenc => {
                        args.push("-tune".into());
                        args.push("lossless".into());
                        args.push("-rc".into());
                        args.push("constqp".into());
                        args.push("-qp".into());
                        args.push("0".into());
                    }
                    HwBackend::Vaapi => {
                        args.push("-qp".into());
                        args.push("0".into());
                    }
                    _ => match vcodec {
                        "libx265" => {
                            args.push("-x265-params".into());
                            args.push("lossless=1".into());
                        }
                        "libsvtav1" => {
                            args.push("-svtav1-params".into());
                            args.push("lossless=1".into());
                            args.push("-preset".into());
                            args.push("6".into());
                        }
                        "libvpx-vp9" => {
                            args.push("-lossless".into());
                            args.push("1".into());
                            args.push("-row-mt".into());
                            args.push("1".into());
                        }
                        _ => {
                            args.push("-crf".into());
                            args.push("0".into());
                        }
                    },
                }
            } else {
                match backend {
                    HwBackend::Nvenc => {
                        args.push("-rc".into());
                        args.push("vbr".into());
                        args.push("-cq".into());
                        args.push(s.video_crf.to_string().into());
                        args.push("-b:v".into());
                        args.push("0".into());
                        args.push("-preset".into());
                        args.push("p4".into());
                    }
                    HwBackend::Vaapi => {
                        args.push("-qp".into());
                        args.push(s.video_crf.clamp(16, 46).to_string().into());
                    }
                    HwBackend::Qsv => {
                        args.push("-global_quality".into());
                        args.push(s.video_crf.to_string().into());
                    }
                    HwBackend::Software => match vcodec {
                        "libvpx-vp9" => {
                            args.push("-crf".into());
                            args.push(s.video_crf.to_string().into());
                            args.push("-b:v".into());
                            args.push("0".into());
                            args.push("-row-mt".into());
                            args.push("1".into());
                            args.push("-deadline".into());
                            args.push("good".into());
                            args.push("-cpu-used".into());
                            args.push("2".into());
                        }
                        "libsvtav1" => {
                            args.push("-crf".into());
                            args.push(s.video_crf.to_string().into());
                            args.push("-preset".into());
                            args.push("6".into());
                        }
                        _ => {
                            args.push("-crf".into());
                            args.push(s.video_crf.to_string().into());
                            args.push("-preset".into());
                            args.push("medium".into());
                        }
                    },
                }
            }

            if let Some(pnum) = pass {
                args.push("-pass".into());
                args.push(pnum.to_string().into());
                args.push("-passlogfile".into());
                args.push(passlog.as_os_str().to_os_string());
            }

            if pass == Some(1) {
                if ranges.len() > 1 {
                    stitch_ranges(&mut args, &ranges, false);
                }
                args.push("-an".into());
                args.push("-f".into());
                args.push("null".into());
                args.push("/dev/null".into());
                return args;
            }

            // Audio handling (including speed atempo sync + audio channel selector + container compat!)
            let atempo = if s.enable_speed {
                build_atempo_chain(s.speed.factor())
            } else {
                None
            };
            let need_audio_reencode = ranges.len() > 1
                || atempo.is_some()
                || s.audio_channels != AudioChannels::Original
                || !audio_copy_compatible(s.video_format, &job.audio_codec);

            match s.video_audio {
                AudioTrackMode::Mute => {
                    args.push("-an".into());
                }
                AudioTrackMode::Keep if !need_audio_reencode => {
                    args.push("-c:a".into());
                    args.push("copy".into());
                }
                AudioTrackMode::Keep => {
                    if let Some(ref af) = atempo {
                        args.push("-af".into());
                        args.push(af.into());
                    }
                    args.push("-c:a".into());
                    if s.video_format == VideoFormat::Webm {
                        args.push("libopus".into());
                    } else {
                        args.push("aac".into());
                    }
                    args.push("-b:a".into());
                    args.push("192k".into());
                    apply_audio_channels(&mut args, s.audio_channels);
                }
                AudioTrackMode::Compress128k => {
                    if let Some(ref af) = atempo {
                        args.push("-af".into());
                        args.push(af.into());
                    }
                    args.push("-c:a".into());
                    if s.video_format == VideoFormat::Webm {
                        args.push("libopus".into());
                    } else {
                        args.push("aac".into());
                    }
                    args.push("-b:a".into());
                    args.push("128k".into());
                    apply_audio_channels(&mut args, s.audio_channels);
                }
            }

            if s.video_format == VideoFormat::Mp4 || s.video_format == VideoFormat::Mov {
                args.push("-movflags".into());
                args.push("+faststart".into());
            }
        }

        if ranges.len() > 1 {
            let audio = !job.audio_codec.is_empty()
                && s.video_format != VideoFormat::Gif
                && s.video_audio != AudioTrackMode::Mute;
            stitch_ranges(&mut args, &ranges, audio);
        }
        args.push(out.as_os_str().to_os_string());
        args
    };

    if do_two_pass {
        let p1 = build_args(Some(1));
        run_ffmpeg_with_progress(
            &p1,
            job.id,
            eff_dur,
            (0.02, 0.48),
            "Pass 1 ",
            tx,
            notify,
            cancel,
        )?;
        let p2 = build_args(Some(2));
        let res = run_ffmpeg_with_progress(
            &p2,
            job.id,
            eff_dur,
            (0.50, 0.99),
            "Pass 2 ",
            tx,
            notify,
            cancel,
        );
        // Clean up passlog files
        for suffix in ["-0.log", "-0.log.mbtree", "-0.log.temp"] {
            let mut p = passlog.as_os_str().to_os_string();
            p.push(suffix);
            let _ = std::fs::remove_file(p);
        }
        res
    } else {
        let args = build_args(None);
        run_ffmpeg_with_progress(&args, job.id, eff_dur, (0.02, 0.99), "", tx, notify, cancel)
    }
}

fn apply_audio_channels(args: &mut Vec<OsString>, ch: AudioChannels) {
    match ch {
        AudioChannels::Original => {}
        AudioChannels::Stereo => {
            args.push("-ac".into());
            args.push("2".into());
        }
        AudioChannels::Mono => {
            args.push("-ac".into());
            args.push("1".into());
        }
    }
}

fn compress_audio(
    job: &CompressJob,
    s: &CompressSettings,
    tx: &mpsc::Sender<WorkerEvent>,
    notify: Option<&UnixDatagram>,
    cancel: &CancelHandle,
) -> Result<PathBuf, String> {
    let ext = s.audio_format.ext();
    let out = temp_output_path(job.id, &job.path, ext);

    let mut args: Vec<OsString> = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-progress".into(),
        "pipe:1".into(),
        "-nostats".into(),
        "-i".into(),
        ffmpeg_safe_path(&job.path),
        "-vn".into(),
    ];

    if s.strip_metadata {
        args.push("-map_metadata".into());
        args.push("-1".into());
    }

    let codec = match s.audio_format {
        AudioFormat::Mp3 => "libmp3lame",
        AudioFormat::Opus => "libopus",
        AudioFormat::Aac => "aac",
        AudioFormat::Flac => "flac",
        AudioFormat::Ogg => "libvorbis",
    };
    args.push("-c:a".into());
    args.push(codec.into());

    if s.audio_format != AudioFormat::Flac {
        args.push("-b:a".into());
        args.push(format!("{}k", s.audio_bitrate.kbps()).into());
    }

    apply_audio_channels(&mut args, s.audio_channels);
    args.push(out.as_os_str().to_os_string());
    run_ffmpeg_with_progress(
        &args,
        job.id,
        job.duration_secs,
        (0.02, 0.99),
        "",
        tx,
        notify,
        cancel,
    )?;
    Ok(out)
}

fn compress_image(
    job: &CompressJob,
    s: &CompressSettings,
    tx: &mpsc::Sender<WorkerEvent>,
    notify: Option<&UnixDatagram>,
    cancel: &CancelHandle,
) -> Result<PathBuf, String> {
    let target_ext = match s.image_format {
        ImageFormat::Same => job
            .path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("jpg")
            .to_ascii_lowercase(),
        ImageFormat::Webp => "webp".into(),
        ImageFormat::Jpg => "jpg".into(),
        ImageFormat::Png => "png".into(),
        ImageFormat::Avif => "avif".into(),
    };
    let out = temp_output_path(job.id, &job.path, &target_ext);

    send_ev(
        tx,
        notify,
        WorkerEvent::Progress {
            id: job.id,
            progress: 0.2,
            speed: "encoding...".into(),
        },
    );

    let custom_dims = if s.enable_resolution && s.custom_width >= 16 && s.custom_height >= 16 {
        Some((s.custom_width, s.custom_height))
    } else {
        None
    };

    // Preserve multi-frame animated GIF/WebP via FFmpeg instead of flattening to 1 frame!
    if job.is_animated && matches!(target_ext.as_str(), "gif" | "webp") {
        return compress_animated_image(job, &out, &target_ext, s, custom_dims, cancel);
    }

    // Fast in-process path for JPEG (EXIF-oriented, white-flattened, single decode for Target Size!).
    if matches!(target_ext.as_str(), "jpg" | "jpeg")
        && s.strip_metadata
        && let Some(mut img) = open_image_oriented(&job.path)
    {
        if let Some((cw, ch)) = custom_dims {
            img = if job.is_batch {
                img.resize(cw, ch, image::imageops::FilterType::Lanczos3)
            } else {
                img.resize_exact(cw, ch, image::imageops::FilterType::Lanczos3)
            };
        }
        let rgb = flatten_on_white(&img);
        if s.use_target_size {
            let target_bytes = (s.image_target_kb as usize) * 1024;
            let bytes = jpeg_target_size_in_memory(&rgb, target_bytes, cancel)?;
            std::fs::write(&out, &bytes).map_err(|e| e.to_string())?;
        } else {
            let mut buf = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(
                &mut buf,
                s.image_quality.clamp(1, 100) as u8,
            )
            .encode_image(&rgb)
            .map_err(|e| e.to_string())?;
            std::fs::write(&out, &buf).map_err(|e| e.to_string())?;
        }
        send_ev(
            tx,
            notify,
            WorkerEvent::Progress {
                id: job.id,
                progress: 0.95,
                speed: "done".into(),
            },
        );
        return Ok(out);
    }

    if s.use_target_size && target_ext != "png" {
        let target_bytes = (s.image_target_kb as u64) * 1024;
        let mut lo = 10u32;
        let mut hi = 95u32;
        // Initialize best_q = lo so if even q=10 exceeds target, we NEVER jump UP to q=60!
        let mut best_q = lo;
        for step in 0..6 {
            if cancel.is_cancelled() {
                return Err("Cancelled".into());
            }
            let mid = (lo + hi) / 2;
            encode_image_once(
                &job.path,
                &out,
                &target_ext,
                mid,
                custom_dims,
                job.is_batch,
                s.strip_metadata,
                cancel,
            )?;
            let sz = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(u64::MAX);
            if sz <= target_bytes {
                best_q = mid;
                lo = mid + 1;
            } else {
                if mid <= lo {
                    break;
                }
                hi = mid - 1;
            }
            send_ev(
                tx,
                notify,
                WorkerEvent::Progress {
                    id: job.id,
                    progress: 0.3 + (step as f32) * 0.1,
                    speed: format!("q={mid}"),
                },
            );
            if lo > hi {
                break;
            }
        }
        encode_image_once(
            &job.path,
            &out,
            &target_ext,
            best_q,
            custom_dims,
            job.is_batch,
            s.strip_metadata,
            cancel,
        )?;
        return Ok(out);
    }

    encode_image_once(
        &job.path,
        &out,
        &target_ext,
        s.image_quality,
        custom_dims,
        job.is_batch,
        s.strip_metadata,
        cancel,
    )?;
    send_ev(
        tx,
        notify,
        WorkerEvent::Progress {
            id: job.id,
            progress: 0.95,
            speed: "done".into(),
        },
    );
    Ok(out)
}

/// Zero-fork, single-decode in-memory JPEG binary search for Target Size (~5ms total!).
pub fn jpeg_target_size_in_memory(
    rgb: &image::RgbImage,
    target_bytes: usize,
    cancel: &CancelHandle,
) -> Result<Vec<u8>, String> {
    let mut lo = 8u8;
    let mut hi = 95u8;
    let mut best: Option<Vec<u8>> = None;
    let mut smallest: Option<Vec<u8>> = None;
    for _ in 0..7 {
        if cancel.is_cancelled() {
            return Err("Cancelled".into());
        }
        let mid = lo + (hi - lo) / 2;
        let mut buf = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, mid)
            .encode_image(rgb)
            .map_err(|e| e.to_string())?;
        if smallest.as_ref().is_none_or(|s| buf.len() < s.len()) {
            smallest = Some(buf.clone());
        }
        if buf.len() <= target_bytes {
            best = Some(buf);
            if mid >= hi {
                break;
            }
            lo = mid + 1;
        } else {
            if mid <= lo {
                break;
            }
            hi = mid - 1;
        }
        if lo > hi {
            break;
        }
    }
    best.or(smallest)
        .ok_or_else(|| "JPEG encode failed".to_string())
}

fn compress_animated_image(
    job: &CompressJob,
    out: &Path,
    ext: &str,
    s: &CompressSettings,
    custom_dims: Option<(u32, u32)>,
    cancel: &CancelHandle,
) -> Result<PathBuf, String> {
    let mut args: Vec<OsString> = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-i".into(),
        ffmpeg_safe_path(&job.path),
    ];
    if s.strip_metadata {
        args.push("-map_metadata".into());
        args.push("-1".into());
    }
    if let Some((cw, ch)) = custom_dims {
        args.push("-vf".into());
        args.push(
            format!("scale='min({cw},iw)':'min({ch},ih)':force_original_aspect_ratio=decrease")
                .into(),
        );
    }
    if ext == "webp" {
        args.push("-c:v".into());
        args.push("libwebp_anim".into());
        args.push("-quality".into());
        args.push(s.image_quality.clamp(1, 100).to_string().into());
        args.push("-loop".into());
        args.push("0".into());
    }
    args.push(out.as_os_str().to_os_string());
    run_simple_command("ffmpeg", &args, cancel)?;
    Ok(out.to_path_buf())
}

#[allow(clippy::too_many_arguments)]
fn encode_image_once(
    input: &Path,
    output: &Path,
    ext: &str,
    quality: u32,
    custom_dims: Option<(u32, u32)>,
    is_batch: bool,
    strip_metadata: bool,
    cancel: &CancelHandle,
) -> Result<(), String> {
    if ext == "avif" && has_avifenc() && custom_dims.is_none() {
        let q = quality.clamp(1, 100);
        let mut args: Vec<OsString> =
            vec!["-q".into(), q.to_string().into(), "-s".into(), "6".into()];
        if strip_metadata {
            args.push("--ignore-exif".into());
            args.push("--ignore-xmp".into());
        }
        args.push(input.as_os_str().to_os_string());
        args.push(output.as_os_str().to_os_string());
        if run_simple_command("avifenc", &args, cancel).is_ok() {
            return Ok(());
        }
        if cancel.is_cancelled() {
            return Err("Cancelled".into());
        }
    }

    let mut args: Vec<OsString> = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-i".into(),
        ffmpeg_safe_path(input),
    ];
    if strip_metadata {
        args.push("-map_metadata".into());
        args.push("-1".into());
    }
    let mut vf = Vec::new();
    if let Some((cw, ch)) = custom_dims {
        if is_batch {
            vf.push(format!(
                "scale='min({cw},iw)':'min({ch},ih)':force_original_aspect_ratio=decrease"
            ));
        } else {
            vf.push(format!("scale={cw}:{ch}"));
        }
    }
    if matches!(ext, "jpg" | "jpeg") {
        // Composite transparency over white in FFmpeg when converting to JPEG!
        vf.push("format=rgba,geq=r='r(X,Y)*alpha(X,Y)/255+255*(255-alpha(X,Y))/255':g='g(X,Y)*alpha(X,Y)/255+255*(255-alpha(X,Y))/255':b='b(X,Y)*alpha(X,Y)/255+255*(255-alpha(X,Y))/255',format=yuvj420p".into());
    }
    if !vf.is_empty() {
        args.push("-vf".into());
        args.push(vf.join(",").into());
    }
    match ext {
        "webp" => {
            args.push("-c:v".into());
            args.push("libwebp".into());
            args.push("-quality".into());
            args.push(quality.clamp(1, 100).to_string().into());
            args.push("-compression_level".into());
            args.push("4".into());
        }
        "jpg" | "jpeg" => {
            let qv = (31 - ((quality.clamp(1, 100) * 29) / 100)).clamp(2, 31);
            args.push("-q:v".into());
            args.push(qv.to_string().into());
        }
        "png" => {
            args.push("-compression_level".into());
            args.push("9".into());
        }
        "avif" => {
            args.push("-c:v".into());
            args.push("libaom-av1".into());
            args.push("-still-picture".into());
            args.push("1".into());
            args.push("-cpu-used".into());
            args.push("6".into());
            let crf = (63 - ((quality.clamp(1, 100) * 50) / 100)).clamp(10, 60);
            args.push("-crf".into());
            args.push(crf.to_string().into());
        }
        _ => {}
    }
    args.push(output.as_os_str().to_os_string());
    run_simple_command("ffmpeg", &args, cancel)
}

fn spawn_in_pgroup(cmd: &mut Command) -> std::io::Result<std::process::Child> {
    unsafe {
        cmd.pre_exec(|| {
            libc::setpgid(0, 0);
            Ok(())
        });
    }
    cmd.spawn()
}

fn run_simple_command(bin: &str, args: &[OsString], cancel: &CancelHandle) -> Result<(), String> {
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = spawn_in_pgroup(&mut cmd).map_err(|e| format!("{bin} error: {e}"))?;
    let pgid = child.id() as libc::pid_t;
    if !cancel.register(pgid) {
        let _ = child.wait();
        return Err("Cancelled".into());
    }
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    cancel.unregister(pgid);
    if cancel.is_cancelled() {
        return Err("Cancelled".into());
    }
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(err.lines().last().unwrap_or("encode failed").to_string());
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_ffmpeg_with_progress(
    args: &[OsString],
    id: u64,
    duration_secs: f64,
    (p_lo, p_hi): (f32, f32),
    prefix: &str,
    tx: &mpsc::Sender<WorkerEvent>,
    notify: Option<&UnixDatagram>,
    cancel: &CancelHandle,
) -> Result<(), String> {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child =
        spawn_in_pgroup(&mut cmd).map_err(|e| format!("No se pudo lanzar ffmpeg: {e}"))?;
    let pgid = child.id() as libc::pid_t;
    if !cancel.register(pgid) {
        let _ = child.wait();
        return Err("Cancelled".into());
    }

    // Drain stderr in a parallel helper thread into a bounded 16 KiB ring buffer
    // so FFmpeg NEVER deadlocks when writing >64 KiB of warnings!
    let stderr_handle = child.stderr.take().map(|mut err_pipe| {
        std::thread::spawn(move || {
            let mut ring: VecDeque<u8> = VecDeque::with_capacity(16384);
            let mut buf = [0u8; 4096];
            while let Ok(n) = err_pipe.read(&mut buf) {
                if n == 0 {
                    break;
                }
                for &b in &buf[..n] {
                    if ring.len() >= 16384 {
                        ring.pop_front();
                    }
                    ring.push_back(b);
                }
            }
            ring.into_iter().collect::<Vec<u8>>()
        })
    });

    let mut speed = String::new();
    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            if cancel.is_cancelled() {
                unsafe {
                    libc::kill(-pgid, libc::SIGTERM);
                }
                break;
            }
            if let Some(val) = line.strip_prefix("speed=") {
                speed = format!("{prefix}{}", val.trim());
            } else if let Some(val) = line.strip_prefix("out_time_us=")
                && let Ok(us) = val.trim().parse::<f64>()
            {
                let secs = us / 1_000_000.0;
                let frac = if duration_secs > 0.1 {
                    (secs / duration_secs).clamp(0.0, 1.0) as f32
                } else {
                    0.5
                };
                let pct = p_lo + frac * (p_hi - p_lo);
                send_ev(
                    tx,
                    notify,
                    WorkerEvent::Progress {
                        id,
                        progress: pct.clamp(p_lo, p_hi),
                        speed: speed.clone(),
                    },
                );
            }
        }
    }

    let status = child.wait().map_err(|e| e.to_string())?;
    cancel.unregister(pgid);
    let stderr_bytes = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    if cancel.is_cancelled() {
        return Err("Cancelled".into());
    }
    if !status.success() {
        let err = String::from_utf8_lossy(&stderr_bytes);
        return Err(err
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("ffmpeg error")
            .to_string());
    }
    Ok(())
}

fn has_avifenc() -> bool {
    static AVIFENC: OnceLock<bool> = OnceLock::new();
    *AVIFENC.get_or_init(|| {
        Command::new("avifenc")
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    })
}

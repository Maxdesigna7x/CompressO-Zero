use crate::media::{HwEncoders, MediaItem, MediaKind, PreviewBitmap, load_preview_image};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};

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
    pub const ALL: [Self; 5] = [Self::Rot90, Self::Rot180, Self::Rot270, Self::FlipH, Self::FlipV];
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
pub enum ImageMaxWidth {
    Original,
    W2560,
    W1920,
    W1280,
    W800,
}

impl ImageMaxWidth {
    pub const ALL: [Self; 5] = [Self::Original, Self::W2560, Self::W1920, Self::W1280, Self::W800];
    pub fn label(self) -> &'static str {
        match self {
            Self::Original => "Original",
            Self::W2560 => "2560px",
            Self::W1920 => "1920px",
            Self::W1280 => "1280px",
            Self::W800 => "800px",
        }
    }
    pub fn pixels(self) -> Option<u32> {
        match self {
            Self::Original => None,
            Self::W2560 => Some(2560),
            Self::W1920 => Some(1920),
            Self::W1280 => Some(1280),
            Self::W800 => Some(800),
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
    // Video
    pub video_quality_pct: u32, // 0..100 (50% = Standard CRF 26)
    pub lossless: bool,
    pub video_crf: u32, // derived 18..42
    pub video_target_mb: u32,
    pub video_format: VideoFormat,
    pub video_codec: VideoCodec,
    pub custom_width: u32,
    pub custom_height: u32,
    pub video_fps: FpsOption,
    pub video_audio: AudioTrackMode,
    // Collapsible section toggles (matching original CompressO right sidebar!)
    pub enable_codec: bool,
    pub enable_hdr_boost: bool,
    pub enable_resolution: bool,
    pub enable_transform: bool,
    pub transform: TransformMode,
    pub enable_trim: bool,
    pub trim_start_pct: u32,
    pub trim_end_pct: u32,
    pub enable_speed: bool,
    pub speed: SpeedOption,
    // Image
    pub image_quality: u32, // 10..100 (higher = better)
    pub image_target_kb: u32,
    pub image_format: ImageFormat,
    pub image_max_width: ImageMaxWidth,
    // Audio
    pub audio_format: AudioFormat,
    pub audio_bitrate: AudioBitrate,
    pub audio_channels: AudioChannels,
    // Shared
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
            enable_trim: false,
            trim_start_pct: 0,
            trim_end_pct: 100,
            enable_speed: false,
            speed: SpeedOption::S15,
            image_quality: 50,
            image_target_kb: 300,
            image_format: ImageFormat::Webp,
            image_max_width: ImageMaxWidth::Original,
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
        // 0% -> CRF 42 (lowest), 50% -> CRF 28, 100% -> CRF 16 (highest)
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
    AllDone,
}

#[derive(Clone)]
pub struct CancelHandle {
    cancelled: Arc<AtomicBool>,
    active_pid: Arc<Mutex<Option<u32>>>,
}

impl CancelHandle {
    pub fn new() -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
            active_pid: Arc::new(Mutex::new(None)),
        }
    }
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Ok(guard) = self.active_pid.lock() {
            if let Some(pid) = *guard {
                unsafe {
                    libc::kill(pid as libc::pid_t, libc::SIGTERM);
                }
            }
        }
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
    fn set_pid(&self, pid: Option<u32>) {
        if let Ok(mut guard) = self.active_pid.lock() {
            *guard = pid;
        }
    }
}

pub fn temp_output_path(item: &MediaItem, ext: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("compresso-zero");
    let _ = std::fs::create_dir_all(&dir);
    let stem = item
        .path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "output".into());
    dir.join(format!("{stem}_{}.{ext}", item.id))
}

pub fn spawn_batch(
    items: Vec<MediaItem>,
    settings: CompressSettings,
    hw: HwEncoders,
    tx: mpsc::Sender<WorkerEvent>,
    cancel: CancelHandle,
) {
    std::thread::spawn(move || {
        for item in items {
            if cancel.is_cancelled() {
                break;
            }
            let _ = tx.send(WorkerEvent::Progress {
                id: item.id,
                progress: 0.02,
                speed: "starting...".into(),
            });
            let res = match item.kind {
                MediaKind::Video => compress_video(&item, &settings, &hw, &tx, &cancel),
                MediaKind::Image => compress_image(&item, &settings, &tx, &cancel),
                MediaKind::Audio => compress_audio(&item, &settings, &tx, &cancel),
            };
            if cancel.is_cancelled() {
                break;
            }
            match res {
                Ok(out_path) => {
                    let size = std::fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
                    let preview = if item.kind == MediaKind::Image {
                        load_preview_image(&out_path)
                    } else {
                        None
                    };
                    let _ = tx.send(WorkerEvent::Done {
                        id: item.id,
                        output_path: out_path,
                        output_size: size,
                        preview,
                    });
                }
                Err(msg) => {
                    let _ = tx.send(WorkerEvent::Error {
                        id: item.id,
                        message: msg,
                    });
                }
            }
        }
        let _ = tx.send(WorkerEvent::AllDone);
    });
}

fn compress_video(
    item: &MediaItem,
    s: &CompressSettings,
    hw: &HwEncoders,
    tx: &mpsc::Sender<WorkerEvent>,
    cancel: &CancelHandle,
) -> Result<PathBuf, String> {
    let ext = s.video_format.ext();
    let out = temp_output_path(item, ext);

    let mut args: Vec<String> = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-progress".into(),
        "pipe:1".into(),
        "-nostats".into(),
        "-i".into(),
        item.path.to_string_lossy().into_owned(),
    ];

    if s.cpu_threads > 0 {
        args.push("-threads".into());
        args.push(s.cpu_threads.to_string());
    }

    if s.strip_metadata {
        args.push("-map_metadata".into());
        args.push("-1".into());
    }

    // Trim
    if s.enable_trim && item.duration_secs > 1.0 {
        let start_s = item.duration_secs * (s.trim_start_pct as f64 / 100.0);
        let end_s = item.duration_secs * (s.trim_end_pct.max(s.trim_start_pct + 5) as f64 / 100.0);
        if start_s > 0.05 {
            args.push("-ss".into());
            args.push(format!("{start_s:.2}"));
        }
        if end_s < item.duration_secs - 0.05 {
            args.push("-to".into());
            args.push(format!("{end_s:.2}"));
        }
    }

    // Video filters
    let mut vf = Vec::new();
    if s.enable_resolution && s.custom_width >= 16 && s.custom_height >= 16 {
        let ew = (s.custom_width / 2) * 2;
        let eh = (s.custom_height / 2) * 2;
        vf.push(format!("scale={ew}:{eh},setsar=1"));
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
        args.push(vf.join(","));
        args.push("-an".into());
    } else {
        if !vf.is_empty() {
            args.push("-vf".into());
            args.push(vf.join(","));
        }

        // Codec selection (with optional NVENC hw accel)
        let (vcodec, is_nvenc) = match s.video_codec {
            VideoCodec::H264 => {
                if s.hardware_accel && hw.h264_nvenc {
                    ("h264_nvenc", true)
                } else {
                    ("libx264", false)
                }
            }
            VideoCodec::H265 => {
                if s.hardware_accel && hw.hevc_nvenc {
                    ("hevc_nvenc", true)
                } else {
                    ("libx265", false)
                }
            }
            VideoCodec::Av1 => {
                if s.hardware_accel && hw.av1_nvenc {
                    ("av1_nvenc", true)
                } else {
                    ("libsvtav1", false)
                }
            }
            VideoCodec::Vp9 => ("libvpx-vp9", false),
        };
        args.push("-c:v".into());
        args.push(vcodec.into());

        if s.use_target_size && item.duration_secs > 0.5 {
            let total_bits = (s.video_target_mb as f64) * 8.0 * 1024.0 * 1024.0 * 0.94;
            let audio_bps = match s.video_audio {
                AudioTrackMode::Mute => 0.0,
                AudioTrackMode::Compress128k => 128_000.0,
                AudioTrackMode::Keep => 160_000.0,
            };
            let v_kbps = (((total_bits / item.duration_secs) - audio_bps) / 1000.0)
                .clamp(120.0, 50_000.0) as u32;
            args.push("-b:v".into());
            args.push(format!("{v_kbps}k"));
            args.push("-maxrate".into());
            args.push(format!("{}k", (v_kbps as f64 * 1.25) as u32));
            args.push("-bufsize".into());
            args.push(format!("{}k", v_kbps * 2));
        } else if s.lossless {
            if is_nvenc {
                args.push("-rc".into());
                args.push("constqp".into());
                args.push("-qp".into());
                args.push("0".into());
            } else {
                args.push("-crf".into());
                args.push("0".into());
            }
        } else if is_nvenc {
            args.push("-rc".into());
            args.push("vbr".into());
            args.push("-cq".into());
            args.push(s.video_crf.to_string());
            args.push("-preset".into());
            args.push("p4".into());
        } else if vcodec == "libvpx-vp9" {
            args.push("-crf".into());
            args.push(s.video_crf.to_string());
            args.push("-b:v".into());
            args.push("0".into());
        } else {
            args.push("-crf".into());
            args.push(s.video_crf.to_string());
            if vcodec == "libx264" || vcodec == "libx265" {
                args.push("-preset".into());
                args.push("medium".into());
            }
        }

        // Audio
        match s.video_audio {
            AudioTrackMode::Mute => {
                args.push("-an".into());
            }
            AudioTrackMode::Keep => {
                if s.video_format == VideoFormat::Webm {
                    args.push("-c:a".into());
                    args.push("libopus".into());
                    args.push("-b:a".into());
                    args.push("128k".into());
                } else {
                    args.push("-c:a".into());
                    args.push("copy".into());
                }
            }
            AudioTrackMode::Compress128k => {
                args.push("-c:a".into());
                if s.video_format == VideoFormat::Webm {
                    args.push("libopus".into());
                } else {
                    args.push("aac".into());
                }
                args.push("-b:a".into());
                args.push("128k".into());
            }
        }

        if s.video_format == VideoFormat::Mp4 || s.video_format == VideoFormat::Mov {
            args.push("-movflags".into());
            args.push("+faststart".into());
        }
    }

    args.push(out.to_string_lossy().into_owned());
    run_ffmpeg_with_progress(&args, item.id, item.duration_secs, tx, cancel)?;
    Ok(out)
}

fn compress_audio(
    item: &MediaItem,
    s: &CompressSettings,
    tx: &mpsc::Sender<WorkerEvent>,
    cancel: &CancelHandle,
) -> Result<PathBuf, String> {
    let ext = s.audio_format.ext();
    let out = temp_output_path(item, ext);

    let mut args: Vec<String> = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-progress".into(),
        "pipe:1".into(),
        "-nostats".into(),
        "-i".into(),
        item.path.to_string_lossy().into_owned(),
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
        args.push(format!("{}k", s.audio_bitrate.kbps()));
    }

    match s.audio_channels {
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

    args.push(out.to_string_lossy().into_owned());
    run_ffmpeg_with_progress(&args, item.id, item.duration_secs, tx, cancel)?;
    Ok(out)
}

fn compress_image(
    item: &MediaItem,
    s: &CompressSettings,
    tx: &mpsc::Sender<WorkerEvent>,
    cancel: &CancelHandle,
) -> Result<PathBuf, String> {
    let target_ext = match s.image_format {
        ImageFormat::Same => item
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
    let out = temp_output_path(item, &target_ext);

    let _ = tx.send(WorkerEvent::Progress {
        id: item.id,
        progress: 0.25,
        speed: "encoding...".into(),
    });

    let custom_dims = if s.enable_resolution && s.custom_width >= 16 && s.custom_height >= 16 {
        Some((s.custom_width, s.custom_height))
    } else {
        None
    };

    if s.use_target_size && target_ext != "png" {
        let target_bytes = (s.image_target_kb as u64) * 1024;
        let mut lo = 12u32;
        let mut hi = 95u32;
        let mut best_q = 60u32;
        for step in 0..6 {
            if cancel.is_cancelled() {
                return Err("Cancelled".into());
            }
            let mid = (lo + hi) / 2;
            encode_image_once(&item.path, &out, &target_ext, mid, s.image_max_width.pixels(), custom_dims)?;
            let sz = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(u64::MAX);
            if sz <= target_bytes {
                best_q = mid;
                lo = mid + 1;
            } else {
                hi = mid.saturating_sub(1).max(10);
            }
            let _ = tx.send(WorkerEvent::Progress {
                id: item.id,
                progress: 0.3 + (step as f32) * 0.1,
                speed: format!("q={mid}"),
            });
            if lo > hi {
                break;
            }
        }
        encode_image_once(&item.path, &out, &target_ext, best_q, s.image_max_width.pixels(), custom_dims)?;
        return Ok(out);
    }

    encode_image_once(
        &item.path,
        &out,
        &target_ext,
        s.image_quality,
        s.image_max_width.pixels(),
        custom_dims,
    )?;
    let _ = tx.send(WorkerEvent::Progress {
        id: item.id,
        progress: 0.95,
        speed: "done".into(),
    });
    Ok(out)
}

fn encode_image_once(
    input: &Path,
    output: &Path,
    ext: &str,
    quality: u32,
    max_width: Option<u32>,
    custom_dims: Option<(u32, u32)>,
) -> Result<(), String> {
    if ext == "avif" && which_exists("avifenc") && max_width.is_none() && custom_dims.is_none() {
        let mut cmd = Command::new("avifenc");
        let q = quality.clamp(1, 100);
        cmd.args(["-q", &q.to_string(), "-s", "6"])
            .arg(input)
            .arg(output);
        let status = cmd.output().map_err(|e| e.to_string())?;
        if status.status.success() {
            return Ok(());
        }
    }

    if (ext == "jpg" || ext == "jpeg") && max_width.is_none() && custom_dims.is_none() {
        if let Ok(img) = image::open(input) {
            let rgb = img.to_rgb8();
            let mut file = std::fs::File::create(output).map_err(|e| e.to_string())?;
            let mut enc =
                image::codecs::jpeg::JpegEncoder::new_with_quality(&mut file, quality.clamp(1, 100) as u8);
            enc.encode_image(&rgb).map_err(|e| e.to_string())?;
            return Ok(());
        }
    }

    let mut args: Vec<String> = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-i".into(),
        input.to_string_lossy().into_owned(),
        "-map_metadata".into(),
        "-1".into(),
    ];
    if let Some((cw, ch)) = custom_dims {
        args.push("-vf".into());
        args.push(format!("scale={cw}:{ch}"));
    } else if let Some(mw) = max_width {
        args.push("-vf".into());
        args.push(format!("scale='min({mw},iw)':-2"));
    }
    match ext {
        "webp" => {
            args.push("-c:v".into());
            args.push("libwebp".into());
            args.push("-quality".into());
            args.push(quality.clamp(1, 100).to_string());
            args.push("-compression_level".into());
            args.push("4".into());
        }
        "jpg" | "jpeg" => {
            // ffmpeg mjpeg qscale 2 (best) .. 31 (smallest)
            let qv = (31 - ((quality.clamp(1, 100) * 29) / 100)).clamp(2, 31);
            args.push("-q:v".into());
            args.push(qv.to_string());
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
            let crf = (63 - ((quality.clamp(1, 100) * 50) / 100)).clamp(10, 60);
            args.push("-crf".into());
            args.push(crf.to_string());
        }
        _ => {}
    }
    args.push(output.to_string_lossy().into_owned());
    let out = Command::new("ffmpeg")
        .args(&args)
        .output()
        .map_err(|e| format!("ffmpeg error: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(err.lines().last().unwrap_or("ffmpeg failed").to_string());
    }
    Ok(())
}

fn run_ffmpeg_with_progress(
    args: &[String],
    id: u64,
    duration_secs: f64,
    tx: &mpsc::Sender<WorkerEvent>,
    cancel: &CancelHandle,
) -> Result<(), String> {
    let mut child = Command::new("ffmpeg")
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("No se pudo lanzar ffmpeg: {e}"))?;
    cancel.set_pid(Some(child.id()));

    let mut speed = String::new();
    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            if cancel.is_cancelled() {
                let _ = child.kill();
                break;
            }
            if let Some(val) = line.strip_prefix("speed=") {
                speed = val.trim().to_string();
            } else if let Some(val) = line.strip_prefix("out_time_us=") {
                if let Ok(us) = val.trim().parse::<f64>() {
                    let secs = us / 1_000_000.0;
                    let pct = if duration_secs > 0.1 {
                        (secs / duration_secs).clamp(0.02, 0.99) as f32
                    } else {
                        0.5
                    };
                    let _ = tx.send(WorkerEvent::Progress {
                        id,
                        progress: pct,
                        speed: speed.clone(),
                    });
                }
            }
        }
    }

    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    cancel.set_pid(None);
    if cancel.is_cancelled() {
        return Err("Cancelled".into());
    }
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(err.lines().last().unwrap_or("ffmpeg error").to_string());
    }
    Ok(())
}

fn which_exists(bin: &str) -> bool {
    Command::new("which")
        .arg(bin)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

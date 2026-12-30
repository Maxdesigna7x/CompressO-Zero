mod compress;
mod config;
mod draw;
mod media;

use compress::{
    AudioBitrate, AudioChannels, AudioFormat, AudioTrackMode, CancelHandle, CompressSettings,
    FpsOption, ImageFormat, ImageMaxWidth, PresetKind, Resolution, VideoCodec, VideoFormat,
    WorkerEvent, spawn_batch,
};
use config::{AppConfig, HistoryEntry, HistoryStore, Theme, load_config, load_history, save_config, save_history};
use draw::{DANGER, PRIMARY, PRIMARY_HOVER, Palette, SUCCESS, blit_fit, circle, dashed_rect, dim_overlay, draw_curved_arrow, draw_drop_icon, draw_logo, rounded_border};
use media::{HwEncoders, ItemStatus, MediaItem, MediaKind, format_bytes, parse_drop_uris, probe_media};
use randy_wayland::{
    Action, App, Input, Options, Ui,
    paint::{Canvas, Rect},
};
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const TITLEBAR_H: i32 = 52;
const BTN_LEFT: u32 = 272;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Modal {
    None,
    Settings,
    History,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BatchFilter {
    All,
    Video,
    Image,
    Audio,
}

#[derive(Clone, Copy)]
enum HitAction {
    TitleDrag,
    WinMin,
    WinMax,
    WinClose,
    ToggleTheme,
    OpenSettings,
    OpenHistory,
    CloseModal,
    PickFiles,
    ExitToDropzone,
    Reconfigure,
    SelectItem(usize),
    RemoveItem(usize),
    SetFilter(BatchFilter),
    SetPreset(PresetKind),
    // Video
    SetVideoFormat(VideoFormat),
    SetVideoCodec(VideoCodec),
    SetResolution(Resolution),
    SetFps(FpsOption),
    SetVideoAudio(AudioTrackMode),
    // Image
    SetImageFormat(ImageFormat),
    SetImageMaxWidth(ImageMaxWidth),
    // Audio
    SetAudioFormat(AudioFormat),
    SetAudioBitrate(AudioBitrate),
    SetAudioChannels(AudioChannels),
    // Toggles & sliders
    ToggleTargetSize,
    ToggleHwAccel,
    ToggleStripMeta,
    QualitySlider(Rect),
    TargetSlider(Rect),
    CompareSlider(Rect),
    // Compression & Save
    StartCompression,
    CancelCompression,
    SaveAll,
    SaveAsSingle,
    OpenOutputFolder,
    // Settings modal
    CycleThreads,
    ClearHistory,
    OpenHistoryPath(usize),
}

struct Hit {
    rect: Rect,
    action: HitAction,
}

enum BgMsg {
    Probed(Vec<MediaItem>),
    HwDetected(HwEncoders),
    PickedFiles(Vec<PathBuf>),
    SavedAs { id: u64, dest: PathBuf },
}

struct CompressOApp {
    cfg: AppConfig,
    history: HistoryStore,
    settings: CompressSettings,
    hw: HwEncoders,
    items: Vec<MediaItem>,
    selected: usize,
    filter: BatchFilter,
    modal: Modal,
    next_id: u64,
    is_compressing: bool,
    is_completed: bool,
    cancel: Option<CancelHandle>,
    worker_rx: Option<mpsc::Receiver<WorkerEvent>>,
    bg_tx: mpsc::Sender<BgMsg>,
    bg_rx: mpsc::Receiver<BgMsg>,
    hits: Vec<Hit>,
    dragging_slider: Option<HitAction>,
    compare_pos: f32,
    scroll_y: i32,
    toast: Option<(String, Instant, u32)>,
    startup_ms: f64,
    start_instant: Instant,
}

impl CompressOApp {
    fn new(initial_paths: Vec<PathBuf>, start_instant: Instant) -> Self {
        let cfg = load_config();
        let history = load_history();
        let mut settings = CompressSettings::default();
        settings.hardware_accel = cfg.hardware_accel;
        settings.strip_metadata = cfg.strip_metadata;
        settings.cpu_threads = cfg.cpu_threads;

        let (bg_tx, bg_rx) = mpsc::channel();
        // Detect hardware encoders off the UI thread so startup stays <5ms
        let tx_hw = bg_tx.clone();
        std::thread::spawn(move || {
            let hw = HwEncoders::detect();
            let _ = tx_hw.send(BgMsg::HwDetected(hw));
        });

        let mut app = Self {
            cfg,
            history,
            settings,
            hw: HwEncoders::default(),
            items: Vec::new(),
            selected: 0,
            filter: BatchFilter::All,
            modal: Modal::None,
            next_id: 1,
            is_compressing: false,
            is_completed: false,
            cancel: None,
            worker_rx: None,
            bg_tx,
            bg_rx,
            hits: Vec::new(),
            dragging_slider: None,
            compare_pos: 0.5,
            scroll_y: 0,
            toast: None,
            startup_ms: 0.0,
            start_instant,
        };
        if !initial_paths.is_empty() {
            app.add_paths(initial_paths);
        }
        app
    }

    fn set_toast(&mut self, msg: impl Into<String>, col: u32) {
        self.toast = Some((msg.into(), Instant::now() + Duration::from_secs(4), col));
    }

    fn add_paths(&mut self, paths: Vec<PathBuf>) {
        let valid: Vec<(u64, PathBuf)> = paths
            .into_iter()
            .filter(|p| p.is_file() && MediaKind::from_path(p).is_some())
            .map(|p| {
                let id = self.next_id;
                self.next_id += 1;
                (id, p)
            })
            .collect();
        if valid.is_empty() {
            self.set_toast("No supported media files found", DANGER);
            return;
        }
        self.is_completed = false;
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let mut probed = Vec::new();
            for (id, p) in valid {
                if let Some(item) = probe_media(id, p) {
                    probed.push(item);
                }
            }
            let _ = tx.send(BgMsg::Probed(probed));
        });
    }

    fn open_file_dialog(&self) {
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            if let Some(files) = rfd::FileDialog::new()
                .set_title("Select media to compress")
                .add_filter(
                    "Media files",
                    &[
                        "mp4", "mkv", "mov", "webm", "avi", "m4v", "png", "jpg", "jpeg", "webp",
                        "gif", "avif", "mp3", "wav", "flac", "ogg", "opus", "aac", "m4a",
                    ],
                )
                .pick_files()
            {
                let _ = tx.send(BgMsg::PickedFiles(files));
            }
        });
    }

    fn start_compression(&mut self) {
        if self.items.is_empty() || self.is_compressing {
            return;
        }
        self.is_compressing = true;
        self.is_completed = false;
        for item in &mut self.items {
            item.status = ItemStatus::Idle;
            item.compressed_preview = None;
        }
        let (tx, rx) = mpsc::channel();
        let cancel = CancelHandle::new();
        self.worker_rx = Some(rx);
        self.cancel = Some(cancel.clone());
        spawn_batch(
            self.items.clone(),
            self.settings.clone(),
            self.hw.clone(),
            tx,
            cancel,
        );
    }

    fn cancel_compression(&mut self) {
        if let Some(c) = self.cancel.take() {
            c.cancel();
        }
        self.is_compressing = false;
        self.set_toast("Compression cancelled", DANGER);
    }

    fn save_all(&mut self) {
        let mut saved_count = 0usize;
        let now_ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        for item in &mut self.items {
            if let ItemStatus::Done {
                output_path,
                output_size,
                saved_path,
            } = &mut item.status
            {
                let ext = output_path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("bin");
                let stem = item
                    .path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "output".into());
                let parent = item.path.parent().unwrap_or_else(|| std::path::Path::new("."));
                let mut dest = parent.join(format!("{stem}{}.{ext}", self.cfg.output_suffix));
                let mut idx = 1u32;
                while dest.exists() {
                    dest = parent.join(format!("{stem}{}_{idx}.{ext}", self.cfg.output_suffix));
                    idx += 1;
                }
                if std::fs::copy(&*output_path, &dest).is_ok() {
                    *saved_path = Some(dest.clone());
                    saved_count += 1;
                    self.history.entries.insert(
                        0,
                        HistoryEntry {
                            file_name: item.name.clone(),
                            kind: item.kind.label().into(),
                            original_bytes: item.original_size,
                            compressed_bytes: *output_size,
                            output_path: dest.to_string_lossy().into_owned(),
                            timestamp: now_ts,
                        },
                    );
                }
            }
        }
        self.history.entries.truncate(50);
        save_history(&self.history);
        if saved_count > 0 {
            self.set_toast(format!("Saved {saved_count} file(s) next to original"), SUCCESS);
        }
    }

    fn save_as_single(&self) {
        let Some(item) = self.items.get(self.selected) else {
            return;
        };
        let ItemStatus::Done { output_path, .. } = &item.status else {
            return;
        };
        let ext = output_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("bin")
            .to_string();
        let stem = item
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "output".into());
        let suggested = format!("{stem}{}.{ext}", self.cfg.output_suffix);
        let src = output_path.clone();
        let id = item.id;
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            if let Some(dest) = rfd::FileDialog::new()
                .set_file_name(&suggested)
                .save_file()
            {
                if std::fs::copy(&src, &dest).is_ok() {
                    let _ = tx.send(BgMsg::SavedAs { id, dest });
                }
            }
        });
    }

    fn open_output_folder(&self) {
        let Some(item) = self.items.get(self.selected) else {
            return;
        };
        let dir = match &item.status {
            ItemStatus::Done {
                saved_path: Some(p),
                ..
            } => p.parent().unwrap_or(p),
            ItemStatus::Done { output_path, .. } => output_path.parent().unwrap_or(output_path),
            _ => item.path.parent().unwrap_or(&item.path),
        };
        let _ = Command::new("xdg-open").arg(dir).spawn();
    }

    fn active_kind(&self) -> MediaKind {
        self.items
            .get(self.selected)
            .map(|i| i.kind)
            .unwrap_or(MediaKind::Video)
    }

    fn filtered_indices(&self) -> Vec<usize> {
        self.items
            .iter()
            .enumerate()
            .filter(|(_, item)| match self.filter {
                BatchFilter::All => true,
                BatchFilter::Video => item.kind == MediaKind::Video,
                BatchFilter::Image => item.kind == MediaKind::Image,
                BatchFilter::Audio => item.kind == MediaKind::Audio,
            })
            .map(|(i, _)| i)
            .collect()
    }

    fn update_slider(&mut self, action: HitAction, mx: i32) {
        match action {
            HitAction::QualitySlider(r) => {
                let t = ((mx - r.0) as f32 / r.2.max(1) as f32).clamp(0.0, 1.0);
                match self.active_kind() {
                    MediaKind::Video => {
                        // Left = Smaller (CRF 42), Right = Better Quality (CRF 18)
                        self.settings.video_crf = (42.0 - t * 24.0).round() as u32;
                    }
                    MediaKind::Image => {
                        self.settings.image_quality = (10.0 + t * 90.0).round() as u32;
                    }
                    MediaKind::Audio => {}
                }
            }
            HitAction::TargetSlider(r) => {
                let t = ((mx - r.0) as f32 / r.2.max(1) as f32).clamp(0.0, 1.0);
                match self.active_kind() {
                    MediaKind::Video => {
                        self.settings.video_target_mb = (1.0 + t * 99.0).round() as u32;
                    }
                    MediaKind::Image => {
                        self.settings.image_target_kb = (25.0 + t * 1975.0).round() as u32;
                    }
                    MediaKind::Audio => {}
                }
            }
            HitAction::CompareSlider(r) => {
                self.compare_pos = ((mx - r.0) as f32 / r.2.max(1) as f32).clamp(0.05, 0.95);
            }
            _ => {}
        }
    }

    fn handle_click(&mut self, u: &mut Ui, action: HitAction) {
        match action {
            HitAction::TitleDrag => u.action = Action::Move,
            HitAction::WinMin => u.action = Action::Min,
            HitAction::WinMax => u.action = Action::Max,
            HitAction::WinClose => u.quit = true,
            HitAction::ToggleTheme => {
                self.cfg.theme = match self.cfg.theme {
                    Theme::Dark => Theme::Light,
                    Theme::Light => Theme::Dark,
                };
                save_config(&self.cfg);
            }
            HitAction::OpenSettings => {
                self.modal = if self.modal == Modal::Settings {
                    Modal::None
                } else {
                    Modal::Settings
                };
            }
            HitAction::OpenHistory => {
                self.modal = if self.modal == Modal::History {
                    Modal::None
                } else {
                    Modal::History
                };
            }
            HitAction::CloseModal => self.modal = Modal::None,
            HitAction::PickFiles => self.open_file_dialog(),
            HitAction::ExitToDropzone => {
                if self.is_compressing {
                    self.cancel_compression();
                }
                self.items.clear();
                self.selected = 0;
                self.is_completed = false;
            }
            HitAction::Reconfigure => {
                self.is_completed = false;
                for item in &mut self.items {
                    item.status = ItemStatus::Idle;
                    item.compressed_preview = None;
                }
            }
            HitAction::SelectItem(idx) => {
                if idx < self.items.len() {
                    self.selected = idx;
                }
            }
            HitAction::RemoveItem(idx) => {
                if idx < self.items.len() && !self.is_compressing {
                    self.items.remove(idx);
                    if self.selected >= self.items.len() && !self.items.is_empty() {
                        self.selected = self.items.len() - 1;
                    }
                    if self.items.is_empty() {
                        self.is_completed = false;
                    }
                }
            }
            HitAction::SetFilter(f) => self.filter = f,
            HitAction::SetPreset(p) => self.settings.apply_preset(p),
            HitAction::SetVideoFormat(v) => self.settings.video_format = v,
            HitAction::SetVideoCodec(v) => self.settings.video_codec = v,
            HitAction::SetResolution(v) => self.settings.video_resolution = v,
            HitAction::SetFps(v) => self.settings.video_fps = v,
            HitAction::SetVideoAudio(v) => self.settings.video_audio = v,
            HitAction::SetImageFormat(v) => self.settings.image_format = v,
            HitAction::SetImageMaxWidth(v) => self.settings.image_max_width = v,
            HitAction::SetAudioFormat(v) => self.settings.audio_format = v,
            HitAction::SetAudioBitrate(v) => self.settings.audio_bitrate = v,
            HitAction::SetAudioChannels(v) => self.settings.audio_channels = v,
            HitAction::ToggleTargetSize => {
                self.settings.use_target_size = !self.settings.use_target_size;
                if self.settings.use_target_size {
                    self.settings.preset = PresetKind::TargetSize;
                }
            }
            HitAction::ToggleHwAccel => {
                self.settings.hardware_accel = !self.settings.hardware_accel;
                self.cfg.hardware_accel = self.settings.hardware_accel;
                save_config(&self.cfg);
            }
            HitAction::ToggleStripMeta => {
                self.settings.strip_metadata = !self.settings.strip_metadata;
                self.cfg.strip_metadata = self.settings.strip_metadata;
                save_config(&self.cfg);
            }
            HitAction::QualitySlider(r)
            | HitAction::TargetSlider(r)
            | HitAction::CompareSlider(r) => {
                self.dragging_slider = Some(action);
                self.update_slider(action, u.cursor.0);
                let _ = r;
            }
            HitAction::StartCompression => self.start_compression(),
            HitAction::CancelCompression => self.cancel_compression(),
            HitAction::SaveAll => self.save_all(),
            HitAction::SaveAsSingle => self.save_as_single(),
            HitAction::OpenOutputFolder => self.open_output_folder(),
            HitAction::CycleThreads => {
                self.cfg.cpu_threads = match self.cfg.cpu_threads {
                    0 => 2,
                    2 => 4,
                    4 => 8,
                    _ => 0,
                };
                self.settings.cpu_threads = self.cfg.cpu_threads;
                save_config(&self.cfg);
            }
            HitAction::ClearHistory => {
                self.history.entries.clear();
                save_history(&self.history);
                self.set_toast("History cleared", PRIMARY);
            }
            HitAction::OpenHistoryPath(idx) => {
                if let Some(e) = self.history.entries.get(idx) {
                    let p = PathBuf::from(&e.output_path);
                    let dir = p.parent().unwrap_or(&p);
                    let _ = Command::new("xdg-open").arg(dir).spawn();
                }
            }
        }
        u.dirty();
    }

    fn push_hit(&mut self, rect: Rect, action: HitAction) {
        self.hits.push(Hit { rect, action });
    }

    fn draw_pill(
        &mut self,
        c: &mut Canvas,
        u: &Ui,
        pal: &Palette,
        rect: Rect,
        label: &str,
        active: bool,
        action: HitAction,
    ) {
        let hovered = rect.has(u.cursor.0, u.cursor.1);
        let (bg, fg, border) = if active {
            (PRIMARY, 0x000000, PRIMARY)
        } else if hovered {
            (pal.pill_hover, pal.text, pal.border_hover)
        } else {
            (pal.pill_bg, pal.muted, pal.border)
        };
        rounded_border(c, rect, 8, bg, border, 1);
        c.center(rect, label, if active { 213 } else { 113 }, fg);
        self.push_hit(rect, action);
    }

    fn draw_toggle(
        &mut self,
        c: &mut Canvas,
        u: &Ui,
        pal: &Palette,
        rect: Rect,
        label: &str,
        on: bool,
        action: HitAction,
    ) {
        let hovered = rect.has(u.cursor.0, u.cursor.1);
        c.left(
            Rect(rect.0, rect.1, rect.2 - 52, rect.3),
            label,
            113,
            if hovered { pal.text } else { pal.muted },
        );
        let sw = Rect(rect.0 + rect.2 - 42, rect.1 + (rect.3 - 22) / 2, 42, 22);
        c.rounded(sw, 11, if on { PRIMARY } else { pal.track });
        let knob_x = if on { sw.0 + sw.2 - 11 } else { sw.0 + 11 };
        circle(c, knob_x, sw.1 + 11, 8, 0xffffff);
        self.push_hit(rect, action);
    }

    fn draw_slider(
        &mut self,
        c: &mut Canvas,
        pal: &Palette,
        rect: Rect,
        t: f32,
        action: HitAction,
    ) {
        let cy = rect.1 + rect.3 / 2;
        let track = Rect(rect.0, cy - 3, rect.2, 6);
        c.rounded(track, 3, pal.track);
        let fill_w = ((rect.2 as f32) * t.clamp(0.0, 1.0)).round() as i32;
        if fill_w > 0 {
            c.rounded(Rect(rect.0, cy - 3, fill_w.max(6), 6), 3, PRIMARY);
        }
        let thumb_x = rect.0 + fill_w;
        circle(c, thumb_x, cy, 8, PRIMARY);
        circle(c, thumb_x, cy, 4, 0xffffff);
        self.push_hit(rect, action);
    }

    fn draw_titlebar(&mut self, u: &Ui, c: &mut Canvas, pal: &Palette) {
        let bar = Rect(0, 0, u.width, TITLEBAR_H);
        c.rect(bar, pal.bg);
        c.rect(Rect(0, TITLEBAR_H - 1, u.width, 1), pal.border);

        // Logo
        draw_logo(c, 18, 12, pal.text);

        // Right controls: Theme, History, Settings, WinMin, WinMax, WinClose
        let mut rx = u.width - 16;
        let btn_y = 11;
        let btn_h = 30;

        for &(kind, act, is_close) in &[
            (2u8, HitAction::WinClose, true),
            (1u8, HitAction::WinMax, false),
            (0u8, HitAction::WinMin, false),
        ] {
            rx -= 32;
            let r = Rect(rx, btn_y, 28, btn_h);
            let hov = r.has(u.cursor.0, u.cursor.1);
            if hov {
                c.rounded(r, 8, if is_close { DANGER } else { pal.pill_hover });
            }
            let fg = if hov && is_close { 0xffffff } else { pal.muted };
            let (cx, cy) = r.mid();
            match kind {
                0 => c.line(cx - 5, cy, cx + 5, cy, 1.6, fg),
                1 => {
                    rounded_border(c, Rect(cx - 5, cy - 5, 10, 10), 2, if hov { pal.pill_hover } else { pal.bg }, fg, 1);
                }
                _ => {
                    c.line(cx - 4, cy - 4, cx + 4, cy + 4, 1.6, fg);
                    c.line(cx + 4, cy - 4, cx - 4, cy + 4, 1.6, fg);
                }
            }
            self.push_hit(r, act);
        }

        rx -= 12;
        c.rect(Rect(rx, 16, 1, 20), pal.border);
        rx -= 10;

        for &(label, act, active) in &[
            ("Settings", HitAction::OpenSettings, self.modal == Modal::Settings),
            ("History", HitAction::OpenHistory, self.modal == Modal::History),
            (
                if self.cfg.theme == Theme::Dark { "Light" } else { "Dark" },
                HitAction::ToggleTheme,
                false,
            ),
        ] {
            let bw = c.width(label, 113) + 22;
            rx -= bw + 6;
            let r = Rect(rx, btn_y, bw, btn_h);
            self.draw_pill(c, u, pal, r, label, active, act);
        }

        // Remaining empty titlebar space drags the window
        self.push_hit(Rect(0, 0, rx.max(180), TITLEBAR_H), HitAction::TitleDrag);
    }

    fn draw_dropzone(&mut self, u: &Ui, c: &mut Canvas, pal: &Palette) {
        let pad_x = (u.width / 8).clamp(48, 180);
        let pad_y = (u.height / 8).clamp(42, 110);
        let drop_r = Rect(
            pad_x,
            TITLEBAR_H + pad_y,
            u.width - pad_x * 2,
            u.height - TITLEBAR_H - pad_y * 2 - 44,
        );
        let hov = drop_r.has(u.cursor.0, u.cursor.1) && self.modal == Modal::None;
        c.rounded(drop_r, 18, if hov { pal.surface_alt } else { pal.surface });
        dashed_rect(c, drop_r, if hov { PRIMARY } else { pal.border_hover });

        let (cx, cy) = drop_r.mid();
        draw_drop_icon(c, cx, cy - 58, if hov { PRIMARY } else { pal.muted });
        c.center(
            Rect(drop_r.0 + 20, cy - 12, drop_r.2 - 40, 34),
            "Drop videos, images or audio here",
            222,
            pal.text,
        );
        c.center(
            Rect(drop_r.0 + 20, cy + 26, drop_r.2 - 40, 24),
            "or click to browse  ·  Ctrl+O to open  ·  Ctrl+V to paste",
            114,
            pal.muted,
        );

        // Supported format badges
        let formats = ["MP4", "MKV", "MOV", "WEBM", "PNG", "JPG", "WEBP", "AVIF", "GIF", "MP3", "FLAC"];
        let badge_w = 54;
        let gap = 8;
        let total_w = formats.len() as i32 * badge_w + (formats.len() as i32 - 1) * gap;
        let mut bx = cx - total_w / 2;
        let by = cy + 68;
        for fmt in formats {
            let br = Rect(bx, by, badge_w, 24);
            rounded_border(c, br, 6, pal.pill_bg, pal.border, 1);
            c.center(br, fmt, 111, pal.dim);
            bx += badge_w + gap;
        }

        self.push_hit(drop_r, HitAction::PickFiles);

        // Footer status bar showing real Zero performance & total saved
        let saved = format_bytes(self.history.total_saved());
        let hw_str = if self.hw.any() { "GPU NVENC/VAAPI Ready" } else { "CPU Optimized" };
        let footer = format!(
            "Wayland Native Zero Engine  ·  Startup {:.1} ms  ·  {}  ·  Total Saved: {}",
            self.startup_ms, hw_str, saved
        );
        c.center(
            Rect(20, u.height - 34, u.width - 40, 22),
            &footer,
            112,
            pal.dim,
        );
    }

    fn draw_workspace(&mut self, u: &Ui, c: &mut Canvas, pal: &Palette) {
        let pad = 22;
        let gap = 20;
        let top = TITLEBAR_H + pad;
        let avail_h = (u.height - top - pad).max(300);
        let right_w = (u.width * 36 / 100).clamp(340, 440);
        let left_w = (u.width - pad * 2 - gap - right_w).max(320);

        let left_r = Rect(pad, top, left_w, avail_h);
        let right_r = Rect(pad + left_w + gap, top, right_w, avail_h);

        // Left bordered panel (1-to-1 with MediaConfig.tsx border-2 border-zinc-800 rounded-xl)
        rounded_border(c, left_r, 14, pal.surface, pal.border, 2);
        self.draw_left_panel(u, c, pal, left_r);

        // Right settings panel
        rounded_border(c, right_r, 14, pal.surface, pal.border, 2);
        self.draw_right_panel(u, c, pal, right_r);
    }

    fn draw_left_panel(&mut self, u: &Ui, c: &mut Canvas, pal: &Palette, panel: Rect) {
        // Top bar inside left panel: Back button, Title/Filter tabs, Add More / Reconfigure
        let back_r = Rect(panel.0 + 16, panel.1 + 14, 84, 30);
        self.draw_pill(c, u, pal, back_r, "< Back", false, HitAction::ExitToDropzone);

        let add_r = Rect(panel.0 + panel.2 - 110, panel.1 + 14, 94, 30);
        if self.is_completed {
            self.draw_pill(c, u, pal, add_r, "Redo", false, HitAction::Reconfigure);
        } else if !self.is_compressing {
            self.draw_pill(c, u, pal, add_r, "+ Add", false, HitAction::PickFiles);
        }

        if self.items.len() > 1 {
            // Filter tabs centered (exact match to MediaConfig.tsx Tabs)
            let tabs = [
                ("All", BatchFilter::All),
                ("Video", BatchFilter::Video),
                ("Image", BatchFilter::Image),
                ("Audio", BatchFilter::Audio),
            ];
            let tw = 62;
            let total = tw * 4 + 12;
            let mut tx = panel.0 + (panel.2 - total) / 2;
            for (label, f) in tabs {
                self.draw_pill(
                    c,
                    u,
                    pal,
                    Rect(tx, panel.1 + 14, tw, 30),
                    label,
                    self.filter == f,
                    HitAction::SetFilter(f),
                );
                tx += tw + 4;
            }
            self.draw_batch_list(u, c, pal, Rect(panel.0 + 16, panel.1 + 58, panel.2 - 32, panel.3 - 74));
        } else if let Some(item) = self.items.first().cloned() {
            c.center(
                Rect(panel.0 + 110, panel.1 + 14, panel.2 - 220, 30),
                &item.name,
                214,
                pal.text,
            );
            self.draw_single_preview(
                u,
                c,
                pal,
                &item,
                Rect(panel.0 + 18, panel.1 + 56, panel.2 - 36, panel.3 - 74),
            );
        }
    }

    fn draw_single_preview(
        &mut self,
        _u: &Ui,
        c: &mut Canvas,
        pal: &Palette,
        item: &MediaItem,
        area: Rect,
    ) {
        let summary_h = match &item.status {
            ItemStatus::Done { .. } => 126,
            ItemStatus::Compressing { .. } => 72,
            ItemStatus::Error(_) => 54,
            ItemStatus::Idle => 42,
        };
        let prev_r = Rect(area.0, area.1, area.2, (area.3 - summary_h - 10).max(120));
        c.rounded(prev_r, 12, pal.bg);

        if let Some(bmp) = &item.preview {
            if let Some(after) = &item.compressed_preview {
                // Interactive Before / After Compare Slider (1-to-1 with MediaOutputCompareSlider.tsx)
                let fitted = blit_fit(c, prev_r.inset(8), bmp, None, None);
                let split_x = fitted.0 + ((fitted.2 as f32) * self.compare_pos).round() as i32;
                let _ = blit_fit(c, prev_r.inset(8), after, Some(split_x), None);
                c.line(split_x, fitted.1, split_x, fitted.1 + fitted.3, 2.0, PRIMARY);
                circle(c, split_x, fitted.1 + fitted.3 / 2, 12, PRIMARY);
                c.center(Rect(split_x - 12, fitted.1 + fitted.3 / 2 - 10, 24, 20), "<>", 212, 0x000000);
                // Labels
                let lb = Rect(fitted.0 + 10, fitted.1 + 10, 68, 22);
                c.rounded(lb, 6, 0x18181b);
                c.center(lb, "Before", 111, 0xffffff);
                let rb = Rect(fitted.0 + fitted.2 - 74, fitted.1 + 10, 64, 22);
                c.rounded(rb, 6, PRIMARY);
                c.center(rb, "After", 211, 0x000000);
                self.push_hit(fitted, HitAction::CompareSlider(fitted));
            } else {
                let _ = blit_fit(c, prev_r.inset(8), bmp, None, None);
            }
        } else {
            // Audio or no thumbnail placeholder
            let (cx, cy) = prev_r.mid();
            circle(c, cx, cy - 14, 34, pal.surface_alt);
            c.center(
                Rect(cx - 34, cy - 30, 68, 32),
                match item.kind {
                    MediaKind::Audio => "AUD",
                    MediaKind::Video => "VID",
                    MediaKind::Image => "IMG",
                },
                218,
                PRIMARY,
            );
            c.center(Rect(prev_r.0, cy + 28, prev_r.2, 24), item.kind.label(), 114, pal.muted);
        }

        // Bottom info / Result summary (1-to-1 with OutputSizeSummary.tsx!)
        let bot = Rect(area.0, prev_r.1 + prev_r.3 + 10, area.2, summary_h);
        match &item.status {
            ItemStatus::Idle => {
                c.center(bot, &item.info_summary(), 113, pal.muted);
            }
            ItemStatus::Compressing { progress, speed } => {
                let pct = (*progress * 100.0).round() as i32;
                c.left(
                    Rect(bot.0, bot.1 + 4, bot.2 - 120, 22),
                    &format!("Compressing... {pct}%"),
                    214,
                    PRIMARY,
                );
                c.right(
                    Rect(bot.0 + bot.2 - 120, bot.1 + 4, 120, 22),
                    speed,
                    113,
                    pal.muted,
                );
                let bar = Rect(bot.0, bot.1 + 34, bot.2, 10);
                c.rounded(bar, 5, pal.track);
                let fw = ((bar.2 as f32) * progress.clamp(0.02, 1.0)).round() as i32;
                c.rounded(Rect(bar.0, bar.1, fw.max(10), 10), 5, PRIMARY);
                c.center(Rect(bot.0, bot.1 + 50, bot.2, 20), &item.info_summary(), 112, pal.dim);
            }
            ItemStatus::Done {
                output_size,
                saved_path,
                ..
            } => {
                // Exact CompressO OutputSizeSummary layout: Old Size -> Curved Arrow -> New Size (Orange) + XX% smaller!
                let old_s = format_bytes(item.original_size);
                let new_s = format_bytes(*output_size);
                let cx = bot.0 + bot.2 / 2;
                c.right(Rect(bot.0, bot.1 + 8, bot.2 / 2 - 46, 30), &old_s, 220, pal.text);
                draw_curved_arrow(c, cx - 32, cx + 32, bot.1 + 24, pal.text);
                c.left(Rect(cx + 46, bot.1 + 6, bot.2 / 2 - 46, 34), &new_s, 224, PRIMARY);

                let diff = if item.original_size > 0 {
                    ((item.original_size as f64 - *output_size as f64) * 100.0)
                        / item.original_size as f64
                } else {
                    0.0
                };
                let pct_txt = if diff >= 0.0 {
                    format!("{:.1}% smaller", diff)
                } else {
                    format!("{:.1}% larger", -diff)
                };
                c.center(
                    Rect(bot.0, bot.1 + 46, bot.2, 42),
                    &pct_txt,
                    230,
                    if diff >= 0.0 { PRIMARY } else { DANGER },
                );
                let sub = if let Some(sp) = saved_path {
                    format!("Saved: {}", sp.file_name().unwrap_or_default().to_string_lossy())
                } else {
                    item.info_summary()
                };
                c.center(Rect(bot.0, bot.1 + 96, bot.2, 22), &sub, 112, pal.muted);
            }
            ItemStatus::Error(err) => {
                c.center(bot, &format!("Error: {err}"), 113, DANGER);
            }
        }
    }

    fn draw_batch_list(&mut self, u: &Ui, c: &mut Canvas, pal: &Palette, area: Rect) {
        let indices = self.filtered_indices();
        let row_h = 68;
        let gap = 8;
        let max_scroll = ((indices.len() as i32 * (row_h + gap)) - area.3).max(0);
        self.scroll_y = self.scroll_y.clamp(0, max_scroll);

        let mut y = area.1 - self.scroll_y;
        for idx in indices {
            let r = Rect(area.0, y, area.2, row_h);
            y += row_h + gap;
            if r.1 + r.3 < area.1 || r.1 > area.1 + area.3 {
                continue;
            }
            let item = &self.items[idx];
            let selected = idx == self.selected;
            let hov = r.has(u.cursor.0, u.cursor.1);
            rounded_border(
                c,
                r,
                10,
                if selected { pal.surface_alt } else { pal.bg },
                if selected {
                    PRIMARY
                } else if hov {
                    pal.border_hover
                } else {
                    pal.border
                },
                if selected { 2 } else { 1 },
            );

            // Thumbnail or badge
            let thumb_r = Rect(r.0 + 10, r.1 + 10, 48, 48);
            c.rounded(thumb_r, 8, pal.surface_alt);
            if let Some(bmp) = &item.preview {
                let _ = blit_fit(c, thumb_r.inset(2), bmp, None, None);
            } else {
                c.center(thumb_r, item.kind.label(), 111, PRIMARY);
            }

            // Filename & metadata
            let text_x = r.0 + 68;
            let text_w = r.2 - 190;
            c.left(Rect(text_x, r.1 + 10, text_w, 22), &item.name, 214, pal.text);
            c.left(Rect(text_x, r.1 + 36, text_w, 20), &item.info_summary(), 112, pal.muted);

            // Right status
            let stat_r = Rect(r.0 + r.2 - 116, r.1 + 12, 74, 44);
            match &item.status {
                ItemStatus::Idle => c.right(stat_r, "Ready", 112, pal.dim),
                ItemStatus::Compressing { progress, .. } => {
                    c.right(stat_r, &format!("{}%", (*progress * 100.0) as i32), 214, PRIMARY);
                }
                ItemStatus::Done { output_size, .. } => {
                    let pct = if item.original_size > 0 {
                        ((item.original_size as f64 - *output_size as f64) * 100.0)
                            / item.original_size as f64
                    } else {
                        0.0
                    };
                    c.right(
                        Rect(stat_r.0, stat_r.1, stat_r.2, 22),
                        &format_bytes(*output_size),
                        213,
                        PRIMARY,
                    );
                    c.right(
                        Rect(stat_r.0, stat_r.1 + 22, stat_r.2, 20),
                        &format!("-{:.0}%", pct.max(0.0)),
                        112,
                        SUCCESS,
                    );
                }
                ItemStatus::Error(_) => c.right(stat_r, "Error", 213, DANGER),
            }

            // Remove button
            let rm_r = Rect(r.0 + r.2 - 34, r.1 + 20, 24, 28);
            let rm_hov = rm_r.has(u.cursor.0, u.cursor.1);
            c.center(rm_r, "×", 116, if rm_hov { DANGER } else { pal.dim });
            self.push_hit(rm_r, HitAction::RemoveItem(idx));
            self.push_hit(Rect(r.0, r.1, r.2 - 36, r.3), HitAction::SelectItem(idx));
        }
    }

    fn draw_right_panel(&mut self, u: &Ui, c: &mut Canvas, pal: &Palette, panel: Rect) {
        let x = panel.0 + 18;
        let w = panel.2 - 36;
        let mut y = panel.1 + 16;

        c.left(Rect(x, y, w, 24), "Output Settings", 216, pal.text);
        y += 32;

        // Preset selector row
        c.left(Rect(x, y, w, 18), "Preset", 112, pal.dim);
        y += 22;
        let pw = (w - 18) / 4;
        for (i, p) in PresetKind::ALL.iter().enumerate() {
            let r = Rect(x + i as i32 * (pw + 6), y, pw, 30);
            self.draw_pill(c, u, pal, r, p.label(), self.settings.preset == *p, HitAction::SetPreset(*p));
        }
        y += 42;

        let kind = self.active_kind();
        match kind {
            MediaKind::Video => {
                // Quality vs Target Size toggle
                self.draw_toggle(
                    c,
                    u,
                    pal,
                    Rect(x, y, w, 28),
                    "Target File Size (MB)",
                    self.settings.use_target_size,
                    HitAction::ToggleTargetSize,
                );
                y += 34;

                if self.settings.use_target_size {
                    c.left(Rect(x, y, w / 2, 20), "Target Size", 113, pal.muted);
                    c.right(
                        Rect(x + w / 2, y, w / 2, 20),
                        &format!("{} MB", self.settings.video_target_mb),
                        214,
                        PRIMARY,
                    );
                    y += 22;
                    let t = (self.settings.video_target_mb.saturating_sub(1)) as f32 / 99.0;
                    self.draw_slider(c, pal, Rect(x, y, w, 26), t, HitAction::TargetSlider(Rect(x, y, w, 26)));
                    y += 34;
                } else {
                    c.left(Rect(x, y, w / 2, 20), "Compression Quality", 113, pal.muted);
                    c.right(
                        Rect(x + w / 2, y, w / 2, 20),
                        &format!("CRF {}", self.settings.video_crf),
                        214,
                        PRIMARY,
                    );
                    y += 22;
                    let t = (42.0 - self.settings.video_crf as f32) / 24.0;
                    self.draw_slider(c, pal, Rect(x, y, w, 26), t, HitAction::QualitySlider(Rect(x, y, w, 26)));
                    y += 34;
                }

                // Format
                c.left(Rect(x, y, w, 18), "Format", 112, pal.dim);
                y += 22;
                let fw = (w - 24) / 5;
                for (i, f) in VideoFormat::ALL.iter().enumerate() {
                    let r = Rect(x + i as i32 * (fw + 6), y, fw, 28);
                    self.draw_pill(c, u, pal, r, f.label(), self.settings.video_format == *f, HitAction::SetVideoFormat(*f));
                }
                y += 38;

                // Video Codec
                c.left(Rect(x, y, w, 18), "Video Codec", 112, pal.dim);
                y += 22;
                let cw = (w - 18) / 4;
                for (i, vc) in VideoCodec::ALL.iter().enumerate() {
                    let r = Rect(x + i as i32 * (cw + 6), y, cw, 28);
                    self.draw_pill(c, u, pal, r, vc.label(), self.settings.video_codec == *vc, HitAction::SetVideoCodec(*vc));
                }
                y += 38;

                // Resolution
                c.left(Rect(x, y, w, 18), "Resolution", 112, pal.dim);
                y += 22;
                for (i, res) in Resolution::ALL.iter().enumerate() {
                    let r = Rect(x + i as i32 * (cw + 6), y, cw, 28);
                    self.draw_pill(c, u, pal, r, res.label(), self.settings.video_resolution == *res, HitAction::SetResolution(*res));
                }
                y += 38;

                // FPS
                c.left(Rect(x, y, w, 18), "Frame Rate (FPS)", 112, pal.dim);
                y += 22;
                for (i, fps) in FpsOption::ALL.iter().enumerate() {
                    let r = Rect(x + i as i32 * (cw + 6), y, cw, 28);
                    self.draw_pill(c, u, pal, r, fps.label(), self.settings.video_fps == *fps, HitAction::SetFps(*fps));
                }
                y += 38;

                // Audio
                c.left(Rect(x, y, w, 18), "Audio", 112, pal.dim);
                y += 22;
                let aw = (w - 12) / 3;
                for (i, am) in AudioTrackMode::ALL.iter().enumerate() {
                    let r = Rect(x + i as i32 * (aw + 6), y, aw, 28);
                    self.draw_pill(c, u, pal, r, am.label(), self.settings.video_audio == *am, HitAction::SetVideoAudio(*am));
                }
                y += 38;

                // Hardware Acceleration
                let hw_label = if self.hw.any() {
                    "GPU Hardware Encoder (NVENC)"
                } else {
                    "GPU Hardware Encoder (N/A)"
                };
                self.draw_toggle(c, u, pal, Rect(x, y, w, 28), hw_label, self.settings.hardware_accel, HitAction::ToggleHwAccel);
                y += 32;
            }
            MediaKind::Image => {
                self.draw_toggle(
                    c,
                    u,
                    pal,
                    Rect(x, y, w, 28),
                    "Target File Size (KB)",
                    self.settings.use_target_size,
                    HitAction::ToggleTargetSize,
                );
                y += 34;

                if self.settings.use_target_size {
                    c.left(Rect(x, y, w / 2, 20), "Target Size", 113, pal.muted);
                    c.right(
                        Rect(x + w / 2, y, w / 2, 20),
                        &format!("{} KB", self.settings.image_target_kb),
                        214,
                        PRIMARY,
                    );
                    y += 22;
                    let t = (self.settings.image_target_kb.saturating_sub(25)) as f32 / 1975.0;
                    self.draw_slider(c, pal, Rect(x, y, w, 26), t, HitAction::TargetSlider(Rect(x, y, w, 26)));
                    y += 36;
                } else {
                    c.left(Rect(x, y, w / 2, 20), "Image Quality", 113, pal.muted);
                    c.right(
                        Rect(x + w / 2, y, w / 2, 20),
                        &format!("{}%", self.settings.image_quality),
                        214,
                        PRIMARY,
                    );
                    y += 22;
                    let t = (self.settings.image_quality.saturating_sub(10)) as f32 / 90.0;
                    self.draw_slider(c, pal, Rect(x, y, w, 26), t, HitAction::QualitySlider(Rect(x, y, w, 26)));
                    y += 36;
                }

                c.left(Rect(x, y, w, 18), "Output Format", 112, pal.dim);
                y += 22;
                let fw = (w - 24) / 5;
                for (i, f) in ImageFormat::ALL.iter().enumerate() {
                    let r = Rect(x + i as i32 * (fw + 6), y, fw, 30);
                    self.draw_pill(c, u, pal, r, f.label(), self.settings.image_format == *f, HitAction::SetImageFormat(*f));
                }
                y += 42;

                c.left(Rect(x, y, w, 18), "Max Width", 112, pal.dim);
                y += 22;
                for (i, mw) in ImageMaxWidth::ALL.iter().enumerate() {
                    let r = Rect(x + i as i32 * (fw + 6), y, fw, 30);
                    self.draw_pill(c, u, pal, r, mw.label(), self.settings.image_max_width == *mw, HitAction::SetImageMaxWidth(*mw));
                }
                y += 42;
            }
            MediaKind::Audio => {
                c.left(Rect(x, y, w, 18), "Output Format", 112, pal.dim);
                y += 22;
                let fw = (w - 24) / 5;
                for (i, f) in AudioFormat::ALL.iter().enumerate() {
                    let r = Rect(x + i as i32 * (fw + 6), y, fw, 30);
                    self.draw_pill(c, u, pal, r, f.label(), self.settings.audio_format == *f, HitAction::SetAudioFormat(*f));
                }
                y += 42;

                c.left(Rect(x, y, w, 18), "Bitrate", 112, pal.dim);
                y += 22;
                let bw = (w - 18) / 4;
                for (i, br) in AudioBitrate::ALL.iter().enumerate() {
                    let r = Rect(x + i as i32 * (bw + 6), y, bw, 30);
                    self.draw_pill(c, u, pal, r, br.label(), self.settings.audio_bitrate == *br, HitAction::SetAudioBitrate(*br));
                }
                y += 42;

                c.left(Rect(x, y, w, 18), "Channels", 112, pal.dim);
                y += 22;
                let cw = (w - 12) / 3;
                for (i, ch) in AudioChannels::ALL.iter().enumerate() {
                    let r = Rect(x + i as i32 * (cw + 6), y, cw, 30);
                    self.draw_pill(c, u, pal, r, ch.label(), self.settings.audio_channels == *ch, HitAction::SetAudioChannels(*ch));
                }
                y += 42;
            }
        }

        // Strip metadata toggle
        self.draw_toggle(
            c,
            u,
            pal,
            Rect(x, y, w, 28),
            "Strip EXIF / Metadata",
            self.settings.strip_metadata,
            HitAction::ToggleStripMeta,
        );

        // Bottom CTA button(s) pinned to bottom of right panel
        let cta_y = panel.1 + panel.3 - 62;
        if self.is_compressing {
            let r = Rect(x, cta_y, w, 44);
            let hov = r.has(u.cursor.0, u.cursor.1);
            c.rounded(r, 10, if hov { 0xdc2626 } else { DANGER });
            c.center(r, "Cancel Compression", 215, 0xffffff);
            self.push_hit(r, HitAction::CancelCompression);
        } else if self.is_completed {
            let half = (w - 8) / 2;
            let save_r = Rect(x, cta_y, half, 44);
            let hov1 = save_r.has(u.cursor.0, u.cursor.1);
            c.rounded(save_r, 10, if hov1 { PRIMARY_HOVER } else { PRIMARY });
            c.center(save_r, "Save", 215, 0x000000);
            self.push_hit(save_r, HitAction::SaveAll);

            let right_btn = Rect(x + half + 8, cta_y, half, 44);
            if self.items.len() == 1 {
                self.draw_pill(c, u, pal, right_btn, "Save As...", false, HitAction::SaveAsSingle);
            } else {
                self.draw_pill(c, u, pal, right_btn, "Open Folder", false, HitAction::OpenOutputFolder);
            }
        } else {
            let r = Rect(x, cta_y, w, 44);
            let hov = r.has(u.cursor.0, u.cursor.1);
            c.rounded(r, 10, if hov { PRIMARY_HOVER } else { PRIMARY });
            let label = if self.items.len() > 1 {
                format!("Compress {} Files  (Ctrl+Enter)", self.items.len())
            } else {
                "Compress  (Ctrl+Enter)".into()
            };
            c.center(r, &label, 215, 0x000000);
            self.push_hit(r, HitAction::StartCompression);
        }
    }

    fn draw_modal(&mut self, u: &Ui, c: &mut Canvas, pal: &Palette) {
        if self.modal == Modal::None {
            return;
        }
        dim_overlay(c, 165);
        let mw = 520.min(u.width - 60);
        let mh = 440.min(u.height - 90);
        let mr = Rect((u.width - mw) / 2, (u.height - mh) / 2, mw, mh);
        rounded_border(c, mr, 16, pal.surface, pal.border_hover, 2);

        let title = match self.modal {
            Modal::Settings => "Settings",
            Modal::History => "Compression History",
            Modal::None => "",
        };
        c.left(Rect(mr.0 + 22, mr.1 + 16, mr.2 - 80, 28), title, 218, pal.text);
        let close_r = Rect(mr.0 + mr.2 - 44, mr.1 + 14, 30, 30);
        self.draw_pill(c, u, pal, close_r, "×", false, HitAction::CloseModal);
        c.rect(Rect(mr.0 + 18, mr.1 + 52, mr.2 - 36, 1), pal.border);

        let x = mr.0 + 22;
        let w = mr.2 - 44;
        let mut y = mr.1 + 68;

        match self.modal {
            Modal::Settings => {
                self.draw_toggle(
                    c,
                    u,
                    pal,
                    Rect(x, y, w, 32),
                    "Dark Mode (OLED Black)",
                    self.cfg.theme == Theme::Dark,
                    HitAction::ToggleTheme,
                );
                y += 42;
                self.draw_toggle(
                    c,
                    u,
                    pal,
                    Rect(x, y, w, 32),
                    "Hardware Acceleration (NVENC / VAAPI)",
                    self.cfg.hardware_accel,
                    HitAction::ToggleHwAccel,
                );
                y += 42;
                self.draw_toggle(
                    c,
                    u,
                    pal,
                    Rect(x, y, w, 32),
                    "Strip EXIF & Metadata by default",
                    self.cfg.strip_metadata,
                    HitAction::ToggleStripMeta,
                );
                y += 46;

                let threads_lbl = if self.cfg.cpu_threads == 0 {
                    "CPU Threads: Auto (Click to change)".into()
                } else {
                    format!("CPU Threads: {} (Click to change)", self.cfg.cpu_threads)
                };
                self.draw_pill(c, u, pal, Rect(x, y, w, 34), &threads_lbl, false, HitAction::CycleThreads);
                y += 52;

                c.left(Rect(x, y, w, 22), "About CompressO Zero", 214, PRIMARY);
                y += 26;
                c.left(
                    Rect(x, y, w, 20),
                    "Rust + Wayland Direct (zero-engine)  ·  No WebKit / No GTK",
                    112,
                    pal.muted,
                );
                y += 22;
                c.left(
                    Rect(x, y, w, 20),
                    &format!("Cold Startup: {:.2} ms  ·  Output Suffix: {}", self.startup_ms, self.cfg.output_suffix),
                    112,
                    pal.dim,
                );
            }
            Modal::History => {
                c.left(
                    Rect(x, y, w - 90, 22),
                    &format!(
                        "{} files compressed  ·  Total saved: {}",
                        self.history.entries.len(),
                        format_bytes(self.history.total_saved())
                    ),
                    113,
                    PRIMARY,
                );
                self.draw_pill(c, u, pal, Rect(x + w - 76, y - 4, 76, 26), "Clear", false, HitAction::ClearHistory);
                y += 34;

                if self.history.entries.is_empty() {
                    c.center(Rect(x, y + 80, w, 30), "No compressions yet", 114, pal.dim);
                } else {
                    for (i, e) in self.history.entries.iter().take(6).enumerate() {
                        let rr = Rect(x, y, w, 44);
                        rounded_border(c, rr, 8, pal.bg, pal.border, 1);
                        c.left(Rect(rr.0 + 12, rr.1 + 4, rr.2 - 150, 20), &e.file_name, 213, pal.text);
                        c.left(
                            Rect(rr.0 + 12, rr.1 + 22, rr.2 - 150, 18),
                            &format!("{}  ->  {}", format_bytes(e.original_bytes), format_bytes(e.compressed_bytes)),
                            111,
                            pal.muted,
                        );
                        let saved_pct = if e.original_bytes > 0 {
                            ((e.original_bytes as f64 - e.compressed_bytes as f64) * 100.0)
                                / e.original_bytes as f64
                        } else {
                            0.0
                        };
                        c.right(
                            Rect(rr.0 + rr.2 - 126, rr.1 + 10, 114, 24),
                            &format!("-{:.0}%", saved_pct.max(0.0)),
                            213,
                            SUCCESS,
                        );
                        self.hits.push(Hit {
                            rect: rr,
                            action: HitAction::OpenHistoryPath(i),
                        });
                        y += 50;
                    }
                }
            }
            Modal::None => {}
        }
    }
}

impl App for CompressOApp {
    fn media_window(&self) -> bool {
        true
    }

    fn inhibit_idle(&self) -> bool {
        self.is_compressing
    }

    fn drop_files(&mut self, u: &mut Ui, uris: String) {
        let paths = parse_drop_uris(&uris);
        if !paths.is_empty() {
            self.add_paths(paths);
            u.dirty();
        }
    }

    fn input(&mut self, u: &mut Ui, event: Input) {
        match event {
            Input::Motion => {
                if let Some(drag) = self.dragging_slider {
                    self.update_slider(drag, u.cursor.0);
                }
                u.dirty();
            }
            Input::Button(BTN_LEFT, true) => {
                let (mx, my) = u.cursor;
                // Check hits in reverse order (topmost drawn wins)
                let mut found = None;
                for h in self.hits.iter().rev() {
                    if h.rect.has(mx, my) {
                        found = Some(h.action);
                        break;
                    }
                }
                if let Some(act) = found {
                    self.handle_click(u, act);
                } else if self.modal != Modal::None {
                    self.modal = Modal::None;
                    u.dirty();
                }
            }
            Input::Button(BTN_LEFT, false) => {
                self.dragging_slider = None;
            }
            Input::Wheel(delta) => {
                self.scroll_y = (self.scroll_y - delta * 24).max(0);
                u.dirty();
            }
            Input::Paste(text) => {
                let paths = parse_drop_uris(&text);
                if !paths.is_empty() {
                    self.add_paths(paths);
                    u.dirty();
                }
            }
            Input::Key(code, text) => {
                // Escape (code 1)
                if code == 1 {
                    if self.modal != Modal::None {
                        self.modal = Modal::None;
                    } else if !self.items.is_empty() && !self.is_compressing {
                        self.items.clear();
                        self.selected = 0;
                        self.is_completed = false;
                    }
                    u.dirty();
                } else if u.ctrl() && (text.eq_ignore_ascii_case("o") || code == 24) {
                    self.open_file_dialog();
                } else if u.ctrl() && (text.eq_ignore_ascii_case("v") || code == 47) {
                    u.action = Action::Paste;
                } else if u.ctrl() && code == 28 {
                    // Ctrl+Enter
                    self.start_compression();
                    u.dirty();
                } else if u.ctrl() && u.shift() && (text.eq_ignore_ascii_case("r") || code == 19) {
                    if self.is_completed {
                        self.handle_click(u, HitAction::Reconfigure);
                    }
                }
            }
            _ => {}
        }
    }

    fn draw(&mut self, u: &Ui, c: &mut Canvas, _slot: usize, _fresh: bool) {
        if self.startup_ms == 0.0 {
            self.startup_ms = self.start_instant.elapsed().as_secs_f64() * 1000.0;
        }
        self.hits.clear();
        let pal = Palette::for_theme(self.cfg.theme);
        c.rect(Rect(0, 0, u.width, u.height), pal.bg);

        self.draw_titlebar(u, c, &pal);

        if self.items.is_empty() {
            self.draw_dropzone(u, c, &pal);
        } else {
            self.draw_workspace(u, c, &pal);
        }

        self.draw_modal(u, c, &pal);

        // Toast notification
        if let Some((msg, until, col)) = &self.toast {
            if Instant::now() < *until {
                let tw = (c.width(msg, 113) + 36).min(u.width - 40);
                let tr = Rect((u.width - tw) / 2, u.height - 54, tw, 36);
                rounded_border(c, tr, 10, pal.surface_alt, *col, 2);
                c.center(tr, msg, 113, pal.text);
            }
        }
    }

    fn tick(&mut self, u: &mut Ui, now: Instant, _fds: &mut Vec<libc::pollfd>) -> Instant {
        let mut changed = false;

        while let Ok(msg) = self.bg_rx.try_recv() {
            match msg {
                BgMsg::HwDetected(hw) => {
                    self.hw = hw;
                    changed = true;
                }
                BgMsg::PickedFiles(paths) => {
                    self.add_paths(paths);
                    changed = true;
                }
                BgMsg::Probed(probed) => {
                    let was_empty = self.items.is_empty();
                    self.items.extend(probed);
                    if was_empty {
                        self.selected = 0;
                    }
                    changed = true;
                }
                BgMsg::SavedAs { id, dest } => {
                    if let Some(item) = self.items.iter_mut().find(|i| i.id == id) {
                        if let ItemStatus::Done { saved_path, .. } = &mut item.status {
                            *saved_path = Some(dest.clone());
                        }
                    }
                    self.set_toast(
                        format!("Saved as {}", dest.file_name().unwrap_or_default().to_string_lossy()),
                        SUCCESS,
                    );
                    changed = true;
                }
            }
        }

        let mut finished = false;
        if let Some(rx) = &self.worker_rx {
            while let Ok(ev) = rx.try_recv() {
                changed = true;
                match ev {
                    WorkerEvent::Progress { id, progress, speed } => {
                        if let Some(item) = self.items.iter_mut().find(|i| i.id == id) {
                            item.status = ItemStatus::Compressing { progress, speed };
                        }
                    }
                    WorkerEvent::Done {
                        id,
                        output_path,
                        output_size,
                        preview,
                    } => {
                        if let Some(item) = self.items.iter_mut().find(|i| i.id == id) {
                            item.compressed_preview = preview;
                            item.status = ItemStatus::Done {
                                output_path,
                                output_size,
                                saved_path: None,
                            };
                        }
                    }
                    WorkerEvent::Error { id, message } => {
                        if let Some(item) = self.items.iter_mut().find(|i| i.id == id) {
                            item.status = ItemStatus::Error(message);
                        }
                    }
                    WorkerEvent::AllDone => {
                        finished = true;
                    }
                }
            }
        }

        if finished {
            self.is_compressing = false;
            self.is_completed = true;
            self.worker_rx = None;
            self.cancel = None;
            self.set_toast("Compression completed!", SUCCESS);
        }

        if let Some((_, until, _)) = self.toast {
            if now >= until {
                self.toast = None;
                changed = true;
            }
        }

        if changed {
            u.dirty();
        }

        if self.is_compressing || self.toast.is_some() {
            now + Duration::from_millis(50)
        } else {
            now + Duration::from_millis(250)
        }
    }
}

fn configure_poppins_font() {
    if std::env::var_os("ZERO_FONT").is_some() {
        return;
    }
    let candidates = [
        PathBuf::from("assets/Poppins-Regular.ttf"),
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("../assets/Poppins-Regular.ttf")))
            .unwrap_or_default(),
        PathBuf::from("/home/randy/Projects/Blood/CompressO-Zero/assets/Poppins-Regular.ttf"),
    ];
    for c in candidates {
        if c.is_file() {
            // SAFETY: called at startup before spawning any threads.
            unsafe { std::env::set_var("ZERO_FONT", c) };
            return;
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let start = Instant::now();
    configure_poppins_font();

    let mut bench = None;
    let mut preview = None;
    let mut files = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--bench" => bench = Some(start),
            "--preview" => {
                if let Some(p) = args.next() {
                    preview = Some((start + Duration::from_millis(120), p));
                }
            }
            a if !a.starts_with('-') => files.push(PathBuf::from(a)),
            _ => {}
        }
    }

    let app = CompressOApp::new(files, start);
    randy_wayland::run(
        app,
        Options {
            title: "CompressO Zero",
            id: "org.zero.CompressO",
            size: (1180, 760),
            min: (900, 620),
            fixed: false,
            bench,
            preview,
        },
    )
}

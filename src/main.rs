mod compress;
mod config;
mod draw;
mod media;

use compress::{
    AudioBitrate, AudioChannels, AudioFormat, AudioTrackMode, CancelHandle, CompressSettings,
    FpsOption, ImageFormat, ImageMaxWidth, ResolutionPreset, SpeedOption, TransformMode,
    VideoCodec, VideoFormat, WorkerEvent, spawn_batch,
};
use config::{
    AppConfig, HistoryEntry, HistoryStore, Theme, load_config, load_history, save_config,
    save_history,
};
use draw::{
    DANGER, PRIMARY, PRIMARY_HOVER, Palette, SUCCESS, blit_fit_rounded, circle, dashed_rect,
    dim_overlay, draw_chevron_down, draw_close_circle, draw_curved_arrow, draw_drop_icon,
    draw_folder_icon, draw_info_circle, draw_logo, draw_reset_icon, draw_updown_chevrons,
    draw_zoom_icon, rounded_border,
};
use media::{
    HwEncoders, ItemStatus, MediaItem, MediaKind, PreviewBitmap, format_bytes, format_duration,
    parse_drop_uris, probe_media,
};

const APP_ICON_PNG: &[u8] = include_bytes!("../assets/icon-48.png");
use randy_wayland::{
    Action, App, Input, Options, Ui,
    paint::{Canvas, Rect},
};
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const TITLEBAR_H: i32 = 40;
const BTN_LEFT: u32 = 272;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Modal {
    None,
    Settings,
    History,
    FullInfo,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BatchFilter {
    All,
    Video,
    Image,
    Audio,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    Primary, // Video or Image or Audio
    Audio,   // Audio tab when editing Video
    Others,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResFocus {
    None,
    Width,
    Height,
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
    OpenFullInfo,
    CloseModal,
    PickFiles,
    ExitToDropzone,
    Reconfigure,
    OpenSourceFolder,
    SelectItem(usize),
    RemoveItem(usize),
    SetFilter(BatchFilter),
    // Right sidebar
    CyclePreset,
    SetSettingsTab(SettingsTab),
    SetQualityMode(bool), // false = Quality, true = Target Size
    ToggleLossless,
    QualitySlider(Rect),
    TargetSlider(Rect),
    CompareSlider(Rect),
    // Collapsible sections (left-toggle rows)
    ToggleSectionCodec,
    ToggleSectionHdr,
    ToggleSectionResolution,
    ToggleSectionTransform,
    ToggleSectionTrim,
    ToggleSectionSpeed,
    ToggleSectionFps,
    // Options inside sections
    SetVideoFormat(VideoFormat),
    SetVideoCodec(VideoCodec),
    SetResolutionPreset(ResolutionPreset),
    FocusResWidth,
    FocusResHeight,
    StepResWidth(i32),
    StepResHeight(i32),
    ResetResolution,
    SetTransform(TransformMode),
    SetSpeed(SpeedOption),
    SetTrimPreset(u32, u32),
    SetFps(FpsOption),
    SetVideoAudio(AudioTrackMode),
    SetImageFormat(ImageFormat),
    SetImageMaxWidth(ImageMaxWidth),
    SetAudioFormat(AudioFormat),
    SetAudioBitrate(AudioBitrate),
    SetAudioChannels(AudioChannels),
    ToggleHwAccel,
    ToggleStripMeta,
    // Actions
    StartCompression,
    CancelCompression,
    SaveAll,
    SaveAsSingle,
    OpenOutputFolder,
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
    settings_tab: SettingsTab,
    enable_fps_section: bool,
    res_focus: ResFocus,
    width_input: String,
    height_input: String,
    app_icon: Option<PreviewBitmap>,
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
    scroll_left: i32,
    scroll_right: i32,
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
        let tx_hw = bg_tx.clone();
        std::thread::spawn(move || {
            let hw = HwEncoders::detect();
            let _ = tx_hw.send(BgMsg::HwDetected(hw));
        });

        let app_icon = image::load_from_memory(APP_ICON_PNG)
            .ok()
            .map(|im| PreviewBitmap::from_dynamic_image(&im, 48, 48));

        let mut app = Self {
            cfg,
            history,
            settings,
            hw: HwEncoders::default(),
            items: Vec::new(),
            selected: 0,
            filter: BatchFilter::All,
            settings_tab: SettingsTab::Primary,
            enable_fps_section: false,
            res_focus: ResFocus::None,
            width_input: "1280".into(),
            height_input: "720".into(),
            app_icon,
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
            scroll_left: 0,
            scroll_right: 0,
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
                let parent = item
                    .path
                    .parent()
                    .unwrap_or_else(|| std::path::Path::new("."));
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
            self.set_toast(
                format!("Saved {saved_count} file(s) next to original"),
                SUCCESS,
            );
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

    fn open_source_folder(&self) {
        if let Some(item) = self.items.get(self.selected) {
            let dir = item.path.parent().unwrap_or(&item.path);
            let _ = Command::new("xdg-open").arg(dir).spawn();
        }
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

    fn active_aspect_ratio(&self) -> f64 {
        if let Some(item) = self.items.get(self.selected) {
            if item.display_width > 0 && item.display_height > 0 {
                return item.display_width as f64 / item.display_height as f64;
            }
            if item.width > 0 && item.height > 0 {
                return item.width as f64 / item.height as f64;
            }
        }
        16.0 / 9.0
    }

    fn round_even(v: f64) -> u32 {
        let n = v.round().clamp(16.0, 15360.0) as u32;
        ((n + 1) / 2) * 2
    }

    fn sync_resolution_from_media(&mut self) {
        if let Some(item) = self.items.get(self.selected) {
            let (w, h) = if item.display_width > 0 && item.display_height > 0 {
                (item.display_width, item.display_height)
            } else if item.width > 0 && item.height > 0 {
                (item.width, item.height)
            } else {
                (1280, 720)
            };
            self.settings.custom_width = w;
            self.settings.custom_height = h;
            self.width_input = w.to_string();
            self.height_input = h.to_string();
        }
    }

    fn set_width_and_sync(&mut self, w: u32, update_width_text: bool) {
        let w = w.clamp(16, 15360);
        let h = Self::round_even(w as f64 / self.active_aspect_ratio());
        self.settings.custom_width = w;
        self.settings.custom_height = h;
        if update_width_text {
            self.width_input = w.to_string();
        }
        self.height_input = h.to_string();
    }

    fn set_height_and_sync(&mut self, h: u32, update_height_text: bool) {
        let h = h.clamp(16, 15360);
        let w = Self::round_even(h as f64 * self.active_aspect_ratio());
        self.settings.custom_width = w;
        self.settings.custom_height = h;
        self.width_input = w.to_string();
        if update_height_text {
            self.height_input = h.to_string();
        }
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
                let pct = (t * 100.0).round() as u32;
                match self.active_kind() {
                    MediaKind::Video => self.settings.set_video_quality_pct(pct),
                    MediaKind::Image => self.settings.image_quality = pct.clamp(5, 100),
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
            HitAction::OpenFullInfo => {
                self.modal = if self.modal == Modal::FullInfo {
                    Modal::None
                } else {
                    Modal::FullInfo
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
            HitAction::OpenSourceFolder => self.open_source_folder(),
            HitAction::SelectItem(idx) => {
                if idx < self.items.len() {
                    self.selected = idx;
                    self.settings_tab = SettingsTab::Primary;
                    self.res_focus = ResFocus::None;
                    self.sync_resolution_from_media();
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
            HitAction::CyclePreset => {
                let next = self.settings.preset.next();
                self.settings.apply_preset(next);
            }
            HitAction::SetSettingsTab(t) => {
                self.settings_tab = t;
                self.scroll_right = 0;
            }
            HitAction::SetQualityMode(target) => {
                self.settings.use_target_size = target;
            }
            HitAction::ToggleLossless => {
                self.settings.lossless = !self.settings.lossless;
            }
            HitAction::ToggleSectionCodec => {
                self.settings.enable_codec = !self.settings.enable_codec;
            }
            HitAction::ToggleSectionHdr => {
                self.settings.enable_hdr_boost = !self.settings.enable_hdr_boost;
            }
            HitAction::ToggleSectionResolution => {
                self.settings.enable_resolution = !self.settings.enable_resolution;
                if self.settings.enable_resolution {
                    self.sync_resolution_from_media();
                } else {
                    self.res_focus = ResFocus::None;
                }
            }
            HitAction::ToggleSectionTransform => {
                self.settings.enable_transform = !self.settings.enable_transform;
            }
            HitAction::ToggleSectionTrim => {
                self.settings.enable_trim = !self.settings.enable_trim;
            }
            HitAction::ToggleSectionSpeed => {
                self.settings.enable_speed = !self.settings.enable_speed;
            }
            HitAction::ToggleSectionFps => {
                self.enable_fps_section = !self.enable_fps_section;
                if !self.enable_fps_section {
                    self.settings.video_fps = FpsOption::Original;
                }
            }
            HitAction::SetVideoFormat(v) => self.settings.video_format = v,
            HitAction::SetVideoCodec(v) => self.settings.video_codec = v,
            HitAction::SetResolutionPreset(p) => {
                self.res_focus = ResFocus::None;
                self.set_height_and_sync(p.height(), true);
            }
            HitAction::FocusResWidth => {
                self.res_focus = ResFocus::Width;
            }
            HitAction::FocusResHeight => {
                self.res_focus = ResFocus::Height;
            }
            HitAction::StepResWidth(delta) => {
                let next = (self.settings.custom_width as i32 + delta).max(16) as u32;
                self.set_width_and_sync(next, true);
            }
            HitAction::StepResHeight(delta) => {
                let next = (self.settings.custom_height as i32 + delta).max(16) as u32;
                self.set_height_and_sync(next, true);
            }
            HitAction::ResetResolution => {
                self.res_focus = ResFocus::None;
                self.sync_resolution_from_media();
            }
            HitAction::SetTransform(v) => self.settings.transform = v,
            HitAction::SetSpeed(v) => self.settings.speed = v,
            HitAction::SetTrimPreset(a, b) => {
                self.settings.trim_start_pct = a;
                self.settings.trim_end_pct = b;
            }
            HitAction::SetFps(v) => self.settings.video_fps = v,
            HitAction::SetVideoAudio(v) => self.settings.video_audio = v,
            HitAction::SetImageFormat(v) => self.settings.image_format = v,
            HitAction::SetImageMaxWidth(v) => self.settings.image_max_width = v,
            HitAction::SetAudioFormat(v) => self.settings.audio_format = v,
            HitAction::SetAudioBitrate(v) => self.settings.audio_bitrate = v,
            HitAction::SetAudioChannels(v) => self.settings.audio_channels = v,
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
            HitAction::QualitySlider(_)
            | HitAction::TargetSlider(_)
            | HitAction::CompareSlider(_) => {
                self.dragging_slider = Some(action);
                self.update_slider(action, u.cursor.0);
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
            (PRIMARY, 0xffffff, PRIMARY)
        } else if hovered {
            (pal.pill_hover, pal.text, pal.border_hover)
        } else {
            (pal.pill_bg, pal.muted, pal.border)
        };
        rounded_border(c, rect, 8, bg, border, 1);
        c.center(rect, label, if active { 212 } else { 112 }, fg);
        self.push_hit(rect, action);
    }

    /// CompressO's signature left-aligned toggle row: [Switch]  Label
    fn draw_left_toggle(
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
        let sw = Rect(rect.0, rect.1 + (rect.3 - 22) / 2, 40, 22);
        c.rounded(sw, 11, if on { PRIMARY } else { 0x2c2c30 });
        let knob_x = if on { sw.0 + sw.2 - 11 } else { sw.0 + 11 };
        circle(c, knob_x, sw.1 + 11, 8, 0xffffff);
        c.left(
            Rect(rect.0 + 50, rect.1, rect.2 - 50, rect.3),
            label,
            113,
            if on || hovered { pal.text } else { pal.muted },
        );
        self.push_hit(rect, action);
    }

    /// CompressO's signature chunky quality/target bar slider (height 36px, dark zinc fill, vertical thumb, orange value)
    fn draw_chunky_slider(
        &mut self,
        c: &mut Canvas,
        pal: &Palette,
        rect: Rect,
        t: f32,
        left_label: &str,
        right_value: &str,
        action: HitAction,
    ) {
        let t = t.clamp(0.0, 1.0);
        rounded_border(c, rect, 10, 0x09090b, pal.border, 1);
        let inner = rect.inset(2);
        let fill_w = ((inner.2 as f32) * t).round() as i32;
        if fill_w > 6 {
            c.rounded(Rect(inner.0, inner.1, fill_w, inner.3), 8, 0x252529);
        }
        // Vertical thumb indicator bar
        let thumb_x = (inner.0 + fill_w - 2).clamp(inner.0 + 4, inner.0 + inner.2 - 4);
        c.rounded(Rect(thumb_x - 1, inner.1 + 7, 3, inner.3 - 14), 1, 0xd4d4d8);
        c.left(Rect(rect.0 + 12, rect.1, rect.2 / 2, rect.3), left_label, 113, pal.muted);
        c.right(Rect(rect.0 + rect.2 / 2, rect.1, rect.2 / 2 - 12, rect.3), right_value, 213, PRIMARY);
        self.push_hit(rect, action);
    }

    fn draw_titlebar(&mut self, u: &Ui, c: &mut Canvas, pal: &Palette) {
        draw_logo(c, 16, 6, pal.text, self.app_icon.as_ref());

        let mut rx = u.width - 14;
        let btn_y = 6;
        let btn_h = 26;

        for &(kind, act, is_close) in &[
            (2u8, HitAction::WinClose, true),
            (1u8, HitAction::WinMax, false),
            (0u8, HitAction::WinMin, false),
        ] {
            rx -= 30;
            let r = Rect(rx, btn_y, 26, btn_h);
            let hov = r.has(u.cursor.0, u.cursor.1);
            if hov {
                c.rounded(r, 7, if is_close { DANGER } else { pal.pill_hover });
            }
            let fg = if hov && is_close { 0xffffff } else { pal.muted };
            let (cx, cy) = r.mid();
            match kind {
                0 => c.line(cx - 5, cy, cx + 5, cy, 1.5, fg),
                1 => {
                    rounded_border(
                        c,
                        Rect(cx - 4, cy - 4, 9, 9),
                        2,
                        if hov { pal.pill_hover } else { pal.bg },
                        fg,
                        1,
                    );
                }
                _ => {
                    c.line(cx - 4, cy - 4, cx + 4, cy + 4, 1.5, fg);
                    c.line(cx + 4, cy - 4, cx - 4, cy + 4, 1.5, fg);
                }
            }
            self.push_hit(r, act);
        }

        rx -= 10;
        c.rect(Rect(rx, 11, 1, 16), pal.border);
        rx -= 8;

        for &(label, act, active) in &[
            ("Settings", HitAction::OpenSettings, self.modal == Modal::Settings),
            ("History", HitAction::OpenHistory, self.modal == Modal::History),
            (
                if self.cfg.theme == Theme::Dark { "Light" } else { "Dark" },
                HitAction::ToggleTheme,
                false,
            ),
        ] {
            let bw = c.width(label, 112) + 18;
            rx -= bw + 6;
            let r = Rect(rx, btn_y, bw, btn_h);
            self.draw_pill(c, u, pal, r, label, active, act);
        }

        self.push_hit(Rect(0, 0, rx.max(180), TITLEBAR_H), HitAction::TitleDrag);
    }

    fn draw_dropzone(&mut self, u: &Ui, c: &mut Canvas, pal: &Palette) {
        let pad_x = (u.width / 8).clamp(48, 180);
        let pad_y = (u.height / 8).clamp(40, 100);
        let drop_r = Rect(
            pad_x,
            TITLEBAR_H + pad_y,
            u.width - pad_x * 2,
            u.height - TITLEBAR_H - pad_y * 2 - 40,
        );
        let hov = drop_r.has(u.cursor.0, u.cursor.1) && self.modal == Modal::None;
        c.rounded(drop_r, 18, if hov { pal.surface_alt } else { pal.surface });
        dashed_rect(c, drop_r, if hov { PRIMARY } else { pal.border_hover });

        let (cx, cy) = drop_r.mid();
        draw_drop_icon(c, cx, cy - 56, if hov { PRIMARY } else { pal.muted });
        c.center(
            Rect(drop_r.0 + 20, cy - 10, drop_r.2 - 40, 34),
            "Drop videos, images or audio here",
            222,
            pal.text,
        );
        c.center(
            Rect(drop_r.0 + 20, cy + 28, drop_r.2 - 40, 24),
            "or click to browse  ·  Ctrl+O to open  ·  Ctrl+V to paste",
            114,
            pal.muted,
        );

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

        let saved = format_bytes(self.history.total_saved());
        let hw_str = if self.hw.any() { "GPU NVENC/VAAPI Ready" } else { "CPU Optimized" };
        let footer = format!(
            "Wayland Native Zero Engine  ·  Startup {:.1} ms  ·  {}  ·  Total Saved: {}",
            self.startup_ms, hw_str, saved
        );
        c.center(Rect(20, u.height - 30, u.width - 40, 20), &footer, 112, pal.dim);
    }

    fn draw_workspace(&mut self, u: &Ui, c: &mut Canvas, pal: &Palette) {
        let pad = 16;
        let gap = 16;
        let top = TITLEBAR_H + 6;
        let avail_h = (u.height - top - pad).max(360);
        let right_w = (u.width * 31 / 100).clamp(320, 390);
        let left_w = (u.width - pad * 2 - gap - right_w).max(360);

        let left_r = Rect(pad, top, left_w, avail_h);
        let right_r = Rect(pad + left_w + gap, top, right_w, avail_h);

        // Exact CompressO pure-black cards with crisp subtle border
        rounded_border(c, left_r, 14, pal.surface, pal.border, 1);
        self.draw_left_panel(u, c, pal, left_r);

        rounded_border(c, right_r, 14, pal.surface, pal.border, 1);
        self.draw_right_panel(u, c, pal, right_r);
    }

    fn draw_left_panel(&mut self, u: &Ui, c: &mut Canvas, pal: &Palette, panel: Rect) {
        if self.items.len() > 1 {
            // Batch mode header
            let back_r = Rect(panel.0 + 16, panel.1 + 14, 78, 30);
            self.draw_pill(c, u, pal, back_r, "Clear", false, HitAction::ExitToDropzone);

            let tabs = [
                ("All", BatchFilter::All),
                ("Video", BatchFilter::Video),
                ("Image", BatchFilter::Image),
                ("Audio", BatchFilter::Audio),
            ];
            let tw = 58;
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

            let add_r = Rect(panel.0 + panel.2 - 114, panel.1 + 14, 98, 30);
            if self.is_completed {
                self.draw_pill(c, u, pal, add_r, "Redo", false, HitAction::Reconfigure);
            } else if !self.is_compressing {
                self.draw_pill(c, u, pal, add_r, "+ Add more", false, HitAction::PickFiles);
            }
            self.draw_batch_list(
                u,
                c,
                pal,
                Rect(panel.0 + 16, panel.1 + 58, panel.2 - 32, panel.3 - 74),
            );
            return;
        }

        let Some(item) = self.items.first().cloned() else {
            return;
        };

        // Top-left: (x) [Filename pill] + [Folder icon] — exact 1-to-1 match to CompressO!
        let close_r = Rect(panel.0 + 18, panel.1 + 16, 28, 28);
        let close_hov = close_r.has(u.cursor.0, u.cursor.1);
        draw_close_circle(
            c,
            close_r.0 + 14,
            close_r.1 + 14,
            if close_hov { pal.text } else { pal.muted },
        );
        self.push_hit(close_r, HitAction::ExitToDropzone);

        let name_pill_w = (c.width(&item.name, 113) + 26).clamp(110, 210);
        let name_pill = Rect(panel.0 + 50, panel.1 + 16, name_pill_w, 28);
        c.rounded(name_pill, 14, pal.surface_alt);
        c.left(Rect(name_pill.0 + 12, name_pill.1, name_pill.2 - 24, name_pill.3), &item.name, 113, pal.text);

        let folder_r = Rect(name_pill.0 + name_pill.2 + 8, panel.1 + 16, 28, 28);
        let folder_hov = folder_r.has(u.cursor.0, u.cursor.1);
        draw_folder_icon(
            c,
            folder_r.0 + 14,
            folder_r.1 + 14,
            if folder_hov { pal.text } else { pal.muted },
        );
        self.push_hit(folder_r, HitAction::OpenSourceFolder);

        // Top-right: "+ Add more" pill (or "Redo" after completion)
        let add_r = Rect(panel.0 + panel.2 - 118, panel.1 + 16, 100, 30);
        if self.is_completed {
            self.draw_pill(c, u, pal, add_r, "Redo", false, HitAction::Reconfigure);
        } else if !self.is_compressing {
            self.draw_pill(c, u, pal, add_r, "+ Add more", false, HitAction::PickFiles);
        }

        // Main preview area + bottom metadata strip
        self.draw_single_preview(
            u,
            c,
            pal,
            &item,
            Rect(panel.0 + 22, panel.1 + 60, panel.2 - 44, panel.3 - 76),
        );
    }

    fn draw_single_preview(
        &mut self,
        u: &Ui,
        c: &mut Canvas,
        pal: &Palette,
        item: &MediaItem,
        area: Rect,
    ) {
        let bottom_h = match &item.status {
            ItemStatus::Done { .. } => 124,
            ItemStatus::Compressing { .. } => 72,
            ItemStatus::Error(_) => 54,
            ItemStatus::Idle => 62,
        };
        let prev_r = Rect(area.0, area.1, area.2, (area.3 - bottom_h - 14).max(160));

        if let Some(bmp) = &item.preview {
            let fitted = if let Some(after) = &item.compressed_preview {
                let f = blit_fit_rounded(c, prev_r, bmp, 18, None, None);
                let split_x = f.0 + ((f.2 as f32) * self.compare_pos).round() as i32;
                let _ = blit_fit_rounded(c, prev_r, after, 18, Some(split_x), None);
                c.line(split_x, f.1, split_x, f.1 + f.3, 2.0, PRIMARY);
                circle(c, split_x, f.1 + f.3 / 2, 12, PRIMARY);
                c.center(Rect(split_x - 12, f.1 + f.3 / 2 - 10, 24, 20), "<>", 212, 0x000000);
                let lb = Rect(f.0 + 10, f.1 + 10, 62, 22);
                c.rounded(lb, 6, 0x18181b);
                c.center(lb, "Before", 111, 0xffffff);
                let rb = Rect(f.0 + f.2 - 66, f.1 + 10, 56, 22);
                c.rounded(rb, 6, PRIMARY);
                c.center(rb, "After", 211, 0xffffff);
                self.push_hit(f, HitAction::CompareSlider(f));
                f
            } else {
                blit_fit_rounded(c, prev_r, bmp, 18, None, None)
            };

            // Bottom-right overlay (i) & zoom buttons inside preview (exact match to original CompressO!)
            if fitted.2 > 80 && fitted.3 > 60 {
                let info_r = Rect(fitted.0 + fitted.2 - 60, fitted.1 + fitted.3 - 34, 24, 24);
                let zoom_r = Rect(fitted.0 + fitted.2 - 32, fitted.1 + fitted.3 - 34, 24, 24);
                circle(c, info_r.0 + 12, info_r.1 + 12, 12, 0x18181b);
                draw_info_circle(c, info_r.0 + 12, info_r.1 + 12, 0xffffff);
                self.push_hit(info_r, HitAction::OpenFullInfo);

                circle(c, zoom_r.0 + 12, zoom_r.1 + 12, 12, 0x18181b);
                draw_zoom_icon(c, zoom_r.0 + 12, zoom_r.1 + 12, 0xffffff);
                self.push_hit(zoom_r, HitAction::OpenFullInfo);
            }
        } else {
            let (cx, cy) = prev_r.mid();
            circle(c, cx, cy - 12, 36, pal.surface_alt);
            c.center(
                Rect(cx - 36, cy - 28, 72, 32),
                match item.kind {
                    MediaKind::Audio => "AUD",
                    MediaKind::Video => "VID",
                    MediaKind::Image => "IMG",
                },
                218,
                PRIMARY,
            );
            c.center(Rect(prev_r.0, cy + 32, prev_r.2, 22), item.kind.label(), 114, pal.muted);
        }

        // Bottom metadata bar or result summary
        let bot = Rect(area.0, prev_r.1 + prev_r.3 + 14, area.2, bottom_h);
        match &item.status {
            ItemStatus::Idle => {
                // EXACT CompressO metadata strip: Size | Extension | Duration | Dimensions | FPS | [View Full Info]
                let mut cols: Vec<(&str, String)> = vec![
                    ("Size", format_bytes(item.original_size)),
                    ("Extension", item.extension.clone()),
                ];
                if item.duration_secs > 0.05 {
                    cols.push(("Duration", format_duration(item.duration_secs)));
                }
                if item.width > 0 && item.height > 0 {
                    cols.push(("Dimensions", format!("{} x {}", item.width, item.height)));
                }
                if item.fps > 0.1 {
                    cols.push(("FPS", format!("{:.0}", item.fps)));
                }

                let btn_w = 114;
                let col_w = ((bot.2 - btn_w - 20) / cols.len().max(1) as i32).clamp(68, 122);
                let total_w = col_w * cols.len() as i32 + btn_w + 16;
                let mut cx = bot.0 + (bot.2 - total_w).max(0) / 2;
                let cy = bot.1 + 8;

                for (i, (k, v)) in cols.iter().enumerate() {
                    if i > 0 {
                        c.rect(Rect(cx - 1, cy + 4, 1, 34), pal.border);
                    }
                    c.left(Rect(cx + 10, cy, col_w - 14, 18), k, 111, pal.dim);
                    c.left(Rect(cx + 10, cy + 20, col_w - 14, 22), v, 214, pal.text);
                    cx += col_w;
                }

                let info_btn = Rect(cx + 10, cy + 6, btn_w, 32);
                self.draw_pill(c, u, pal, info_btn, "View Full Info", false, HitAction::OpenFullInfo);
            }
            ItemStatus::Compressing { progress, speed } => {
                let pct = (*progress * 100.0).round() as i32;
                c.left(
                    Rect(bot.0, bot.1 + 4, bot.2 - 120, 22),
                    &format!("Processing... {pct}%"),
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
                let old_s = format_bytes(item.original_size);
                let new_s = format_bytes(*output_size);
                let cx = bot.0 + bot.2 / 2;
                c.right(Rect(bot.0, bot.1 + 6, bot.2 / 2 - 46, 30), &old_s, 220, pal.text);
                draw_curved_arrow(c, cx - 32, cx + 32, bot.1 + 22, pal.text);
                c.left(Rect(cx + 46, bot.1 + 4, bot.2 / 2 - 46, 34), &new_s, 224, PRIMARY);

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
                    Rect(bot.0, bot.1 + 44, bot.2, 42),
                    &pct_txt,
                    230,
                    if diff >= 0.0 { PRIMARY } else { DANGER },
                );
                let sub = if let Some(sp) = saved_path {
                    format!("Saved: {}", sp.file_name().unwrap_or_default().to_string_lossy())
                } else {
                    item.info_summary()
                };
                c.center(Rect(bot.0, bot.1 + 92, bot.2, 22), &sub, 112, pal.muted);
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
        self.scroll_left = self.scroll_left.clamp(0, max_scroll);

        let mut y = area.1 - self.scroll_left;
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

            let thumb_r = Rect(r.0 + 10, r.1 + 10, 48, 48);
            c.rounded(thumb_r, 8, pal.surface_alt);
            if let Some(bmp) = &item.preview {
                let _ = blit_fit_rounded(c, thumb_r.inset(2), bmp, 6, None, None);
            } else {
                c.center(thumb_r, item.kind.label(), 111, PRIMARY);
            }

            let text_x = r.0 + 68;
            let text_w = r.2 - 190;
            c.left(Rect(text_x, r.1 + 10, text_w, 22), &item.name, 214, pal.text);
            c.left(Rect(text_x, r.1 + 36, text_w, 20), &item.info_summary(), 112, pal.muted);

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
                    c.right(Rect(stat_r.0, stat_r.1, stat_r.2, 22), &format_bytes(*output_size), 213, PRIMARY);
                    c.right(Rect(stat_r.0, stat_r.1 + 22, stat_r.2, 20), &format!("-{:.0}%", pct.max(0.0)), 112, SUCCESS);
                }
                ItemStatus::Error(_) => c.right(stat_r, "Error", 213, DANGER),
            }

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

        // "Output Settings" — "Output" bright white, "Settings" muted gray (1-to-1!)
        c.left(Rect(x, y, 76, 26), "Output", 218, pal.text);
        let ow = c.width("Output", 218);
        c.left(Rect(x + ow + 6, y, 120, 26), "Settings", 118, pal.muted);
        y += 32;

        // "Preset:" dropdown box (1-to-1!)
        c.left(Rect(x, y, w, 18), "Preset:", 112, pal.dim);
        y += 22;
        let preset_r = Rect(x, y, w, 36);
        let phov = preset_r.has(u.cursor.0, u.cursor.1);
        rounded_border(
            c,
            preset_r,
            10,
            pal.bg,
            if phov { pal.border_hover } else { pal.border },
            1,
        );
        c.left(Rect(preset_r.0 + 14, preset_r.1, preset_r.2 - 40, preset_r.3), self.settings.preset.label(), 214, pal.text);
        draw_chevron_down(c, preset_r.0 + preset_r.2 - 18, preset_r.1 + 18, pal.muted);
        self.push_hit(preset_r, HitAction::CyclePreset);
        y += 48;

        // Segmented Tabs: [Video | Audio | Others] (or Image | Others, Audio | Others)
        let kind = self.active_kind();
        let tab_bar = Rect(x, y, w, 36);
        rounded_border(c, tab_bar, 10, 0x0a0a0c, pal.border, 1);
        let tabs: Vec<(&str, SettingsTab)> = match kind {
            MediaKind::Video => vec![
                ("Video", SettingsTab::Primary),
                ("Audio", SettingsTab::Audio),
                ("Others", SettingsTab::Others),
            ],
            MediaKind::Image => vec![
                ("Image", SettingsTab::Primary),
                ("Others", SettingsTab::Others),
            ],
            MediaKind::Audio => vec![
                ("Audio", SettingsTab::Primary),
                ("Others", SettingsTab::Others),
            ],
        };
        let tw = (tab_bar.2 - 8) / tabs.len() as i32;
        for (i, (lbl, tab)) in tabs.iter().enumerate() {
            let tr = Rect(tab_bar.0 + 4 + i as i32 * tw, tab_bar.1 + 4, tw, tab_bar.3 - 8);
            let active = self.settings_tab == *tab;
            if active {
                rounded_border(c, tr, 8, 0x26262a, 0x38383f, 1);
            }
            c.center(tr, lbl, if active { 213 } else { 113 }, if active { pal.text } else { pal.muted });
            self.push_hit(tr, HitAction::SetSettingsTab(*tab));
        }
        y += 48;

        // Scrollable content area above the bottom CTA button
        let cta_y = panel.1 + panel.3 - 60;
        let content_top = y;
        let content_bottom = cta_y - 12;
        let mut cy = content_top - self.scroll_right;

        match self.settings_tab {
            SettingsTab::Primary => match kind {
                MediaKind::Video => {
                    // Quality / Target Size inner box (exact 1-to-1 match!)
                    let box_h = if self.settings.use_target_size { 132 } else { 166 };
                    let qbox = Rect(x, cy, w, box_h);
                    if qbox.1 + qbox.3 > content_top && qbox.1 < content_bottom {
                        rounded_border(c, qbox, 12, pal.bg, pal.border, 1);
                        // Centered 2-tab pill switcher: Quality | Target Size
                        let sw_w = 196.min(w - 24);
                        let sw_r = Rect(qbox.0 + (qbox.2 - sw_w) / 2, qbox.1 + 12, sw_w, 30);
                        rounded_border(c, sw_r, 15, 0x0e0e11, pal.border, 1);
                        let half = (sw_w - 6) / 2;
                        let q_tab = Rect(sw_r.0 + 3, sw_r.1 + 3, half, sw_r.3 - 6);
                        let t_tab = Rect(sw_r.0 + 3 + half, sw_r.1 + 3, half, sw_r.3 - 6);
                        if !self.settings.use_target_size {
                            rounded_border(c, q_tab, 12, 0x26262a, 0x38383f, 1);
                        } else {
                            rounded_border(c, t_tab, 12, 0x26262a, 0x38383f, 1);
                        }
                        c.center(q_tab, "Quality", 112, if !self.settings.use_target_size { pal.text } else { pal.muted });
                        c.center(t_tab, "Target Size", 112, if self.settings.use_target_size { pal.text } else { pal.muted });
                        self.push_hit(q_tab, HitAction::SetQualityMode(false));
                        self.push_hit(t_tab, HitAction::SetQualityMode(true));

                        if !self.settings.use_target_size {
                            self.draw_left_toggle(
                                c,
                                u,
                                pal,
                                Rect(qbox.0 + 14, qbox.1 + 52, qbox.2 - 28, 28),
                                "Lossless Compression",
                                self.settings.lossless,
                                HitAction::ToggleLossless,
                            );
                            let sl_r = Rect(qbox.0 + 14, qbox.1 + 92, qbox.2 - 28, 36);
                            let t = self.settings.video_quality_pct as f32 / 100.0;
                            self.draw_chunky_slider(
                                c,
                                pal,
                                sl_r,
                                t,
                                "Quality",
                                &format!("{}%", self.settings.video_quality_pct),
                                HitAction::QualitySlider(sl_r),
                            );
                            let lbl_y = qbox.1 + 134;
                            c.left(Rect(sl_r.0, lbl_y, 60, 18), "Low", 111, pal.dim);
                            c.center(Rect(sl_r.0, lbl_y, sl_r.2, 18), "Medium", 111, pal.dim);
                            c.right(Rect(sl_r.0 + sl_r.2 - 60, lbl_y, 60, 18), "High", 111, pal.dim);
                        } else {
                            let sl_r = Rect(qbox.0 + 14, qbox.1 + 58, qbox.2 - 28, 36);
                            let t = (self.settings.video_target_mb.saturating_sub(1)) as f32 / 99.0;
                            self.draw_chunky_slider(
                                c,
                                pal,
                                sl_r,
                                t,
                                "Target Size",
                                &format!("{} MB", self.settings.video_target_mb),
                                HitAction::TargetSlider(sl_r),
                            );
                            let lbl_y = qbox.1 + 100;
                            c.left(Rect(sl_r.0, lbl_y, 60, 18), "1 MB", 111, pal.dim);
                            c.center(Rect(sl_r.0, lbl_y, sl_r.2, 18), "50 MB", 111, pal.dim);
                            c.right(Rect(sl_r.0 + sl_r.2 - 60, lbl_y, 60, 18), "100 MB", 111, pal.dim);
                        }
                    }
                    cy += box_h + 12;

                    // Collapsible left-toggle accordion rows matching original CompressO 1-to-1!
                    // 1. Codec
                    if cy >= content_top - 10 && cy + 36 <= content_bottom {
                        self.draw_left_toggle(c, u, pal, Rect(x, cy, w, 34), "Codec", self.settings.enable_codec, HitAction::ToggleSectionCodec);
                    }
                    cy += 38;
                    if self.settings.enable_codec {
                        if cy >= content_top && cy + 68 <= content_bottom {
                            let cw = (w - 18) / 4;
                            for (i, vc) in VideoCodec::ALL.iter().enumerate() {
                                self.draw_pill(c, u, pal, Rect(x + i as i32 * (cw + 6), cy, cw, 28), vc.label(), self.settings.video_codec == *vc, HitAction::SetVideoCodec(*vc));
                            }
                            let fw = (w - 24) / 5;
                            for (i, vf) in VideoFormat::ALL.iter().enumerate() {
                                self.draw_pill(c, u, pal, Rect(x + i as i32 * (fw + 6), cy + 34, fw, 26), vf.label(), self.settings.video_format == *vf, HitAction::SetVideoFormat(*vf));
                            }
                        }
                        cy += 68;
                    }
                    if cy >= content_top && cy <= content_bottom { c.rect(Rect(x, cy, w, 1), 0x1a1a1e); }
                    cy += 8;

                    // 2. HDR Boost
                    if cy >= content_top - 10 && cy + 36 <= content_bottom {
                        self.draw_left_toggle(c, u, pal, Rect(x, cy, w, 34), "HDR Boost", self.settings.enable_hdr_boost, HitAction::ToggleSectionHdr);
                    }
                    cy += 38;
                    if cy >= content_top && cy <= content_bottom { c.rect(Rect(x, cy, w, 1), 0x1a1a1e); }
                    cy += 8;

                    // 3. Resolution (with Custom Width/Height synced by aspect ratio + 480p..4k presets + Reset!)
                    if cy >= content_top - 10 && cy + 36 <= content_bottom {
                        self.draw_left_toggle(c, u, pal, Rect(x, cy, w - 34, 34), "Resolution", self.settings.enable_resolution, HitAction::ToggleSectionResolution);
                        if self.settings.enable_resolution {
                            let rst_r = Rect(x + w - 28, cy + 3, 28, 28);
                            let hov = rst_r.has(u.cursor.0, u.cursor.1);
                            draw_reset_icon(c, rst_r.0 + 14, rst_r.1 + 14, if hov { pal.text } else { pal.muted });
                            self.push_hit(rst_r, HitAction::ResetResolution);
                        }
                    }
                    cy += 38;
                    if self.settings.enable_resolution {
                        if cy >= content_top - 10 && cy + 96 <= content_bottom {
                            let half = (w - 12) / 2;
                            // Width label & input
                            c.left(Rect(x, cy, half, 16), "Width", 111, pal.dim);
                            c.left(Rect(x + half + 12, cy, half, 16), "Height", 111, pal.dim);

                            let wr = Rect(x, cy + 20, half, 34);
                            let hr = Rect(x + half + 12, cy + 20, half, 34);

                            let w_border = if self.res_focus == ResFocus::Width { PRIMARY } else { pal.border };
                            rounded_border(c, wr, 8, 0x0b0b0e, w_border, 1);
                            let w_txt = if self.res_focus == ResFocus::Width {
                                format!("{}|", self.width_input)
                            } else {
                                self.width_input.clone()
                            };
                            c.left(Rect(wr.0 + 12, wr.1, wr.2 - 34, wr.3), &w_txt, 213, pal.text);
                            draw_updown_chevrons(c, wr.0 + wr.2 - 14, wr.1 + 17, pal.dim);
                            self.push_hit(Rect(wr.0, wr.1, wr.2 - 24, wr.3), HitAction::FocusResWidth);
                            self.push_hit(Rect(wr.0 + wr.2 - 24, wr.1, 24, wr.3 / 2), HitAction::StepResWidth(16));
                            self.push_hit(Rect(wr.0 + wr.2 - 24, wr.1 + wr.3 / 2, 24, wr.3 / 2), HitAction::StepResWidth(-16));

                            let h_border = if self.res_focus == ResFocus::Height { PRIMARY } else { pal.border };
                            rounded_border(c, hr, 8, 0x0b0b0e, h_border, 1);
                            let h_txt = if self.res_focus == ResFocus::Height {
                                format!("{}|", self.height_input)
                            } else {
                                self.height_input.clone()
                            };
                            c.left(Rect(hr.0 + 12, hr.1, hr.2 - 34, hr.3), &h_txt, 213, pal.text);
                            draw_updown_chevrons(c, hr.0 + hr.2 - 14, hr.1 + 17, pal.dim);
                            self.push_hit(Rect(hr.0, hr.1, hr.2 - 24, hr.3), HitAction::FocusResHeight);
                            self.push_hit(Rect(hr.0 + hr.2 - 24, hr.1, 24, hr.3 / 2), HitAction::StepResHeight(16));
                            self.push_hit(Rect(hr.0 + hr.2 - 24, hr.1 + hr.3 / 2, 24, hr.3 / 2), HitAction::StepResHeight(-16));

                            // Presets: 480p 720p 1080p 2k 4k
                            let pw = (w - 24) / 5;
                            for (i, p) in ResolutionPreset::ALL.iter().enumerate() {
                                let active = self.settings.custom_height == p.height();
                                self.draw_pill(
                                    c,
                                    u,
                                    pal,
                                    Rect(x + i as i32 * (pw + 6), cy + 62, pw, 28),
                                    p.label(),
                                    active,
                                    HitAction::SetResolutionPreset(*p),
                                );
                            }
                        }
                        cy += 98;
                    }
                    if cy >= content_top && cy <= content_bottom { c.rect(Rect(x, cy, w, 1), 0x1a1a1e); }
                    cy += 8;

                    // 4. Transform
                    if cy >= content_top - 10 && cy + 36 <= content_bottom {
                        self.draw_left_toggle(c, u, pal, Rect(x, cy, w, 34), "Transform", self.settings.enable_transform, HitAction::ToggleSectionTransform);
                    }
                    cy += 38;
                    if self.settings.enable_transform {
                        if cy >= content_top && cy + 34 <= content_bottom {
                            let tw = (w - 24) / 5;
                            for (i, tm) in TransformMode::ALL.iter().enumerate() {
                                self.draw_pill(c, u, pal, Rect(x + i as i32 * (tw + 6), cy, tw, 28), tm.label(), self.settings.transform == *tm, HitAction::SetTransform(*tm));
                            }
                        }
                        cy += 36;
                    }
                    if cy >= content_top && cy <= content_bottom { c.rect(Rect(x, cy, w, 1), 0x1a1a1e); }
                    cy += 8;

                    // 5. Trim
                    if cy >= content_top - 10 && cy + 36 <= content_bottom {
                        self.draw_left_toggle(c, u, pal, Rect(x, cy, w, 34), "Trim", self.settings.enable_trim, HitAction::ToggleSectionTrim);
                    }
                    cy += 38;
                    if self.settings.enable_trim {
                        if cy >= content_top && cy + 34 <= content_bottom {
                            let presets = [("Full", 0, 100), ("First 50%", 0, 50), ("Middle", 25, 75), ("Last 50%", 50, 100)];
                            let cw = (w - 18) / 4;
                            for (i, (lbl, a, b)) in presets.iter().enumerate() {
                                let act = self.settings.trim_start_pct == *a && self.settings.trim_end_pct == *b;
                                self.draw_pill(c, u, pal, Rect(x + i as i32 * (cw + 6), cy, cw, 28), lbl, act, HitAction::SetTrimPreset(*a, *b));
                            }
                        }
                        cy += 36;
                    }
                    if cy >= content_top && cy <= content_bottom { c.rect(Rect(x, cy, w, 1), 0x1a1a1e); }
                    cy += 8;

                    // 6. Speed
                    if cy >= content_top - 10 && cy + 36 <= content_bottom {
                        self.draw_left_toggle(c, u, pal, Rect(x, cy, w, 34), "Speed", self.settings.enable_speed, HitAction::ToggleSectionSpeed);
                    }
                    cy += 38;
                    if self.settings.enable_speed {
                        if cy >= content_top && cy + 34 <= content_bottom {
                            let sw = (w - 24) / 5;
                            for (i, sp) in SpeedOption::ALL.iter().enumerate() {
                                self.draw_pill(c, u, pal, Rect(x + i as i32 * (sw + 6), cy, sw, 28), sp.label(), self.settings.speed == *sp, HitAction::SetSpeed(*sp));
                            }
                        }
                        cy += 36;
                    }
                }
                MediaKind::Image => {
                    let box_h = 136;
                    let qbox = Rect(x, cy, w, box_h);
                    rounded_border(c, qbox, 12, pal.bg, pal.border, 1);
                    let sw_w = 196.min(w - 24);
                    let sw_r = Rect(qbox.0 + (qbox.2 - sw_w) / 2, qbox.1 + 12, sw_w, 30);
                    rounded_border(c, sw_r, 15, 0x0e0e11, pal.border, 1);
                    let half = (sw_w - 6) / 2;
                    let q_tab = Rect(sw_r.0 + 3, sw_r.1 + 3, half, sw_r.3 - 6);
                    let t_tab = Rect(sw_r.0 + 3 + half, sw_r.1 + 3, half, sw_r.3 - 6);
                    if !self.settings.use_target_size {
                        rounded_border(c, q_tab, 12, 0x26262a, 0x38383f, 1);
                    } else {
                        rounded_border(c, t_tab, 12, 0x26262a, 0x38383f, 1);
                    }
                    c.center(q_tab, "Quality", 112, if !self.settings.use_target_size { pal.text } else { pal.muted });
                    c.center(t_tab, "Target Size", 112, if self.settings.use_target_size { pal.text } else { pal.muted });
                    self.push_hit(q_tab, HitAction::SetQualityMode(false));
                    self.push_hit(t_tab, HitAction::SetQualityMode(true));

                    let sl_r = Rect(qbox.0 + 14, qbox.1 + 58, qbox.2 - 28, 36);
                    if !self.settings.use_target_size {
                        let t = self.settings.image_quality as f32 / 100.0;
                        self.draw_chunky_slider(c, pal, sl_r, t, "Quality", &format!("{}%", self.settings.image_quality), HitAction::QualitySlider(sl_r));
                        c.left(Rect(sl_r.0, qbox.1 + 102, 60, 18), "Low", 111, pal.dim);
                        c.center(Rect(sl_r.0, qbox.1 + 102, sl_r.2, 18), "Medium", 111, pal.dim);
                        c.right(Rect(sl_r.0 + sl_r.2 - 60, qbox.1 + 102, 60, 18), "High", 111, pal.dim);
                    } else {
                        let t = (self.settings.image_target_kb.saturating_sub(25)) as f32 / 1975.0;
                        self.draw_chunky_slider(c, pal, sl_r, t, "Target Size", &format!("{} KB", self.settings.image_target_kb), HitAction::TargetSlider(sl_r));
                    }
                    cy += box_h + 18;

                    c.left(Rect(x, cy, w, 18), "Output Format", 112, pal.dim);
                    cy += 22;
                    let fw = (w - 24) / 5;
                    for (i, f) in ImageFormat::ALL.iter().enumerate() {
                        self.draw_pill(c, u, pal, Rect(x + i as i32 * (fw + 6), cy, fw, 30), f.label(), self.settings.image_format == *f, HitAction::SetImageFormat(*f));
                    }
                    cy += 44;

                    // Custom Resolution for Images too (synced by aspect ratio!)
                    self.draw_left_toggle(c, u, pal, Rect(x, cy, w - 34, 34), "Resolution", self.settings.enable_resolution, HitAction::ToggleSectionResolution);
                    if self.settings.enable_resolution {
                        let rst_r = Rect(x + w - 28, cy + 3, 28, 28);
                        let hov = rst_r.has(u.cursor.0, u.cursor.1);
                        draw_reset_icon(c, rst_r.0 + 14, rst_r.1 + 14, if hov { pal.text } else { pal.muted });
                        self.push_hit(rst_r, HitAction::ResetResolution);
                    }
                    cy += 38;
                    if self.settings.enable_resolution {
                        let half = (w - 12) / 2;
                        c.left(Rect(x, cy, half, 16), "Width", 111, pal.dim);
                        c.left(Rect(x + half + 12, cy, half, 16), "Height", 111, pal.dim);
                        let wr = Rect(x, cy + 20, half, 34);
                        let hr = Rect(x + half + 12, cy + 20, half, 34);
                        rounded_border(c, wr, 8, 0x0b0b0e, if self.res_focus == ResFocus::Width { PRIMARY } else { pal.border }, 1);
                        let w_txt = if self.res_focus == ResFocus::Width { format!("{}|", self.width_input) } else { self.width_input.clone() };
                        c.left(Rect(wr.0 + 12, wr.1, wr.2 - 34, wr.3), &w_txt, 213, pal.text);
                        draw_updown_chevrons(c, wr.0 + wr.2 - 14, wr.1 + 17, pal.dim);
                        self.push_hit(Rect(wr.0, wr.1, wr.2 - 24, wr.3), HitAction::FocusResWidth);
                        self.push_hit(Rect(wr.0 + wr.2 - 24, wr.1, 24, wr.3 / 2), HitAction::StepResWidth(16));
                        self.push_hit(Rect(wr.0 + wr.2 - 24, wr.1 + wr.3 / 2, 24, wr.3 / 2), HitAction::StepResWidth(-16));

                        rounded_border(c, hr, 8, 0x0b0b0e, if self.res_focus == ResFocus::Height { PRIMARY } else { pal.border }, 1);
                        let h_txt = if self.res_focus == ResFocus::Height { format!("{}|", self.height_input) } else { self.height_input.clone() };
                        c.left(Rect(hr.0 + 12, hr.1, hr.2 - 34, hr.3), &h_txt, 213, pal.text);
                        draw_updown_chevrons(c, hr.0 + hr.2 - 14, hr.1 + 17, pal.dim);
                        self.push_hit(Rect(hr.0, hr.1, hr.2 - 24, hr.3), HitAction::FocusResHeight);
                        self.push_hit(Rect(hr.0 + hr.2 - 24, hr.1, 24, hr.3 / 2), HitAction::StepResHeight(16));
                        self.push_hit(Rect(hr.0 + hr.2 - 24, hr.1 + hr.3 / 2, 24, hr.3 / 2), HitAction::StepResHeight(-16));

                        let pw = (w - 24) / 5;
                        for (i, p) in ResolutionPreset::ALL.iter().enumerate() {
                            let active = self.settings.custom_height == p.height();
                            self.draw_pill(c, u, pal, Rect(x + i as i32 * (pw + 6), cy + 62, pw, 28), p.label(), active, HitAction::SetResolutionPreset(*p));
                        }
                        cy += 98;
                    }
                }
                MediaKind::Audio => {
                    c.left(Rect(x, cy, w, 18), "Output Format", 112, pal.dim);
                    cy += 22;
                    let fw = (w - 24) / 5;
                    for (i, f) in AudioFormat::ALL.iter().enumerate() {
                        self.draw_pill(c, u, pal, Rect(x + i as i32 * (fw + 6), cy, fw, 30), f.label(), self.settings.audio_format == *f, HitAction::SetAudioFormat(*f));
                    }
                    cy += 44;

                    c.left(Rect(x, cy, w, 18), "Bitrate", 112, pal.dim);
                    cy += 22;
                    let bw = (w - 18) / 4;
                    for (i, br) in AudioBitrate::ALL.iter().enumerate() {
                        self.draw_pill(c, u, pal, Rect(x + i as i32 * (bw + 6), cy, bw, 30), br.label(), self.settings.audio_bitrate == *br, HitAction::SetAudioBitrate(*br));
                    }
                    cy += 44;

                    c.left(Rect(x, cy, w, 18), "Channels", 112, pal.dim);
                    cy += 22;
                    let cw = (w - 12) / 3;
                    for (i, ch) in AudioChannels::ALL.iter().enumerate() {
                        self.draw_pill(c, u, pal, Rect(x + i as i32 * (cw + 6), cy, cw, 30), ch.label(), self.settings.audio_channels == *ch, HitAction::SetAudioChannels(*ch));
                    }
                    cy += 40;
                }
            },
            SettingsTab::Audio => {
                c.left(Rect(x, cy, w, 18), "Audio Track", 112, pal.dim);
                cy += 24;
                let aw = (w - 12) / 3;
                for (i, am) in AudioTrackMode::ALL.iter().enumerate() {
                    self.draw_pill(c, u, pal, Rect(x + i as i32 * (aw + 6), cy, aw, 32), am.label(), self.settings.video_audio == *am, HitAction::SetVideoAudio(*am));
                }
                cy += 46;
                c.left(Rect(x, cy, w, 18), "Channels", 112, pal.dim);
                cy += 24;
                for (i, ch) in AudioChannels::ALL.iter().enumerate() {
                    self.draw_pill(c, u, pal, Rect(x + i as i32 * (aw + 6), cy, aw, 32), ch.label(), self.settings.audio_channels == *ch, HitAction::SetAudioChannels(*ch));
                }
                cy += 44;
            }
            SettingsTab::Others => {
                self.draw_left_toggle(c, u, pal, Rect(x, cy, w, 34), "Strip Metadata / EXIF", self.settings.strip_metadata, HitAction::ToggleStripMeta);
                cy += 42;
                c.rect(Rect(x, cy, w, 1), 0x1a1a1e);
                cy += 10;
                self.draw_left_toggle(c, u, pal, Rect(x, cy, w, 34), "Frame Rate (FPS)", self.enable_fps_section, HitAction::ToggleSectionFps);
                cy += 40;
                if self.enable_fps_section {
                    let cw = (w - 18) / 4;
                    for (i, fps) in FpsOption::ALL.iter().enumerate() {
                        self.draw_pill(c, u, pal, Rect(x + i as i32 * (cw + 6), cy, cw, 28), fps.label(), self.settings.video_fps == *fps, HitAction::SetFps(*fps));
                    }
                    cy += 38;
                }
                c.rect(Rect(x, cy, w, 1), 0x1a1a1e);
                cy += 10;
                let hw_lbl = if self.hw.any() { "GPU Hardware Encoder (NVENC)" } else { "GPU Hardware Encoder (Auto)" };
                self.draw_left_toggle(c, u, pal, Rect(x, cy, w, 34), hw_lbl, self.settings.hardware_accel, HitAction::ToggleHwAccel);
                cy += 40;
            }
        }
        let total_content_h = (cy + self.scroll_right) - content_top;
        let max_scroll = (total_content_h - (content_bottom - content_top)).max(0);
        self.scroll_right = self.scroll_right.clamp(0, max_scroll);

        // Bottom CTA button pinned cleanly — exact CompressO "Process" button (white bold on #FF8400)!
        if self.is_compressing {
            let r = Rect(x, cta_y, w, 44);
            let hov = r.has(u.cursor.0, u.cursor.1);
            c.rounded(r, 10, if hov { 0xdc2626 } else { DANGER });
            c.center(r, "Cancel", 215, 0xffffff);
            self.push_hit(r, HitAction::CancelCompression);
        } else if self.is_completed {
            let half = (w - 8) / 2;
            let save_r = Rect(x, cta_y, half, 44);
            let hov1 = save_r.has(u.cursor.0, u.cursor.1);
            c.rounded(save_r, 10, if hov1 { PRIMARY_HOVER } else { PRIMARY });
            c.center(save_r, "Save", 215, 0xffffff);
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
                format!("Process ({})", self.items.len())
            } else {
                "Process".into()
            };
            c.center(r, &label, 215, 0xffffff);
            self.push_hit(r, HitAction::StartCompression);
        }
    }

    fn draw_modal(&mut self, u: &Ui, c: &mut Canvas, pal: &Palette) {
        if self.modal == Modal::None {
            return;
        }
        dim_overlay(c, 175);
        let mw = 520.min(u.width - 60);
        let mh = 440.min(u.height - 90);
        let mr = Rect((u.width - mw) / 2, (u.height - mh) / 2, mw, mh);
        rounded_border(c, mr, 16, 0x0d0d10, pal.border_hover, 1);

        let title = match self.modal {
            Modal::Settings => "Settings",
            Modal::History => "Compression History",
            Modal::FullInfo => "Media Full Info",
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
            Modal::FullInfo => {
                if let Some(item) = self.items.get(self.selected) {
                    let rows = [
                        ("File Name", item.name.clone()),
                        ("Path", item.path.to_string_lossy().into_owned()),
                        ("Type / Extension", format!("{} (.{})", item.kind.label(), item.extension)),
                        ("File Size", format_bytes(item.original_size)),
                        ("Stored Dimensions", format!("{} x {}", item.width, item.height)),
                        ("Display Dimensions", format!("{} x {}", item.display_width, item.display_height)),
                        ("Video / Image Codec", if item.codec.is_empty() { "-".into() } else { item.codec.to_uppercase() }),
                        ("Audio Codec", if item.audio_codec.is_empty() { "-".into() } else { item.audio_codec.to_uppercase() }),
                        ("Duration", if item.duration_secs > 0.05 { format_duration(item.duration_secs) } else { "-".into() }),
                        ("Frame Rate", if item.fps > 0.1 { format!("{:.2} fps", item.fps) } else { "-".into() }),
                        ("Bitrate", if item.bitrate > 0 { format!("{} kbps", item.bitrate / 1000) } else { "-".into() }),
                    ];
                    for (k, v) in rows {
                        c.left(Rect(x, y, 165, 24), k, 112, pal.dim);
                        c.left(Rect(x + 170, y, w - 170, 24), &v, 212, pal.text);
                        y += 30;
                    }
                }
            }
            Modal::Settings => {
                self.draw_left_toggle(c, u, pal, Rect(x, y, w, 32), "Dark Mode (OLED Black)", self.cfg.theme == Theme::Dark, HitAction::ToggleTheme);
                y += 42;
                self.draw_left_toggle(c, u, pal, Rect(x, y, w, 32), "Hardware Acceleration (NVENC / VAAPI)", self.cfg.hardware_accel, HitAction::ToggleHwAccel);
                y += 42;
                self.draw_left_toggle(c, u, pal, Rect(x, y, w, 32), "Strip EXIF & Metadata by default", self.cfg.strip_metadata, HitAction::ToggleStripMeta);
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
                c.left(Rect(x, y, w, 20), "Rust + Wayland Direct (zero-engine)  ·  No WebKit / No GTK", 112, pal.muted);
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
                let mut found = None;
                for h in self.hits.iter().rev() {
                    if h.rect.has(mx, my) {
                        found = Some(h.action);
                        break;
                    }
                }
                if let Some(act) = found {
                    if !matches!(act, HitAction::FocusResWidth | HitAction::FocusResHeight) {
                        self.res_focus = ResFocus::None;
                    }
                    self.handle_click(u, act);
                } else {
                    self.res_focus = ResFocus::None;
                    if self.modal != Modal::None {
                        self.modal = Modal::None;
                    }
                    u.dirty();
                }
            }
            Input::Button(BTN_LEFT, false) => {
                self.dragging_slider = None;
            }
            Input::Wheel(delta) => {
                // Scroll whichever column the cursor is over
                let right_w = (u.width * 31 / 100).clamp(320, 390);
                if u.cursor.0 >= u.width - right_w - 20 {
                    self.scroll_right = (self.scroll_right - delta * 24).max(0);
                } else {
                    self.scroll_left = (self.scroll_left - delta * 24).max(0);
                }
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
                if self.res_focus != ResFocus::None {
                    if code == 1 || code == 28 {
                        // Escape or Enter commits & unfocuses
                        self.res_focus = ResFocus::None;
                        self.width_input = self.settings.custom_width.to_string();
                        self.height_input = self.settings.custom_height.to_string();
                        u.dirty();
                        return;
                    } else if code == 15 {
                        // Tab toggles between Width and Height
                        self.res_focus = match self.res_focus {
                            ResFocus::Width => ResFocus::Height,
                            ResFocus::Height => ResFocus::Width,
                            ResFocus::None => ResFocus::None,
                        };
                        u.dirty();
                        return;
                    } else if code == 14 {
                        // Backspace
                        match self.res_focus {
                            ResFocus::Width => {
                                self.width_input.pop();
                                if let Ok(v) = self.width_input.parse::<u32>() {
                                    if v >= 16 {
                                        self.set_width_and_sync(v, false);
                                    }
                                }
                            }
                            ResFocus::Height => {
                                self.height_input.pop();
                                if let Ok(v) = self.height_input.parse::<u32>() {
                                    if v >= 16 {
                                        self.set_height_and_sync(v, false);
                                    }
                                }
                            }
                            ResFocus::None => {}
                        }
                        u.dirty();
                        return;
                    } else if let Some(ch) = text.chars().next().filter(|c| c.is_ascii_digit()) {
                        match self.res_focus {
                            ResFocus::Width => {
                                if self.width_input.len() < 5 {
                                    self.width_input.push(ch);
                                    if let Ok(v) = self.width_input.parse::<u32>() {
                                        if v >= 16 {
                                            self.set_width_and_sync(v, false);
                                        }
                                    }
                                }
                            }
                            ResFocus::Height => {
                                if self.height_input.len() < 5 {
                                    self.height_input.push(ch);
                                    if let Ok(v) = self.height_input.parse::<u32>() {
                                        if v >= 16 {
                                            self.set_height_and_sync(v, false);
                                        }
                                    }
                                }
                            }
                            ResFocus::None => {}
                        }
                        u.dirty();
                        return;
                    }
                }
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
        if u.max {
            c.rect(Rect(0, 0, u.width, u.height), pal.bg);
        } else {
            // True transparent Wayland SHM rounded window corners!
            c.p.fill(0);
            rounded_border(c, Rect(0, 0, u.width, u.height), 14, pal.bg, pal.border, 1);
        }

        self.draw_titlebar(u, c, &pal);

        if self.items.is_empty() {
            self.draw_dropzone(u, c, &pal);
        } else {
            self.draw_workspace(u, c, &pal);
        }

        self.draw_modal(u, c, &pal);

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
                        self.settings_tab = SettingsTab::Primary;
                        self.sync_resolution_from_media();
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
                        format!(
                            "Saved as {}",
                            dest.file_name().unwrap_or_default().to_string_lossy()
                        ),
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
                    preview = Some((start + Duration::from_millis(300), p));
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
            size: (1180, 820),
            min: (920, 660),
            fixed: false,
            bench,
            preview,
        },
    )
}

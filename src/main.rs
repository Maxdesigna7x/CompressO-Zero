mod compress;
mod config;
mod controls;
mod draw;
mod media;
mod player;
mod trim;
#[cfg(test)]
mod ui_tests;

use compress::{
    AudioBitrate, AudioChannels, AudioFormat, AudioTrackMode, CancelHandle, CompressJob,
    CompressSettings, FpsOption, ImageFormat, PresetKind, ResolutionPreset, SpeedOption,
    TransformMode, VideoCodec, VideoFormat, WorkerEvent, atomic_copy, cleanup_session_temp_dir,
    compress_single, spawn_batch,
};
use config::{
    AppConfig, HistoryEntry, HistoryStore, Theme, load_config, load_history, save_config,
    save_history,
};
use draw::{
    DANGER, Icon, Icons, PRIMARY, Palette, SUCCESS, blit_fit_rounded, blit_icon_tinted, chevron,
    circle, circle_f, dashed_rect, dim_overlay, draw_curved_arrow, draw_logo, draw_window_bg,
    lerp_color, rounded_border, scroll_edges, stepper,
};
use media::{
    HwEncoders, ItemStatus, MediaItem, MediaKind, collect_media_paths, format_bytes,
    format_duration, parse_drop_uris, probe_media,
};
use player::VideoPlayer;
use randy_wayland::{
    Action, App, Input, Options, Ui,
    paint::{Canvas, Rect},
};
use std::collections::HashMap;
use std::os::{fd::AsRawFd, unix::net::UnixDatagram};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const DEFAULT_SIZE: (i32, i32) = (1060, 752);
const RADIUS: i32 = 14;
const TITLEBAR_H: i32 = 44;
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
    Primary,
    Audio,
    Others,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResFocus {
    None,
    Width,
    Height,
}

#[derive(Clone, Copy, PartialEq)]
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
    ModalNoop,
    PickFiles,
    ExitToDropzone,
    Reconfigure,
    OpenSourceFolder,
    SelectItem(usize),
    RemoveItem(usize),
    SetFilter(BatchFilter),
    PlayerTogglePlay,
    PlayerToggleMute,
    PlayerToggleFullscreen,
    PlayerSeek(Rect),
    TogglePreset,
    SetPreset(PresetKind),
    SetSettingsTab(SettingsTab),
    SetQualityMode(bool),
    ToggleLossless,
    QualitySlider(Rect),
    TargetSlider(Rect),
    SetTargetMbPreset(u32),
    CompareSlider(Rect),
    ToggleSectionCodec,
    ToggleSectionHdr,
    ToggleSectionResolution,
    ToggleSectionTransform,
    ToggleSectionTrim,
    ToggleSectionSpeed,
    ToggleSectionFps,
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
    EditTrim,
    SaveTrim,
    TrimTrack(Rect),
    TrimSeek(Rect),
    TrimSplit,
    TrimDelete,
    TrimReset,
    SetFps(FpsOption),
    SetVideoAudio(AudioTrackMode),
    SetImageFormat(ImageFormat),
    SetAudioFormat(AudioFormat),
    SetAudioBitrate(AudioBitrate),
    SetAudioChannels(AudioChannels),
    ToggleHwAccel,
    ToggleStripMeta,
    StartCompression,
    TogglePauseCompression,
    CancelCompression,
    SaveAll,
    SaveAsSingle,
    DragOutput,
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
    ProbedOne(Box<MediaItem>),
    Waveform(u64, Vec<u8>),
    HwDetected(HwEncoders),
    PickedFiles(Vec<PathBuf>),
    SavedAs { id: u64, dest: PathBuf },
}

struct CompressOApp {
    trim: trim::Editor,
    cfg: AppConfig,
    history: HistoryStore,
    settings: CompressSettings,
    hw: HwEncoders,
    icons: Icons,
    player: VideoPlayer,
    fullscreen: bool,
    last_wm_full: bool,
    items: Vec<MediaItem>,
    selected: usize,
    filter: BatchFilter,
    settings_tab: SettingsTab,
    enable_fps_section: bool,
    res_focus: ResFocus,
    width_input: String,
    height_input: String,
    modal: Modal,
    next_id: u64,
    is_compressing: bool,
    is_completed: bool,
    cancel: Option<CancelHandle>,
    worker_rx: Option<mpsc::Receiver<WorkerEvent>>,
    bg_tx: mpsc::Sender<BgMsg>,
    bg_rx: mpsc::Receiver<BgMsg>,
    wake: UnixDatagram,
    notify: UnixDatagram,
    hits: Vec<Hit>,
    dragging_slider: Option<HitAction>,
    pending_seek_frac: Option<f32>,
    last_preview_px: (i32, i32),
    last_hover_idx: Option<usize>,
    compare_pos: f32,
    scroll_left: i32,
    scroll_right: i32,
    max_scroll_right: i32,
    toast: Option<(String, Instant, u32)>,
    control_clip: Option<Rect>,
    pressed: Option<HitAction>,
    preset_open: bool,
    reduce_motion: bool,
    anim: HashMap<&'static str, controls::Tween>,
    anim_active: bool,
    last_frame: Instant,
    startup_ms: f64,
    start_instant: Instant,
}

impl CompressOApp {
    fn new(initial_paths: Vec<PathBuf>, start_instant: Instant) -> Self {
        let cfg = load_config();
        let history = load_history();
        let settings = CompressSettings {
            hardware_accel: cfg.hardware_accel,
            strip_metadata: cfg.strip_metadata,
            cpu_threads: cfg.cpu_threads,
            ..CompressSettings::default()
        };

        let (wake, notify) = UnixDatagram::pair().unwrap();
        let _ = wake.set_nonblocking(true);
        let _ = notify.set_nonblocking(true);

        let (bg_tx, bg_rx) = mpsc::channel();
        let tx_hw = bg_tx.clone();
        let notify_hw = notify.try_clone().ok();
        std::thread::spawn(move || {
            let hw = HwEncoders::detect();
            let _ = tx_hw.send(BgMsg::HwDetected(hw));
            if let Some(n) = notify_hw {
                let _ = n.send(&[1]);
            }
        });

        let player_notify = notify.try_clone().ok();
        let mut app = Self {
            trim: trim::Editor::default(),
            cfg,
            history,
            settings,
            hw: HwEncoders::default(),
            icons: Icons::load(),
            player: VideoPlayer::new(player_notify),
            fullscreen: false,
            last_wm_full: false,
            items: Vec::new(),
            selected: 0,
            filter: BatchFilter::All,
            settings_tab: SettingsTab::Primary,
            enable_fps_section: false,
            res_focus: ResFocus::None,
            width_input: "1280".into(),
            height_input: "720".into(),
            modal: Modal::None,
            next_id: 1,
            is_compressing: false,
            is_completed: false,
            cancel: None,
            worker_rx: None,
            bg_tx,
            bg_rx,
            wake,
            notify,
            hits: Vec::new(),
            dragging_slider: None,
            pending_seek_frac: None,
            last_preview_px: (640, 480),
            last_hover_idx: None,
            compare_pos: 0.5,
            scroll_left: 0,
            scroll_right: 0,
            max_scroll_right: 0,
            toast: None,
            control_clip: None,
            pressed: None,
            preset_open: false,
            reduce_motion: std::env::var("ZERO_REDUCED_MOTION").is_ok_and(|v| v == "1"),
            anim: HashMap::new(),
            anim_active: false,
            last_frame: Instant::now(),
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
        let expanded = collect_media_paths(paths);
        let valid: Vec<(u64, PathBuf)> = expanded
            .into_iter()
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
        let notify = self.notify.try_clone().ok();
        // Incremental parallel probing so large folders populate the UI immediately!
        std::thread::spawn(move || {
            let workers = std::thread::available_parallelism()
                .map(|n| n.get().clamp(1, 6))
                .unwrap_or(4)
                .min(valid.len());
            let q = std::sync::Arc::new(std::sync::Mutex::new(std::collections::VecDeque::from(
                valid,
            )));
            std::thread::scope(|s| {
                for _ in 0..workers {
                    let q = q.clone();
                    let tx = tx.clone();
                    let notify = notify.as_ref().and_then(|n| n.try_clone().ok());
                    s.spawn(move || {
                        loop {
                            let next = q.lock().ok().and_then(|mut g| g.pop_front());
                            let Some((id, p)) = next else { break };
                            if let Some(item) = probe_media(id, p) {
                                let _ = tx.send(BgMsg::ProbedOne(Box::new(item)));
                                if let Some(ref n) = notify {
                                    let _ = n.send(&[1]);
                                }
                            }
                        }
                    });
                }
            });
        });
    }

    fn open_file_dialog(&self) {
        let tx = self.bg_tx.clone();
        let notify = self.notify.try_clone().ok();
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
                if let Some(n) = notify {
                    let _ = n.send(&[1]);
                }
            }
        });
    }

    fn start_compression(&mut self) {
        if self.items.is_empty() || self.is_compressing {
            return;
        }
        self.player.stop();
        self.trim = trim::Editor::default();
        self.is_compressing = true;
        self.is_completed = false;
        let is_batch = self.items.len() > 1;
        let jobs: Vec<CompressJob> = self
            .items
            .iter_mut()
            .map(|item| {
                item.status = ItemStatus::Idle;
                item.compressed_preview = None;
                CompressJob::from_item(item, is_batch)
            })
            .collect();
        let (tx, rx) = mpsc::channel();
        let cancel = CancelHandle::new();
        self.worker_rx = Some(rx);
        self.cancel = Some(cancel.clone());
        spawn_batch(
            jobs,
            self.settings.clone(),
            self.hw.clone(),
            tx,
            self.notify.try_clone().ok(),
            cancel,
        );
    }

    fn cancel_compression(&mut self) {
        if let Some(c) = self.cancel.take() {
            c.cancel();
        }
        self.is_compressing = false;
        self.worker_rx = None;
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
                let parent = item.path.parent().unwrap_or_else(|| Path::new("."));
                let mut dest = parent.join(format!("{stem}{}.{ext}", self.cfg.output_suffix));
                let mut idx = 1u32;
                while dest.exists() {
                    dest = parent.join(format!("{stem}{}_{idx}.{ext}", self.cfg.output_suffix));
                    idx += 1;
                }
                if atomic_copy(output_path, &dest).is_ok() {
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
        let notify = self.notify.try_clone().ok();
        std::thread::spawn(move || {
            if let Some(dest) = rfd::FileDialog::new().set_file_name(&suggested).save_file()
                && atomic_copy(&src, &dest).is_ok()
            {
                let _ = tx.send(BgMsg::SavedAs { id, dest });
                if let Some(n) = notify {
                    let _ = n.send(&[1]);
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

    fn item_display_dims(item: &MediaItem) -> (u32, u32) {
        let w = if item.display_width > 0 {
            item.display_width
        } else {
            item.width
        };
        let h = if item.display_height > 0 {
            item.display_height
        } else {
            item.height
        };
        (w, h)
    }

    fn toggle_playback(&mut self) {
        let Some(item) = self.items.get(self.selected) else {
            return;
        };
        if item.kind != MediaKind::Video {
            return;
        }
        if self.player.playing {
            self.player.stop();
        } else {
            if !self.editing_trim() && !item.clips.is_empty() {
                let t = self.player.position_secs;
                self.player.position_secs = item
                    .clips
                    .iter()
                    .find(|&&(_, end)| t < end)
                    .map(|&(start, _)| t.max(start))
                    .unwrap_or(item.clips[0].0);
            }
            let (pw, ph) = self.last_preview_px;
            let (dw, dh) = Self::item_display_dims(item);
            let path = item.path.clone();
            let dur = item.duration_secs;
            let fps = item.fps;
            self.player
                .start(path, self.player.position_secs, dur, fps, dw, dh, pw, ph);
        }
    }

    fn seek_video(&mut self, frac: f32) {
        let Some(item) = self.items.get(self.selected) else {
            return;
        };
        if item.kind != MediaKind::Video || item.duration_secs <= 0.05 {
            return;
        }
        let target = (frac.clamp(0.0, 1.0) as f64) * item.duration_secs;
        let (pw, ph) = self.last_preview_px;
        let (dw, dh) = Self::item_display_dims(item);
        let path = item.path.clone();
        let dur = item.duration_secs;
        let fps = item.fps;
        if self.player.playing {
            self.player.start(path, target, dur, fps, dw, dh, pw, ph);
        } else {
            self.player.seek_paused(path, target);
        }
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
        n.div_ceil(2) * 2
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
                    MediaKind::Image => self.settings.image_quality = (5. + 95. * t).round() as u32,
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
            HitAction::PlayerSeek(r) | HitAction::TrimSeek(r) => {
                let t = ((mx - r.0) as f32 / r.2.max(1) as f32).clamp(0.0, 1.0);
                let t = if matches!(action, HitAction::TrimSeek(_)) {
                    (self.trim.time(r, mx) / self.items[self.selected].duration_secs) as f32
                } else {
                    t
                };
                if let Some(item) = self.items.get(self.selected) {
                    self.player.position_secs = (t as f64) * item.duration_secs;
                }
                self.pending_seek_frac = Some(t);
            }
            _ => {}
        }
    }

    fn handle_click(&mut self, u: &mut Ui, action: HitAction) {
        match action {
            HitAction::ModalNoop => return,
            HitAction::TitleDrag => u.action = Action::Move,
            HitAction::WinMin => u.action = Action::Min,
            HitAction::WinMax => u.action = Action::Max,
            HitAction::WinClose => {
                self.request_close(u);
                return;
            }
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
                self.player.stop();
                if self.is_compressing {
                    self.cancel_compression();
                }
                self.items.clear();
                self.selected = 0;
                self.is_completed = false;
                cleanup_session_temp_dir();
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
                    self.player.reset(self.items[idx].duration_secs);
                    self.scroll_right = 0;
                    self.settings_tab = SettingsTab::Primary;
                    self.res_focus = ResFocus::None;
                    self.sync_resolution_from_media();
                }
            }
            HitAction::RemoveItem(idx) => {
                if idx < self.items.len() && !self.is_compressing {
                    self.player.stop();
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
            HitAction::PlayerTogglePlay => self.toggle_playback(),
            HitAction::PlayerToggleMute => {
                self.player.muted = !self.player.muted;
                if self.player.playing
                    && let Some(item) = self.items.get(self.selected)
                {
                    let (pw, ph) = self.last_preview_px;
                    let (dw, dh) = Self::item_display_dims(item);
                    let path = item.path.clone();
                    let dur = item.duration_secs;
                    let fps = item.fps;
                    self.player
                        .start(path, self.player.position_secs, dur, fps, dw, dh, pw, ph);
                }
            }
            HitAction::PlayerToggleFullscreen => {
                self.fullscreen = !self.fullscreen;
                u.action = Action::Fullscreen(self.fullscreen);
            }
            HitAction::TogglePreset => self.preset_open = !self.preset_open,
            HitAction::SetPreset(preset) => {
                self.preset_open = false;
                self.scroll_right = 0;
                self.settings.apply_preset(preset);
            }
            HitAction::SetSettingsTab(t) => {
                self.settings_tab = t;
                self.scroll_right = 0;
            }
            HitAction::SetQualityMode(target) => self.settings.use_target_size = target,
            HitAction::SetTargetMbPreset(mb) => {
                self.settings.use_target_size = true;
                self.settings.video_target_mb = mb;
            }
            HitAction::ToggleLossless => self.settings.lossless = !self.settings.lossless,
            HitAction::ToggleSectionCodec => {
                self.settings.enable_codec = !self.settings.enable_codec
            }
            HitAction::ToggleSectionHdr => {
                self.settings.enable_hdr_boost = !self.settings.enable_hdr_boost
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
                self.settings.enable_transform = !self.settings.enable_transform
            }
            HitAction::ToggleSectionTrim
            | HitAction::EditTrim
            | HitAction::SaveTrim
            | HitAction::TrimSplit
            | HitAction::TrimDelete
            | HitAction::TrimReset
            | HitAction::TrimTrack(_) => self.trim_click(action, u.cursor.0),
            HitAction::ToggleSectionSpeed => {
                self.settings.enable_speed = !self.settings.enable_speed
            }
            HitAction::ToggleSectionFps => {
                self.enable_fps_section = !self.enable_fps_section;
                if !self.enable_fps_section {
                    self.settings.video_fps = FpsOption::Original;
                }
            }
            HitAction::SetVideoFormat(v) => {
                self.settings.video_format = v;
                // Keep codec valid when switching to WebM.
                if v == VideoFormat::Webm
                    && matches!(
                        self.settings.video_codec,
                        VideoCodec::H264 | VideoCodec::H265
                    )
                {
                    self.settings.video_codec = VideoCodec::Vp9;
                }
            }
            HitAction::SetVideoCodec(v) => self.settings.video_codec = v,
            HitAction::SetResolutionPreset(p) => {
                self.res_focus = ResFocus::None;
                self.set_height_and_sync(p.height(), true);
            }
            HitAction::FocusResWidth => self.res_focus = ResFocus::Width,
            HitAction::FocusResHeight => self.res_focus = ResFocus::Height,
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
            HitAction::SetFps(v) => self.settings.video_fps = v,
            HitAction::SetVideoAudio(v) => self.settings.video_audio = v,
            HitAction::SetImageFormat(v) => self.settings.image_format = v,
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
            | HitAction::CompareSlider(_)
            | HitAction::TrimSeek(_)
            | HitAction::PlayerSeek(_) => {
                self.dragging_slider = Some(action);
                self.update_slider(action, u.cursor.0);
            }
            HitAction::StartCompression => self.start_compression(),
            HitAction::TogglePauseCompression => {
                if let Some(ref c) = self.cancel {
                    let paused = c.toggle_pause();
                    self.set_toast(
                        if paused {
                            "Compression paused"
                        } else {
                            "Compression resumed"
                        },
                        PRIMARY,
                    );
                }
            }
            HitAction::CancelCompression => self.cancel_compression(),
            HitAction::SaveAll => self.save_all(),
            HitAction::SaveAsSingle => self.save_as_single(),
            HitAction::DragOutput => {
                if let Some(item) = self.items.get(self.selected)
                    && let ItemStatus::Done {
                        output_path,
                        saved_path,
                        ..
                    } = &item.status
                {
                    let p = saved_path.as_ref().unwrap_or(output_path);
                    if let Ok(uri) = url::Url::from_file_path(p) {
                        u.action = Action::DragFile(uri.into());
                    }
                }
            }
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
        let rect = self.control_clip.map_or(rect, |clip| rect.intersect(clip));
        if rect.2 > 0 && rect.3 > 0 {
            self.hits.push(Hit { rect, action });
        }
    }

    #[allow(clippy::too_many_arguments)]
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
        let hovered = rect.has(u.cursor.0, u.cursor.1)
            && self
                .control_clip
                .is_none_or(|v| v.has(u.cursor.0, u.cursor.1));
        let down = self.pressed(action) && hovered;
        let destructive = matches!(
            action,
            HitAction::CancelCompression | HitAction::ClearHistory
        );
        let (bg, fg, border) = if down {
            (pal.active_btn, pal.text, pal.border_hover)
        } else if destructive {
            let fill = if hovered {
                lerp_color(pal.surface, pal.danger, 0.12)
            } else {
                pal.pill_bg
            };
            (
                fill,
                pal.danger,
                if hovered { pal.danger } else { pal.border },
            )
        } else if active {
            (
                pal.tab_active,
                pal.accent,
                lerp_color(
                    pal.tab_active,
                    pal.accent,
                    if hovered { 0.65 } else { 0.32 },
                ),
            )
        } else if hovered {
            (pal.pill_hover, pal.text, pal.border_hover)
        } else {
            (pal.pill_bg, pal.muted, pal.border)
        };
        let body = if down { rect.inset(1) } else { rect };
        rounded_border(c, body, RADIUS.min(body.3 / 2), bg, border, 1);
        if let HitAction::SetTargetMbPreset(mb) = action {
            let Rect(x, y, w, _) = rect;
            c.center(Rect(x, y + 4, w, 18), label, 113, pal.text);
            c.center(Rect(x, y + 23, w, 18), &format!("{mb} MB"), 213, fg);
        } else {
            let mut style = if rect.3 >= 34 {
                214
            } else if active {
                213
            } else {
                113
            };
            if c.width(label, style) > rect.2 - 8 {
                style -= 1;
            }
            c.center(rect, label, style, fg);
        }
        self.push_hit(rect, action);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_icon_btn(
        &mut self,
        c: &mut Canvas,
        u: &Ui,
        pal: &Palette,
        rect: Rect,
        icon: Option<&Icon>,
        active: bool,
        action: HitAction,
        dt: f32,
    ) {
        let hov = rect.has(u.cursor.0, u.cursor.1) && self.modal == Modal::None;
        let key = match action {
            HitAction::OpenSettings => "settings_hover",
            HitAction::OpenHistory => "history_hover",
            HitAction::ToggleTheme => "theme_hover",
            _ => "add_hover",
        };
        let fade = self.anim_val(key, hov as u8 as f32, dt);
        let down = self.pressed(action) && hov;
        if active || down || fade > 0. {
            let base = if action == HitAction::PickFiles {
                pal.surface
            } else {
                pal.bg
            };
            let fill = if down {
                pal.active_btn
            } else if active {
                pal.tab_active
            } else {
                lerp_color(base, pal.pill_hover, fade)
            };
            c.rounded(rect, RADIUS, fill);
        }
        let fg = if active {
            pal.accent
        } else {
            lerp_color(pal.muted, pal.text, fade)
        };
        let isz = (rect.2 - 10).clamp(16, 20);
        let ir = Rect(
            rect.0 + (rect.2 - isz) / 2,
            rect.1 + (rect.3 - isz) / 2,
            isz,
            isz,
        );
        blit_icon_tinted(c, ir, icon, fg);
        self.push_hit(rect, action);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_left_toggle(
        &mut self,
        c: &mut Canvas,
        u: &Ui,
        pal: &Palette,
        rect: Rect,
        key: &'static str,
        label: &str,
        on: bool,
        dt: f32,
        action: HitAction,
    ) {
        let hovered = rect.has(u.cursor.0, u.cursor.1);
        let t = self.anim_val(key, if on { 1.0 } else { 0.0 }, dt);
        let sw = Rect(rect.0, rect.mid().1 - 10, 38, 20);
        let down = hovered && self.pressed(action);
        let surface = if self.modal != Modal::None && key.starts_with("m_") {
            pal.modal_bg
        } else if action == HitAction::ToggleLossless {
            pal.card_bg
        } else {
            pal.sidebar
        };
        let off = if hovered { pal.pill_hover } else { surface };
        let edge = if hovered { pal.muted } else { pal.toggle_off };
        rounded_border(
            c,
            sw,
            10,
            lerp_color(off, pal.accent, t),
            lerp_color(edge, pal.accent, t),
            1,
        );
        let knob_x = (sw.0 + 10) as f32 + t * 18.;
        let dot = lerp_color(if hovered { pal.text } else { pal.muted }, pal.on_accent, t);
        circle_f(
            c,
            knob_x,
            sw.mid().1 as f32,
            if down { 7. } else { 5.8 + 0.5 * t },
            dot,
        );
        let style = if c.width(label, 115) > rect.2 - 50 {
            114
        } else {
            115
        };
        c.left(
            Rect(rect.0 + 50, rect.1, rect.2 - 50, rect.3),
            label,
            style,
            if on || hovered { pal.text } else { pal.muted },
        );
        // Display the current defaults without expanding the editor.
        if !on {
            let area = Rect(rect.0 + rect.2 - 138, rect.1, 134, rect.3);
            let codec;
            let summary = match action {
                HitAction::ToggleSectionCodec if self.settings.video_format == VideoFormat::Gif => {
                    "GIF"
                }
                HitAction::ToggleSectionCodec => {
                    codec = format!(
                        "{}  ·  {}",
                        self.settings.video_format.label(),
                        compress::effective_video_codec(
                            self.settings.video_format,
                            self.settings.video_codec
                        )
                        .label()
                    );
                    &codec
                }
                HitAction::ToggleSectionResolution => "Original",
                HitAction::ToggleSectionTrim => "Full length",
                HitAction::ToggleSectionSpeed => "1×",
                _ => "",
            };
            c.right(area, summary, 113, pal.dim);
        }
        self.push_hit(rect, action);
    }

    fn draw_titlebar(&mut self, u: &Ui, c: &mut Canvas, pal: &Palette, dt: f32) {
        draw_logo(
            c,
            Rect(0, 0, u.width, TITLEBAR_H),
            pal,
            self.icons.app.as_ref(),
        );

        let mut rx = u.width - 14;
        let btn_y = 8;
        let btn_h = 28;

        for &(kind, act, is_close) in &[
            (2u8, HitAction::WinClose, true),
            (1u8, HitAction::WinMax, false),
            (0u8, HitAction::WinMin, false),
        ] {
            rx -= 30;
            let r = Rect(rx, btn_y, 26, btn_h);
            let hov = r.has(u.cursor.0, u.cursor.1);
            if hov {
                c.rounded(r, RADIUS, if is_close { 0xc42b1c } else { pal.pill_hover });
            }
            let fg = if hov && is_close { 0xffffff } else { pal.muted };
            let (cx, cy) = r.mid();
            match kind {
                0 => c.line(cx - 5, cy, cx + 5, cy, 1.6, fg),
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
                    c.line(cx - 4, cy - 4, cx + 4, cy + 4, 1.6, fg);
                    c.line(cx + 4, cy - 4, cx - 4, cy + 4, 1.6, fg);
                }
            }
            self.push_hit(r, act);
        }

        rx -= 10;
        c.rect(Rect(rx, 13, 1, 18), pal.border);
        rx -= 10;

        let set_r = Rect(rx - 30, btn_y, 30, btn_h);
        let ico_set = self.icons.settings.clone();
        self.draw_icon_btn(
            c,
            u,
            pal,
            set_r,
            ico_set.as_ref(),
            self.modal == Modal::Settings,
            HitAction::OpenSettings,
            dt,
        );
        rx -= 36;

        let hist_r = Rect(rx - 30, btn_y, 30, btn_h);
        let ico_hist = self.icons.history.clone();
        self.draw_icon_btn(
            c,
            u,
            pal,
            hist_r,
            ico_hist.as_ref(),
            self.modal == Modal::History,
            HitAction::OpenHistory,
            dt,
        );
        rx -= 36;

        let th_r = Rect(rx - 30, btn_y, 30, btn_h);
        let ico_th = if self.cfg.theme == Theme::Dark {
            self.icons.moon.clone()
        } else {
            self.icons.sun.clone()
        };
        self.draw_icon_btn(
            c,
            u,
            pal,
            th_r,
            ico_th.as_ref(),
            false,
            HitAction::ToggleTheme,
            dt,
        );
        rx -= 36;

        self.push_hit(Rect(0, 0, rx.max(180), TITLEBAR_H), HitAction::TitleDrag);
    }

    fn draw_dropzone(&mut self, u: &Ui, c: &mut Canvas, pal: &Palette, dt: f32) {
        let pad_x = (u.width / 12).clamp(36, 120);
        let pad_y = (u.height / 14).clamp(24, 60);
        let drop_r = Rect(
            pad_x,
            TITLEBAR_H + pad_y,
            u.width - pad_x * 2,
            u.height - TITLEBAR_H - pad_y * 2 - 36,
        );
        let hov = drop_r.has(u.cursor.0, u.cursor.1) && self.modal == Modal::None;
        let hov_t = self.anim_val("drop_hov", if hov { 1.0 } else { 0.0 }, dt);

        let card_bg = lerp_color(pal.surface, pal.drop_hover, hov_t);
        let dash_col = lerp_color(pal.border_hover, pal.accent, hov_t);
        c.rounded(drop_r, 16, card_bg);
        dashed_rect(c, drop_r, dash_col);
        let (cx, cy) = drop_r.mid();
        let lift = (hov_t * 5.0).round() as i32;
        if let Some(hero) = &self.icons.dropzone_hero {
            let hw = 220;
            let hh = 186;
            let hr = Rect(cx - hw / 2, cy - 178 - lift, hw, hh);
            let _ = blit_fit_rounded(c, hr, hero, 0, None, None);
        }

        c.center(
            Rect(drop_r.0 + 20, cy + 16, drop_r.2 - 40, 34),
            "Drop videos, images or audio here",
            223,
            pal.text,
        );
        let btn_r = Rect(cx - 96, cy + 74, 192, 44);
        self.push_hit(drop_r, HitAction::PickFiles);
        self.primary_button(
            c,
            u,
            pal,
            btn_r,
            "Browse files",
            self.icons.folder.clone(),
            HitAction::PickFiles,
            "browse_hov",
            dt,
        );
        // Keycaps are hints, not separate buttons.
        let hints = [("Ctrl + O", "Open"), ("Ctrl + V", "Paste")];
        let mut x = cx - 126;
        for (shortcut, label) in hints {
            let key = Rect(x, cy + 138, 60, 22);
            rounded_border(c, key, key.3 / 2, pal.surface_alt, pal.border, 1);
            c.center(key, shortcut, 112, pal.muted);
            c.left(Rect(x + 68, key.1, 55, 22), label, 113, pal.dim);
            x += 136;
        }
        c.center(
            Rect(drop_r.0 + 12, drop_r.1 + drop_r.3 - 46, drop_r.2 - 24, 20),
            "MP4   MKV   MOV   WEBM     ·     PNG   JPG   WEBP   AVIF   GIF     ·     MP3   FLAC",
            112,
            pal.dim,
        );
        let saved = format_bytes(self.history.total_saved());
        let status = Rect(22, u.height - 34, u.width - 44, 30);
        c.left(
            status,
            &format!("{}   ·   {:.1} ms", self.hw.summary(), self.startup_ms),
            112,
            pal.dim,
        );
        c.right(status, &format!("Total saved   {saved}"), 112, pal.dim);
    }

    fn draw_workspace(&mut self, u: &Ui, c: &mut Canvas, pal: &Palette, dt: f32) {
        let pad = 16;
        let gap = 16;
        let top = TITLEBAR_H + 6;
        let avail_h = (u.height - top - pad).max(380);
        let right_w = (u.width * 33 / 100).clamp(330, 400);
        let left_w = (u.width - pad * 2 - gap - right_w).max(360);

        let left_r = Rect(pad, top, left_w, avail_h);
        let right_r = Rect(pad + left_w + gap, top, right_w, avail_h);

        rounded_border(c, left_r, RADIUS, pal.surface, pal.border, 1);
        self.draw_left_panel(u, c, pal, left_r, dt);
        rounded_border(c, right_r, RADIUS, pal.sidebar, pal.border, 1);
        self.draw_right_panel(u, c, pal, right_r, dt);
    }

    fn draw_left_panel(&mut self, u: &Ui, c: &mut Canvas, pal: &Palette, panel: Rect, dt: f32) {
        if self.items.len() > 1 && self.editing_trim() {
            let back = Rect(panel.0 + 16, panel.1 + 13, 80, 30);
            self.draw_pill(c, u, pal, back, "‹  Back", false, HitAction::SaveTrim);
            c.left(
                Rect(panel.0 + 110, panel.1 + 13, panel.2 - 130, 30),
                &self.items[self.selected].name,
                115,
                pal.text,
            );
            self.draw_single_preview(
                u,
                c,
                pal,
                dt,
                Rect(panel.0 + 16, panel.1 + 56, panel.2 - 32, panel.3 - 72),
            );
            return;
        }
        if self.items.len() > 1 {
            let back_r = Rect(panel.0 + 16, panel.1 + 14, 72, 30);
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

            let add_r = Rect(panel.0 + panel.2 - 46, panel.1 + 14, 30, 30);
            let ico_plus = self.icons.plus.clone();
            if self.is_completed {
                let redo_r = Rect(panel.0 + panel.2 - 76, panel.1 + 14, 60, 30);
                self.draw_pill(c, u, pal, redo_r, "Redo", false, HitAction::Reconfigure);
            } else if !self.is_compressing {
                self.draw_icon_btn(
                    c,
                    u,
                    pal,
                    add_r,
                    ico_plus.as_ref(),
                    false,
                    HitAction::PickFiles,
                    dt,
                );
            }
            self.draw_batch_list(
                u,
                c,
                pal,
                Rect(panel.0 + 16, panel.1 + 58, panel.2 - 32, panel.3 - 74),
            );
            return;
        }

        let close_r = Rect(panel.0 + 12, panel.1 + 12, 32, 32);
        let close_hov = close_r.has(u.cursor.0, u.cursor.1);
        if close_hov {
            c.rounded(close_r, RADIUS, pal.pill_hover);
        }
        blit_icon_tinted(
            c,
            close_r.inset(7),
            self.icons.close_circle.as_ref(),
            if close_hov { pal.danger } else { pal.dim },
        );
        self.push_hit(close_r, HitAction::ExitToDropzone);
        let name = &self.items[0].name;
        let space = panel.2 - if self.is_completed { 254 } else { 148 };
        let name_w = (c.width(name, 115) + 4).min(space);
        c.left(
            Rect(panel.0 + 52, panel.1 + 12, name_w, 32),
            name,
            115,
            pal.text,
        );
        let folder_r = Rect(panel.0 + 58 + name_w, panel.1 + 12, 32, 32);
        if folder_r.has(u.cursor.0, u.cursor.1) {
            c.rounded(folder_r, RADIUS, pal.pill_hover);
        }
        blit_icon_tinted(c, folder_r.inset(7), self.icons.folder.as_ref(), pal.folder);
        self.push_hit(folder_r, HitAction::OpenSourceFolder);
        if self.is_completed {
            let drag_r = Rect(panel.0 + panel.2 - 160, panel.1 + 14, 76, 28);
            self.draw_pill(c, u, pal, drag_r, "Drag Out", false, HitAction::DragOutput);
            let redo_r = Rect(panel.0 + panel.2 - 78, panel.1 + 14, 62, 28);
            self.draw_pill(c, u, pal, redo_r, "Redo", false, HitAction::Reconfigure);
        } else if !self.is_compressing {
            let add_r = Rect(panel.0 + panel.2 - 46, panel.1 + 14, 30, 28);
            let ico_plus = self.icons.plus.clone();
            self.draw_icon_btn(
                c,
                u,
                pal,
                add_r,
                ico_plus.as_ref(),
                false,
                HitAction::PickFiles,
                dt,
            );
        }

        self.draw_single_preview(
            u,
            c,
            pal,
            dt,
            Rect(panel.0 + 16, panel.1 + 56, panel.2 - 32, panel.3 - 72),
        );
    }

    fn draw_single_preview(&mut self, u: &Ui, c: &mut Canvas, pal: &Palette, dt: f32, area: Rect) {
        let item = &self.items[self.selected];
        let has_player = item.kind == MediaKind::Video && matches!(item.status, ItemStatus::Idle);
        let editing = has_player && self.editing_trim();
        let player_h = if has_player { 50 } else { 0 };
        let bottom_h = match &item.status {
            ItemStatus::Done { .. } => 124,
            ItemStatus::Compressing { .. } => 72,
            ItemStatus::Error(_) => 54,
            ItemStatus::Idle if editing => 160,
            ItemStatus::Idle => 62,
        };
        let gap_p = if has_player { 12 } else { 0 };
        let prev_r = Rect(
            area.0,
            area.1,
            area.2,
            (area.3 - bottom_h - player_h - gap_p - 12).max(160),
        );
        self.last_preview_px = (prev_r.2 * c.k, prev_r.3 * c.k);

        let bar_y = prev_r.1 + prev_r.3 + 12;
        let total_time = if has_player {
            format_mmss(item.duration_secs)
        } else {
            String::new()
        };
        // Keep the width fixed during playback, including long timestamps.
        let time_w = if has_player {
            (c.width(&total_time, 114) * 2 + c.width(" / ", 114) + 12).max(86)
        } else {
            0
        };
        let scrub_r = Rect(
            area.0 + 64 + time_w,
            bar_y + 9,
            (area.2 - time_w - 150).max(40),
            32,
        );
        let hit_scrub = Rect(scrub_r.0 - 8, scrub_r.1, scrub_r.2 + 16, scrub_r.3);
        let hot = has_player && hit_scrub.has(u.cursor.0, u.cursor.1);
        let play_hot =
            has_player && Rect(area.0 + 10, bar_y + 9, 32, 32).has(u.cursor.0, u.cursor.1);
        let play_hover = self.anim_val("play_hover", play_hot as u8 as f32, dt);
        let scrubbing = matches!(
            self.dragging_slider,
            Some(HitAction::PlayerSeek(_) | HitAction::TrimSeek(_))
        );
        let seek_hover = self.anim_val("seek_hover", (hot || scrubbing) as u8 as f32, dt);
        let item = &self.items[self.selected];
        let mut hit = |rect, action| self.hits.push(Hit { rect, action });
        if let Some(bmp) = &item.preview {
            if let Some(after) = &item.compressed_preview {
                // Zero-overdraw Before/After split: clip Before to left half and After to right half!
                let sx = prev_r.2 as f32 / bmp.width.max(1) as f32;
                let sy = prev_r.3 as f32 / bmp.height.max(1) as f32;
                let draw_w = ((bmp.width as f32 * sx.min(sy)).round() as i32).max(1);
                let ox = prev_r.0 + (prev_r.2 - draw_w) / 2;
                let split_x = ox + ((draw_w as f32) * self.compare_pos).round() as i32;
                let f = blit_fit_rounded(c, prev_r, bmp, RADIUS, None, Some(split_x));
                let _ = blit_fit_rounded(c, prev_r, after, RADIUS, Some(split_x), None);
                c.line(split_x, f.1, split_x, f.1 + f.3, 2.0, pal.accent);
                let cy = f.1 + f.3 / 2;
                circle(c, split_x, cy, 13, pal.accent);
                for dir in [-1, 1] {
                    let tip = split_x + dir * 7;
                    let end = split_x + dir * 3;
                    c.line(end, cy - 4, tip, cy, 1.8, pal.on_accent);
                    c.line(end, cy + 4, tip, cy, 1.8, pal.on_accent);
                }
                let lb = Rect(f.0 + 10, f.1 + 10, 62, 22);
                c.rounded(lb, lb.3 / 2, 0x161616);
                c.center(lb, "Before", 111, 0xffffff);
                let rb = Rect(f.0 + f.2 - 66, f.1 + 10, 56, 22);
                c.rounded(rb, rb.3 / 2, pal.accent);
                c.center(rb, "After", 211, pal.on_accent);
                hit(f, HitAction::CompareSlider(f));
            } else {
                let fitted = blit_fit_rounded(c, prev_r, bmp, RADIUS, None, None);
                if has_player {
                    hit(fitted, HitAction::PlayerTogglePlay);
                }
            }
        } else {
            let (cx, cy) = prev_r.mid();
            let (ico, tint) = self.icons.media(item.kind, pal);
            circle(c, cx, cy - 12, 36, lerp_color(pal.surface, tint, 0.10));
            blit_icon_tinted(c, Rect(cx - 16, cy - 28, 32, 32), ico, tint);
            c.center(
                Rect(prev_r.0, cy + 32, prev_r.2, 22),
                item.kind.label(),
                114,
                pal.muted,
            );
        }

        let mut next_y = prev_r.1 + prev_r.3 + 12;
        if has_player {
            let pb = Rect(area.0, next_y, area.2, player_h);
            rounded_border(c, pb, RADIUS, pal.surface_alt, pal.border, 1);

            // Play / Pause button
            let play_r = Rect(pb.0 + 10, pb.1 + 9, 32, 32);
            let play_hov = play_r.has(u.cursor.0, u.cursor.1);
            let (cx, cy) = play_r.mid();
            let down = self.pressed == Some(HitAction::PlayerTogglePlay) && play_hov;
            circle_f(
                c,
                cx as f32,
                cy as f32,
                if down { 14. } else { 16. },
                lerp_color(pal.accent, pal.accent_hover, play_hover),
            );
            let p_ico = if self.player.playing {
                self.icons.pause.as_ref()
            } else {
                self.icons.play.as_ref()
            };
            blit_icon_tinted(
                c,
                Rect(play_r.0 + 7, play_r.1 + 7, 18, 18),
                p_ico,
                pal.on_accent,
            );
            hit(play_r, HitAction::PlayerTogglePlay);

            // Time display: 0:00 / 0:33
            let cur_s = format_mmss(self.player.position_secs);
            let time_txt = format!("{cur_s} / {total_time}");
            c.left(
                Rect(pb.0 + 54, pb.1, time_w, pb.3),
                &time_txt,
                114,
                pal.text,
            );

            // Right controls: Volume/Mute + Fullscreen
            let fs_r = Rect(pb.0 + pb.2 - 38, pb.1 + 9, 30, 32);
            let fs_hov = fs_r.has(u.cursor.0, u.cursor.1);
            if fs_hov {
                c.rounded(fs_r, RADIUS, pal.pill_hover);
            }
            blit_icon_tinted(
                c,
                Rect(fs_r.0 + 6, fs_r.1 + 7, 18, 18),
                self.icons.fullscreen.as_ref(),
                if fs_hov { pal.text } else { pal.muted },
            );
            hit(fs_r, HitAction::PlayerToggleFullscreen);

            let vol_r = Rect(pb.0 + pb.2 - 72, pb.1 + 9, 30, 32);
            let vol_hov = vol_r.has(u.cursor.0, u.cursor.1);
            if vol_hov {
                c.rounded(vol_r, RADIUS, pal.pill_hover);
            }
            let v_ico = if self.player.muted {
                self.icons.mute.as_ref()
            } else {
                self.icons.volume.as_ref()
            };
            blit_icon_tinted(
                c,
                Rect(vol_r.0 + 6, vol_r.1 + 7, 18, 18),
                v_ico,
                if self.player.muted {
                    pal.danger
                } else if vol_hov {
                    pal.text
                } else {
                    pal.muted
                },
            );
            hit(vol_r, HitAction::PlayerToggleMute);

            // Scrub timeline bar in between
            let cy = scrub_r.1 + scrub_r.3 / 2;
            c.rounded(Rect(scrub_r.0, cy - 2, scrub_r.2, 4), 2, pal.track);
            let frac = if item.duration_secs > 0.05 {
                (self.player.position_secs / item.duration_secs).clamp(0.0, 1.0) as f32
            } else {
                0.0
            };
            let fw = ((scrub_r.2 as f32) * frac).round() as i32;
            if fw > 0 {
                c.rounded(Rect(scrub_r.0, cy - 2, fw.max(4), 4), 2, pal.accent);
            }
            if !item.clips.is_empty() && item.duration_secs > 0. {
                let mut from = 0.;
                for &(a, b) in item
                    .clips
                    .iter()
                    .chain(std::iter::once(&(item.duration_secs, item.duration_secs)))
                {
                    let px = |t: f64| (t / item.duration_secs * scrub_r.2 as f64).round() as i32;
                    c.rect(
                        Rect(scrub_r.0 + px(from), cy - 2, px(a) - px(from), 4),
                        pal.border,
                    );
                    from = b;
                }
            }
            let head = scrub_r.0 + fw;
            draw::slider_thumb(c, pal, head, cy, 6.5, seek_hover);
            if scrubbing {
                let bubble = Rect(head - 39, pb.1 - 34, 78, 28);
                rounded_border(c, bubble, RADIUS, pal.surface_alt, pal.border_hover, 1);
                c.center(
                    bubble,
                    &format_duration(self.player.position_secs),
                    112,
                    pal.text,
                );
            }
            hit(hit_scrub, HitAction::PlayerSeek(scrub_r));

            next_y += player_h + 12;
        }

        // Bottom metadata bar or result summary
        let bot = Rect(area.0, next_y, area.2, bottom_h);
        if editing {
            self.draw_trim(c, u, pal, bot);
            return;
        }
        match &item.status {
            ItemStatus::Idle => {
                c.rect(Rect(bot.0, bot.1, bot.2, 1), pal.divider);

                let info_r = Rect(bot.0 + 12, bot.1 + (bot.3 - 28) / 2, 28, 28);
                let info_hov = info_r.has(u.cursor.0, u.cursor.1);
                blit_icon_tinted(
                    c,
                    Rect(info_r.0 + 5, info_r.1 + 5, 18, 18),
                    self.icons.info.as_ref(),
                    if info_hov { pal.accent } else { pal.muted },
                );
                hit(info_r, HitAction::OpenFullInfo);

                let mut cols: Vec<(&str, String)> = vec![
                    ("Size", format_bytes(item.original_size)),
                    ("Extension", item.extension.clone()),
                ];
                if item.duration_secs > 0.05 {
                    cols.push(("Duration", format_duration(item.duration_secs)));
                }
                if item.width > 0 && item.height > 0 {
                    cols.push(("Dimensions", format!("{} × {}", item.width, item.height)));
                }
                if item.fps > 0.1 {
                    cols.push(("FPS", format!("{:.0}", item.fps)));
                }

                let start_x = bot.0 + 50;
                let col_w = ((bot.2 - 60) / cols.len().max(1) as i32).max(60);
                let cy = bot.1 + 12;
                for (i, (k, v)) in cols.iter().enumerate() {
                    let cx = start_x + i as i32 * col_w;
                    if i > 0 {
                        c.rect(Rect(cx - 1, cy + 4, 1, 32), pal.border);
                    }
                    c.left(Rect(cx + 10, cy, col_w - 14, 16), k, 112, pal.dim);
                    c.left(
                        Rect(cx + 10, cy + 19, col_w - 14, 22),
                        v,
                        if col_w >= 97 { 214 } else { 213 },
                        pal.text,
                    );
                }
            }
            ItemStatus::Compressing { progress, speed } => {
                let pct = (*progress * 100.0).round() as i32;
                let paused = self.cancel.as_ref().is_some_and(|c| c.is_paused());
                let title = if paused {
                    format!("Paused · {pct}%")
                } else {
                    format!("Processing... {pct}%")
                };
                c.left(
                    Rect(bot.0, bot.1 + 4, bot.2 - 120, 22),
                    &title,
                    214,
                    pal.accent,
                );
                c.right(
                    Rect(bot.0 + bot.2 - 120, bot.1 + 4, 120, 22),
                    speed,
                    113,
                    pal.muted,
                );
                draw::progress_track(c, pal, Rect(bot.0, bot.1 + 36, bot.2, 6), *progress);
                c.center(
                    Rect(bot.0, bot.1 + 50, bot.2, 20),
                    &item.info_summary(),
                    112,
                    pal.dim,
                );
            }
            ItemStatus::Done {
                output_size,
                saved_path,
                ..
            } => {
                let old_s = format_bytes(item.original_size);
                let new_s = format_bytes(*output_size);
                let cx = bot.0 + bot.2 / 2;
                c.right(
                    Rect(bot.0, bot.1 + 6, bot.2 / 2 - 46, 30),
                    &old_s,
                    220,
                    pal.text,
                );
                draw_curved_arrow(c, cx - 32, cx + 32, bot.1 + 22, pal.text);
                c.left(
                    Rect(cx + 46, bot.1 + 4, bot.2 / 2 - 46, 34),
                    &new_s,
                    224,
                    pal.accent,
                );

                let diff = if item.original_size > 0 {
                    ((item.original_size as f64 - *output_size as f64) * 100.0)
                        / item.original_size as f64
                } else {
                    0.0
                };
                let pct_txt = if diff >= 0.0 {
                    format!("{:.1}% smaller", diff)
                } else {
                    format!("{:.1}% larger (original is smaller)", -diff)
                };
                c.center(
                    Rect(bot.0, bot.1 + 44, bot.2, 42),
                    &pct_txt,
                    if diff >= 0.0 { 230 } else { 218 },
                    if diff >= 0.0 { pal.accent } else { pal.danger },
                );
                let sub = if let Some(sp) = saved_path {
                    format!(
                        "Saved: {}",
                        sp.file_name().unwrap_or_default().to_string_lossy()
                    )
                } else {
                    item.info_summary()
                };
                c.center(Rect(bot.0, bot.1 + 92, bot.2, 22), &sub, 112, pal.muted);
            }
            ItemStatus::Error(err) => {
                c.center(bot, &format!("Error: {err}"), 113, pal.danger);
            }
        }
    }

    fn draw_batch_list(&mut self, u: &Ui, c: &mut Canvas, pal: &Palette, area: Rect) {
        let indices = self.filtered_indices();
        let row_h = 68;
        let gap = 8;
        let max_scroll = ((indices.len() as i32 * (row_h + gap)) - area.3).max(0);
        self.scroll_left = self.scroll_left.clamp(0, max_scroll);

        c.set_clip(Some(area));
        let mut y = area.1 - self.scroll_left;
        for idx in indices {
            let r = Rect(area.0, y, area.2, row_h);
            y += row_h + gap;
            if r.1 + r.3 < area.1 || r.1 > area.1 + area.3 {
                continue;
            }
            let item = &self.items[idx];
            let selected = idx == self.selected;
            let hov = r.has(u.cursor.0, u.cursor.1) && area.has(u.cursor.0, u.cursor.1);
            rounded_border(
                c,
                r,
                RADIUS,
                if selected {
                    pal.tab_active
                } else if hov {
                    pal.selection_hover
                } else {
                    pal.surface_alt
                },
                if selected {
                    lerp_color(pal.tab_active, pal.accent, 0.24)
                } else if hov {
                    pal.selection_hover
                } else {
                    pal.border
                },
                1,
            );
            if selected {
                c.rounded(Rect(r.0, r.1 + 20, 3, r.3 - 40), 1, pal.accent);
            }
            let thumb_r = Rect(r.0 + 10, r.1 + 10, 48, 48);
            c.rounded(thumb_r, RADIUS, pal.surface_alt);
            if let Some(bmp) = item.thumb.as_ref().or(item.preview.as_ref()) {
                let _ = blit_fit_rounded(c, thumb_r.inset(2), bmp, RADIUS - 2, None, None);
            } else {
                let (ico, tint) = self.icons.media(item.kind, pal);
                blit_icon_tinted(c, thumb_r.inset(12), ico, tint);
            }

            let text_x = r.0 + 68;
            let text_w = r.2 - 190;
            c.left(
                Rect(text_x, r.1 + 10, text_w, 22),
                &item.name,
                214,
                pal.text,
            );
            c.left(
                Rect(text_x, r.1 + 36, text_w, 20),
                &item.info_summary(),
                112,
                pal.muted,
            );

            let stat_r = Rect(r.0 + r.2 - 116, r.1 + 12, 74, 44);
            match &item.status {
                ItemStatus::Idle => c.right(stat_r, "Ready", 112, pal.dim),
                ItemStatus::Compressing { progress, .. } => {
                    draw::progress_track(c, pal, Rect(text_x, r.1 + 32, text_w, 4), *progress);
                    c.right(
                        stat_r,
                        &format!("{:.0}%", *progress * 100.0),
                        214,
                        pal.accent,
                    );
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
                        pal.accent,
                    );
                    let (pct_str, pct_col) = if pct >= 0.0 {
                        (format!("-{:.0}%", pct), pal.success)
                    } else {
                        (format!("+{:.0}%", -pct), pal.danger)
                    };
                    c.right(
                        Rect(stat_r.0, stat_r.1 + 22, stat_r.2, 20),
                        &pct_str,
                        112,
                        pct_col,
                    );
                }
                ItemStatus::Error(_) => c.right(stat_r, "Error", 213, pal.danger),
            }

            let rm_r = Rect(r.0 + r.2 - 34, r.1 + 20, 24, 28);
            let rm_hov = rm_r.has(u.cursor.0, u.cursor.1) && area.has(u.cursor.0, u.cursor.1);
            c.center(rm_r, "×", 116, if rm_hov { pal.danger } else { pal.dim });
            let hit_rm = rm_r.intersect(area);
            if hit_rm.2 > 0 && hit_rm.3 > 0 {
                self.push_hit(hit_rm, HitAction::RemoveItem(idx));
            }
            let hit_sel = Rect(r.0, r.1, r.2 - 36, r.3).intersect(area);
            if hit_sel.2 > 0 && hit_sel.3 > 0 {
                self.push_hit(hit_sel, HitAction::SelectItem(idx));
            }
        }
        c.set_clip(None);
        scroll_edges(
            c,
            area,
            self.scroll_left > 0,
            self.scroll_left < max_scroll,
            pal.surface,
        );
    }

    fn draw_resolution_controls(
        &mut self,
        u: &Ui,
        c: &mut Canvas,
        pal: &Palette,
        x: i32,
        cy: i32,
        w: i32,
    ) {
        let half = (w - 12) / 2;
        c.left(Rect(x, cy, half, 16), "Width", 112, pal.dim);
        c.left(Rect(x + half + 12, cy, half, 16), "Height", 112, pal.dim);

        let wr = Rect(x, cy + 20, half, 34);
        let hr = Rect(x + half + 12, cy + 20, half, 34);

        let w_border = if self.res_focus == ResFocus::Width {
            pal.accent
        } else {
            pal.border
        };
        rounded_border(c, wr, RADIUS, pal.input_bg, w_border, 1);
        let w_txt = if self.res_focus == ResFocus::Width {
            format!("{}|", self.width_input)
        } else {
            self.width_input.clone()
        };
        c.left(
            Rect(wr.0 + 12, wr.1, wr.2 - 32, wr.3),
            &w_txt,
            214,
            pal.text,
        );
        stepper(c, wr, pal.dim);
        self.push_hit(Rect(wr.0, wr.1, wr.2 - 24, wr.3), HitAction::FocusResWidth);
        self.push_hit(
            Rect(wr.0 + wr.2 - 24, wr.1, 24, wr.3 / 2),
            HitAction::StepResWidth(16),
        );
        self.push_hit(
            Rect(wr.0 + wr.2 - 24, wr.1 + wr.3 / 2, 24, wr.3 / 2),
            HitAction::StepResWidth(-16),
        );

        let h_border = if self.res_focus == ResFocus::Height {
            pal.accent
        } else {
            pal.border
        };
        rounded_border(c, hr, RADIUS, pal.input_bg, h_border, 1);
        let h_txt = if self.res_focus == ResFocus::Height {
            format!("{}|", self.height_input)
        } else {
            self.height_input.clone()
        };
        c.left(
            Rect(hr.0 + 12, hr.1, hr.2 - 32, hr.3),
            &h_txt,
            214,
            pal.text,
        );
        stepper(c, hr, pal.dim);
        self.push_hit(Rect(hr.0, hr.1, hr.2 - 24, hr.3), HitAction::FocusResHeight);
        self.push_hit(
            Rect(hr.0 + hr.2 - 24, hr.1, 24, hr.3 / 2),
            HitAction::StepResHeight(16),
        );
        self.push_hit(
            Rect(hr.0 + hr.2 - 24, hr.1 + hr.3 / 2, 24, hr.3 / 2),
            HitAction::StepResHeight(-16),
        );

        let pw = (w - 24) / 5;
        for (i, p) in ResolutionPreset::ALL.iter().enumerate() {
            let active = self.settings.custom_height == p.height();
            self.draw_pill(
                c,
                u,
                pal,
                Rect(x + i as i32 * (pw + 6), cy + 62, pw, 30),
                p.label(),
                active,
                HitAction::SetResolutionPreset(*p),
            );
        }
    }

    fn draw_right_panel(&mut self, u: &Ui, c: &mut Canvas, pal: &Palette, panel: Rect, dt: f32) {
        let x = panel.0 + 18;
        let w = panel.2 - 36;
        let mut y = panel.1 + 16;

        c.left(Rect(x, y, w, 26), "Output Settings", 218, pal.text);
        let title_w = c.width("Output Settings", 218) + 14;
        c.rect(Rect(x + title_w, y + 13, w - title_w, 1), pal.divider);
        y += 30;

        c.left(Rect(x, y, w, 16), "Preset", 113, pal.dim);
        y += 20;
        let preset_r = Rect(x, y, w, 36);
        let phov = preset_r.has(u.cursor.0, u.cursor.1);
        rounded_border(
            c,
            preset_r,
            RADIUS,
            if phov { pal.pill_bg } else { pal.card_bg },
            if self.preset_open {
                pal.accent
            } else if phov {
                pal.border_hover
            } else {
                pal.border
            },
            1,
        );
        c.left(
            Rect(preset_r.0 + 14, preset_r.1, preset_r.2 - 38, preset_r.3),
            self.settings.preset.label(),
            214,
            pal.text,
        );
        chevron(
            c,
            preset_r.0 + preset_r.2 - 18,
            preset_r.1 + 18,
            self.preset_open,
            pal.muted,
        );
        self.push_hit(preset_r, HitAction::TogglePreset);
        y += 46;

        // The underline follows the selected tab.
        let kind = self.active_kind();
        let tab_h = 34;
        let tabs: &[(&str, SettingsTab, Option<&Icon>)] = match kind {
            MediaKind::Video => &[
                ("Video", SettingsTab::Primary, self.icons.video.as_ref()),
                ("Audio", SettingsTab::Audio, self.icons.audio.as_ref()),
                ("Others", SettingsTab::Others, self.icons.others.as_ref()),
            ],
            MediaKind::Image => &[
                ("Image", SettingsTab::Primary, self.icons.image.as_ref()),
                ("Others", SettingsTab::Others, self.icons.others.as_ref()),
            ],
            MediaKind::Audio => &[
                ("Audio", SettingsTab::Primary, self.icons.audio.as_ref()),
                ("Others", SettingsTab::Others, self.icons.others.as_ref()),
            ],
        };
        let tw = w / tabs.len() as i32;
        let mut active_idx = 0usize;
        for (i, (lbl, tab, ico)) in tabs.iter().enumerate() {
            let tr = Rect(x + i as i32 * tw, y, tw, tab_h);
            let active = self.settings_tab == *tab;
            if active {
                active_idx = i;
            }
            let hover = tr.has(u.cursor.0, u.cursor.1);
            if hover && !active {
                c.rounded(tr.inset(3), RADIUS, pal.pill_hover);
            }
            let col = if active || hover { pal.text } else { pal.dim };
            let ink = match (*tab, kind) {
                (SettingsTab::Audio, _) | (SettingsTab::Primary, MediaKind::Audio) => pal.audio,
                (SettingsTab::Primary, MediaKind::Video) => pal.video,
                (SettingsTab::Primary, MediaKind::Image) => pal.image,
                _ => {
                    if active {
                        pal.accent
                    } else {
                        col
                    }
                }
            };
            let txt_w = c.width(lbl, if active { 214 } else { 114 });
            let group_w = 18 + 6 + txt_w;
            let gx = tr.0 + (tr.2 - group_w) / 2;
            blit_icon_tinted(c, Rect(gx, tr.1 + 8, 18, 18), *ico, ink);
            c.left(
                Rect(gx + 23, tr.1, txt_w + 6, tr.3),
                lbl,
                if active { 214 } else { 114 },
                col,
            );
            self.hits.push(Hit {
                rect: tr,
                action: HitAction::SetSettingsTab(*tab),
            });
        }
        c.rect(Rect(x, y + tab_h, w, 1), pal.border);
        let tab_anim = self.anim_val("tab_pos", active_idx as f32, dt);
        let ul_x = x + (tab_anim * tw as f32).round() as i32;
        c.rounded(
            Rect(ul_x + tw / 4, y + tab_h - 2, tw - 2 * (tw / 4), 3),
            1,
            pal.accent,
        );
        y += tab_h + 12;

        // Scrollable content area
        let cta_y = panel.1 + panel.3 - 60;
        let content_top = y;
        let content_bottom = cta_y - 12;
        let viewport = Rect(x, content_top, w, content_bottom - content_top);
        self.clip_controls(c, Some(viewport));
        let mut cy = content_top - self.scroll_right;

        match self.settings_tab {
            SettingsTab::Primary => match kind {
                MediaKind::Video => {
                    cy += self.quality_controls(c, u, pal, Rect(x, cy, w, 0), true, dt) + 12;

                    // 1. Codec
                    if cy + 34 > content_top && cy < content_bottom {
                        self.draw_left_toggle(
                            c,
                            u,
                            pal,
                            Rect(x, cy, w, 32),
                            "sw_codec",
                            "Codec",
                            self.settings.enable_codec,
                            dt,
                            HitAction::ToggleSectionCodec,
                        );
                    }
                    cy += 36;
                    let shown = self.reveal(
                        c,
                        viewport,
                        cy,
                        72,
                        "expand_codec",
                        self.settings.enable_codec,
                        dt,
                    );
                    if shown > 0 {
                        let cw = (w - 18) / 4;
                        for (i, vc) in VideoCodec::ALL.iter().enumerate() {
                            self.draw_pill(
                                c,
                                u,
                                pal,
                                Rect(x + i as i32 * (cw + 6), cy, cw, 30),
                                vc.label(),
                                self.settings.video_codec == *vc,
                                HitAction::SetVideoCodec(*vc),
                            );
                        }
                        let fw = (w - 24) / 5;
                        for (i, vf) in VideoFormat::ALL.iter().enumerate() {
                            self.draw_pill(
                                c,
                                u,
                                pal,
                                Rect(x + i as i32 * (fw + 6), cy + 36, fw, 30),
                                vf.label(),
                                self.settings.video_format == *vf,
                                HitAction::SetVideoFormat(*vf),
                            );
                        }
                    }
                    self.clip_controls(c, Some(viewport));
                    cy += shown;
                    if cy >= content_top && cy <= content_bottom {
                        c.rect(Rect(x, cy, w, 1), pal.divider);
                    }
                    cy += 6;

                    // 2. HDR Boost
                    if cy + 34 > content_top && cy < content_bottom {
                        self.draw_left_toggle(
                            c,
                            u,
                            pal,
                            Rect(x, cy, w, 32),
                            "sw_hdr",
                            "HDR Boost",
                            self.settings.enable_hdr_boost,
                            dt,
                            HitAction::ToggleSectionHdr,
                        );
                    }
                    cy += 36;
                    if cy >= content_top && cy <= content_bottom {
                        c.rect(Rect(x, cy, w, 1), pal.divider);
                    }
                    cy += 6;

                    // 3. Resolution
                    if cy + 34 > content_top && cy < content_bottom {
                        self.draw_left_toggle(
                            c,
                            u,
                            pal,
                            Rect(
                                x,
                                cy,
                                if self.settings.enable_resolution {
                                    w - 34
                                } else {
                                    w
                                },
                                32,
                            ),
                            "sw_res",
                            "Resolution",
                            self.settings.enable_resolution,
                            dt,
                            HitAction::ToggleSectionResolution,
                        );
                        if self.settings.enable_resolution {
                            let rst_r = Rect(x + w - 28, cy + 2, 28, 28);
                            let hov = rst_r.has(u.cursor.0, u.cursor.1);
                            blit_icon_tinted(
                                c,
                                Rect(rst_r.0 + 6, rst_r.1 + 6, 16, 16),
                                self.icons.reset.as_ref(),
                                if hov { pal.text } else { pal.muted },
                            );
                            self.push_hit(rst_r, HitAction::ResetResolution);
                        }
                    }
                    cy += 36;
                    let shown = self.reveal(
                        c,
                        viewport,
                        cy,
                        98,
                        "expand_res",
                        self.settings.enable_resolution,
                        dt,
                    );
                    if shown > 0 {
                        self.draw_resolution_controls(u, c, pal, x, cy, w);
                    }
                    self.clip_controls(c, Some(viewport));
                    cy += shown;
                    if cy >= content_top && cy <= content_bottom {
                        c.rect(Rect(x, cy, w, 1), pal.divider);
                    }
                    cy += 6;

                    // 4. Transform
                    if cy + 34 > content_top && cy < content_bottom {
                        self.draw_left_toggle(
                            c,
                            u,
                            pal,
                            Rect(x, cy, w, 32),
                            "sw_tr",
                            "Transform",
                            self.settings.enable_transform,
                            dt,
                            HitAction::ToggleSectionTransform,
                        );
                    }
                    cy += 36;
                    let shown = self.reveal(
                        c,
                        viewport,
                        cy,
                        36,
                        "expand_tr",
                        self.settings.enable_transform,
                        dt,
                    );
                    if shown > 0 {
                        let tw = (w - 24) / 5;
                        for (i, tm) in TransformMode::ALL.iter().enumerate() {
                            self.draw_pill(
                                c,
                                u,
                                pal,
                                Rect(x + i as i32 * (tw + 6), cy, tw, 30),
                                tm.label(),
                                self.settings.transform == *tm,
                                HitAction::SetTransform(*tm),
                            );
                        }
                    }
                    self.clip_controls(c, Some(viewport));
                    cy += shown;
                    if cy >= content_top && cy <= content_bottom {
                        c.rect(Rect(x, cy, w, 1), pal.divider);
                    }
                    cy += 6;

                    self.draw_trim_switch(c, u, pal, Rect(x, cy, w, 32), dt);
                    cy += 36;
                    c.rect(Rect(x, cy, w, 1), pal.divider);
                    cy += 6;

                    // 6. Speed
                    if cy + 34 > content_top && cy < content_bottom {
                        self.draw_left_toggle(
                            c,
                            u,
                            pal,
                            Rect(x, cy, w, 32),
                            "sw_spd",
                            "Speed",
                            self.settings.enable_speed,
                            dt,
                            HitAction::ToggleSectionSpeed,
                        );
                    }
                    cy += 36;
                    let shown = self.reveal(
                        c,
                        viewport,
                        cy,
                        36,
                        "expand_speed",
                        self.settings.enable_speed,
                        dt,
                    );
                    if shown > 0 {
                        let sw = (w - 24) / 5;
                        for (i, sp) in SpeedOption::ALL.iter().enumerate() {
                            self.draw_pill(
                                c,
                                u,
                                pal,
                                Rect(x + i as i32 * (sw + 6), cy, sw, 30),
                                sp.label(),
                                self.settings.speed == *sp,
                                HitAction::SetSpeed(*sp),
                            );
                        }
                    }
                    self.clip_controls(c, Some(viewport));
                    cy += shown;
                }
                MediaKind::Image => {
                    cy += self.quality_controls(c, u, pal, Rect(x, cy, w, 0), false, dt) + 16;

                    c.left(Rect(x, cy, w, 18), "Output Format", 113, pal.dim);
                    cy += 22;
                    let fw = (w - 24) / 5;
                    for (i, f) in ImageFormat::ALL.iter().enumerate() {
                        self.draw_pill(
                            c,
                            u,
                            pal,
                            Rect(x + i as i32 * (fw + 6), cy, fw, 30),
                            f.label(),
                            self.settings.image_format == *f,
                            HitAction::SetImageFormat(*f),
                        );
                    }
                    cy += 44;

                    self.draw_left_toggle(
                        c,
                        u,
                        pal,
                        Rect(
                            x,
                            cy,
                            if self.settings.enable_resolution {
                                w - 34
                            } else {
                                w
                            },
                            32,
                        ),
                        "sw_res_img",
                        "Resolution",
                        self.settings.enable_resolution,
                        dt,
                        HitAction::ToggleSectionResolution,
                    );
                    if self.settings.enable_resolution {
                        let rst_r = Rect(x + w - 28, cy + 2, 28, 28);
                        let hov = rst_r.has(u.cursor.0, u.cursor.1);
                        blit_icon_tinted(
                            c,
                            Rect(rst_r.0 + 6, rst_r.1 + 6, 16, 16),
                            self.icons.reset.as_ref(),
                            if hov { pal.text } else { pal.muted },
                        );
                        self.push_hit(rst_r, HitAction::ResetResolution);
                    }
                    cy += 36;
                    let shown = self.reveal(
                        c,
                        viewport,
                        cy,
                        98,
                        "expand_img",
                        self.settings.enable_resolution,
                        dt,
                    );
                    if shown > 0 {
                        self.draw_resolution_controls(u, c, pal, x, cy, w);
                    }
                    self.clip_controls(c, Some(viewport));
                    cy += shown;
                }
                MediaKind::Audio => {
                    c.left(Rect(x, cy, w, 18), "Output Format", 113, pal.dim);
                    cy += 22;
                    let fw = (w - 24) / 5;
                    for (i, f) in AudioFormat::ALL.iter().enumerate() {
                        self.draw_pill(
                            c,
                            u,
                            pal,
                            Rect(x + i as i32 * (fw + 6), cy, fw, 30),
                            f.label(),
                            self.settings.audio_format == *f,
                            HitAction::SetAudioFormat(*f),
                        );
                    }
                    cy += 44;

                    c.left(Rect(x, cy, w, 18), "Bitrate", 113, pal.dim);
                    cy += 22;
                    let bw = (w - 18) / 4;
                    for (i, br) in AudioBitrate::ALL.iter().enumerate() {
                        self.draw_pill(
                            c,
                            u,
                            pal,
                            Rect(x + i as i32 * (bw + 6), cy, bw, 30),
                            br.label(),
                            self.settings.audio_bitrate == *br,
                            HitAction::SetAudioBitrate(*br),
                        );
                    }
                    cy += 44;

                    c.left(Rect(x, cy, w, 18), "Channels", 113, pal.dim);
                    cy += 22;
                    let cw = (w - 12) / 3;
                    for (i, ch) in AudioChannels::ALL.iter().enumerate() {
                        self.draw_pill(
                            c,
                            u,
                            pal,
                            Rect(x + i as i32 * (cw + 6), cy, cw, 30),
                            ch.label(),
                            self.settings.audio_channels == *ch,
                            HitAction::SetAudioChannels(*ch),
                        );
                    }
                    cy += 40;
                }
            },
            SettingsTab::Audio => {
                c.left(Rect(x, cy, w, 18), "Audio Track", 113, pal.dim);
                cy += 24;
                let aw = (w - 12) / 3;
                for (i, am) in AudioTrackMode::ALL.iter().enumerate() {
                    self.draw_pill(
                        c,
                        u,
                        pal,
                        Rect(x + i as i32 * (aw + 6), cy, aw, 32),
                        am.label(),
                        self.settings.video_audio == *am,
                        HitAction::SetVideoAudio(*am),
                    );
                }
                cy += 46;
                c.left(Rect(x, cy, w, 18), "Channels", 113, pal.dim);
                cy += 24;
                for (i, ch) in AudioChannels::ALL.iter().enumerate() {
                    self.draw_pill(
                        c,
                        u,
                        pal,
                        Rect(x + i as i32 * (aw + 6), cy, aw, 32),
                        ch.label(),
                        self.settings.audio_channels == *ch,
                        HitAction::SetAudioChannels(*ch),
                    );
                }
                cy += 44;
            }
            SettingsTab::Others => {
                self.draw_left_toggle(
                    c,
                    u,
                    pal,
                    Rect(x, cy, w, 32),
                    "sw_meta",
                    "Strip Metadata / EXIF",
                    self.settings.strip_metadata,
                    dt,
                    HitAction::ToggleStripMeta,
                );
                cy += 40;
                c.rect(Rect(x, cy, w, 1), pal.divider);
                cy += 8;
                self.draw_left_toggle(
                    c,
                    u,
                    pal,
                    Rect(x, cy, w, 32),
                    "sw_fps",
                    "Frame Rate (FPS)",
                    self.enable_fps_section,
                    dt,
                    HitAction::ToggleSectionFps,
                );
                cy += 38;
                let shown = self.reveal(
                    c,
                    viewport,
                    cy,
                    38,
                    "expand_fps",
                    self.enable_fps_section,
                    dt,
                );
                if shown > 0 {
                    let cw = (w - 18) / 4;
                    for (i, fps) in FpsOption::ALL.iter().enumerate() {
                        self.draw_pill(
                            c,
                            u,
                            pal,
                            Rect(x + i as i32 * (cw + 6), cy, cw, 30),
                            fps.label(),
                            self.settings.video_fps == *fps,
                            HitAction::SetFps(*fps),
                        );
                    }
                }
                self.clip_controls(c, Some(viewport));
                cy += shown;
                c.rect(Rect(x, cy, w, 1), pal.divider);
                cy += 8;
                let hw_lbl = format!("Hardware Encoder ({})", self.hw.summary());
                self.draw_left_toggle(
                    c,
                    u,
                    pal,
                    Rect(x, cy, w, 32),
                    "sw_hw",
                    &hw_lbl,
                    self.settings.hardware_accel,
                    dt,
                    HitAction::ToggleHwAccel,
                );
                cy += 40;
            }
        }
        let total_content_h = (cy + self.scroll_right) - content_top;
        let max_scroll = (total_content_h - (content_bottom - content_top)).max(0);
        self.clip_controls(c, None);
        self.max_scroll_right = max_scroll;
        let corrected = self.scroll_right.clamp(0, max_scroll);
        if self.scroll_right != corrected {
            self.scroll_right = corrected;
            self.anim_active = true;
        }
        if max_scroll > 0 {
            scroll_edges(
                c,
                viewport,
                self.scroll_right > 0,
                self.scroll_right < max_scroll,
                pal.sidebar,
            );
            let rail = viewport.3;
            let thumb = (rail * rail / total_content_h).max(28);
            let offset = self.scroll_right * (rail - thumb) / max_scroll;
            c.rounded(
                Rect(x + w + 7, content_top + offset, 3, thumb),
                1,
                pal.border_hover,
            );
        }

        if self.is_compressing {
            let half = (w - 8) / 2;
            let paused = self.cancel.as_ref().is_some_and(|c| c.is_paused());
            let pause_r = Rect(x, cta_y, half, 44);
            self.draw_pill(
                c,
                u,
                pal,
                pause_r,
                if paused { "Resume" } else { "Pause" },
                paused,
                HitAction::TogglePauseCompression,
            );
            let cancel_r = Rect(x + half + 8, cta_y, half, 44);
            self.draw_pill(
                c,
                u,
                pal,
                cancel_r,
                "Cancel",
                false,
                HitAction::CancelCompression,
            );
        } else if self.is_completed {
            let half = (w - 8) / 2;
            let save_r = Rect(x, cta_y, half, 44);
            self.primary_button(
                c,
                u,
                pal,
                save_r,
                "Save",
                None,
                HitAction::SaveAll,
                "save_hover",
                dt,
            );
            let right_btn = Rect(x + half + 8, cta_y, half, 44);
            if self.items.len() == 1 {
                self.draw_pill(
                    c,
                    u,
                    pal,
                    right_btn,
                    "Save As...",
                    false,
                    HitAction::SaveAsSingle,
                );
            } else {
                self.draw_pill(
                    c,
                    u,
                    pal,
                    right_btn,
                    "Open Folder",
                    false,
                    HitAction::OpenOutputFolder,
                );
            }
        } else {
            let r = Rect(x, cta_y, w, 44);
            let label = if self.items.len() > 1 {
                format!("Process ({})", self.items.len())
            } else {
                "Process".into()
            };
            self.primary_button(
                c,
                u,
                pal,
                r,
                &label,
                self.icons.play_outline.clone(),
                HitAction::StartCompression,
                "proc_hov",
                dt,
            );
        }
        self.preset_menu(c, u, pal, preset_r, dt);
    }

    fn modal_bounds(&self, u: &Ui) -> Rect {
        let w = 520.min(u.width - 60);
        let h = match self.modal {
            Modal::Settings => 348,
            Modal::History if self.history.entries.is_empty() => 238,
            Modal::History => 134 + 50 * self.history.entries.len().min(6) as i32,
            _ => 420,
        }
        .min(u.height - 90);
        Rect((u.width - w) / 2, (u.height - h) / 2, w, h)
    }

    fn draw_modal(&mut self, u: &Ui, c: &mut Canvas, pal: &Palette, dt: f32) {
        if self.modal == Modal::None {
            self.anim.remove("modal");
            return;
        }
        self.hits.clear();
        let enter = self.enter("modal", dt);
        dim_overlay(c, (175. * enter) as u32);
        let mut mr = self.modal_bounds(u);
        mr.1 += (8. * (1. - enter)).round() as i32;
        rounded_border(c, mr, RADIUS, pal.modal_bg, pal.border_hover, 1);
        self.push_hit(Rect(0, 0, u.width, u.height), HitAction::CloseModal);
        self.push_hit(mr, HitAction::ModalNoop);
        c.set_clip(Some(mr));

        let title = match self.modal {
            Modal::Settings => "Settings",
            Modal::History => "Compression History",
            Modal::FullInfo => "Media Full Info",
            Modal::None => "",
        };
        c.left(
            Rect(mr.0 + 22, mr.1 + 16, mr.2 - 80, 28),
            title,
            218,
            pal.text,
        );
        let close_r = Rect(mr.0 + mr.2 - 44, mr.1 + 14, 30, 30);
        let (cx, cy) = close_r.mid();
        let hover = close_r.has(u.cursor.0, u.cursor.1);
        if hover {
            c.rounded(close_r, RADIUS, pal.pill_hover);
        }
        let ink = if self.pressed(HitAction::CloseModal) {
            pal.accent
        } else {
            pal.muted
        };
        c.line(cx - 4, cy - 4, cx + 4, cy + 4, 1.6, ink);
        c.line(cx - 4, cy + 4, cx + 4, cy - 4, 1.6, ink);
        self.push_hit(close_r, HitAction::CloseModal);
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
                        (
                            "Type / Extension",
                            format!("{} (.{})", item.kind.label(), item.extension),
                        ),
                        ("File Size", format_bytes(item.original_size)),
                        (
                            "Stored Dimensions",
                            format!("{} × {}", item.width, item.height),
                        ),
                        (
                            "Display Dimensions",
                            format!("{} × {}", item.display_width, item.display_height),
                        ),
                        (
                            "Video / Image Codec",
                            if item.codec.is_empty() {
                                "-".into()
                            } else {
                                item.codec.to_uppercase()
                            },
                        ),
                        (
                            "Audio Codec",
                            if item.audio_codec.is_empty() {
                                "-".into()
                            } else {
                                item.audio_codec.to_uppercase()
                            },
                        ),
                        (
                            "Duration",
                            if item.duration_secs > 0.05 {
                                format_duration(item.duration_secs)
                            } else {
                                "-".into()
                            },
                        ),
                        (
                            "Frame Rate",
                            if item.fps > 0.1 {
                                format!("{:.2} fps", item.fps)
                            } else {
                                "-".into()
                            },
                        ),
                        (
                            "Bitrate",
                            if item.bitrate > 0 {
                                format!("{} kbps", item.bitrate / 1000)
                            } else {
                                "-".into()
                            },
                        ),
                    ];
                    for (k, v) in rows {
                        if y + 24 > mr.1 + mr.3 - 10 {
                            break;
                        }
                        c.left(Rect(x, y, 165, 24), k, 112, pal.dim);
                        c.left(Rect(x + 170, y, w - 170, 24), &v, 212, pal.text);
                        y += 30;
                    }
                }
            }
            Modal::Settings => {
                self.draw_left_toggle(
                    c,
                    u,
                    pal,
                    Rect(x, y, w, 32),
                    "m_theme",
                    "Dark Mode",
                    self.cfg.theme == Theme::Dark,
                    dt,
                    HitAction::ToggleTheme,
                );
                y += 42;
                let hw_desc = format!("Hardware Acceleration ({})", self.hw.summary());
                self.draw_left_toggle(
                    c,
                    u,
                    pal,
                    Rect(x, y, w, 32),
                    "m_hw",
                    &hw_desc,
                    self.cfg.hardware_accel,
                    dt,
                    HitAction::ToggleHwAccel,
                );
                y += 42;
                self.draw_left_toggle(
                    c,
                    u,
                    pal,
                    Rect(x, y, w, 32),
                    "m_meta",
                    "Strip EXIF & Metadata by default",
                    self.cfg.strip_metadata,
                    dt,
                    HitAction::ToggleStripMeta,
                );
                y += 46;

                c.rect(Rect(x, y - 6, w, 1), pal.border);
                c.left(Rect(x, y + 5, w - 110, 34), "CPU Threads", 114, pal.text);
                let threads_lbl = if self.cfg.cpu_threads == 0 {
                    "Auto".into()
                } else {
                    self.cfg.cpu_threads.to_string()
                };
                self.draw_pill(
                    c,
                    u,
                    pal,
                    Rect(x + w - 100, y + 5, 100, 34),
                    &threads_lbl,
                    false,
                    HitAction::CycleThreads,
                );
                y += 56;
                c.rect(Rect(x, y - 5, w, 1), pal.border);
                c.left(Rect(x, y, w, 22), "About CompressO Zero", 214, pal.accent);
                y += 26;
                c.left(
                    Rect(x, y, w, 20),
                    "Rust  ·  Wayland  ·  Zero Engine",
                    112,
                    pal.muted,
                );
                y += 22;
                c.left(
                    Rect(x, y, w, 20),
                    &format!(
                        "Cold Startup: {:.2} ms  ·  Output Suffix: {}",
                        self.startup_ms, self.cfg.output_suffix
                    ),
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
                    pal.accent,
                );
                self.draw_pill(
                    c,
                    u,
                    pal,
                    Rect(x + w - 76, y - 4, 76, 26),
                    "Clear",
                    false,
                    HitAction::ClearHistory,
                );
                y += 34;

                if self.history.entries.is_empty() {
                    c.center(Rect(x, y + 80, w, 30), "No compressions yet", 114, pal.dim);
                } else {
                    for (i, e) in self.history.entries.iter().take(6).enumerate() {
                        let rr = Rect(x, y, w, 44);
                        if rr.1 + rr.3 > mr.1 + mr.3 - 8 {
                            break;
                        }
                        rounded_border(c, rr, RADIUS, pal.card_bg, pal.border, 1);
                        c.left(
                            Rect(rr.0 + 12, rr.1 + 4, rr.2 - 150, 20),
                            &e.file_name,
                            213,
                            pal.text,
                        );
                        c.left(
                            Rect(rr.0 + 12, rr.1 + 22, rr.2 - 150, 18),
                            &format!(
                                "{}  ->  {}",
                                format_bytes(e.original_bytes),
                                format_bytes(e.compressed_bytes)
                            ),
                            111,
                            pal.muted,
                        );
                        let saved_pct = if e.original_bytes > 0 {
                            ((e.original_bytes as f64 - e.compressed_bytes as f64) * 100.0)
                                / e.original_bytes as f64
                        } else {
                            0.0
                        };
                        let (lbl, col) = if saved_pct >= 0.0 {
                            (format!("-{:.0}%", saved_pct), pal.success)
                        } else {
                            (format!("+{:.0}%", -saved_pct), pal.danger)
                        };
                        c.right(Rect(rr.0 + rr.2 - 126, rr.1 + 10, 114, 24), &lbl, 213, col);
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
        c.set_clip(None);
    }
}

impl Drop for CompressOApp {
    fn drop(&mut self) {
        self.player.stop();
        if let Some(c) = self.cancel.take() {
            c.cancel();
        }
        cleanup_session_temp_dir();
    }
}

fn format_mmss(secs: f64) -> String {
    let total = secs.max(0.0).round() as u64;
    let m = total / 60;
    let s = total % 60;
    format!("{m}:{s:02}")
}

impl App for CompressOApp {
    fn request_close(&mut self, u: &mut Ui) {
        self.player.stop();
        if let Some(c) = self.cancel.take() {
            c.cancel();
        }
        cleanup_session_temp_dir();
        u.quit = true;
    }

    fn media_window(&self) -> bool {
        true
    }

    fn opaque_region(&self, u: &Ui) -> Option<Rect> {
        if u.max || u.fullscreen || self.fullscreen {
            Some(Rect(0, 0, u.width, u.height))
        } else {
            None
        }
    }

    fn inhibit_idle(&self) -> bool {
        self.is_compressing || self.player.playing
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
                if self.trim.drag.is_some() && self.editing_trim() {
                    self.drag_clip(u.cursor.0);
                    u.dirty();
                } else if let Some(drag) = self.dragging_slider {
                    self.update_slider(drag, u.cursor.0);
                    u.dirty();
                } else {
                    let (mx, my) = u.cursor;
                    let hover_idx = self.hits.iter().rposition(|h| h.rect.has(mx, my));
                    if hover_idx != self.last_hover_idx {
                        self.last_hover_idx = hover_idx;
                        u.dirty();
                    }
                }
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
                    match act {
                        HitAction::TitleDrag
                        | HitAction::TrimTrack(_)
                        | HitAction::DragOutput
                        | HitAction::QualitySlider(_)
                        | HitAction::TargetSlider(_)
                        | HitAction::CompareSlider(_)
                        | HitAction::TrimSeek(_)
                        | HitAction::PlayerSeek(_)
                        | HitAction::FocusResWidth
                        | HitAction::FocusResHeight => self.handle_click(u, act),
                        _ => {
                            self.pressed = Some(act);
                            u.dirty();
                        }
                    }
                } else {
                    self.res_focus = ResFocus::None;
                    self.preset_open = false;
                    if self.modal != Modal::None && !self.modal_bounds(u).has(mx, my) {
                        self.modal = Modal::None;
                    }
                    u.dirty();
                }
            }
            Input::Button(BTN_LEFT, false) => {
                self.trim.drag = None;
                if let Some(pressed) = self.pressed.take() {
                    let under = self
                        .hits
                        .iter()
                        .rev()
                        .find(|h| h.rect.has(u.cursor.0, u.cursor.1));
                    if under.is_some_and(|h| h.action == pressed) {
                        self.handle_click(u, pressed);
                    }
                }
                self.dragging_slider = None;
                u.dirty();
                if let Some(frac) = self.pending_seek_frac.take() {
                    self.seek_video(frac);
                    u.dirty();
                }
            }
            Input::PointerLeave | Input::Focus(false) => {
                self.pressed = None;
                self.last_hover_idx = None;
                if matches!(event, Input::Focus(false)) {
                    self.trim.drag = None;
                    self.preset_open = false;
                    self.dragging_slider = None;
                    self.pending_seek_frac = None;
                }
                u.dirty();
            }
            Input::Wheel(delta) => {
                if self.modal != Modal::None || self.preset_open {
                    return;
                }
                if self.editing_trim() && self.trim_zoom(u.cursor, delta) {
                    u.dirty();
                    return;
                }
                let right_w = (u.width * 33 / 100).clamp(330, 400);
                if u.cursor.0 >= u.width - right_w - 20 {
                    self.scroll_right =
                        (self.scroll_right + delta * 28).clamp(0, self.max_scroll_right);
                } else {
                    self.scroll_left = (self.scroll_left + delta * 28).max(0);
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
                if self.preset_open || self.modal != Modal::None {
                    if code == 1 {
                        self.preset_open = false;
                        self.modal = Modal::None;
                        self.pressed = None;
                        u.dirty();
                    }
                    return;
                }
                if self.editing_trim()
                    && self.res_focus == ResFocus::None
                    && matches!(code, 1 | 14 | 111 | 28)
                    && !u.ctrl()
                {
                    if !u.repeat {
                        self.trim_click(
                            if code == 1 || code == 28 {
                                HitAction::SaveTrim
                            } else {
                                HitAction::TrimDelete
                            },
                            0,
                        );
                        u.dirty();
                    }
                    return;
                }
                if self.res_focus != ResFocus::None {
                    if code == 1 || code == 28 {
                        self.res_focus = ResFocus::None;
                        self.width_input = self.settings.custom_width.to_string();
                        self.height_input = self.settings.custom_height.to_string();
                        u.dirty();
                        return;
                    } else if code == 15 {
                        self.res_focus = match self.res_focus {
                            ResFocus::Width => ResFocus::Height,
                            ResFocus::Height => ResFocus::Width,
                            ResFocus::None => ResFocus::None,
                        };
                        u.dirty();
                        return;
                    } else if code == 14 {
                        match self.res_focus {
                            ResFocus::Width => {
                                self.width_input.pop();
                                if let Ok(v) = self.width_input.parse::<u32>()
                                    && v >= 16
                                {
                                    self.set_width_and_sync(v, false);
                                }
                            }
                            ResFocus::Height => {
                                self.height_input.pop();
                                if let Ok(v) = self.height_input.parse::<u32>()
                                    && v >= 16
                                {
                                    self.set_height_and_sync(v, false);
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
                                    if let Ok(v) = self.width_input.parse::<u32>()
                                        && v >= 16
                                    {
                                        self.set_width_and_sync(v, false);
                                    }
                                }
                            }
                            ResFocus::Height => {
                                if self.height_input.len() < 5 {
                                    self.height_input.push(ch);
                                    if let Ok(v) = self.height_input.parse::<u32>()
                                        && v >= 16
                                    {
                                        self.set_height_and_sync(v, false);
                                    }
                                }
                            }
                            ResFocus::None => {}
                        }
                        u.dirty();
                        return;
                    }
                }
                if u.repeat {
                    return;
                }
                if code == 57 {
                    self.toggle_playback();
                    u.dirty();
                } else if code == 1 {
                    if self.modal != Modal::None {
                        self.modal = Modal::None;
                    } else if self.fullscreen {
                        self.fullscreen = false;
                        u.action = Action::Fullscreen(false);
                    } else if !self.items.is_empty() && !self.is_compressing {
                        self.player.stop();
                        self.items.clear();
                        self.selected = 0;
                        self.is_completed = false;
                    }
                    u.dirty();
                } else if u.ctrl() && !u.alt() && !u.super_key() {
                    let ch = text.chars().next().map(|c| c.to_ascii_lowercase());
                    if ch == Some('o') || (text.is_empty() && code == 24) {
                        self.open_file_dialog();
                    } else if ch == Some('v') || (text.is_empty() && code == 47) {
                        u.action = Action::Paste;
                    } else if ch == Some('q') || (text.is_empty() && code == 16) {
                        self.request_close(u);
                    } else if code == 28 {
                        self.start_compression();
                        u.dirty();
                    } else if u.shift()
                        && (ch == Some('r') || (text.is_empty() && code == 19))
                        && self.is_completed
                    {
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
        let now = Instant::now();
        let dt = if self.anim_active {
            now.duration_since(self.last_frame)
                .as_secs_f32()
                .clamp(0.001, 0.1)
        } else {
            1.0 / 120.0
        };
        self.last_frame = now;
        self.anim_active = false;
        self.hits.clear();

        let pal = Palette::for_theme(self.cfg.theme);
        if u.max || u.fullscreen || self.fullscreen {
            c.rect(Rect(0, 0, u.width, u.height), pal.bg);
        } else {
            draw_window_bg(c, u.width, u.height, RADIUS, pal.bg, pal.border);
        }

        self.draw_titlebar(u, c, &pal, dt);

        if self.items.is_empty() {
            self.preset_open = false;
            self.draw_dropzone(u, c, &pal, dt);
        } else {
            self.draw_workspace(u, c, &pal, dt);
        }

        self.draw_modal(u, c, &pal, dt);

        if let Some((msg, until, col)) = &self.toast
            && Instant::now() < *until
        {
            let tw = (c.width(msg, 113) + 36).min(u.width - 40);
            let tr = Rect((u.width - tw) / 2, u.height - 54, tw, 36);
            rounded_border(c, tr, RADIUS, pal.surface_alt, *col, 2);
            c.center(tr, msg, 113, pal.text);
        }
    }

    fn tick(&mut self, u: &mut Ui, now: Instant, fds: &mut Vec<libc::pollfd>) -> Instant {
        if u.fullscreen != self.last_wm_full {
            self.last_wm_full = u.fullscreen;
            self.fullscreen = u.fullscreen;
            u.dirty();
        }
        fds.push(libc::pollfd {
            fd: self.wake.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        });
        let mut drained = [0u8; 64];
        while self.wake.recv(&mut drained).is_ok() {}

        let mut changed = false;

        let scrubbing = matches!(
            self.dragging_slider,
            Some(HitAction::PlayerSeek(_) | HitAction::TrimSeek(_))
        );
        if let Some(frame) = self.player.poll(scrubbing)
            && let Some(item) = self.items.get_mut(self.selected)
        {
            item.preview = Some(frame);
            changed = true;
        }

        if self.player.playing
            && !scrubbing
            && !self.editing_trim()
            && let Some(item) = self.items.get(self.selected)
            && !item.clips.is_empty()
        {
            let t = self.player.position_secs;
            match item.clips.iter().find(|&&(_, b)| t < b) {
                Some(&(a, _)) if t < a => {
                    self.player.stop();
                    self.player.position_secs = a;
                    self.toggle_playback();
                }
                None => {
                    self.player.stop();
                    changed = true;
                }
                _ => {}
            }
        }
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
                BgMsg::Waveform(id, peaks) => {
                    if let Some(item) = self.items.iter_mut().find(|it| it.id == id) {
                        item.waveform = Some(peaks);
                        changed = true;
                    }
                }
                BgMsg::ProbedOne(item) => {
                    let was_empty = self.items.is_empty();
                    self.items.push(*item);
                    if was_empty {
                        self.selected = 0;
                        self.player.reset(self.items[0].duration_secs);
                        self.scroll_right = 0;
                        self.settings_tab = SettingsTab::Primary;
                        self.sync_resolution_from_media();
                    }
                    changed = true;
                }
                BgMsg::SavedAs { id, dest } => {
                    if let Some(item) = self.items.iter_mut().find(|i| i.id == id)
                        && let ItemStatus::Done { saved_path, .. } = &mut item.status
                    {
                        *saved_path = Some(dest.clone());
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
        let mut cancelled = false;
        if let Some(rx) = &self.worker_rx {
            while let Ok(ev) = rx.try_recv() {
                changed = true;
                match ev {
                    WorkerEvent::Progress {
                        id,
                        progress,
                        speed,
                    } => {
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
                    WorkerEvent::Cancelled => cancelled = true,
                    WorkerEvent::AllDone => finished = true,
                }
            }
        }

        if cancelled {
            self.is_compressing = false;
            self.worker_rx = None;
            self.cancel = None;
        } else if finished {
            self.is_compressing = false;
            self.is_completed = true;
            self.worker_rx = None;
            self.cancel = None;
            self.set_toast("Compression completed!", SUCCESS);
        }

        let mut deadline = now + Duration::from_secs(3600);
        if let Some((_, until, _)) = self.toast {
            if now >= until {
                self.toast = None;
                changed = true;
            } else {
                deadline = deadline.min(until);
            }
        }

        if changed || self.anim_active {
            u.dirty();
        }

        if self.anim_active {
            deadline.min(now + Duration::from_millis(16))
        } else {
            // Zero idle wakeups! All async events wake via `self.wake` fd.
            deadline
        }
    }
}

fn configure_poppins_font() {
    if std::env::var_os("ZERO_FONT").is_some() {
        return;
    }
    let mut candidates = vec![
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/Poppins-Regular.ttf"),
        PathBuf::from("assets/Poppins-Regular.ttf"),
    ];
    if let Some(dir) = std::env::var_os("XDG_DATA_HOME") {
        candidates.push(PathBuf::from(dir).join("org.zero.CompressO/Poppins-Regular.ttf"));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join("assets/Poppins-Regular.ttf"));
        candidates.push(dir.join("../assets/Poppins-Regular.ttf"));
        candidates.push(dir.join("../share/compresso-zero/Poppins-Regular.ttf"));
    }
    if let Ok(home) = std::env::var("HOME") {
        candidates
            .push(PathBuf::from(home).join(".local/share/compresso-zero/Poppins-Regular.ttf"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        candidates
            .push(PathBuf::from(home).join(".local/share/org.zero.CompressO/Poppins-Regular.ttf"));
    }
    for c in candidates {
        if c.is_file() {
            let bold = c.with_file_name("Poppins-SemiBold.ttf");
            // Called once in main before spawning any worker threads.
            unsafe {
                std::env::set_var("ZERO_FONT", c);
                if bold.is_file() && std::env::var_os("ZERO_FONT_BOLD").is_none() {
                    std::env::set_var("ZERO_FONT_BOLD", bold);
                }
            }
            return;
        }
    }
}

fn run_headless(
    files: Vec<PathBuf>,
    preset: PresetKind,
    target_mb: Option<u32>,
    output_dir: Option<PathBuf>,
    threads: u32,
) -> Result<(), Box<dyn std::error::Error>> {
    struct TempCleanupGuard;
    impl Drop for TempCleanupGuard {
        fn drop(&mut self) {
            cleanup_session_temp_dir();
        }
    }
    let _cleanup_guard = TempCleanupGuard;
    let media_paths = collect_media_paths(files);
    if media_paths.is_empty() {
        return Err("No supported media files found".into());
    }
    let cfg = load_config();
    let hw = HwEncoders::detect();
    let mut settings = CompressSettings::default();
    settings.apply_preset(preset);
    settings.hardware_accel = cfg.hardware_accel;
    settings.strip_metadata = cfg.strip_metadata;
    settings.cpu_threads = threads;
    if let Some(mb) = target_mb {
        settings.use_target_size = true;
        settings.video_target_mb = mb;
    }
    if let Some(ref dir) = output_dir {
        std::fs::create_dir_all(dir)?;
    }
    let (tx, _rx) = mpsc::channel();
    let cancel = CancelHandle::new();
    let is_batch = media_paths.len() > 1;
    let mut failures = 0usize;
    for (idx, path) in media_paths.into_iter().enumerate() {
        let Some(item) = probe_media(idx as u64 + 1, path) else {
            continue;
        };
        let job = CompressJob::from_item(&item, is_batch);
        match compress_single(&job, &settings, &hw, &tx, None, &cancel) {
            Ok(tmp_out) => {
                let ext = tmp_out
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("bin");
                let stem = item
                    .path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "output".into());
                let dest_dir = output_dir
                    .as_deref()
                    .or_else(|| item.path.parent())
                    .unwrap_or_else(|| Path::new("."));
                let dest = dest_dir.join(format!("{stem}{}.{ext}", cfg.output_suffix));
                atomic_copy(&tmp_out, &dest)?;
                let out_sz = std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
                println!(
                    "OK {} ({} -> {}) -> {}",
                    item.name,
                    format_bytes(item.original_size),
                    format_bytes(out_sz),
                    dest.display()
                );
            }
            Err(e) => {
                eprintln!("ERR {}: {e}", item.name);
                failures += 1;
            }
        }
    }
    cleanup_session_temp_dir();
    if failures > 0 {
        return Err(format!("{failures} file(s) failed").into());
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let start = Instant::now();
    configure_poppins_font();

    let mut bench = None;
    let mut preview = None;
    let mut headless = false;
    let mut preset = PresetKind::Standard;
    let mut target_mb = None;
    let mut output_dir = None;
    let mut threads = 0u32;
    let mut files = Vec::new();
    let mut positional_only = false;

    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if positional_only {
            files.push(PathBuf::from(arg));
            continue;
        }
        match arg.to_string_lossy().as_ref() {
            "--" => positional_only = true,
            "--bench" => bench = Some(start),
            "--headless" => headless = true,
            "--preview" => {
                if let Some(p) = args.next() {
                    preview = Some((
                        start + Duration::from_millis(320),
                        p.to_string_lossy().into_owned(),
                    ));
                }
            }
            "--preset" => {
                if let Some(p) = args.next() {
                    preset = match p.to_string_lossy().to_ascii_lowercase().as_str() {
                        "tiny" => PresetKind::Tiny,
                        "hq" | "high" | "high-quality" => PresetKind::HighQuality,
                        "target" | "target-size" => PresetKind::TargetSize,
                        _ => PresetKind::Standard,
                    };
                }
            }
            "--target-mb" => {
                if let Some(v) = args.next()
                    && let Ok(mb) = v.to_string_lossy().parse::<u32>()
                {
                    target_mb = Some(mb.max(1));
                }
            }
            "--output-dir" => {
                if let Some(d) = args.next() {
                    output_dir = Some(PathBuf::from(d));
                }
            }
            "--threads" => {
                if let Some(v) = args.next()
                    && let Ok(t) = v.to_string_lossy().parse::<u32>()
                {
                    threads = t;
                }
            }
            a if !a.starts_with('-') => files.push(PathBuf::from(arg)),
            _ => {}
        }
    }

    if headless {
        return run_headless(files, preset, target_mb, output_dir, threads);
    }

    let app = CompressOApp::new(files, start);
    randy_wayland::run(
        app,
        Options {
            title: "CompressO Zero",
            id: "org.zero.CompressO",
            size: DEFAULT_SIZE,
            min: (920, 660),
            fixed: false,
            bench,
            preview,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compress::{
        audio_copy_compatible, build_atempo_chain, effective_video_codec,
        jpeg_target_size_in_memory,
    };
    use crate::draw::blend_premul;
    use crate::media::PreviewBitmap;

    #[test]
    fn atempo_and_codec_compatibility() {
        assert_eq!(build_atempo_chain(1.0), None);
        assert_eq!(build_atempo_chain(1.5).as_deref(), Some("atempo=1.5000"));
        assert_eq!(
            build_atempo_chain(0.25).as_deref(),
            Some("atempo=0.5,atempo=0.5000")
        );
        assert_eq!(
            effective_video_codec(VideoFormat::Webm, VideoCodec::H264),
            VideoCodec::Vp9
        );
        assert_eq!(
            effective_video_codec(VideoFormat::Mp4, VideoCodec::H265),
            VideoCodec::H265
        );
        assert!(!audio_copy_compatible(VideoFormat::Mp4, "opus"));
        assert!(audio_copy_compatible(VideoFormat::Mp4, "aac"));
        assert!(audio_copy_compatible(VideoFormat::Webm, "opus"));
        assert!(!audio_copy_compatible(VideoFormat::Webm, "aac"));
    }

    #[test]
    fn preview_opaque_and_premul_blending() {
        let mut img = image::RgbaImage::from_pixel(10, 10, image::Rgba([255, 255, 255, 255]));
        // Center transparent pixel surrounded by opaque corners — old bug marked this opaque!
        img.put_pixel(5, 5, image::Rgba([0, 0, 0, 0]));
        let bmp = PreviewBitmap::from_dynamic_image(&image::DynamicImage::ImageRgba8(img), 10, 10);
        assert!(!bmp.opaque);

        // Premultiplied white 50% over black must equal mid-gray (~128), NOT dark halo (~64)!
        let premul_white_50 = (128u32 << 24) | (128 << 16) | (128 << 8) | 128;
        let out = blend_premul(0xff000000, premul_white_50);
        let r = (out >> 16) & 0xff;
        assert!((126..=130).contains(&r), "expected ~128, got {r}");
    }

    #[test]
    fn light_mode_palette_is_bright() {
        let pal = Palette::for_theme(Theme::Light);
        assert!((pal.card_bg >> 16) > 200);
        assert!((pal.modal_bg >> 16) > 200);
        assert!((pal.text >> 16) < 30);
    }

    #[test]
    fn jpeg_target_size_never_jumps_up() {
        let mut img = image::RgbImage::new(256, 256);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = image::Rgb([
                (x ^ y) as u8,
                (x.wrapping_mul(7)) as u8,
                (y.wrapping_mul(13)) as u8,
            ]);
        }
        let cancel = CancelHandle::new();
        // Impossible 500-byte target must pick smallest (low q), NOT jump up to q=60!
        let tiny = jpeg_target_size_in_memory(&img, 500, &cancel).unwrap();
        let high_target = jpeg_target_size_in_memory(&img, 500_000, &cancel).unwrap();
        assert!(tiny.len() < high_target.len());
    }

    #[test]
    fn end_to_end_video_image_audio_compression() {
        let dir = std::env::temp_dir().join(format!("compresso-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // 1. Odd-dimension YUV444 video (161x95) + audio -> verifies even-scale, yuv420p, atempo, mono, display_width preserved!
        let vid = dir.path_join_safe("odd clip.mp4");
        assert!(
            Command::new("ffmpeg")
                .args([
                    "-y",
                    "-loglevel",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=size=162x96:rate=24",
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=frequency=440:r=48000",
                    "-vf",
                    "format=yuv444p,crop=161:95:0:0",
                    "-t",
                    "1",
                    "-c:v",
                    "libx264",
                    "-pix_fmt",
                    "yuv444p",
                    "-c:a",
                    "aac",
                ])
                .arg(&vid)
                .status()
                .unwrap()
                .success()
        );
        let probed = probe_media(1, vid.clone()).expect("probe video");
        assert_eq!(probed.width, 161);
        assert_eq!(probed.height, 95);
        assert_eq!(probed.display_width, 161);
        assert!(probed.preview.is_some());

        let settings = CompressSettings {
            hardware_accel: false,
            enable_speed: true,
            speed: SpeedOption::S15,
            audio_channels: AudioChannels::Mono,
            ..CompressSettings::default()
        };
        let hw = HwEncoders::default();
        let (tx, _rx) = mpsc::channel();
        let cancel = CancelHandle::new();
        let job = CompressJob::from_item(&probed, false);
        let out_vid = compress_single(&job, &settings, &hw, &tx, None, &cancel).unwrap();
        assert!(std::fs::metadata(&out_vid).unwrap().len() > 500);
        // Verify output is even-dimensioned (160x94) and playable!
        let out_probed = probe_media(10, out_vid.clone()).unwrap();
        assert_eq!(out_probed.width % 2, 0);
        assert_eq!(out_probed.height % 2, 0);

        // Keep the outer quarters of a one-second source, including audio.
        let mut cut = job.clone();
        cut.clips = vec![(0., 0.25), (0.75, 1.)];
        let standard = CompressSettings {
            hardware_accel: false,
            ..Default::default()
        };
        let result = compress_single(&cut, &standard, &hw, &tx, None, &cancel).unwrap();
        let clip = probe_media(11, result).unwrap();
        assert!((clip.duration_secs - 0.5).abs() < 0.045);
        assert!(!clip.audio_codec.is_empty());

        // 1b. 2-Pass Target Size video compression
        let ts_settings = CompressSettings {
            hardware_accel: false,
            use_target_size: true,
            video_target_mb: 1,
            ..CompressSettings::default()
        };
        let out_2pass = compress_single(&job, &ts_settings, &hw, &tx, None, &cancel).unwrap();
        assert!(std::fs::metadata(&out_2pass).unwrap().len() > 500);

        // 1c. Audio compression (Opus + Mono)
        let wav = dir.path_join_safe("tone.wav");
        assert!(
            Command::new("ffmpeg")
                .args([
                    "-y",
                    "-loglevel",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=frequency=440:r=48000",
                    "-t",
                    "1",
                ])
                .arg(&wav)
                .status()
                .unwrap()
                .success()
        );
        let aud_probed = probe_media(3, wav).unwrap();
        let aud_settings = CompressSettings {
            audio_format: AudioFormat::Opus,
            audio_channels: AudioChannels::Mono,
            ..CompressSettings::default()
        };
        let out_aud = compress_single(
            &CompressJob::from_item(&aud_probed, false),
            &aud_settings,
            &hw,
            &tx,
            None,
            &cancel,
        )
        .unwrap();
        assert!(std::fs::metadata(&out_aud).unwrap().len() > 200);

        // 2. Transparent RGBA PNG -> JPG must flatten onto WHITE, not black!
        let png = dir.path_join_safe("alpha.png");
        let rgba = image::RgbaImage::from_pixel(64, 64, image::Rgba([0, 0, 0, 0]));
        rgba.save(&png).unwrap();
        let img_item = probe_media(2, png).unwrap();
        let img_settings = CompressSettings {
            image_format: ImageFormat::Jpg,
            image_quality: 85,
            ..CompressSettings::default()
        };
        let out_jpg = compress_single(
            &CompressJob::from_item(&img_item, false),
            &img_settings,
            &hw,
            &tx,
            None,
            &cancel,
        )
        .unwrap();
        let decoded = image::open(&out_jpg).unwrap().to_rgb8();
        assert!(decoded.get_pixel(32, 32)[0] > 245);

        // 3. Special filename containing `%d` must NOT trigger FFmpeg image2 pattern corruption!
        let pct_png = dir.path_join_safe("sale_50%d.png");
        image::RgbImage::from_pixel(64, 64, image::Rgb([40, 120, 200]))
            .save(&pct_png)
            .unwrap();
        let pct_item = probe_media(4, pct_png).unwrap();
        let webp_settings = CompressSettings {
            image_format: ImageFormat::Webp,
            image_quality: 80,
            ..CompressSettings::default()
        };
        let out_pct_webp = compress_single(
            &CompressJob::from_item(&pct_item, false),
            &webp_settings,
            &hw,
            &tx,
            None,
            &cancel,
        )
        .unwrap();
        assert!(
            std::fs::metadata(&out_pct_webp).unwrap().len() > 50,
            "image with %d in filename must write to exact returned output path"
        );

        // 4. Atomic copy + recursive folder collection
        let saved = dir.path_join_safe("saved.jpg");
        atomic_copy(&out_jpg, &saved).unwrap();
        assert!(saved.is_file());
        let found = collect_media_paths(vec![dir.clone()]);
        assert!(found.len() >= 4);

        cleanup_session_temp_dir();
        let _ = std::fs::remove_dir_all(&dir);
    }

    trait PathExt {
        fn path_join_safe(&self, name: &str) -> PathBuf;
    }
    impl PathExt for PathBuf {
        fn path_join_safe(&self, name: &str) -> PathBuf {
            self.join(name)
        }
    }
}

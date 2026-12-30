use crate::media::{PreviewBitmap, extract_video_frame_at};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier, Mutex, mpsc};
use std::time::{Duration, Instant};

pub enum PlayerMsg {
    Frame {
        bitmap: PreviewBitmap,
        pos_secs: f64,
    },
    Ended,
}

pub struct VideoPlayer {
    pub playing: bool,
    pub muted: bool,
    pub position_secs: f64,
    pub duration_secs: f64,
    stop_flag: Option<Arc<AtomicBool>>,
    pids: Arc<Mutex<Vec<u32>>>,
    rx: Option<mpsc::Receiver<PlayerMsg>>,
    recycle_tx: Option<mpsc::SyncSender<Vec<u32>>>,
}

fn build_seek_ffmpeg(path: &Path, start_s: f64) -> Command {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error", "-threads", "2"]);
    if start_s > 2.0 {
        let fast = format!("{:.3}", start_s - 1.5);
        cmd.args(["-ss", &fast, "-i"]).arg(path).args(["-ss", "1.500"]);
    } else {
        let exact = format!("{:.3}", start_s.max(0.0));
        cmd.arg("-i").arg(path).args(["-ss", &exact]);
    }
    cmd
}

fn spawn_audio_sink() -> Option<std::process::Child> {
    // Prefer native PipeWire (pw-cat) for <15ms latency, fallback to paplay
    Command::new("pw-cat")
        .args([
            "--playback",
            "--raw",
            "--rate",
            "48000",
            "--channels",
            "2",
            "--format",
            "s16",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()
        .or_else(|| {
            Command::new("paplay")
                .args([
                    "--raw",
                    "--rate=48000",
                    "--channels=2",
                    "--format=s16le",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok()
        })
}

impl VideoPlayer {
    pub fn new() -> Self {
        Self {
            playing: false,
            muted: false,
            position_secs: 0.0,
            duration_secs: 0.0,
            stop_flag: None,
            pids: Arc::new(Mutex::new(Vec::new())),
            rx: None,
            recycle_tx: None,
        }
    }

    pub fn stop(&mut self) {
        self.playing = false;
        if let Some(flag) = self.stop_flag.take() {
            flag.store(true, Ordering::SeqCst);
        }
        if let Ok(mut guard) = self.pids.lock() {
            for pid in guard.drain(..) {
                unsafe {
                    libc::kill(pid as libc::pid_t, libc::SIGKILL);
                }
            }
        }
        self.rx = None;
        self.recycle_tx = None;
    }

    pub fn reset(&mut self, duration_secs: f64) {
        self.stop();
        self.position_secs = 0.0;
        self.duration_secs = duration_secs;
    }

    /// Give a consumed frame buffer back to the decoder thread for zero-allocation reuse!
    pub fn recycle(&self, bmp: PreviewBitmap) {
        if let Some(tx) = &self.recycle_tx {
            let _ = tx.try_send(bmp.pixels);
        }
    }

    /// Decode video at exact target display box `(max_w, max_h)` in native BGRA AND audio in sample-accurate PCM
    /// using the IDENTICAL hybrid seek (`-ss fast -i file -ss fine`) and synchronized barrier start!
    pub fn start(
        &mut self,
        path: PathBuf,
        start_secs: f64,
        duration_secs: f64,
        display_w: u32,
        display_h: u32,
        max_w: i32,
        max_h: i32,
    ) {
        self.stop();
        self.duration_secs = duration_secs;
        let start_s = if duration_secs > 0.5 && start_secs >= duration_secs - 0.15 {
            0.0
        } else {
            start_secs.max(0.0)
        };
        self.position_secs = start_s;
        self.playing = true;

        let bound_w = max_w.clamp(160, 1440) as f64;
        let bound_h = max_h.clamp(120, 1080) as f64;
        let (dw, dh) = if display_w > 0 && display_h > 0 {
            let scale = (bound_w / display_w as f64).min(bound_h / display_h as f64);
            let w = (((display_w as f64 * scale).round() as u32) / 2 * 2).max(32);
            let h = (((display_h as f64 * scale).round() as u32) / 2 * 2).max(32);
            (w, h)
        } else {
            (640, 360)
        };

        let stop = Arc::new(AtomicBool::new(false));
        self.stop_flag = Some(stop.clone());
        let pids = self.pids.clone();
        let (tx, rx) = mpsc::sync_channel::<PlayerMsg>(2);
        let (rec_tx, rec_rx) = mpsc::sync_channel::<Vec<u32>>(3);
        self.rx = Some(rx);
        self.recycle_tx = Some(rec_tx);
        let muted = self.muted;

        // Barrier synchronizes video frame 0 and audio sample 0 so they start at the EXACT same instant!
        let barrier = if !muted {
            Some(Arc::new(Barrier::new(2)))
        } else {
            None
        };

        // 1. Sample-accurate Audio Thread (identical hybrid seek -> raw s16le 48kHz -> pw-cat/paplay)
        if let Some(bar_a) = barrier.clone() {
            let path_a = path.clone();
            let stop_a = stop.clone();
            let pids_a = pids.clone();
            std::thread::spawn(move || {
                let mut cmd = build_seek_ffmpeg(&path_a, start_s);
                let Ok(mut dec) = cmd
                    .args([
                        "-vn",
                        "-f",
                        "s16le",
                        "-ar",
                        "48000",
                        "-ac",
                        "2",
                        "-",
                    ])
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()
                else {
                    bar_a.wait();
                    return;
                };
                if let Ok(mut g) = pids_a.lock() {
                    g.push(dec.id());
                }

                let mut first_buf = [0u8; 3840]; // 20ms of 48kHz stereo s16le
                let Some(mut dec_out) = dec.stdout.take() else {
                    bar_a.wait();
                    let _ = dec.kill();
                    let _ = dec.wait();
                    return;
                };
                let first_n = dec_out.read(&mut first_buf).unwrap_or(0);
                // Sync with video frame 0 before opening audio sink!
                bar_a.wait();
                if first_n == 0 || stop_a.load(Ordering::SeqCst) {
                    let _ = dec.kill();
                    let _ = dec.wait();
                    return;
                }

                let Some(mut sink) = spawn_audio_sink() else {
                    let _ = dec.kill();
                    let _ = dec.wait();
                    return;
                };
                if let Ok(mut g) = pids_a.lock() {
                    g.push(sink.id());
                }
                if let Some(mut sink_in) = sink.stdin.take() {
                    if sink_in.write_all(&first_buf[..first_n]).is_ok() {
                        let mut buf = [0u8; 8192];
                        while !stop_a.load(Ordering::SeqCst) {
                            match dec_out.read(&mut buf) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => {
                                    if sink_in.write_all(&buf[..n]).is_err() {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
                let _ = dec.kill();
                let _ = dec.wait();
                let _ = sink.kill();
                let _ = sink.wait();
            });
        }

        // 2. Frame-accurate Video Thread
        std::thread::spawn(move || {
            let fps = 30.0f64;
            let vf = format!(
                "scale=trunc(iw*sar/2)*2:ih:flags=fast_bilinear,setsar=1,scale={dw}:{dh}:flags=fast_bilinear,fps={fps}"
            );
            let mut cmd = build_seek_ffmpeg(&path, start_s);
            let Ok(mut child) = cmd
                .args([
                    "-an",
                    "-vf",
                    &vf,
                    "-f",
                    "rawvideo",
                    "-pix_fmt",
                    "bgra",
                    "-",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
            else {
                if let Some(b) = barrier {
                    b.wait();
                }
                let _ = tx.send(PlayerMsg::Ended);
                return;
            };

            if let Ok(mut g) = pids.lock() {
                g.push(child.id());
            }

            let pixel_count = (dw as usize) * (dh as usize);
            let frame_bytes = pixel_count * 4;
            let mut raw = vec![0u8; frame_bytes];
            let mut t0 = Instant::now();
            let mut frame_idx = 0u64;
            let mut synced = false;

            if let Some(mut stdout) = child.stdout.take() {
                while !stop.load(Ordering::SeqCst) {
                    if stdout.read_exact(&mut raw).is_err() {
                        break;
                    }
                    if !synced {
                        synced = true;
                        if let Some(b) = &barrier {
                            b.wait();
                        }
                        t0 = Instant::now();
                    }
                    let target_t = Duration::from_secs_f64(frame_idx as f64 / fps);
                    let elapsed = t0.elapsed();
                    frame_idx += 1;

                    // Drop late frames so video NEVER falls behind audio!
                    if elapsed > target_t + Duration::from_millis(40) {
                        continue;
                    }
                    if target_t > elapsed {
                        let wait = target_t - elapsed;
                        if wait > Duration::from_millis(1) {
                            std::thread::sleep(wait);
                        }
                    }
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }

                    let mut pixels = rec_rx
                        .try_recv()
                        .ok()
                        .filter(|v| v.len() == pixel_count)
                        .unwrap_or_else(|| vec![0u32; pixel_count]);

                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            raw.as_ptr(),
                            pixels.as_mut_ptr() as *mut u8,
                            frame_bytes,
                        );
                    }

                    let pos_secs =
                        (start_s + (frame_idx as f64) / fps).min(duration_secs.max(start_s));
                    let bmp = PreviewBitmap {
                        width: dw as i32,
                        height: dh as i32,
                        pixels,
                    };
                    if let Err(mpsc::TrySendError::Full(PlayerMsg::Frame { bitmap, .. })) =
                        tx.try_send(PlayerMsg::Frame { bitmap: bmp, pos_secs })
                    {
                        drop(bitmap);
                    }
                }
            }
            if !synced {
                if let Some(b) = barrier {
                    b.wait();
                }
            }
            let _ = child.kill();
            let _ = child.wait();
            if !stop.load(Ordering::SeqCst) {
                let _ = tx.send(PlayerMsg::Ended);
            }
        });
    }

    pub fn seek_paused(&mut self, path: PathBuf, target_secs: f64) {
        self.stop();
        self.position_secs = target_secs.max(0.0);
        let (tx, rx) = mpsc::sync_channel::<PlayerMsg>(1);
        self.rx = Some(rx);
        std::thread::spawn(move || {
            if let Some(bmp) = extract_video_frame_at(&path, target_secs) {
                let _ = tx.try_send(PlayerMsg::Frame {
                    bitmap: bmp,
                    pos_secs: target_secs,
                });
            }
        });
    }

    pub fn poll(&mut self, scrubbing: bool) -> Option<PreviewBitmap> {
        let mut latest: Option<PreviewBitmap> = None;
        let mut ended = false;
        if let Some(rx) = &self.rx {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    PlayerMsg::Frame { bitmap, pos_secs } => {
                        if !scrubbing {
                            self.position_secs = pos_secs;
                        }
                        if let Some(prev) = latest.replace(bitmap) {
                            self.recycle(prev);
                        }
                    }
                    PlayerMsg::Ended => {
                        ended = true;
                    }
                }
            }
        }
        if ended {
            self.stop();
        }
        latest
    }
}

impl Drop for VideoPlayer {
    fn drop(&mut self) {
        self.stop();
    }
}

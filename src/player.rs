use crate::media::{PreviewBitmap, extract_video_frame_at, ffmpeg_safe_path};
use std::io::{Read, Write};
use std::os::unix::net::UnixDatagram;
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
    notify: Option<UnixDatagram>,
}

fn build_seek_ffmpeg(path: &Path, start_s: f64) -> Command {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error", "-threads", "2"]);
    let safe_path = ffmpeg_safe_path(path);
    if start_s > 2.0 {
        let fast = format!("{:.3}", start_s - 1.5);
        cmd.args(["-ss", &fast, "-i"])
            .arg(&safe_path)
            .args(["-ss", "1.500"]);
    } else {
        let exact = format!("{:.3}", start_s.max(0.0));
        cmd.arg("-i").arg(&safe_path).args(["-ss", &exact]);
    }
    cmd
}

fn spawn_audio_sink() -> Option<std::process::Child> {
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

fn register_pid(pids: &Arc<Mutex<Vec<u32>>>, stop: &Arc<AtomicBool>, pid: u32) -> bool {
    let Ok(mut g) = pids.lock() else {
        return false;
    };
    if stop.load(Ordering::SeqCst) {
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGKILL);
        }
        return false;
    }
    g.push(pid);
    true
}

fn unregister_pid(pids: &Arc<Mutex<Vec<u32>>>, pid: u32) {
    if let Ok(mut g) = pids.lock() {
        g.retain(|&p| p != pid);
    }
}

impl VideoPlayer {
    pub fn new(notify: Option<UnixDatagram>) -> Self {
        Self {
            playing: false,
            muted: false,
            position_secs: 0.0,
            duration_secs: 0.0,
            stop_flag: None,
            pids: Arc::new(Mutex::new(Vec::new())),
            rx: None,
            notify,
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
    }

    pub fn reset(&mut self, duration_secs: f64) {
        self.stop();
        self.position_secs = 0.0;
        self.duration_secs = duration_secs;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start(
        &mut self,
        path: PathBuf,
        start_secs: f64,
        duration_secs: f64,
        source_fps: f64,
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

        let fps = if source_fps.is_finite() && source_fps >= 10.0 {
            source_fps.clamp(15.0, 60.0)
        } else {
            30.0
        };

        let stop = Arc::new(AtomicBool::new(false));
        self.stop_flag = Some(stop.clone());
        let pids = Arc::new(Mutex::new(Vec::new()));
        self.pids = pids.clone();
        let (tx, rx) = mpsc::sync_channel::<PlayerMsg>(2);
        self.rx = Some(rx);
        let muted = self.muted;
        let notify = self.notify.as_ref().and_then(|s| s.try_clone().ok());

        let barrier = if !muted {
            Some(Arc::new(Barrier::new(2)))
        } else {
            None
        };

        // 1. Sample-accurate Audio Thread — pre-spawns pw-cat/paplay BEFORE barrier for ~0ms A/V sync!
        if let Some(bar_a) = barrier.clone() {
            let path_a = path.clone();
            let stop_a = stop.clone();
            let pids_a = pids.clone();
            std::thread::spawn(move || {
                let mut cmd = build_seek_ffmpeg(&path_a, start_s);
                let Ok(mut dec) = cmd
                    .args([
                        "-vn", "-f", "s16le", "-ar", "48000", "-ac", "2", "-",
                    ])
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()
                else {
                    bar_a.wait();
                    return;
                };
                let dec_pid = dec.id();
                if !register_pid(&pids_a, &stop_a, dec_pid) {
                    bar_a.wait();
                    let _ = dec.wait();
                    return;
                }

                let mut first_buf = [0u8; 3840];
                let Some(mut dec_out) = dec.stdout.take() else {
                    bar_a.wait();
                    let _ = dec.kill();
                    let _ = dec.wait();
                    unregister_pid(&pids_a, dec_pid);
                    return;
                };
                let first_n = dec_out.read(&mut first_buf).unwrap_or(0);
                // Pre-spawn audio sink BEFORE barrier so audio starts with 0ms startup lag!
                let sink_opt = if first_n > 0 && !stop_a.load(Ordering::SeqCst) {
                    spawn_audio_sink()
                } else {
                    None
                };
                let sink_pid = sink_opt.as_ref().map(|s| s.id());
                if let Some(spid) = sink_pid
                    && !register_pid(&pids_a, &stop_a, spid)
                {
                    bar_a.wait();
                    let _ = dec.kill();
                    let _ = dec.wait();
                    unregister_pid(&pids_a, dec_pid);
                    if let Some(mut s) = sink_opt {
                        let _ = s.wait();
                    }
                    return;
                }

                bar_a.wait();
                if first_n == 0 || stop_a.load(Ordering::SeqCst) {
                    let _ = dec.kill();
                    let _ = dec.wait();
                    unregister_pid(&pids_a, dec_pid);
                    if let Some(mut s) = sink_opt {
                        let _ = s.kill();
                        let _ = s.wait();
                        if let Some(spid) = sink_pid {
                            unregister_pid(&pids_a, spid);
                        }
                    }
                    return;
                }

                if let Some(mut sink) = sink_opt {
                    if let Some(mut sink_in) = sink.stdin.take()
                        && sink_in.write_all(&first_buf[..first_n]).is_ok()
                    {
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
                    let _ = sink.kill();
                    let _ = sink.wait();
                    if let Some(spid) = sink_pid {
                        unregister_pid(&pids_a, spid);
                    }
                }
                let _ = dec.kill();
                let _ = dec.wait();
                unregister_pid(&pids_a, dec_pid);
            });
        }

        // 2. Frame-accurate Video Thread
        std::thread::spawn(move || {
            let vf = format!(
                "scale=trunc(iw*sar/2)*2:ih:flags=fast_bilinear,setsar=1,scale={dw}:{dh}:flags=fast_bilinear,fps={fps:.3}"
            );
            let mut cmd = build_seek_ffmpeg(&path, start_s);
            let Ok(mut child) = cmd
                .args([
                    "-an", "-vf", &vf, "-f", "rawvideo", "-pix_fmt", "bgra", "-",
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
                if let Some(ref n) = notify {
                    let _ = n.send(&[1]);
                }
                return;
            };

            let child_pid = child.id();
            if !register_pid(&pids, &stop, child_pid) {
                if let Some(b) = barrier {
                    b.wait();
                }
                let _ = child.wait();
                return;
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

                    let mut pixels = vec![0u32; pixel_count];
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            raw.as_ptr(),
                            pixels.as_mut_ptr() as *mut u8,
                            frame_bytes,
                        );
                    }
                    // Ensure alpha byte is 0xff so Wayland surface stays opaque.
                    for p in &mut pixels {
                        *p |= 0xff000000;
                    }

                    let pos_secs =
                        (start_s + (frame_idx as f64) / fps).min(duration_secs.max(start_s));
                    let bmp = PreviewBitmap::from_opaque_vec(dw as i32, dh as i32, pixels);
                    if tx
                        .try_send(PlayerMsg::Frame {
                            bitmap: bmp,
                            pos_secs,
                        })
                        .is_ok()
                        && let Some(ref n) = notify
                    {
                        let _ = n.send(&[1]);
                    }
                }
            }
            if !synced
                && let Some(b) = barrier
            {
                b.wait();
            }
            let _ = child.kill();
            let _ = child.wait();
            unregister_pid(&pids, child_pid);
            if !stop.load(Ordering::SeqCst) {
                let _ = tx.send(PlayerMsg::Ended);
                if let Some(ref n) = notify {
                    let _ = n.send(&[1]);
                }
            }
        });
    }

    pub fn seek_paused(&mut self, path: PathBuf, target_secs: f64) {
        self.stop();
        self.position_secs = target_secs.max(0.0);
        let (tx, rx) = mpsc::sync_channel::<PlayerMsg>(1);
        self.rx = Some(rx);
        let notify = self.notify.as_ref().and_then(|s| s.try_clone().ok());
        std::thread::spawn(move || {
            if let Some(bmp) = extract_video_frame_at(&path, target_secs) {
                let _ = tx.try_send(PlayerMsg::Frame {
                    bitmap: bmp,
                    pos_secs: target_secs,
                });
                if let Some(ref n) = notify {
                    let _ = n.send(&[1]);
                }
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
                        latest = Some(bitmap);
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

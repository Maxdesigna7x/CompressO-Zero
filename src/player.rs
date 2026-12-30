use crate::media::{PreviewBitmap, extract_video_frame_at};
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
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

    pub fn start(
        &mut self,
        path: PathBuf,
        start_secs: f64,
        duration_secs: f64,
        display_w: u32,
        display_h: u32,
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

        // Compute clean target decode dimensions (max 960x720, even, preserving exact display aspect ratio)
        let (dw, dh) = if display_w > 0 && display_h > 0 {
            let scale = (960.0 / display_w as f64)
                .min(720.0 / display_h as f64)
                .min(1.0);
            let w = (((display_w as f64 * scale).round() as u32) / 2 * 2).max(64);
            let h = (((display_h as f64 * scale).round() as u32) / 2 * 2).max(64);
            (w, h)
        } else {
            (640, 360)
        };

        let stop = Arc::new(AtomicBool::new(false));
        self.stop_flag = Some(stop.clone());
        let pids = self.pids.clone();
        let (tx, rx) = mpsc::sync_channel::<PlayerMsg>(2);
        self.rx = Some(rx);
        let muted = self.muted;

        std::thread::spawn(move || {
            let ss_str = format!("{start_s:.3}");

            // Optional audio playback via ffplay (zero-dependency, instant kill on pause/stop)
            if !muted {
                if let Ok(audio_child) = Command::new("ffplay")
                    .args([
                        "-nodisp",
                        "-autoexit",
                        "-loglevel",
                        "quiet",
                        "-ss",
                        &ss_str,
                    ])
                    .arg(&path)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                {
                    if let Ok(mut g) = pids.lock() {
                        g.push(audio_child.id());
                    }
                }
            }

            let fps = 24.0f64;
            let vf = format!("fps={fps},scale={dw}:{dh}:flags=bilinear,setsar=1");
            let Ok(mut child) = Command::new("ffmpeg")
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-ss",
                    &ss_str,
                    "-i",
                ])
                .arg(&path)
                .args([
                    "-vf",
                    &vf,
                    "-f",
                    "rawvideo",
                    "-pix_fmt",
                    "rgba",
                    "-",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
            else {
                let _ = tx.send(PlayerMsg::Ended);
                return;
            };

            let child_pid = child.id();
            if let Ok(mut g) = pids.lock() {
                g.push(child_pid);
            }

            let frame_bytes = (dw as usize) * (dh as usize) * 4;
            let mut buf = vec![0u8; frame_bytes];
            let t0 = Instant::now();
            let mut frame_idx = 0u64;

            if let Some(mut stdout) = child.stdout.take() {
                while !stop.load(Ordering::SeqCst) {
                    if stdout.read_exact(&mut buf).is_err() {
                        break;
                    }
                    let target_t = Duration::from_secs_f64(frame_idx as f64 / fps);
                    let elapsed = t0.elapsed();
                    if target_t > elapsed {
                        std::thread::sleep(target_t - elapsed);
                    }
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }

                    // Convert RGBA -> premultiplied ARGB8888
                    let mut pixels = Vec::with_capacity((dw * dh) as usize);
                    for chunk in buf.chunks_exact(4) {
                        let r = chunk[0] as u32;
                        let g = chunk[1] as u32;
                        let b = chunk[2] as u32;
                        pixels.push(0xff000000 | (r << 16) | (g << 8) | b);
                    }
                    let pos_secs = (start_s + frame_idx as f64 / fps).min(duration_secs.max(start_s));
                    frame_idx += 1;
                    let bmp = PreviewBitmap {
                        width: dw as i32,
                        height: dh as i32,
                        pixels,
                    };
                    let _ = tx.try_send(PlayerMsg::Frame {
                        bitmap: bmp,
                        pos_secs,
                    });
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

    pub fn poll(&mut self) -> Option<PreviewBitmap> {
        let mut latest = None;
        let mut ended = false;
        if let Some(rx) = &self.rx {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    PlayerMsg::Frame { bitmap, pos_secs } => {
                        self.position_secs = pos_secs;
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

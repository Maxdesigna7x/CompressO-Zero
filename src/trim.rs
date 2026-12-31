//! The time axis always refers to the source. Intervals are kept in source
//! order and never overlap, including when moved against another interval.
use super::*;
use HitAction::*;

#[derive(Default)]
pub(super) struct Editor {
    id: Option<u64>,
    selected: Option<usize>,
    pub(super) drag: Option<Drag>,
    last: Option<(Instant, i32)>,
    offset: f64,
    span: f64,
}
pub(super) struct Drag {
    origin: i32,
    scale: f64,
    initial: (f64, f64),
    mode: Grip,
}
enum Grip {
    Left,
    Right,
    Body,
}

fn snap(t: f64, fps: f64) -> f64 {
    if fps.is_finite() && fps >= 1. {
        (t * fps).round() / fps
    } else {
        t
    }
}

fn clock(t: f64) -> String {
    let n = (t * 100.).round() as u64;
    format!("{}:{:02}.{:02}", n / 6000, n / 100 % 60, n % 100)
}

impl Editor {
    pub(super) fn time(&self, r: Rect, x: i32) -> f64 {
        self.offset + self.span * ((x - r.0) as f64 / r.2 as f64).clamp(0., 1.)
    }
    fn x(&self, r: Rect, t: f64) -> i32 {
        r.0 + ((t - self.offset) / self.span * r.2 as f64)
            .round()
            .clamp(-1e7, 1e7) as i32
    }
}

impl CompressOApp {
    pub(super) fn editing_trim(&self) -> bool {
        !self.is_compressing
            && !self.is_completed
            && self
                .items
                .get(self.selected)
                .is_some_and(|v| self.trim.id == Some(v.id) && !v.clips.is_empty())
    }

    pub(super) fn trim_zoom(&mut self, p: (i32, i32), delta: i32) -> bool {
        let Some(r) = self.hits.iter().find_map(|h| match h.action {
            TrimTrack(r) if Rect(r.0, r.1 - 56, r.2, 100).has(p.0, p.1) => Some(r),
            _ => None,
        }) else {
            return false;
        };
        if self.trim.drag.is_some() {
            return true;
        }
        let duration = self.items[self.selected].duration_secs;
        let t = self.trim.time(r, p.0);
        let f = (t - self.trim.offset) / self.trim.span;
        self.trim.span =
            (self.trim.span * 1.35f64.powi(delta.clamp(-8, 8))).clamp(duration.min(1.), duration);
        self.trim.offset = (t - f * self.trim.span).clamp(0., duration - self.trim.span);
        true
    }

    pub(super) fn trim_click(&mut self, action: HitAction, x: i32) {
        if self.is_compressing || self.is_completed {
            return;
        }
        let editing = self.editing_trim();
        let Some(item) = self.items.get_mut(self.selected) else {
            return;
        };
        let d = item.duration_secs;
        if item.kind != MediaKind::Video || !d.is_finite() || d <= 0. {
            return;
        }
        if action == SaveTrim || (action == ToggleSectionTrim && !item.clips.is_empty()) {
            if action == ToggleSectionTrim {
                item.clips.clear();
            }
            self.trim = Editor::default();
            self.player.stop();
            return;
        }
        if matches!(action, EditTrim | ToggleSectionTrim) {
            if item.clips.is_empty() {
                item.clips.push((0., d));
            }
            self.trim = Editor {
                id: Some(item.id),
                span: d,
                ..Default::default()
            };
            if !item.audio_codec.is_empty() && item.waveform.is_none() {
                item.waveform = Some(Vec::new());
                let (id, path, tx, notify) = (
                    item.id,
                    item.path.clone(),
                    self.bg_tx.clone(),
                    self.notify.try_clone().ok(),
                );
                std::thread::spawn(move || {
                    let peaks = waveform(path, d).unwrap_or_default();
                    let _ = tx.send(BgMsg::Waveform(id, peaks));
                    if let Some(n) = notify {
                        let _ = n.send(&[1]);
                    }
                });
            }
            return;
        }
        if !editing {
            return;
        }
        let clips = &mut item.clips;
        let e = &mut self.trim;
        e.drag = None;
        let t = match action {
            TrimDelete => {
                if let Some(i) = e.selected.take()
                    && clips.len() > 1
                {
                    clips.remove(i);
                }
                e.last = None;
                return;
            }
            TrimReset => {
                *clips = vec![(0., d)];
                *e = Editor {
                    id: Some(item.id),
                    span: d,
                    ..Default::default()
                };
                return;
            }
            TrimTrack(r) => {
                let t = snap(e.time(r, x), item.fps).clamp(0., d);
                self.player.stop();
                self.player.position_secs = t;
                self.pending_seek_frac = Some((t / d) as f32);
                let double = e.last.take().is_some_and(|(when, px)| {
                    when.elapsed() < Duration::from_millis(400) && (x - px).abs() <= 4
                });
                if !double {
                    e.last = Some((Instant::now(), x));
                    e.selected = clips
                        .iter()
                        .position(|&(a, b)| x >= e.x(r, a) && x < e.x(r, b));
                    if let Some(i) = e.selected {
                        let (a, b) = clips[i];
                        let left = e.x(r, a);
                        let right = e.x(r, b);
                        let grip = ((right - left) / 3).clamp(2, 11);
                        let mode = if x - left <= grip {
                            Grip::Left
                        } else if right - x <= grip {
                            Grip::Right
                        } else {
                            Grip::Body
                        };
                        e.drag = Some(Drag {
                            origin: x,
                            scale: e.span / r.2 as f64,
                            initial: (a, b),
                            mode,
                        });
                    }
                    return;
                }
                t
            }
            TrimSplit => snap(self.player.position_secs, item.fps),
            _ => return,
        };
        let i = clips.partition_point(|&(_, b)| b <= t);
        if let Some(&(a, b)) = clips.get(i)
            && t >= a
        {
            if t - a < 0.5 || b - t < 0.5 {
                self.set_toast("Leave at least 0.5 s on each side", PRIMARY);
                return;
            }
            clips[i].1 = t;
            clips.insert(i + 1, (t, b));
            e.selected = Some(i + 1);
        } else if matches!(action, TrimTrack(_)) {
            let l = if i == 0 { 0. } else { clips[i - 1].1 };
            let r = clips.get(i).map_or(d, |v| v.0);
            if r - l >= 0.3 {
                let a = (t - 0.15).max(l).min(r - 0.3);
                clips.insert(i, (a, (a + 0.3).min(r)));
                e.selected = Some(i);
            }
        }
    }

    pub(super) fn drag_clip(&mut self, x: i32) {
        let e = &mut self.trim;
        let (Some(drag), Some(i)) = (&e.drag, e.selected) else {
            return;
        };
        let item = &mut self.items[self.selected];
        let clips = &mut item.clips;
        let l = if i == 0 { 0. } else { clips[i - 1].1 };
        let r = clips.get(i + 1).map_or(item.duration_secs, |v| v.0);
        let (a, b) = drag.initial;
        let dx = snap((x - drag.origin) as f64 * drag.scale, item.fps);
        if (x - drag.origin).abs() > 3 {
            e.last = None;
        }
        let min = (1. / item.fps.max(10.)).min(b - a);
        let range = match drag.mode {
            Grip::Left => ((a + dx).max(l).min(b - min), b),
            Grip::Right => (a, (b + dx).min(r).max(a + min)),
            Grip::Body => {
                let shift = dx.max(l - a).min(r - b);
                ((a + shift).max(l), (b + shift).min(r))
            }
        };
        clips[i] = range;
        let time = match drag.mode {
            Grip::Left => range.0,
            Grip::Right => (range.1 - min).max(range.0),
            Grip::Body => return,
        };
        self.player.position_secs = time;
        self.pending_seek_frac = Some((time / item.duration_secs) as f32);
    }

    pub(super) fn draw_trim_switch(
        &mut self,
        c: &mut Canvas,
        u: &Ui,
        p: &Palette,
        r: Rect,
        dt: f32,
    ) {
        let item = &self.items[self.selected];
        let on = !item.clips.is_empty();
        let edit = self.editing_trim();
        let duration: f64 = item.clips.iter().map(|(l, r)| r - l).sum();
        let disabled = self.is_compressing || self.is_completed || item.duration_secs <= 0.;
        let hits = self.hits.len();
        self.draw_left_toggle(
            c,
            u,
            p,
            Rect(r.0, r.1, r.2 - if on { 84 } else { 0 }, r.3),
            "sw_trim",
            "Trim",
            on,
            dt,
            ToggleSectionTrim,
        );
        if on {
            c.right(
                Rect(r.0 + 102, r.1, r.2 - 190, r.3),
                &clock(duration),
                112,
                p.dim,
            );
            let btn = Rect(r.0 + r.2 - 76, r.1 + 1, 76, 30);
            if edit {
                let hover = btn.has(u.cursor.0, u.cursor.1);
                c.rounded(
                    btn,
                    15,
                    lerp_color(p.sidebar, p.success, if hover { 0.26 } else { 0.14 }),
                );
                c.center(btn, "Save", 213, p.success);
                self.push_hit(btn, SaveTrim);
            } else {
                self.draw_pill(c, u, p, btn, "Edit", true, EditTrim);
            }
        }
        if disabled {
            self.hits.truncate(hits);
        }
    }

    pub(super) fn draw_trim(&mut self, c: &mut Canvas, u: &Ui, p: &Palette, area: Rect) {
        let Rect(x, y, w, h) = area;
        let e = &self.trim;
        let item = &self.items[self.selected];
        let clips = &item.clips;
        let r = Rect(x + 14, y + 87, w - 28, 34);
        let selected = e.selected.and_then(|i| clips.get(i));
        let can_delete = selected.is_some() && clips.len() > 1;
        let info = if let Some(&(a, b)) = selected {
            format!("{}  –  {}", clock(a), clock(b))
        } else {
            format!(
                "{}  /  {}",
                clock(self.player.position_secs),
                clock(item.duration_secs)
            )
        };
        rounded_border(c, area, RADIUS, p.surface_alt, p.border, 1);
        c.left(Rect(x + 15, y + 7, w - 240, 28), &info, 213, p.text);

        c.set_clip(Some(Rect(r.0, y + 39, r.2, 86)));
        let step_target = e.span * 72. / r.2 as f64;
        let base = 10f64.powf(step_target.log10().floor());
        let step = base
            * [1., 2., 5., 10.]
                .into_iter()
                .find(|v| v * base >= step_target)
                .unwrap_or(10.);
        let first = (e.offset / step).floor();
        for i in 0..=(e.span / step).ceil() as i32 + 1 {
            let t = (first + i as f64) * step;
            let tx = e.x(r, t);
            let label = if step < 1. {
                format!("{t:.2}s")
            } else {
                format_mmss(t)
            };
            c.left(Rect(tx + 2, y + 38, 70, 16), &label, 111, p.dim);
            for j in 0..4 {
                let px = e.x(r, t + step * j as f64 / 4.);
                let height = if j == 0 { 7 } else { 3 };
                c.rect(Rect(px, y + 61 - height, 1, height), p.border_hover);
            }
        }
        let band = Rect(r.0, y + 63, r.2, 20);
        c.rounded(band, 5, p.tab_active);
        if let Some(peaks) = item.waveform.as_ref().filter(|v| !v.is_empty()) {
            for dx in (2..r.2 - 1).step_by(3) {
                let t = e.time(r, r.0 + dx);
                let i = (t / item.duration_secs * peaks.len() as f64) as usize;
                let amp = 1 + (peaks[i.min(peaks.len() - 1)] as i32 * 8 / 255);
                c.rect(Rect(r.0 + dx, y + 73 - amp, 2, amp * 2), p.accent);
            }
        } else {
            c.rect(
                Rect(r.0 + 5, y + 72, r.2 - 10, 2),
                lerp_color(p.tab_active, p.accent, 0.5),
            );
        }
        c.rounded(r, 7, p.pill_bg);
        for (i, &(a, b)) in clips.iter().enumerate() {
            if b <= e.offset || a >= e.offset + e.span {
                continue;
            }
            let left = e.x(r, a);
            let right = e.x(r, b);
            let part = Rect(left, r.1, (right - left - 1).max(1), r.3);
            let active = e.selected == Some(i);
            let fill = if active || part.has(u.cursor.0, u.cursor.1) {
                p.accent_hover
            } else {
                p.accent
            };
            rounded_border(
                c,
                part,
                8,
                fill,
                if active { p.text } else { fill },
                if active { 2 } else { 0 },
            );
            if part.2 >= 15 {
                for px in [left + 5, right - 8] {
                    c.rounded(Rect(px, r.1 + 9, 2, 16), 1, p.on_accent);
                }
            }
            let visible = part.intersect(r);
            let value = format!("{:.2}s", b - a);
            if c.width(&value, 213) + 25 < visible.2 {
                c.center(visible, &value, 213, p.on_accent);
            }
        }
        let pos = e.x(r, self.player.position_secs);
        if pos >= r.0 && pos <= r.0 + r.2 {
            let px = pos.clamp(r.0 + 1, r.0 + r.2 - 2);
            c.rect(Rect(px - 1, y + 56, 3, 66), p.on_accent);
            c.rect(Rect(px, y + 56, 1, 66), p.text);
            circle(c, px, y + 56, 4, p.text);
        }
        c.set_clip(None);

        c.center(
            Rect(x + 4, y + h - 32, w - 8, 24),
            "Double-click to split or add   ·   Drag edges to trim   ·   Scroll to zoom",
            112,
            p.dim,
        );
        self.push_hit(Rect(r.0, y + 39, r.2, 46), TrimSeek(r));
        self.push_hit(r, TrimTrack(r));
        for (idx, (label, action)) in [
            ("Split", TrimSplit),
            ("Delete", TrimDelete),
            ("Reset", TrimReset),
        ]
        .into_iter()
        .enumerate()
        {
            let btn = Rect(x + w - 220 + idx as i32 * 70, y + 7, 64, 27);
            if action == TrimDelete && !can_delete {
                c.center(btn, label, 112, p.dim);
            } else {
                self.draw_pill(c, u, p, btn, label, false, action);
            }
        }
    }
}

// Downsample once on demand; retain only a fixed-size peak envelope.
fn waveform(path: PathBuf, duration: f64) -> Option<Vec<u8>> {
    use std::io::Read;
    use std::process::Stdio;
    let mut child = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-threads", "1", "-i"])
        .arg(media::ffmpeg_safe_path(&path))
        .args([
            "-map", "0:a:0", "-ac", "1", "-ar", "4000", "-f", "u8", "pipe:1",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut pipe = child.stdout.take()?;
    let mut peaks = vec![0u8; 2048];
    let mut buf = [0u8; 8192];
    let mut n = 0usize;
    let samples = (duration * 4000.).ceil().max(1.) as usize;
    while let Ok(count) = pipe.read(&mut buf) {
        if count == 0 {
            break;
        }
        for &s in &buf[..count] {
            let idx = (n * peaks.len() / samples).min(peaks.len() - 1);
            peaks[idx] = peaks[idx].max(s.abs_diff(128));
            n += 1;
        }
    }
    drop(pipe);
    child.wait().ok()?;
    let max = peaks.iter().copied().max()?.max(1);
    for v in &mut peaks {
        *v = (*v as u16 * 255 / max as u16) as u8;
    }
    Some(peaks)
}

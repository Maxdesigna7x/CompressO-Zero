//! Painting and motion shared by the existing workspace controls.
use super::*;

/// A time-based transition. A reversal starts from the last visible value.
pub(super) struct Tween {
    from: f32,
    to: f32,
    elapsed: f32,
    value: f32,
}

impl Tween {
    fn settled(value: f32) -> Self {
        Self {
            from: value,
            to: value,
            elapsed: 1.,
            value,
        }
    }

    fn advance(&mut self, target: f32, dt: f32, duration: f32) -> f32 {
        if self.to != target {
            self.from = self.value;
            self.to = target;
            self.elapsed = 0.;
        }
        self.elapsed += dt;
        let t = (self.elapsed / duration).min(1.);
        self.value = target + (self.from - target) * (1. - t).powi(3);
        self.value
    }
}

impl CompressOApp {
    pub(super) fn anim_val(&mut self, key: &'static str, target: f32, dt: f32) -> f32 {
        if self.reduce_motion {
            return target;
        }
        let duration = match key {
            "tab_pos" | "quality_mode" | "modal" => 0.16,
            "browse_hov" | "proc_hov" | "seek_hover" | "play_hover" => 0.10,
            _ => 0.14,
        };
        let tween = self
            .anim
            .entry(key)
            .or_insert_with(|| Tween::settled(target));
        let value = tween.advance(target, dt, duration);
        self.anim_active |= value != target;
        value
    }

    pub(super) fn enter(&mut self, key: &'static str, dt: f32) -> f32 {
        self.anim.entry(key).or_insert_with(|| Tween::settled(0.));
        self.anim_val(key, 1., dt)
    }

    pub(super) fn pressed(&self, action: HitAction) -> bool {
        self.pressed == Some(action)
    }

    // A partly revealed control must not receive clicks outside the visible area.
    pub(super) fn clip_controls(&mut self, c: &mut Canvas, clip: Option<Rect>) {
        self.control_clip = clip;
        c.set_clip(clip);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn reveal(
        &mut self,
        c: &mut Canvas,
        viewport: Rect,
        y: i32,
        height: i32,
        key: &'static str,
        open: bool,
        dt: f32,
    ) -> i32 {
        let progress = self.anim_val(key, open as u8 as f32, dt);
        let visible = (progress * height as f32).round() as i32;
        let rect = Rect(viewport.0, y, viewport.2, visible).intersect(viewport);
        self.clip_controls(c, Some(rect));
        visible
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn primary_button(
        &mut self,
        c: &mut Canvas,
        u: &Ui,
        pal: &Palette,
        r: Rect,
        text: &str,
        icon: Option<Icon>,
        action: HitAction,
        key: &'static str,
        dt: f32,
    ) {
        let hover = r.has(u.cursor.0, u.cursor.1) && self.modal == Modal::None;
        let t = self.anim_val(key, hover as u8 as f32, dt);
        let down = hover && self.pressed(action);
        let fill = if down {
            pal.accent_press
        } else {
            lerp_color(pal.accent, pal.accent_hover, t)
        };
        let body = if down { r.inset(1) } else { r };
        // Two hairlines define the edge without a shadow pass.
        rounded_border(
            c,
            body,
            RADIUS,
            fill,
            lerp_color(fill, pal.on_accent, 0.12),
            1,
        );
        if !down {
            c.rect(
                Rect(r.0 + RADIUS, r.1 + 1, r.2 - 2 * RADIUS, 1),
                lerp_color(fill, 0xffffff, 0.20),
            );
        }
        let tw = c.width(text, 215);
        let x = r.0 + (r.2 - tw - if icon.is_some() { 26 } else { 0 }) / 2;
        let y = r.1 + i32::from(down);
        if let Some(icon) = icon {
            blit_icon_tinted(
                c,
                Rect(x, y + (r.3 - 18) / 2, 18, 18),
                Some(&icon),
                pal.on_accent,
            );
            c.left(Rect(x + 26, y, tw + 4, r.3), text, 215, pal.on_accent);
        } else {
            c.center(Rect(r.0, y, r.2, r.3), text, 215, pal.on_accent);
        }
        self.push_hit(r, action);
    }

    pub(super) fn quality_controls(
        &mut self,
        c: &mut Canvas,
        u: &Ui,
        pal: &Palette,
        at: Rect,
        video: bool,
        dt: f32,
    ) -> i32 {
        let target = self.settings.use_target_size;
        let position = self.anim_val("quality_mode", target as u8 as f32, dt);
        let extra = if video {
            (36. * (1. - position)).round() as i32
        } else {
            0
        };
        let Rect(x, y, w, _) = at;
        let h = if video { 171 } else { 135 };
        rounded_border(c, Rect(x, y, w, h), RADIUS, pal.card_bg, pal.border, 1);
        let rail = Rect(x + 12, y + 12, w - 24, 34);
        rounded_border(c, rail, rail.3 / 2, pal.card_alt, pal.border, 1);
        let half = (rail.2 - 6) / 2;
        let offset = (position * half as f32).round() as i32;
        let active = Rect(rail.0 + 3 + offset, rail.1 + 3, half, 28);
        c.rounded(active, active.3 / 2, pal.tab_active);
        for (i, label) in ["Quality", "Target Size"].into_iter().enumerate() {
            let r = Rect(rail.0 + 3 + i as i32 * half, rail.1 + 3, half, 28);
            let selected = (i == 1) == target;
            let hover = r.has(u.cursor.0, u.cursor.1);
            c.center(
                r,
                label,
                if selected { 214 } else { 114 },
                if hover || selected { pal.text } else { pal.dim },
            );
            self.push_hit(r, HitAction::SetQualityMode(i == 1));
        }
        if video && extra > 0 {
            let clip = self.control_clip;
            let visible = Rect(x, y + 50, w, extra);
            self.clip_controls(c, Some(clip.map_or(visible, |v| visible.intersect(v))));
            self.draw_left_toggle(
                c,
                u,
                pal,
                Rect(x + 15, y + 52, w - 30, 28),
                "sw_lossless",
                "Lossless Compression",
                self.settings.lossless,
                dt,
                HitAction::ToggleLossless,
            );
            self.clip_controls(c, clip);
        }
        let (value, ratio, labels) = match (target, video) {
            (false, _) => {
                let n = if video {
                    self.settings.video_quality_pct
                } else {
                    self.settings.image_quality
                };
                let ratio = if video {
                    n as f32 / 100.
                } else {
                    n.saturating_sub(5) as f32 / 95.
                };
                (format!("{n}%"), ratio, ["Low", "Medium", "High"])
            }
            (true, true) => {
                let n = self.settings.video_target_mb;
                (
                    format!("{n} MB"),
                    n.saturating_sub(1) as f32 / 99.,
                    ["1 MB", "50 MB", "100 MB"],
                )
            }
            (true, false) => {
                let n = self.settings.image_target_kb;
                (
                    format!("{n} KB"),
                    n.saturating_sub(25) as f32 / 1975.,
                    ["25 KB", "1 MB", "2 MB"],
                )
            }
        };
        let top = y + 54 + extra;
        let disabled = video && !target && self.settings.lossless;
        let label = match (target, video) {
            (true, true) => "Target · 1–100 MB",
            (true, false) => "Target",
            _ => "Quality",
        };
        c.left(Rect(x + 16, top, w - 120, 22), label, 114, pal.muted);
        let text = if disabled { "Lossless" } else { &value };
        let vw = c.width(text, 214) + 16;
        let badge = Rect(x + w - vw - 14, top, vw, 22);
        c.rounded(badge, badge.3 / 2, pal.tab_active);
        c.center(badge, text, 214, pal.accent);

        let track = Rect(x + 21, top + 25, w - 42, 24);
        let cy = track.mid().1;
        let hover = track.has(u.cursor.0, u.cursor.1);
        let hot = hover
            || matches!(
                self.dragging_slider,
                Some(HitAction::QualitySlider(_) | HitAction::TargetSlider(_))
            );
        let t = self.anim_val("quality_hover", hot as u8 as f32, dt);
        let fill = (track.2 as f32 * ratio.clamp(0., 1.)).round() as i32;
        c.rounded(Rect(track.0, cy - 2, track.2, 4), 2, pal.track);
        if !disabled {
            c.rounded(Rect(track.0, cy - 2, fill, 4), 2, pal.accent);
            draw::slider_thumb(c, pal, track.0 + fill, cy, 8.5, t);
            // The value maps to the track endpoints, not the label or wider hit area.
            self.push_hit(
                Rect(track.0 - 9, track.1, track.2 + 18, track.3),
                if target {
                    HitAction::TargetSlider(track)
                } else {
                    HitAction::QualitySlider(track)
                },
            );
        }
        if target && video {
            let presets = [("Discord", 10u32), ("WhatsApp", 16), ("Email", 25)];
            let pw = (w - 36) / 3;
            let clip = self.control_clip;
            let bounds = Rect(x, y + 104, w, h - 112);
            self.clip_controls(c, Some(clip.map_or(bounds, |v| bounds.intersect(v))));
            for (i, (service, mb)) in presets.iter().enumerate() {
                self.draw_pill(
                    c,
                    u,
                    pal,
                    Rect(x + 12 + i as i32 * (pw + 6), top + 59, pw, 46),
                    service,
                    self.settings.video_target_mb == *mb,
                    HitAction::SetTargetMbPreset(*mb),
                );
            }
            self.clip_controls(c, clip);
        } else {
            let captions = Rect(x + 15, cy + 12, w - 30, 18);
            c.left(captions, labels[0], 112, pal.dim);
            c.center(captions, labels[1], 112, pal.dim);
            c.right(captions, labels[2], 112, pal.dim);
        }
        h
    }

    pub(super) fn preset_menu(
        &mut self,
        c: &mut Canvas,
        u: &Ui,
        pal: &Palette,
        anchor: Rect,
        dt: f32,
    ) {
        if !self.preset_open {
            self.anim.remove("menu");
            return;
        }
        self.hits.clear();
        self.push_hit(anchor, HitAction::TogglePreset);
        let t = self.enter("menu", dt);
        let y = anchor.1 + anchor.3 + 6 - ((1. - t) * 5.).round() as i32;
        let menu = Rect(anchor.0, y, anchor.2, 166);
        rounded_border(c, menu, RADIUS, pal.modal_bg, pal.border, 1);
        let mut option = PresetKind::Standard;
        for i in 0..4 {
            let row = Rect(menu.0 + 5, y + 5 + i * 39, menu.2 - 10, 39);
            let selected = self.settings.preset == option;
            if row.has(u.cursor.0, u.cursor.1) || selected {
                c.rounded(
                    row,
                    RADIUS,
                    if selected {
                        pal.tab_active
                    } else {
                        pal.pill_hover
                    },
                );
            }
            c.left(
                Rect(row.0 + 12, row.1, row.2 - 50, row.3),
                option.label(),
                if selected { 214 } else { 114 },
                if selected { pal.accent } else { pal.text },
            );
            if selected {
                let (x, y) = (row.0 + row.2 - 19, row.mid().1);
                c.line(x - 5, y, x - 1, y + 4, 1.8, pal.accent);
                c.line(x - 1, y + 4, x + 6, y - 4, 1.8, pal.accent);
            }
            self.push_hit(row, HitAction::SetPreset(option));
            option = option.next();
        }
    }
}

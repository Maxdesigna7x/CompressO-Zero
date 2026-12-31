use super::*;
use randy_wayland::paint::Type;

fn window(width: i32, height: i32) -> Ui {
    Ui {
        width,
        height,
        cursor: (-1, -1),
        mods: 0,
        max: false,
        fullscreen: false,
        suspended: false,
        repeat: false,
        quit: false,
        redraw: false,
        action: Action::None,
        min: (920, 660),
        fixed: false,
        focus: true,
    }
}

fn workspace() -> CompressOApp {
    let mut app = CompressOApp::new(Vec::new(), Instant::now());
    let mut item = probe_media(
        1,
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/icon-48.png"),
    )
    .unwrap();
    item.kind = MediaKind::Video;
    item.duration_secs = 5.;
    app.items.push(item);
    app.reduce_motion = true;
    app.cfg.theme = Theme::Dark;
    app
}

#[test]
fn quality_uses_actual_track_endpoints_and_respects_lossless() {
    let mut app = workspace();
    let (w, h) = (1180, 820);
    let mut ui = window(w, h);
    let mut c = Canvas {
        p: &mut vec![0; (w * h) as usize],
        w,
        h,
        k: 1,
        font: &mut Type::new(false),
    };
    app.draw(&ui, &mut c, 0, true);
    let track = app
        .hits
        .iter()
        .find_map(|h| match h.action {
            HitAction::QualitySlider(r) => Some(r),
            _ => None,
        })
        .unwrap();
    for (offset, pct) in [(0, 0), (track.2 / 2, 50), (track.2, 100)] {
        ui.cursor = (track.0 + offset, track.mid().1);
        app.input(&mut ui, Input::Button(BTN_LEFT, true));
        app.input(&mut ui, Input::Button(BTN_LEFT, false));
        assert_eq!(app.settings.video_quality_pct, pct);
    }
    app.settings.lossless = true;
    app.draw(&ui, &mut c, 0, false);
    assert!(
        !app.hits
            .iter()
            .any(|h| matches!(h.action, HitAction::QualitySlider(_)))
    );
    assert!(!app.anim_active);
}

#[test]
fn clipped_settings_cannot_cover_tabs_or_receive_hidden_clicks() {
    let mut app = workspace();
    let (w, h) = (920, 660);
    let ui = window(w, h);
    let mut c = Canvas {
        p: &mut vec![0; (w * h * 4) as usize],
        w,
        h,
        k: 2,
        font: &mut Type::new(false),
    };
    app.settings.enable_resolution = true;
    app.settings.enable_codec = true;
    app.draw(&ui, &mut c, 0, true);
    let header = c.p[..(c.stride() * 394) as usize].to_vec();
    app.scroll_right = 100;
    app.draw(&ui, &mut c, 0, false);
    assert!(header == c.p[..header.len()]);
    for hit in &app.hits {
        if matches!(
            hit.action,
            HitAction::QualitySlider(_)
                | HitAction::ToggleSectionCodec
                | HitAction::SetVideoCodec(_)
                | HitAction::SetResolutionPreset(_)
        ) {
            assert!(hit.rect.1 >= 208 && hit.rect.1 + hit.rect.3 <= 572);
        }
    }
    assert_eq!(c.clip_px(), Rect(0, 0, 2 * w, 2 * h));
}

#[test]
fn preset_and_dialog_own_their_input() {
    let mut app = workspace();
    let (w, h) = (920, 660);
    let mut ui = window(w, h);
    let mut c = Canvas {
        p: &mut vec![0; (w * h) as usize],
        w,
        h,
        k: 1,
        font: &mut Type::new(false),
    };
    app.draw(&ui, &mut c, 0, true);
    let find = |a: &CompressOApp, action| {
        a.hits
            .iter()
            .find(|h| h.action == action)
            .unwrap()
            .rect
            .mid()
    };
    let preset = find(&app, HitAction::TogglePreset);
    ui.cursor = preset;
    app.input(&mut ui, Input::Button(BTN_LEFT, true));
    ui.cursor = (0, 0);
    app.input(&mut ui, Input::Button(BTN_LEFT, false));
    assert!(!app.preset_open);
    ui.cursor = preset;
    app.input(&mut ui, Input::Button(BTN_LEFT, true));
    app.input(&mut ui, Input::Button(BTN_LEFT, false));
    app.draw(&ui, &mut c, 0, false);
    assert_eq!(
        app.hits
            .iter()
            .filter(|h| matches!(h.action, HitAction::SetPreset(_)))
            .count(),
        4
    );
    ui.cursor = find(&app, HitAction::SetPreset(PresetKind::HighQuality));
    app.input(&mut ui, Input::Button(BTN_LEFT, true));
    app.input(&mut ui, Input::Button(BTN_LEFT, false));
    assert!(!app.preset_open);
    assert_eq!(app.settings.preset, PresetKind::HighQuality);
    app.modal = Modal::Settings;
    app.draw(&ui, &mut c, 0, false);
    assert!(
        !app.hits
            .iter()
            .any(|h| h.action == HitAction::StartCompression)
    );
    app.input(&mut ui, Input::Key(1, String::new()));
    assert!(app.modal == Modal::None && !app.items.is_empty());
}

#[test]
fn premultiplied_transparency_and_partial_rounding_are_preserved() {
    let mut c = Canvas {
        p: &mut [0xffffffff; 256],
        w: 16,
        h: 16,
        k: 1,
        font: &mut Type::new(false),
    };
    let mut bmp = media::PreviewBitmap {
        pixels: vec![0xff000000; 256].into(),
        opaque: false,
        width: 16,
        height: 16,
    };
    std::sync::Arc::make_mut(&mut bmp.pixels)[128 + 8] = 0x80800000;
    blit_fit_rounded(&mut c, Rect(0, 0, 16, 16), &bmp, 5, None, None);
    assert_eq!(c.p[128 + 8], 0xffff7f7f);
    assert_eq!(c.p[0], 0xffffffff);
    assert!(c.p[..8].iter().any(|&p| p != 0xffffffff && p != 0xff000000));
    for i in 0..8 {
        assert_eq!(c.p[i], c.p[15 - i]);
    }
}

#[test]
fn transitions_reverse_and_settle_without_a_tail() {
    let mut app = workspace();
    app.reduce_motion = false;
    assert_eq!(app.anim_val("sw_codec", 0., 0.), 0.);
    let mid = app.anim_val("sw_codec", 1., 0.05);
    assert!(mid > 0. && mid < 1.);
    let back = app.anim_val("sw_codec", 0., 0.02);
    assert!(back > 0. && back < mid);
    app.anim_active = false;
    assert_eq!(app.anim_val("sw_codec", 0., 0.16), 0.);
    assert!(!app.anim_active);
}

#[test]
fn resolution_controls_keep_the_preview_position() {
    let mut app = workspace();
    let mut ui = window(1180, 820);
    app.player.position_secs = 3.25;
    app.handle_click(&mut ui, HitAction::ToggleSectionResolution);
    app.handle_click(&mut ui, HitAction::ResetResolution);
    assert_eq!(app.player.position_secs, 3.25);
}

#[test]
fn image_quality_and_target_map_to_the_full_rail() {
    let mut app = workspace();
    app.items[0].kind = MediaKind::Image;
    let r = Rect(100, 0, 200, 22);
    for (x, quality, kb) in [(100, 5, 25), (200, 53, 1013), (300, 100, 2000)] {
        app.update_slider(HitAction::QualitySlider(r), x);
        app.update_slider(HitAction::TargetSlider(r), x);
        assert_eq!(app.settings.image_quality, quality);
        assert_eq!(app.settings.image_target_kb, kb);
    }
}

#[test]
fn rounded_controls_antialias_the_whole_arc_inside_the_clip() {
    let mut c = Canvas {
        p: &mut [0xff000000; 64 * 64],
        w: 32,
        h: 32,
        k: 2,
        font: &mut Type::new(false),
    };
    c.set_clip(Some(Rect(0, 0, 16, 32)));
    c.rounded(Rect(0, 0, 32, 32), 14, 0xffffff);
    let partial = c.p[..32]
        .iter()
        .filter(|&&p| p != 0xff000000 && p != 0xffffffff)
        .count();
    assert!(partial > 1);
    assert!(
        c.p.as_chunks::<64>()
            .0
            .iter()
            .all(|row| row[32..].iter().all(|&p| p == 0xff000000))
    );
    assert_eq!(c.p[32 * 64 + 31], 0xffffffff);
}

#[test]
fn action_and_selection_text_stays_legible_in_both_themes() {
    fn light(rgb: u32) -> f64 {
        let linear = |v: u32| {
            let v = (v & 255) as f64 / 255.;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(rgb >> 16) + 0.7152 * linear(rgb >> 8) + 0.0722 * linear(rgb)
    }
    for theme in [Theme::Light, Theme::Dark] {
        let p = Palette::for_theme(theme);
        for (fg, bg) in [
            (p.on_accent, p.accent),
            (p.on_accent, p.accent_hover),
            (p.on_accent, p.accent_press),
            (p.text, p.tab_active),
            (p.accent, p.tab_active),
            (p.dim, p.surface),
            (p.dim, p.modal_bg),
            (p.muted, p.pill_bg),
        ] {
            let (a, b) = (light(fg), light(bg));
            let contrast = (a.max(b) + 0.05) / (a.min(b) + 0.05);
            assert!(
                contrast >= 4.5,
                "{fg:06x} on {bg:06x} has contrast {contrast}"
            );
        }
    }
}

#[test]
fn size_shortcuts_work_in_a_scrolled_compact_panel() {
    let mut app = workspace();
    let (w, h) = (920, 660);
    let mut ui = window(w, h);
    let mut c = Canvas {
        p: &mut vec![0; (w * h) as usize],
        w,
        h,
        k: 1,
        font: &mut Type::new(false),
    };
    app.settings.enable_codec = true;
    app.settings.enable_resolution = true;
    app.handle_click(&mut ui, HitAction::SetQualityMode(true));
    app.scroll_right = 60;
    for mb in [16, 25, 10] {
        app.draw(&ui, &mut c, 0, true);
        assert!(app.scroll_right > 0);
        let r = app
            .hits
            .iter()
            .find(|h| h.action == HitAction::SetTargetMbPreset(mb))
            .unwrap()
            .rect;
        assert!(r.2 >= c.width("WhatsApp", 113) + 8 && r.3 >= 44);
        ui.cursor = r.mid();
        app.input(&mut ui, Input::Button(BTN_LEFT, true));
        assert_ne!(app.settings.video_target_mb, mb);
        app.input(&mut ui, Input::Button(BTN_LEFT, false));
        assert_eq!(app.settings.video_target_mb, mb);
    }
    app.handle_click(&mut ui, HitAction::SetQualityMode(false));
    app.draw(&ui, &mut c, 0, true);
    assert!(
        !app.hits
            .iter()
            .any(|h| matches!(h.action, HitAction::SetTargetMbPreset(_)))
    );
}

#[test]
fn progress_track_reflects_zero_and_complete_without_overflow() {
    let mut c = Canvas {
        p: &mut [0; 64 * 8],
        w: 64,
        h: 8,
        k: 1,
        font: &mut Type::new(false),
    };
    let p = Palette::for_theme(Theme::Dark);
    for (progress, filled) in [(0., 0), (0.5, 30), (1., 60), (1.1, 60)] {
        draw::progress_track(&mut c, &p, Rect(2, 2, 60, 4), progress);
        let row = &c.p[(4 * 64)..(5 * 64)];
        assert_eq!(row[1], 0);
        assert_eq!(row[62], 0);
        // The rounded tips blend blue with neutral gray at fractional coverage.
        assert_eq!(
            row.iter()
                .filter(|&&px| (px & 255) > ((px >> 16) & 255))
                .count(),
            filled
        );
    }
}

#[test]
fn dropzone_uses_original_artwork_without_recoloring() {
    let mut app = CompressOApp::new(Vec::new(), Instant::now());
    app.reduce_motion = true;
    let (w, h) = DEFAULT_SIZE;
    let mut ui = window(w, h);
    let original = image::load_from_memory(include_bytes!("../assets/dropzone-hero.png")).unwrap();
    let art = media::PreviewBitmap::from_dynamic_image(&original, 420, 356);
    for (theme, k, hover) in [(Theme::Dark, 1, false), (Theme::Light, 2, true)] {
        app.cfg.theme = theme;
        let pal = Palette::for_theme(theme);
        let bg = if hover { pal.drop_hover } else { pal.surface };
        let mut c = Canvas {
            p: &mut vec![0; (w * h * k * k) as usize],
            w,
            h,
            k,
            font: &mut Type::new(false),
        };
        let mut expected = Canvas {
            p: &mut vec![bg | 0xff000000; (220 * 186 * k * k) as usize],
            w: 220,
            h: 186,
            k,
            font: &mut Type::new(false),
        };
        blit_fit_rounded(&mut expected, Rect(0, 0, 220, 186), &art, 0, None, None);
        if hover {
            ui.cursor = (w / 2, h / 2);
        }
        app.draw(&ui, &mut c, 0, true);
        let x = (w / 2 - 110) * k;
        let y = ((h + TITLEBAR_H - 36) / 2 - 178 - if hover { 5 } else { 0 }) * k;
        for row in 0..186 * k {
            let actual = ((y + row) * c.stride() + x) as usize;
            let offset = (row * expected.stride()) as usize;
            let len = expected.stride() as usize;
            assert!(
                c.p[actual..actual + len] == expected.p[offset..offset + len],
                "artwork differs at row {row}"
            );
        }
    }
}

#[test]
fn title_stays_centered_and_draggable_at_both_scales() {
    let mut app = workspace();
    let pal = Palette::for_theme(Theme::Dark);
    for (w, k) in [(920, 1), (DEFAULT_SIZE.0, 1), (1181, 2)] {
        let mut ui = window(w, 752);
        let mut c = Canvas {
            p: &mut vec![0xff000000 | pal.bg; (w * TITLEBAR_H * k * k) as usize],
            w,
            h: TITLEBAR_H,
            k,
            font: &mut Type::new(false),
        };
        app.hits.clear();
        app.draw_titlebar(&ui, &mut c, &pal, 0.);
        let theme = app
            .hits
            .iter()
            .find(|h| h.action == HitAction::ToggleTheme)
            .unwrap()
            .rect;
        let mut left = w * k;
        let mut right = 0;
        // Measure the painted icon and both words, excluding the right-hand controls.
        for row in c.p.chunks_exact(c.stride() as usize) {
            for (x, &pixel) in row[..(theme.0 * k) as usize].iter().enumerate() {
                if pixel & 0xffffff != pal.bg {
                    left = left.min(x as i32);
                    right = right.max(x as i32 + 1);
                }
            }
        }
        assert!(right - left > 185 * k);
        assert!((left + right - w * k).abs() <= 4 * k);
        assert!(right < (theme.0 - 8) * k);
        for x in [left / k + 12, w / 2] {
            ui.cursor = (x, TITLEBAR_H / 2);
            ui.action = Action::None;
            app.input(&mut ui, Input::Button(BTN_LEFT, true));
            assert!(matches!(ui.action, Action::Move));
            app.input(&mut ui, Input::Button(BTN_LEFT, false));
        }
        ui.cursor = theme.mid();
        app.input(&mut ui, Input::Button(BTN_LEFT, true));
        assert!(app.pressed(HitAction::ToggleTheme));
        app.pressed = None;
    }
}

#[test]
fn trim_split_move_insert_and_save_per_item() {
    use HitAction::*;
    let mut app = workspace();
    let mut second = app.items[0].clone();
    second.id = 2;
    app.items.push(second);
    let r = Rect(0, 0, 500, 34);
    let mut ui = window(920, 660);
    app.trim_click(ToggleSectionTrim, 0);
    for x in [100, 300] {
        app.trim_click(TrimTrack(r), x);
        app.trim_click(TrimTrack(r), x);
    }
    assert_eq!(app.items[0].clips, [(0., 1.), (1., 3.), (3., 5.)]);
    app.trim_click(TrimTrack(r), 220);
    app.input(&mut ui, Input::Key(111, String::new()));
    assert_eq!(app.items[0].clips, [(0., 1.), (3., 5.)]);
    app.trim_click(TrimTrack(r), 50);
    app.drag_clip(450);
    assert_eq!(app.items[0].clips, [(2., 3.), (3., 5.)]);
    app.trim_click(TrimTrack(r), 100);
    app.trim_click(TrimTrack(r), 100);
    assert_eq!(app.items[0].clips.len(), 3);
    app.trim_click(SaveTrim, 0);
    assert!(!app.editing_trim());
    assert!(app.items[1].clips.is_empty());
    app.trim_click(EditTrim, 0);
    assert_eq!(app.items[0].clips.len(), 3);
    app.trim_click(TrimReset, 0);
    app.trim_click(TrimDelete, 0);
    assert_eq!(app.items[0].clips, [(0., 5.)]);
    app.trim_click(ToggleSectionTrim, 0);
    assert!(app.items[0].clips.is_empty());
}

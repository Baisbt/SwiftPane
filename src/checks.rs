use super::*;
use windows::Win32::{
    Foundation::RECT,
    Graphics::Gdi::*,
    System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
};

#[test]
#[ignore = "Read local hardware and media capabilities without modifying them"]
fn probe() {
    unsafe { RoInitialize(RO_INIT_MULTITHREADED).unwrap() };
    let sound = audio::Audio::new().and_then(|a| a.read());
    let screen = brightness::Brightness::new().and_then(|b| b.read());
    let player = media::Media::new();
    println!(
        "Audio: {:?}, internal panel: {screen:?}, power: {:?}, GSMTC: {}, active player: {}",
        sound.map(|s| s.level),
        devices::power(),
        player.is_some(),
        player.as_ref().and_then(media::Media::read).is_some()
    );
    let mix = mixer::Mixer::new()
        .and_then(|m| m.read())
        .expect("Core Audio mixer unavailable");
    let mut icons = icons::Icons::default();
    icons.update(&mix);
    println!(
        "Outputs {}, current {}, application and system groups {}, system present {}, icons {}, blank labels {}",
        mix.devices.len(),
        mix.devices.iter().filter(|d| d.current).count(),
        mix.sessions.len(),
        mix.sessions.iter().any(|s| s.system),
        mix.sessions.iter().filter(|s| icons.has(&s.path)).count(),
        mix.sessions
            .iter()
            .filter(|s| s.name.trim().is_empty())
            .count()
    );
    println!(
        "Muted groups: {}, zero level: {}",
        mix.sessions.iter().filter(|s| s.muted).count(),
        mix.sessions.iter().filter(|s| s.level == 0).count()
    );
    let bt = bluetooth::Bluetooth::new().and_then(|b| b.read());
    println!(
        "Bluetooth (on, supports power, paired, connectable): {:?}",
        bt.as_ref().map(|b| (
            b.enabled,
            b.can_toggle,
            b.devices.len(),
            b.devices.iter().filter(|d| d.can_connect).count()
        ))
    );
    drop(player);
    unsafe { RoUninitialize() };
}

fn sample_panel() -> panel::Panel {
    let mut p = panel::Panel::default();
    p.state.track = Some(media::Track {
        source: "Music".into(),
        art: None,
        title: "アンコール / Encore".into(),
        artist: "White Girl".into(),
        playing: true,
    });
    p.state.audio = Some(audio::Sound {
        name: "扬声器 (Realtek(R) Audio)".into(),
        level: 88,
        gain: 580000,
        range_db: 96000,
        muted: false,
    });
    p.state.brightness = Some(70);
    p.state.power = Some((Some(100), true));
    p.state.mix = Some(mixer::Mix {
        devices: [
            "扬声器 (HECATE G2无线版)",
            "耳机 (Bluetooth Audio)",
            "扬声器 (Realtek(R) Audio)",
        ]
        .iter()
        .enumerate()
        .map(|(i, &name)| mixer::Output {
            id: i as u64,
            name: name.to_owned(),
            current: i == 0,
        })
        .collect(),
        sessions: ["系统声音", "音乐播放器", "计算器", "记事本", "浏览器"]
            .iter()
            .enumerate()
            .map(|(i, &name)| mixer::Session {
                active: false,
                id: i as u64,
                name: name.to_owned(),
                level: [100, 68, 34, 50, 60][i] * 10_000,
                system: i == 0,
                muted: i == 2,
                path: match i {
                    1 => r"C:\Windows\System32\wmplayer.exe",
                    2 => r"C:\Windows\System32\calc.exe",
                    3 => r"C:\Windows\System32\notepad.exe",
                    _ => "",
                }
                .to_owned(),
            })
            .collect(),
    });
    p.state.bluetooth = Some(bluetooth::BluetoothInfo {
        enabled: true,
        can_toggle: true,
        scanning: true,
        devices: ["无线耳机", "蓝牙键盘", "客厅音箱", "无线耳塞"]
            .iter()
            .enumerate()
            .map(|(i, &name)| bluetooth::Device {
                address: Some(i as u64 + 1),
                id: i as u64,
                name: name.to_owned(),
                connected: i < 2,
                can_connect: i == 0 || i == 2,
                nearby: i == 3,
                battery: (i == 0).then_some(85),
            })
            .collect(),
    });
    p.state.wifi = Some(wifi::WifiInfo {
        enabled: true,
        can_toggle: true,
        denied: false,
        networks: ["Home_5G", "Home", "Guest"]
            .iter()
            .enumerate()
            .map(|(i, &name)| wifi::Network {
                id: i as u64,
                name: name.to_owned(),
                connected: i == 0,
                saved: i < 2,
                secure: true,
                signal: 96 - i as u8 * 19,
            })
            .collect(),
    });
    p
}

#[test]
fn controls_fit_and_hit_at_common_display_scales() {
    use panel::{HEIGHT, Page, Rect, WIDTH};
    let mut p = sample_panel();
    // Exercise the last visible row and both pagination arrows.
    for id in 3..=6 {
        p.state.mix.as_mut().unwrap().devices.push(mixer::Output {
            id,
            ..Default::default()
        });
        p.state
            .bluetooth
            .as_mut()
            .unwrap()
            .devices
            .push(bluetooth::Device {
                id,
                can_connect: true,
                ..Default::default()
            });
        p.state.wifi.as_mut().unwrap().networks.push(wifi::Network {
            id,
            saved: true,
            ..Default::default()
        });
    }
    for page in [
        Page::Home,
        Page::Mixer,
        Page::Outputs,
        Page::Bluetooth,
        Page::Wifi,
    ] {
        p.navigate(page);
        for _ in 0..p.pages() {
            let mut items = p.items();
            items.retain(|&i| p.bounds(i).center_y() < HEIGHT as f32);
            for (index, &item) in items.iter().enumerate() {
                let Rect(x, y, w, h) = item.bounds();
                assert!(
                    x >= 0.
                        && y >= 0.
                        && w > 0.
                        && h > 0.
                        && x + w <= WIDTH as f32
                        && y + h <= HEIGHT as f32,
                    "{page:?}: {item:?} outside panel"
                );
                for other in &items[..index] {
                    let Rect(a, b, c, d) = other.bounds();
                    assert!(
                        x + w <= a || a + c <= x || y + h <= b || b + d <= y,
                        "{page:?}: {item:?} overlaps {other:?}"
                    );
                }
                for scale in [1., 1.25, 1.5] {
                    let center = |v: f32| (v * scale).round() / scale;
                    let hit = p.hit(center(x + w / 2.), center(y + h / 2.));
                    assert_eq!(
                        hit,
                        p.enabled(item).then_some(item),
                        "{page:?}: {item:?} at {scale}x"
                    );
                }
            }
            p.turn(1);
        }
    }
}

#[test]
#[ignore = "Render both themes with sample data without opening a window"]
fn preview() {
    use panel::{HEIGHT, WIDTH};
    let mut p = sample_panel();
    p.state.icons.update(p.state.mix.as_ref().unwrap());
    let scale = 1.0;
    let (w, h) = (
        (WIDTH as f32 * scale) as i32,
        (HEIGHT as f32 * scale) as i32,
    );
    let len = (w * h * 4) as u32;
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: 40,
            biWidth: w,
            biHeight: h,
            biPlanes: 1,
            biBitCount: 32,
            biSizeImage: len,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        let mut bits = std::ptr::null_mut();
        let dc = CreateCompatibleDC(None);
        let bitmap = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
        let prev = SelectObject(dc, bitmap.into());
        let canvas = render::Canvas::new().unwrap();
        let rect = RECT {
            right: w,
            bottom: h,
            ..Default::default()
        };
        canvas.paint(dc, &rect, scale, &p).unwrap();
        let start = std::time::Instant::now();
        for _ in 0..50 {
            canvas.paint(dc, &rect, scale, &p).unwrap();
        }
        let _ = GdiFlush();
        println!("Mean warmed-up offscreen paint: {:?}", start.elapsed() / 50);
        let mut file = b"BM".to_vec();
        for v in [
            len + 54,
            0,
            54,
            40,
            w as u32,
            h as u32,
            0x200001,
            0,
            len,
            0,
            0,
            0,
            0,
        ] {
            file.extend(v.to_le_bytes());
        }
        for (name, theme) in [("dark", theme::Theme::Dark), ("light", theme::Theme::Light)] {
            p.theme = theme;
            p.startup = Some(crate::integration::Startup::Off);
            for (suffix, page) in [
                ("", panel::Page::Home),
                ("-mixer", panel::Page::Mixer),
                ("-bt", panel::Page::Bluetooth),
                ("-wifi", panel::Page::Wifi),
                ("-outputs", panel::Page::Outputs),
                ("-badge", panel::Page::Home),
                ("-bili", panel::Page::Home),
                ("-douyin", panel::Page::Home),
                ("-bt-link", panel::Page::Bluetooth),
                ("-wifi-link", panel::Page::Wifi),
            ] {
                p.navigate(page);
                p.update = if suffix == "-badge" {
                    crate::update::Status::New("0.6.1".into())
                } else {
                    Default::default()
                };
                p.state.track.as_mut().unwrap().art = match suffix {
                    "-bili" | "-douyin" => Some(media::preview_badge(suffix == "-bili")),
                    _ => None,
                };
                if suffix.ends_with("-link") {
                    p.pending = Some(if page == panel::Page::Wifi {
                        crate::devices::Change::WifiLink(1, true)
                    } else {
                        crate::devices::Change::BluetoothLink(2, true)
                    });
                    p.notice = Some("正在连接…");
                    p.link_started =
                        Some(std::time::Instant::now() - std::time::Duration::from_millis(350));
                    assert!(p.link_animation().is_some());
                }
                canvas.paint(dc, &rect, scale, &p).unwrap();
                let _ = GdiFlush();
                file.truncate(54);
                file.extend_from_slice(std::slice::from_raw_parts(bits.cast::<u8>(), len as usize));
                std::fs::write(format!("target/{name}{suffix}.bmp"), &file).unwrap();
                if suffix == "-mixer" && name == "dark" {
                    for frame in 0..=26 {
                        p.mute_frames
                            .insert(2, (frame as f32 / 26., std::time::Instant::now()));
                        canvas.paint(dc, &rect, scale, &p).unwrap();
                        let _ = GdiFlush();
                        file.truncate(54);
                        file.extend_from_slice(std::slice::from_raw_parts(
                            bits.cast::<u8>(),
                            len as usize,
                        ));
                        std::fs::write(format!("target/mute-{frame}.bmp"), &file).unwrap();
                    }
                }
            }
        }
        drop(canvas);
        SelectObject(dc, prev);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
    }
}

#[test]
fn settings_hit_areas() {
    use render::preferences::*;
    let p = sample_panel();
    for tab in 0..=ABOUT {
        let view = View {
            tab,
            ..Default::default()
        };
        let controls = view.layout();
        for (i, (action, panel::Rect(x, y, w, h))) in controls.iter().copied().enumerate() {
            assert!(x >= 0. && y >= 0. && x + w <= W as f32 && y + h <= H as f32);
            assert_eq!(
                view.hit(&p, x + w / 2., y + h / 2.),
                action.enabled(&p).then_some(action)
            );
            for (_, panel::Rect(a, b, c, d)) in &controls[..i] {
                assert!(x + w <= *a || y + h <= *b || a + c <= x || b + d <= y);
            }
        }
    }
}

#[test]
#[ignore = "Render standalone settings with example data"]
fn settings_preview() {
    use render::preferences::*;
    let mut p = sample_panel();
    p.startup = Some(crate::integration::Startup::Off);
    p.display_instance = Some(r"DISPLAY\BOE0B70\sample".into());
    p.state.brightness_source = p.display_instance.clone();
    p.state.screen_info = Some((crate::profiles::Mode::Wmi, 70));
    p.library.entries = vec![(
        "TRG0000".into(),
        crate::profiles::parse("TRG0000", crate::profiles::EXAMPLE),
    )];
    let len = (W * H * 4) as u32;
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: 40,
            biWidth: W,
            biHeight: H,
            biPlanes: 1,
            biBitCount: 32,
            biSizeImage: len,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        let mut bits = std::ptr::null_mut();
        let dc = CreateCompatibleDC(None);
        let bitmap = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
        let prev = SelectObject(dc, bitmap.into());
        let canvas = render::Canvas::new().unwrap();
        let rect = RECT {
            right: W,
            bottom: H,
            ..Default::default()
        };
        for (name, theme) in [("dark", theme::Theme::Dark), ("light", theme::Theme::Light)] {
            p.theme = theme;
            for (tab, section) in [
                "settings",
                "shortcuts",
                "curves",
                "displays",
                "lyrics",
                "about",
                "badge-about",
            ]
            .iter()
            .enumerate()
            {
                p.auto_check = tab > ABOUT;
                p.update = if p.auto_check {
                    crate::update::Status::New("0.6.1".into())
                } else {
                    Default::default()
                };
                let tab = tab.min(ABOUT);
                p.lyrics.entrance = if name == "dark" {
                    crate::lyrics::Entrance::Meteor
                } else {
                    crate::lyrics::Entrance::Rise
                };
                canvas
                    .preferences(
                        dc,
                        &rect,
                        1.,
                        &p,
                        &View {
                            tab,
                            ..Default::default()
                        },
                    )
                    .unwrap();
                let _ = GdiFlush();
                let mut file = b"BM".to_vec();
                for n in [
                    len + 54,
                    0,
                    54,
                    40,
                    W as u32,
                    H as u32,
                    0x200001,
                    0,
                    len,
                    0,
                    0,
                    0,
                    0,
                ] {
                    file.extend(n.to_le_bytes());
                }
                file.extend_from_slice(std::slice::from_raw_parts(bits.cast::<u8>(), len as usize));
                std::fs::write(format!("target/{name}-{section}.bmp"), &file).unwrap();
            }
        }
        drop(canvas);
        SelectObject(dc, prev);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
    }
}

#[test]
fn lyric_controls_track_their_displayed_values() {
    use crate::lyrics::{Direction, Parameter};
    use render::preferences::*;
    let mut panel = sample_panel();
    let view = View {
        tab: LYRICS,
        ..Default::default()
    };
    for param in Parameter::ALL {
        let (min, max) = param.bounds();
        assert_eq!(lyric_value_at(param, 0.), i32::from(min));
        assert_eq!(lyric_value_at(param, W as f32), i32::from(max));
        assert_eq!(lyric_value_at(param, 483.5), i32::from((min + max) / 2));
    }
    assert_eq!(
        view.hit(&panel, 580., 200.),
        Some(Action::LyricEntrance(crate::lyrics::Entrance::Meteor))
    );
    assert_eq!(
        view.hit(&panel, 621., 355.),
        Some(Action::LyricSlider(Parameter::Size))
    );
    for step in 0..=10 {
        let pointer = 346. + step as f32 * 27.5;
        assert_eq!(
            view.hit(&panel, pointer, 394.),
            Some(Action::LyricSlider(Parameter::Linger))
        );
        assert_eq!(lyric_value_at(Parameter::Linger, pointer), step + 2);
    }
    assert_eq!(view.hit(&panel, 601., 493.), Some(Action::LyricColor(1)));
    panel.lyrics.direction = Direction::Solid;
    assert_eq!(view.hit(&panel, 601., 493.), None);
    assert_eq!(view.hit(&panel, 275., 493.), Some(Action::LyricColor(0)));
}

#[test]
fn settings_brightness_slider() {
    use render::preferences::*;
    let mut p = sample_panel();
    let v = View {
        tab: 3,
        ..Default::default()
    };
    assert_eq!(v.hit(&p, 474., 172.), Some(LEVEL));
    assert_eq!(
        [
            level_at(10.),
            level_at(324.),
            level_at(474.),
            level_at(624.),
            level_at(700.)
        ],
        [0, 0, 50, 100, 100]
    );
    assert_eq!(
        p.step(panel::Item::Brightness, -20),
        Some(devices::Change::Brightness(50))
    );
    p.state.brightness = None;
    assert_eq!(v.hit(&p, 474., 172.), None);
    assert_eq!(p.step(panel::Item::Brightness, 2), None);
}

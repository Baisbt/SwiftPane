use super::*;

use crate::panel::{APPS_CARD, DEVICES_CARD, Item, MIX_LEFT, MIXER_CARD, RADIO_CARD};

pub(super) fn blend(a: u32, b: u32, t: f32) -> u32 {
    let channel = |n: u32| {
        let x = ((a >> n) & 255) as f32;
        let y = ((b >> n) & 255) as f32;
        ((x + (y - x) * t).round() as u32) << n
    };
    channel(16) | channel(8) | channel(0)
}
impl Canvas {
    pub(super) fn subpage(&self, p: &Panel) {
        let c = p.theme.palette();
        let hot = |i| p.hover == Some(i) || p.pressed == Some(i);
        for i in [Back, Appearance, Settings, PageUp, PageDown] {
            if hot(i) {
                self.fill(i.bounds(), 9., c.hover);
            }
        }
        self.label(Back.bounds(), "\u{e72b}", &self.icon, c.text);
        self.label(
            Rect(56., 14., 119., 38.),
            p.page.title(),
            &self.header,
            c.text,
        );
        if let Some(text) = p.notice {
            self.label(Rect(166., 14., 116., 38.), text, &self.center, c.warning);
        } else if p.pages() > 1 {
            for (i, glyph) in [(PageUp, "\u{e70e}"), (PageDown, "\u{e70d}")] {
                self.label(
                    i.bounds(),
                    glyph,
                    &self.small,
                    if p.enabled(i) { c.text } else { c.disabled },
                );
            }
            self.label(
                Rect(205., 14., 40., 38.),
                &format!("{}/{}", p.page_no() + 1, p.pages()),
                &self.center,
                c.secondary,
            );
        }

        self.header_actions(p);

        if p.page == Page::Mixer {
            self.mixer(p);
            return;
        }
        self.surface(RADIO_CARD, c);
        self.surface(DEVICES_CARD, c);
        let empty = |s: &str| self.label(DEVICES_CARD, s, &self.center, c.secondary);
        let status = |message: &str| {
            self.label(
                Rect(
                    34.,
                    RADIO_CARD.1,
                    if p.page == Page::Bluetooth {
                        132.
                    } else {
                        210.
                    },
                    RADIO_CARD.3,
                ),
                message,
                &self.body,
                c.text,
            )
        };
        let toggle = |enabled: bool, can_toggle: bool| {
            if !can_toggle {
                self.label(Radio.bounds(), "只读", &self.center, c.secondary);
                return;
            }
            if hot(Radio) {
                self.fill(Radio.bounds(), 10., c.hover);
            }
            self.fill(
                Rect(302., Radio.bounds().center_y() - 11., 40., 22.),
                11.,
                if enabled { c.accent } else { c.track },
            );
            self.dot(
                if enabled { 331. } else { 313. },
                Radio.bounds().center_y(),
                8.,
                if enabled { c.on_accent } else { c.secondary },
            );
        };
        let animation = p.link_animation();
        let draw_link = |id: u64, y: f32| {
            let Some((_, t)) = animation.filter(|(target, _)| *target == id) else {
                return false;
            };
            let pulse = (t * 4.8).sin();
            self.fill(
                Rect(24., y, 334., 52.),
                9.,
                blend(c.card, c.accent, 0.10 + 0.04 * pulse),
            );
            for i in 0..12 {
                let f = i as f32 / 12.;
                let angle = (t * 1.2 + f) * std::f32::consts::TAU;
                self.dot(
                    43. + 10. * angle.cos(),
                    y + 26. + 10. * angle.sin(),
                    1.2 + f,
                    blend(c.card, c.accent, 0.25 + 0.75 * f),
                );
            }
            let travel = 0.5 - 0.5 * (t * 3.6).cos();
            self.fill(Rect(65., y + 48., 275., 3.), 1.5, c.track);
            self.fill(Rect(65. + 201. * travel, y + 48., 74., 3.), 1.5, c.accent);
            true
        };
        let action_button = |x: f32, y: f32, width: f32, text: &str, ink: u32, hovered: bool| {
            let r = Rect(x, y + 12., width, 28.);
            self.fill(
                r,
                10.,
                blend(c.card, ink, if hovered { 0.22 } else { 0.10 }),
            );
            self.outline(r.inset(0.5), 9.5, blend(c.card, ink, 0.23));
            self.label(r, text, &self.center, ink);
        };
        let row = |i: Item, icon: &str, name: &str, detail: &str, action: &str, active: bool| {
            let r = i.bounds();
            let y = r.1;
            if hot(i) {
                self.fill(r, 9., c.hover);
            }
            let fg = if active { c.accent } else { c.secondary };
            if !matches!(i, LinkWifi(id, _) if draw_link(id, y)) {
                self.dot(43., y + r.3 / 2., 16., blend(c.card, fg, 0.12));
                self.label(Rect(26., y, 34., r.3), icon, &self.icon, fg);
            }
            let w = if action.is_empty() { 280. } else { 210. };
            if detail.is_empty() {
                self.label(Rect(66., y, w, r.3), name, &self.body, c.text);
            } else {
                self.label(Rect(66., y + 4., w, 22.), name, &self.body, c.text);
                self.label(
                    Rect(66., y + 27., w, 20.),
                    detail,
                    &self.subtitle,
                    c.secondary,
                );
            }
            if !action.is_empty() && matches!(i, LinkWifi(..)) {
                action_button(294., y, 54., action, c.accent, hot(i));
            } else if !action.is_empty() {
                self.label(
                    Rect(282., y, 61., r.3),
                    action,
                    &self.small_right,
                    if hot(i) { c.text } else { c.accent },
                );
            }
        };
        match p.page {
            Page::Outputs => {
                status("选择默认播放设备");
                if let Some(m) = &p.state.mix {
                    for (index, d) in m.devices.iter().skip(p.offset).take(5).enumerate() {
                        row(
                            ChooseOutput(d.id, index),
                            if d.current { "\u{e73e}" } else { "\u{e767}" },
                            &d.name,
                            "",
                            if d.current { "当前输出" } else { "" },
                            d.current,
                        );
                    }
                    if m.devices.is_empty() {
                        empty("没有可用的播放设备");
                    }
                } else {
                    empty(if p.state.mixer_ready {
                        "无法读取播放设备"
                    } else {
                        "正在读取设备…"
                    });
                }
            }
            Page::Bluetooth => {
                self.fill(
                    ManageBlocked.bounds().inset(4.),
                    10.,
                    if hot(ManageBlocked) { c.hover } else { c.card },
                );
                self.label(ManageBlocked.bounds(), "黑名单", &self.center, c.accent);
                let Some(b) = &p.state.bluetooth else {
                    status("蓝牙设备");
                    empty(if p.state.bluetooth_ready {
                        "未检测到可用的蓝牙适配器"
                    } else {
                        "正在读取蓝牙设备…"
                    });
                    return;
                };
                status(if b.enabled {
                    if b.scanning {
                        "蓝牙 · 扫描中…"
                    } else {
                        "蓝牙 · 扫描暂停"
                    }
                } else {
                    "蓝牙已关闭"
                });
                toggle(b.enabled, b.can_toggle);
                if !b.enabled {
                    empty("开启蓝牙后可查看已配对设备");
                    return;
                }
                if hot(Scan) {
                    self.fill(Scan.bounds(), 9., c.hover);
                }
                self.label(Scan.bounds(), "\u{e72c}", &self.icon, c.text);
                if b.devices.is_empty() {
                    empty(if b.scanning {
                        "正在查找附近设备，请让设备进入配对模式"
                    } else {
                        "未能扫描，请点击刷新重试"
                    });
                }
                for (index, d) in b.devices.iter().skip(p.offset).take(5).enumerate() {
                    let link = LinkBluetooth(d.id, index);
                    let pair = Pair(d.id, index, d.nearby);
                    let y = pair.bounds().1;
                    if !d.nearby && (hot(link) || hot(pair)) {
                        let item = if hot(link) { link } else { pair };
                        self.fill(item.bounds().inset(1.), 9., c.hover);
                    }
                    let moving = draw_link(d.id, y);
                    if !moving {
                        let ink = if p.blocked.contains(d.address) {
                            c.warning
                        } else if d.connected {
                            c.accent
                        } else {
                            c.secondary
                        };
                        self.dot(43., y + 26., 16., blend(c.card, ink, 0.13));
                        self.label(Rect(26., y, 34., 52.), "\u{e702}", &self.icon, ink);
                    }
                    self.label(
                        Rect(
                            65.,
                            y + 4.,
                            if d.can_connect || d.nearby {
                                170.
                            } else {
                                222.
                            },
                            22.,
                        ),
                        &d.name,
                        &self.body,
                        c.text,
                    );
                    let blocked = p.blocked.contains(d.address);
                    let mut detail = if blocked {
                        if p.blocked.active(d.address) {
                            "已拉黑"
                        } else {
                            "拦截未启用"
                        }
                    } else if moving {
                        p.notice.unwrap_or_default()
                    } else if d.nearby {
                        "附近设备"
                    } else if d.connected {
                        "已连接"
                    } else {
                        "已配对"
                    }
                    .to_string();
                    if let Some(n) = d.battery {
                        detail.push_str(&format!("  ·  {n}%"));
                    }
                    self.label(
                        Rect(65., y + 27., 172., 20.),
                        &detail,
                        &self.subtitle,
                        c.secondary,
                    );
                    if d.nearby {
                        if !blocked {
                            action_button(241., y, 50., "配对", c.accent, hot(pair));
                        }
                        let block = d.address.map(|mac| BlockDevice(mac, index, blocked));
                        action_button(
                            298.,
                            y,
                            50.,
                            if blocked { "解除" } else { "拉黑" },
                            if block.is_none() {
                                c.disabled
                            } else if blocked {
                                c.accent
                            } else {
                                c.warning
                            },
                            block.is_some_and(hot),
                        );
                        continue;
                    }
                    if d.can_connect && !moving {
                        action_button(
                            241.,
                            y,
                            50.,
                            if d.connected { "断开" } else { "连接" },
                            c.accent,
                            hot(link),
                        );
                    }
                    action_button(
                        298.,
                        y,
                        50.,
                        "移除",
                        if hot(pair) { c.warning } else { c.secondary },
                        hot(pair),
                    );
                }
            }
            Page::Wifi => {
                let Some(w) = &p.state.wifi else {
                    status("无线网络");
                    empty(if p.state.wifi_ready {
                        "未检测到可用的无线网卡"
                    } else {
                        "正在读取无线网络…"
                    });
                    return;
                };
                status(if w.enabled {
                    "WLAN 已开启"
                } else if w.denied {
                    "无线网络"
                } else {
                    "WLAN 已关闭"
                });
                toggle(w.enabled, w.can_toggle);
                if w.denied {
                    empty("Windows 未授权访问网络列表，请检查位置权限");
                    return;
                }
                if !w.enabled {
                    empty("开启 WLAN 后可查看无线网络");
                    return;
                }
                if hot(Scan) {
                    self.fill(Scan.bounds(), 9., c.hover);
                }
                self.label(Scan.bounds(), "\u{e72c}", &self.icon, c.text);
                if w.networks.is_empty() {
                    empty("未找到网络，可点击刷新重新扫描");
                }
                for (index, n) in w.networks.iter().skip(p.offset).take(5).enumerate() {
                    let action = if n.connected {
                        "断开"
                    } else if n.saved {
                        "连接"
                    } else {
                        ""
                    };
                    let moving = animation.is_some_and(|(id, _)| id == n.id);
                    let kind = if moving {
                        p.notice.unwrap_or_default()
                    } else if n.connected {
                        "已连接"
                    } else if n.saved {
                        "已保存"
                    } else if n.secure {
                        "安全 · 首次连接请点齿轮"
                    } else {
                        "开放 · 首次连接请点齿轮"
                    };
                    row(
                        LinkWifi(n.id, index),
                        "\u{e701}",
                        &n.name,
                        &format!("{}%  ·  {kind}", n.signal),
                        if moving { "" } else { action },
                        n.connected,
                    );
                }
            }
            _ => {}
        }
    }

    fn mixer(&self, p: &Panel) {
        let c = p.theme.palette();
        let hot = |i| p.hover == Some(i) || p.pressed == Some(i);
        self.surface(MIXER_CARD, c);
        self.surface(APPS_CARD, c);
        for i in [Outputs, MasterMute] {
            if hot(i) {
                self.fill(i.bounds(), 8., c.hover);
            }
        }
        let mix = p.state.mix.as_ref();
        let master = p.state.audio.as_ref();
        let output = mix
            .and_then(|m| m.devices.iter().find(|d| d.current))
            .map(|d| d.name.as_str())
            .or_else(|| master.map(|s| s.name.as_str()))
            .unwrap_or("选择输出设备");
        let Rect(x, y, width, height) = Outputs.bounds();
        self.label(
            Rect(x + 23., y, width - 46., height),
            output,
            &self.center_title,
            c.text,
        );
        self.label(
            Rect(x + width - 23., y, 20., height),
            "\u{e70d}",
            &self.small,
            c.secondary,
        );
        let slider = |item: Item, raw: u32, progress: f32| {
            let app = matches!(item, AppVolume(..));
            let level = if app {
                p.curve.position(raw)
            } else {
                raw as u8
            };
            let right = crate::panel::MIX_RIGHT;
            let y = p.bounds(item).center_y();
            let x = MIX_LEFT + (right - MIX_LEFT) * level as f32 / 100.;
            let color = if progress > 0. { c.disabled } else { c.accent };
            self.fill(
                Rect(MIX_LEFT - 3., y - 3., right - MIX_LEFT + 6., 6.),
                3.,
                c.track,
            );
            self.fill(
                Rect(MIX_LEFT - 3., y - 3., x - MIX_LEFT + 3., 6.),
                3.,
                color,
            );
            // A traveling packet of equalizer bars crosses the whole rail, even at zero volume.
            if progress > 0. && progress < 1. {
                let phase = 1. - progress;
                let energy = (std::f32::consts::PI * phase).sin().sqrt();
                let front = phase * 1.32 - 0.16;
                for i in 0..=45 {
                    let u = i as f32 / 45.;
                    let cx = MIX_LEFT + (right - MIX_LEFT) * u;
                    let d = u - front;
                    let wave = (-14. * d * d).exp() * energy;
                    let rhythm = (u * 51. - phase * 17.).sin().abs() * 0.65
                        + (u * 93. + phase * 6.).cos().abs() * 0.35;
                    let height = 3. + wave * (4. + 9. * rhythm);
                    let base = if cx <= x {
                        blend(c.disabled, c.accent, (0.5 - d * 9.).clamp(0., 1.))
                    } else {
                        c.track
                    };
                    let ink = blend(base, c.accent, wave.sqrt());
                    let width = 5.9 - 2.6 * wave;
                    self.fill(
                        Rect(cx - width / 2., y - height, width, height * 2.),
                        width / 2.,
                        ink,
                    );
                    if i % 3 == 1 && wave > 0.24 {
                        let sign = if i % 2 == 0 { 1. } else { -1. };
                        self.dot(
                            cx + sign * wave * 3.,
                            y + sign * (height + 4. * wave),
                            1.65 * wave,
                            ink,
                        );
                    }
                }
            }
            self.thumb(x, y, color, hot(item), c);
            self.label(
                Rect(right + 8., y - 14., 348. - right - 8., 28.),
                &level.to_string(),
                &self.value,
                blend(c.text, c.disabled, progress),
            );
        };
        if let Some(audio) = master {
            self.label(
                MasterMute.bounds(),
                if audio.muted { "\u{e74f}" } else { "\u{e767}" },
                &self.icon,
                c.text,
            );
            slider(
                MasterVolume,
                audio.position(p.curve) as u32,
                audio.muted as u8 as f32,
            );
        } else {
            self.label(
                MasterVolume.bounds(),
                "主音量不可用",
                &self.center,
                c.secondary,
            );
        }
        if mix.is_none_or(|m| m.sessions.is_empty()) {
            let msg = if !p.state.mixer_ready {
                "正在读取应用音量…"
            } else if mix.is_none() {
                "无法读取音频会话"
            } else {
                "此设备暂无音频会话"
            };
            self.label(APPS_CARD, msg, &self.center, c.secondary);
        }
        if let Some(m) = mix {
            let view = crate::panel::APP_VIEW;
            let max = p.max_scroll();
            if max > 0. {
                let h = (view.3 * view.3 / (view.3 + max)).max(22.);
                self.fill(
                    Rect(355., view.1 + (view.3 - h) * p.scroll / max, 3., h),
                    1.5,
                    c.disabled,
                );
            }
            unsafe {
                self.target
                    .PushAxisAlignedClip(&view.native(), D2D1_ANTIALIAS_MODE_ALIASED);
            }
            for (row, s) in m.sessions.iter().enumerate() {
                let item = AppMute(s.id, row);
                let r = p.bounds(item);
                if r.1 + r.3 < view.1 || r.1 >= view.1 + view.3 {
                    continue;
                }
                if hot(item) {
                    self.fill(p.bounds(item), 8., c.hover);
                }
                let progress = p.mute_progress(s.id, s.muted);
                if progress > 0. && progress < 1. {
                    // Concentric pulses collapse into the badge on mute, burst out on restore.
                    let pulse = (progress * std::f32::consts::PI).sin();
                    let cy = r.center_y();
                    let bg = if hot(item) { c.hover } else { c.card };
                    for n in 0..2 {
                        let t = ((1. - progress) * 1.5 - n as f32 * 0.5).clamp(0., 1.);
                        let radius = 13. + 11. * t;
                        let ink = blend(bg, c.accent, (t * std::f32::consts::PI).sin() * 0.88);
                        if t > 0. && t < 1. {
                            self.outline(
                                Rect(43. - radius, cy - radius, radius * 2., radius * 2.),
                                radius,
                                ink,
                            );
                        }
                    }
                    for n in 0..12 {
                        let theta = n as f32 * std::f32::consts::TAU / 12. + progress * 1.45;
                        let rad = 16. + pulse * (5. + (n % 3) as f32 * 2.);
                        self.dot(
                            43. + theta.cos() * rad,
                            cy + theta.sin() * rad,
                            pulse * (1. + (n % 3) as f32 * 0.5),
                            c.accent,
                        );
                    }
                }
                if s.system || !p.state.icons.has(&s.path) {
                    self.label(
                        r,
                        if s.system { "\u{e7f4}" } else { "\u{e8d6}" },
                        &self.icon,
                        c.text,
                    );
                }
                if progress > 0. {
                    let y = r.center_y() + 16.;
                    let pop = ((progress - 0.45) / 0.55).clamp(0., 1.);
                    let radius = 8.5 * (pop + 0.53 * (pop * std::f32::consts::PI).sin());
                    self.dot(58., y, radius, c.accent);
                    if progress > 0.65 {
                        self.label(
                            Rect(49., y - 9., 18., 18.),
                            "\u{e74f}",
                            &self.small,
                            blend(c.accent, c.on_accent, ((progress - 0.55) / 0.35).min(1.)),
                        );
                    }
                }
                self.label(
                    Rect(70., p.bounds(item).1, 268., 22.),
                    &s.name,
                    &self.body,
                    blend(c.text, c.secondary, progress),
                );
                slider(AppVolume(s.id, row), s.level, progress);
            }
            unsafe {
                self.target.PopAxisAlignedClip();
            }
        }
    }
}

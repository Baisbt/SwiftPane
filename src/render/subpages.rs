use super::*;
use crate::panel::{APPS_CARD, DEVICES_CARD, Item, MIX_LEFT, MIXER_CARD, RADIO_CARD};

fn blend(a: u32, b: u32, t: f32) -> u32 {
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
        if p.page == Page::Preferences {
            for rect in [Rect(18., 66., 346., 104.), Rect(18., 180., 346., 208.)] {
                self.fill(rect, 13., c.card);
            }
            let dark = p.theme == crate::theme::Theme::Dark;
            for (index, (glyph, title, detail, on)) in [
                (
                    "\u{e790}",
                    "深色主题",
                    if dark { "黑白灰" } else { "蓝白浅色" },
                    dark,
                ),
                (
                    "\u{e767}",
                    "托盘左键打开合成器",
                    "中键始终打开音量合成器",
                    p.mixer_default,
                ),
                (
                    "\u{e7f4}",
                    "接管任务栏快捷设置",
                    "点击网络、音量或电池打开 SwiftPane",
                    p.takeover[0],
                ),
                (
                    "\u{e765}",
                    "接管 Win + A",
                    "使用系统快捷键打开 SwiftPane",
                    p.takeover[1],
                ),
                (
                    "\u{e767}",
                    "接管 Win + Alt + V",
                    "打开或收起音量合成器",
                    p.takeover[2],
                ),
                (
                    "\u{e7e8}",
                    "开机自启",
                    if p.startup.is_some() {
                        "登录 Windows 后在托盘运行"
                    } else {
                        "启动项不可用或与其他路径冲突"
                    },
                    p.startup.unwrap_or(false),
                ),
            ]
            .into_iter()
            .enumerate()
            {
                let i = OptionRow(index as u8);
                let r = i.bounds();
                let y = r.center_y();
                if index != 0 && index != 2 {
                    self.fill(Rect(64., r.1, 282., 1.), 0., c.divider);
                }
                if hot(i) {
                    self.fill(r.inset(2.), 10., c.hover);
                }
                self.label(Rect(26., r.1, 34., r.3), glyph, &self.icon, c.accent);
                self.label(Rect(66., y - 23., 230., 24.), title, &self.body, c.text);
                self.label(
                    Rect(66., y + 1., 232., 21.),
                    detail,
                    &self.subtitle,
                    c.secondary,
                );
                self.fill(
                    Rect(306., y - 11., 40., 22.),
                    11.,
                    if on { c.accent } else { c.track },
                );
                self.dot(
                    if on { 335. } else { 317. },
                    y,
                    8.,
                    if on { c.on_accent } else { c.secondary },
                );
            }
            self.fill(
                CurveMode.bounds(),
                10.,
                if hot(CurveMode) { c.hover } else { c.card },
            );
            self.label(
                CurveMode.bounds(),
                &format!("音量曲线 · {}  ↻", p.curve.name()),
                &self.center,
                c.accent,
            );
            if hot(SystemLink) {
                self.fill(SystemLink.bounds(), 9., c.hover);
            }
            let link = match p.origin {
                Page::Bluetooth => "Windows 蓝牙设置",
                Page::Wifi => "Windows WLAN 设置",
                Page::Mixer | Page::Outputs => "Windows 声音设置",
                _ => "Windows 设置",
            };
            self.label(Rect(198., 396., 140., 36.), link, &self.center, c.secondary);
            self.label(
                Rect(334., 396., 30., 36.),
                "\u{e8a7}",
                &self.icon,
                c.secondary,
            );
            return;
        }
        self.header_actions(p);

        if p.page == Page::Mixer {
            self.mixer(p);
            return;
        }
        self.fill(RADIO_CARD, 13., c.card);
        self.fill(DEVICES_CARD, 13., c.card);
        let empty = |s: &str| self.label(DEVICES_CARD, s, &self.center, c.secondary);
        let status = |message: &str| {
            self.label(
                Rect(34., RADIO_CARD.1, 210., RADIO_CARD.3),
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
        let row = |i: Item, icon: &str, name: &str, detail: &str, action: &str, active: bool| {
            let r = i.bounds();
            let y = r.1;
            if hot(i) {
                self.fill(r, 9., c.hover);
            }
            let fg = if active { c.accent } else { c.secondary };
            self.label(Rect(26., y, 34., r.3), icon, &self.icon, fg);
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
            if !action.is_empty() {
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
                        "蓝牙已开启   ·   扫描中…"
                    } else {
                        "蓝牙已开启   ·   扫描暂停"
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
                    for i in [link, pair] {
                        if hot(i) {
                            self.fill(i.bounds(), 9., c.hover);
                        }
                    }
                    self.label(Rect(26., y, 34., 52.), "\u{e702}", &self.icon, c.accent);
                    self.label(
                        Rect(65., y + 4., if d.can_connect { 170. } else { 222. }, 22.),
                        &d.name,
                        &self.body,
                        c.text,
                    );
                    let mut detail = if d.nearby {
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
                        Rect(65., y + 27., 190., 20.),
                        &detail,
                        &self.subtitle,
                        c.secondary,
                    );
                    if d.can_connect {
                        self.label(
                            Rect(240., y, 52., 52.),
                            if d.connected { "断开" } else { "连接" },
                            &self.center,
                            c.accent,
                        );
                    }
                    self.label(
                        pair.bounds(),
                        if d.nearby { "配对" } else { "移除" },
                        &self.center,
                        if d.nearby { c.accent } else { c.secondary },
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
                    let kind = if n.connected {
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
                        action,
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
        self.fill(MIXER_CARD, 13., c.card);
        self.fill(APPS_CARD, 13., c.card);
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
            let width = if hot(item) { 13. } else { 11. };
            let knob = Rect(x - width / 2., y - 8., width, 16.);
            self.fill(knob, 3., c.card);
            self.outline(knob, 3., if hot(item) { c.accent } else { c.secondary });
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

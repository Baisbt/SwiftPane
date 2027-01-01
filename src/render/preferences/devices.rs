use super::*;
use crate::theme::Palette;

const CURVES: [(Curve, Rect); 3] = [
    (Curve::System, Rect(545., 165., 85., 34.)),
    (Curve::Perceptual, Rect(634., 165., 85., 34.)),
    (Curve::Log, Rect(723., 165., 85., 34.)),
];
const RELOAD: Rect = Rect(694., 375., 118., 40.);
const BUTTONS: [(Item, Rect, &str); 6] = [
    (ProfilePrev, Rect(594., 553., 34., 40.), "\u{e76b}"),
    (ProfileNext, Rect(682., 553., 34., 40.), "\u{e76c}"),
    (ProfileEdit, Rect(728., 555., 84., 36.), "编辑方案"),
    (ProfileNew, Rect(132., 625., 144., 36.), "创建当前型号模板"),
    (ProfileFolder, Rect(288., 625., 116., 36.), "打开方案目录"),
    (ProfileGuide, Rect(684., 625., 128., 36.), "AI 适配指南 ↗"),
];

pub(super) fn layout(items: &mut Vec<(Action, Rect)>) {
    items.extend(CURVES.map(|(mode, rect)| (VolumeMode(mode), rect)));
    items.push((Control(ProfileReload), RELOAD));
    items.push((LEVEL, RAIL.inset(-12.)));
    items.extend(BUTTONS.map(|(item, rect, _)| (Control(item), rect)));
}

impl Canvas {
    fn gain_chart(&self, curve: Curve, palette: &Palette) {
        let point = |percent: u8, mode: Curve| Vector2 {
            X: 136. + 2.1 * f32::from(percent),
            Y: 310. - 75. * mode.gain(percent) as f32 / 1_000_000.,
        };
        for grid in [
            Rect(136., 235., 1., 75.),
            Rect(241., 235., 1., 75.),
            Rect(136., 272., 210., 1.),
            Rect(136., 310., 210., 1.),
        ] {
            self.fill(grid, 0., palette.track);
        }
        unsafe {
            if curve != Curve::System {
                self.brush.SetColor(&color(palette.disabled));
                for step in (0..100).step_by(5) {
                    self.target.DrawLine(
                        point(step, Curve::System),
                        point(step + 2, Curve::System),
                        &self.brush,
                        1.,
                        None,
                    );
                }
            }
            self.brush.SetColor(&color(palette.accent));
            let mut start = point(0, curve);
            for step in (4..=100).step_by(4) {
                let end = point(step, curve);
                self.target.DrawLine(start, end, &self.brush, 3., None);
                start = end;
            }
        }
        let middle = point(50, curve);
        self.dot(middle.X, middle.Y, 5., palette.accent);
        self.dot(middle.X, middle.Y, 4., 0xFFFFFF);
    }

    pub(super) fn devices_page(&self, panel: &Panel, view: &View, palette: &Palette) {
        let hot = |action| view.hover == Some(action) || view.down == Some(action);
        let dark = panel.theme == Theme::Dark;
        let detail = |top, width, name: &str, note: &str| {
            self.label(
                Rect(132., top, width, 24.),
                name,
                &self.setting_body,
                palette.text,
            );
            self.label(
                Rect(132., top + 24., width, 22.),
                note,
                &self.setting_small,
                palette.secondary,
            );
        };
        for (top, name) in [
            (123., "音量调节"),
            (337., "当前显示器"),
            (514., "本地适配方案"),
        ] {
            self.label(Rect(132., top, 310., 26.), name, &self.body, palette.accent);
        }
        for top in [214., 427., 491., 605.] {
            self.fill(Rect(132., top, 680., 1.), 0., palette.divider);
        }
        detail(159., 390., "音量曲线", "适用于主音量与应用音量");
        self.fill(
            Rect(541., 161., 271., 42.),
            10.,
            if dark { 0x111419 } else { 0xEBEFF5 },
        );
        for (mode, rect) in CURVES {
            let selected = panel.curve == mode;
            if selected {
                self.fill(rect, 7., if dark { 0x323E50 } else { 0xFFFFFF });
            } else if hot(VolumeMode(mode)) {
                self.fill(rect, 7., palette.hover);
            }
            self.label(
                rect,
                mode.name(),
                &self.center_title,
                if selected {
                    palette.accent
                } else {
                    palette.secondary
                },
            );
        }
        self.gain_chart(panel.curve, palette);
        self.label(
            Rect(384., 249., 415., 24.),
            panel.curve.name(),
            &self.setting_body,
            palette.text,
        );
        self.label(
            Rect(384., 274., 428., 22.),
            match panel.curve {
                Curve::System => "遵循 Windows 默认调节方式，切换曲线会保留当前音量。",
                Curve::Perceptual => "低音量时调节更细，切换曲线会保留当前音量。",
                Curve::Log => "按分贝等步长调节，切换曲线会保留当前音量。",
            },
            &self.setting_small,
            palette.secondary,
        );
        let model = panel
            .display_instance
            .as_deref()
            .and_then(crate::profiles::model);
        let brightness = panel.brightness();
        let info = panel.state.screen_info.filter(|_| brightness.is_some());
        let reading = info.map_or_else(
            || "无读数".to_owned(),
            |(mode, level)| format!("{}　·　硬件亮度 {level}%", mode.label()),
        );
        detail(371., 540., model.unwrap_or("未知显示器"), &reading);
        if hot(Control(ProfileReload)) {
            self.fill(RELOAD, 8., palette.hover);
        }
        self.label(
            Rect(702., 375., 28., 40.),
            "\u{e72c}",
            &self.small,
            palette.accent,
        );
        self.label(
            Rect(736., 375., 76., 40.),
            "重新检测",
            &self.body,
            palette.accent,
        );
        self.label(
            Rect(132., 439., 250., 40.),
            "屏幕亮度",
            &self.setting_body,
            palette.text,
        );
        self.fill(RAIL, 2., palette.track);
        let value = Rect(754., 439., 58., 40.);
        if let Some(level) = brightness {
            let width = RAIL.2 * f32::from(level) / 100.;
            self.fill(Rect(RAIL.0, RAIL.1, width, RAIL.3), 2., palette.accent);
            let radius = if hot(LEVEL) { 8. } else { 7. };
            self.dot(
                RAIL.0 + width,
                RAIL.center_y(),
                radius,
                if dark { 0xE1EFFF } else { palette.accent },
            );
            if !dark {
                self.dot(RAIL.0 + width, RAIL.center_y(), radius - 2., 0xFFFFFF);
            }
            self.label(value, &format!("{level}%"), &self.value, palette.text);
        } else {
            self.label(value, "不可用", &self.small_right, palette.disabled);
        }
        let library = &panel.library;
        if let Some((id, entry)) = library.entries.get(library.index) {
            let (name, description) = match entry {
                Ok(profile) => (
                    profile.name.as_str(),
                    format!(
                        "{id}　·　{}　·　{}–{}%　·　{}",
                        profile.mode.label(),
                        profile.min,
                        profile.max,
                        if model == Some(id) {
                            "当前型号"
                        } else {
                            "与当前型号不匹配"
                        }
                    ),
                ),
                Err(error) => (id.as_str(), format!("配置错误 · {error}")),
            };
            detail(550., 450., name, &description);
        } else {
            detail(550., 450., "暂无方案", "创建当前型号模板后即可编辑。");
        }
        let count = library.entries.len();
        self.label(
            Rect(626., 553., 58., 40.),
            &format!("{} / {count}", (library.index + 1).min(count)),
            &self.center_title,
            palette.text,
        );
        for (item, rect, label) in BUTTONS {
            let action = Control(item);
            let enabled = action.enabled(panel);
            let hover = hot(action) && enabled;
            let mut ink = if enabled {
                palette.text
            } else {
                palette.disabled
            };
            let format = match item {
                ProfileNew if enabled => {
                    self.fill(
                        rect,
                        8.,
                        if hover {
                            palette.accent_hover
                        } else {
                            palette.accent
                        },
                    );
                    ink = palette.on_accent;
                    &self.center_title
                }
                ProfilePrev | ProfileNext | ProfileGuide => {
                    if hover {
                        self.fill(rect, 8., palette.hover);
                    }
                    if item == ProfileGuide {
                        ink = palette.accent;
                        &self.center_title
                    } else {
                        &self.small
                    }
                }
                _ => {
                    self.fill(rect, 7., if hover { palette.hover } else { palette.card });
                    self.outline(rect.inset(0.5), 7., palette.edge);
                    &self.center_title
                }
            };
            self.label(rect, label, format, ink);
        }
    }
}

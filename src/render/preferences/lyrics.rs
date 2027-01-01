use super::*;
use crate::lyrics::FrameRate;

fn rates() -> impl Iterator<Item = (FrameRate, Rect)> {
    FrameRate::ALL
        .into_iter()
        .enumerate()
        .map(|(index, rate)| (rate, Rect(468. + 86. * index as f32, 688., 84., 32.)))
}
use crate::theme::Palette;

const TOGGLE: Rect = Rect(568., 63., 110., 37.);
const PREVIEW: Rect = Rect(697., 63., 115., 37.);
const SKY: Rect = Rect(132., 121., 680., 146.);
const SLIDERS: [(Parameter, &str, f32); 5] = [
    (Parameter::Size, "歌词大小", 372.),
    (Parameter::Opacity, "不透明度", 429.),
    (Parameter::Shake, "抖动频率", 543.),
    (Parameter::Linger, "唱完后停留", 600.),
    (Parameter::Timing, "歌词出现时机", 657.),
];
const _: () = assert!(Parameter::ALL.len() == SLIDERS.len());

fn slider_rect(center: f32) -> Rect {
    Rect(LYRIC_START - 12., center - 22., LYRIC_WIDTH + 24., 44.)
}

fn swatch(index: usize) -> Rect {
    Rect(604. + 103. * index as f32, 467., 103., 38.)
}

pub fn effect_rect(row: usize) -> Rect {
    if row == 3 {
        Rect(480., 467., 121., 38.)
    } else {
        let width = (SKY.2 - 28.) / 3.;
        Rect(SKY.0 + (width + 14.) * row as f32, 281., width, 46.)
    }
}

pub fn dropdown_panel(row: usize) -> Rect {
    let rect = effect_rect(row);
    Rect(
        rect.0,
        rect.1 + rect.3 + 4.,
        rect.2,
        Effect::ROWS[row].len() as f32 * 38. + 8.,
    )
}

pub fn dropdown_option(row: usize, column: usize) -> Rect {
    let rect = dropdown_panel(row);
    Rect(
        rect.0 + 4.,
        rect.1 + 4. + 38. * column as f32,
        rect.2 - 8.,
        37.,
    )
}

pub(super) fn layout(items: &mut Vec<(Action, Rect)>) {
    items.extend([(ToggleLyrics, TOGGLE), (PreviewLyrics, PREVIEW)]);
    for row in 0..3 {
        items.push((LyricEffect(row), effect_rect(row)));
    }
    for (param, _, center) in SLIDERS {
        if param == Parameter::Shake {
            items.push((LyricEffect(3), effect_rect(3)));
            for index in 0..2 {
                items.push((LyricColor(index), swatch(index)));
            }
        }
        items.push((LyricSlider(param), slider_rect(center)));
    }
    items.extend(rates().map(|(rate, rect)| (LyricRate(rate), rect)));
}

fn value_label(param: Parameter, prefs: &crate::lyrics::Preferences) -> String {
    let value = param.value(prefs);
    match param {
        Parameter::Size => format!("{value} px"),
        Parameter::Opacity => format!("{value}%"),
        Parameter::Linger => format!("{} 秒", f32::from(value) / 4.),
        Parameter::Timing if prefs.timing_halves == 0 => "0 秒".into(),
        Parameter::Timing => format!("{:+} 秒", f32::from(prefs.timing_halves) / 2.),
        Parameter::Shake if value == 0 => "关闭".into(),
        Parameter::Shake => format!("{:.1}×", f32::from(value) / 10.),
    }
}

impl Canvas {
    fn lyric_sky(&self, panel: &Panel) -> Result<()> {
        let point = |left: f32, top: f32| Vector2 {
            X: SKY.0 + left * SKY.2 / 700.,
            Y: SKY.1 + top,
        };
        let sky = gradient(
            &self.target,
            [0x0c1a30, 0x294c76],
            point(0., 0.),
            (0., SKY.3),
        )?;
        unsafe {
            self.target.FillRoundedRectangle(&SKY.rounded(12.), &sky);
        }
        for index in 0..125 {
            let star = point((index * 137 % 700) as f32, (index * index * 3 % 120) as f32);
            if star.Y > SKY.1 + 2. && star.X > SKY.0 + 10. && star.X < SKY.0 + SKY.2 - 10. {
                self.dot(star.X, star.Y, 0.4 + (index % 4) as f32 * 0.27, 0x8b9db4);
            }
        }
        let moon = point(588., 42.);
        self.dot(moon.X, moon.Y, 18.5, 0xcee5ff);
        let factory = unsafe { self.target.GetFactory()? };
        let ridge = |ink: u32, points: &[(f32, f32)]| -> Result<()> {
            unsafe {
                let geometry = factory.CreatePathGeometry()?;
                let sink = geometry.Open()?;
                sink.BeginFigure(point(0., 134.), D2D1_FIGURE_BEGIN_FILLED);
                for &(left, top) in points {
                    sink.AddLine(point(left, top));
                }
                for (left, top) in [
                    (700., 134.),
                    (698., 141.),
                    (693., 145.),
                    (688., 146.),
                    (12., 146.),
                    (7., 145.),
                    (2., 141.),
                ] {
                    sink.AddLine(point(left, top));
                }
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                sink.Close()?;
                self.brush.SetColor(&color(ink));
                self.target.FillGeometry(&geometry, &self.brush, None);
            }
            Ok(())
        };
        ridge(
            0x1d3959,
            &[
                (0., 73.),
                (62., 33.),
                (140., 101.),
                (198., 79.),
                (270., 134.),
                (389., 101.),
                (453., 118.),
                (560., 62.),
                (590., 80.),
                (647., 32.),
                (700., 65.),
            ],
        )?;
        ridge(
            0x10223a,
            &[
                (0., 49.),
                (105., 105.),
                (172., 94.),
                (292., 143.),
                (435., 126.),
                (509., 91.),
                (551., 103.),
                (700., 39.),
            ],
        )?;
        ridge(
            0x091728,
            &[
                (0., 92.),
                (125., 130.),
                (245., 141.),
                (485., 146.),
                (700., 81.),
            ],
        )?;
        let text = "我们追着星光，穿过夜空";
        let rect = Rect(SKY.0, SKY.1 + 32., SKY.2, 48.);
        let brush = gradient(
            &self.target,
            panel.lyrics.gradient_colors(),
            point(170., 38.),
            panel.lyrics.direction.vector(330., 34.),
        )?;
        unsafe {
            self.target.DrawText(
                &text.encode_utf16().collect::<Vec<_>>(),
                &self.lyric_sample,
                &rect.native(),
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        self.label(
            Rect(SKY.0, SKY.1 + 78., SKY.2, 24.),
            "We follow the stars across the sky",
            &self.center_title,
            0xcedff6,
        );
        Ok(())
    }

    pub(super) fn lyrics_page(&self, panel: &Panel, view: &View, colors: &Palette) {
        let prefs = &panel.lyrics;
        let hot = |action| {
            view.hover == Some(action) || view.down == Some(action) || view.focus == Some(action)
        };
        let toggle_hot = hot(ToggleLyrics);
        self.label(
            Rect(TOGGLE.0, TOGGLE.1, 70., TOGGLE.3),
            "显示歌词",
            &self.setting_body,
            if toggle_hot {
                colors.accent
            } else {
                colors.text
            },
        );
        self.setting_toggle(TOGGLE, prefs.visible, toggle_hot, colors);
        self.fill(
            PREVIEW,
            7.,
            if hot(PreviewLyrics) {
                colors.accent_hover
            } else {
                colors.accent
            },
        );
        self.label(PREVIEW, "▷　桌面预览", &self.center_title, colors.on_accent);
        let _ = self.lyric_sky(panel);
        for row in 0..Effect::ROWS.len() {
            let rect = effect_rect(row);
            let open = view.dropdown == Some(row);
            let active = hot(LyricEffect(row)) || open;
            self.fill(rect, 7., if active { colors.hover } else { colors.card });
            self.outline(
                rect.inset(0.5),
                7.,
                if active { colors.accent } else { colors.edge },
            );
            if let Some(stage) = ["弹出", "展示", "消失"].get(row) {
                self.label(
                    Rect(rect.0 + 14., rect.1, 45., rect.3),
                    stage,
                    &self.body,
                    colors.secondary,
                );
            }
            let effect = Effect::ROWS[row]
                .iter()
                .find(|effect| effect.selected(prefs))
                .unwrap();
            self.label(
                Rect(rect.0 + rect.2 - 107., rect.1, 74., rect.3),
                effect.label(),
                &self.center_title,
                colors.text,
            );
            self.label(
                Rect(rect.0 + rect.2 - 32., rect.1, 24., rect.3),
                if open { "\u{e70e}" } else { "\u{e70d}" },
                &self.small,
                colors.secondary,
            );
        }
        for center in [372., 429., 486., 543., 600., 657.] {
            self.fill(Rect(132., center + 26., 680., 1.), 0., colors.divider);
        }
        for (param, title, center) in SLIDERS {
            let active = hot(LyricSlider(param));
            let (min, max) = param.bounds();
            let width = LYRIC_WIDTH * f32::from(param.value(prefs) - min) / f32::from(max - min);
            self.label(
                Rect(132., center - 20., 290., 40.),
                title,
                &self.setting_body,
                colors.text,
            );
            self.fill(
                Rect(LYRIC_START, center - 2., LYRIC_WIDTH, 4.),
                2.,
                colors.track,
            );
            if width > 0. {
                self.fill(Rect(LYRIC_START, center - 2., width, 4.), 2., colors.accent);
            }
            let radius = if active { 9. } else { 7. };
            self.dot(LYRIC_START + width, center, radius, colors.accent);
            self.dot(
                LYRIC_START + width,
                center,
                radius - 2.,
                if panel.theme == Theme::Light {
                    0xffffff
                } else {
                    0xe1efff
                },
            );
            self.label(
                Rect(740., center - 20., 72., 40.),
                &value_label(param, prefs),
                &self.value,
                colors.text,
            );
        }
        self.label(
            Rect(132., 466., 210., 40.),
            "文字颜色",
            &self.setting_body,
            colors.text,
        );
        for index in 0..2 {
            let rect = swatch(index);
            let action = LyricColor(index);
            let enabled = action.enabled(panel);
            if enabled && hot(action) {
                self.fill(rect, 7., colors.hover);
            }
            let rgb = prefs.colors[index];
            self.dot(rect.0 + 13., 486., 9.5, colors.edge);
            self.dot(
                rect.0 + 13.,
                486.,
                8.5,
                if enabled { rgb } else { colors.disabled },
            );
            self.label(
                Rect(rect.0 + 28., rect.1, 74., rect.3),
                &format!("#{rgb:06X}"),
                &self.body,
                if enabled {
                    colors.text
                } else {
                    colors.disabled
                },
            );
        }
        self.label(
            Rect(132., 684., 290., 40.),
            "动画帧率",
            &self.setting_body,
            colors.text,
        );
        let dark = panel.theme == Theme::Dark;
        self.fill(
            Rect(464., 686., 348., 36.),
            10.,
            if dark { 0x111419 } else { 0xEBEFF5 },
        );
        for (rate, rect) in rates() {
            let selected = rate == prefs.frame_rate;
            if selected {
                self.fill(rect, 7., if dark { 0x323E50 } else { 0xFFFFFF });
            } else if hot(LyricRate(rate)) {
                self.fill(rect, 7., colors.hover);
            }
            self.label(
                rect,
                if rate == FrameRate::Vsync {
                    "垂直同步"
                } else {
                    rate.key()
                },
                &self.center_title,
                if selected {
                    colors.accent
                } else {
                    colors.secondary
                },
            );
        }
        if panel.notice.is_none() && panel.lyric_warning.is_none() {
            self.label(
                Rect(132., 727., 680., 30.),
                "向左提前，向右延迟，最多调整 2 秒。静止展示时，抖动频率不生效。",
                &self.setting_small,
                colors.secondary,
            );
        }
        if let Some(row) = view.dropdown.filter(|row| *row < Effect::ROWS.len()) {
            let panel_rect = dropdown_panel(row);
            self.fill(panel_rect, 10., colors.card);
            self.outline(panel_rect.inset(0.5), 10., colors.edge);
            for (column, effect) in Effect::ROWS[row].iter().enumerate() {
                let rect = dropdown_option(row, column);
                let selected = effect.selected(prefs);
                let highlight = hot(LyricOption(row, column))
                    || (view.hover.is_none() && view.dropdown_index == Some(column));
                if selected || highlight {
                    self.fill(
                        rect,
                        7.,
                        if highlight {
                            colors.hover
                        } else {
                            subpages::blend(colors.card, colors.accent, 0.15)
                        },
                    );
                }
                self.label(
                    Rect(rect.0 + 12., rect.1, rect.2 - 30., rect.3),
                    effect.label(),
                    &self.body,
                    if selected { colors.accent } else { colors.text },
                );
                if selected {
                    self.dot(rect.0 + rect.2 - 13., rect.center_y(), 3., colors.accent);
                }
            }
        }
    }
}

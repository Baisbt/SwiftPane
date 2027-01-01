pub(crate) mod preferences;
mod subpages;
use crate::panel::{Item::*, LEFT, MEDIA_CARD, Page, Panel, RIGHT, Rect, SLIDERS_CARD};
use windows::{
    Win32::{
        Foundation::RECT,
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::HDC,
        },
    },
    core::{PCWSTR, Result, w},
};
use windows_numerics::Vector2;

fn color(c: u32) -> D2D1_COLOR_F {
    let [_, r, g, b] = c.to_be_bytes();
    D2D1_COLOR_F {
        r: r as f32 / 255.,
        g: g as f32 / 255.,
        b: b as f32 / 255.,
        a: 1.,
    }
}

pub(crate) fn gradient(
    target: &ID2D1RenderTarget,
    colors: [u32; 2],
    start: Vector2,
    vector: (f32, f32),
) -> Result<ID2D1LinearGradientBrush> {
    let stops = [
        D2D1_GRADIENT_STOP {
            position: 0.,
            color: color(colors[0]),
        },
        D2D1_GRADIENT_STOP {
            position: 1.,
            color: color(colors[1]),
        },
    ];
    unsafe {
        let collection =
            target.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
        target.CreateLinearGradientBrush(
            &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: start,
                endPoint: Vector2 {
                    X: start.X + vector.0,
                    Y: start.Y + vector.1,
                },
            },
            None,
            &collection,
        )
    }
}

impl Rect {
    fn native(self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.0,
            top: self.1,
            right: self.0 + self.2,
            bottom: self.1 + self.3,
        }
    }
    fn rounded(self, r: f32) -> D2D1_ROUNDED_RECT {
        D2D1_ROUNDED_RECT {
            rect: self.native(),
            radiusX: r,
            radiusY: r,
        }
    }
}

pub struct Canvas {
    target: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    header: IDWriteTextFormat,
    title: IDWriteTextFormat,
    body: IDWriteTextFormat,
    subtitle: IDWriteTextFormat,
    value: IDWriteTextFormat,
    icon: IDWriteTextFormat,
    small: IDWriteTextFormat,
    center: IDWriteTextFormat,
    center_title: IDWriteTextFormat,
    small_right: IDWriteTextFormat,
    setting_heading: IDWriteTextFormat,
    setting_body: IDWriteTextFormat,
    setting_small: IDWriteTextFormat,
    setting_icon: IDWriteTextFormat,
    lyric_sample: IDWriteTextFormat,
}

impl Canvas {
    pub fn new() -> Result<Self> {
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let target = factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                ..Default::default()
            })?;
            let brush = target.CreateSolidColorBrush(&color(0xFFFFFF), None)?;
            let text: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let font = |family: PCWSTR, size, weight, align| -> Result<IDWriteTextFormat> {
                let fmt = text.CreateTextFormat(
                    family,
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("zh-CN"),
                )?;
                fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                fmt.SetTextAlignment(align)?;
                fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                let trim = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    ..Default::default()
                };
                fmt.SetTrimming(&trim, &text.CreateEllipsisTrimmingSign(&fmt)?)?;
                Ok(fmt)
            };
            let ui = w!("Microsoft YaHei UI");
            let icons = w!("Segoe Fluent Icons");
            let normal = DWRITE_FONT_WEIGHT_NORMAL;
            let bold = DWRITE_FONT_WEIGHT_SEMI_BOLD;
            let left = DWRITE_TEXT_ALIGNMENT_LEADING;
            let center = DWRITE_TEXT_ALIGNMENT_CENTER;
            Ok(Self {
                target,
                brush,
                header: font(ui, 18., bold, left)?,
                title: font(ui, 14., bold, left)?,
                body: font(ui, 14., normal, left)?,
                subtitle: font(ui, 12., normal, left)?,
                value: font(w!("Segoe UI"), 14., bold, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
                icon: font(icons, 18., normal, center)?,
                small: font(icons, 12., normal, center)?,
                center: font(ui, 12., normal, center)?,
                center_title: font(ui, 14., bold, center)?,
                small_right: font(ui, 12., normal, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
                setting_heading: font(ui, 30., DWRITE_FONT_WEIGHT_BOLD, left)?,
                setting_body: font(ui, 16., DWRITE_FONT_WEIGHT_MEDIUM, left)?,
                setting_small: font(ui, 13., normal, left)?,
                setting_icon: font(icons, 22., normal, center)?,
                lyric_sample: font(ui, 30., DWRITE_FONT_WEIGHT_BOLD, center)?,
            })
        }
    }

    fn fill(&self, r: Rect, radius: f32, c: u32) {
        unsafe {
            self.brush.SetColor(&color(c));
            self.target
                .FillRoundedRectangle(&r.rounded(radius), &self.brush);
        }
    }
    fn surface(&self, r: Rect, c: &crate::theme::Palette) {
        self.fill(r, 16., c.card);
        self.outline(r.inset(0.5), 15.5, c.edge);
    }

    fn thumb(&self, x: f32, y: f32, ink: u32, hot: bool, c: &crate::theme::Palette) {
        let size = if hot { 9. } else { 8. };
        self.dot(x, y + 1., size + 1., c.track);
        self.dot(x, y, size, 0xFFFFFF);
        self.dot(x, y, if hot { 4. } else { 5. }, ink);
    }

    fn outline(&self, r: Rect, radius: f32, c: u32) {
        unsafe {
            self.brush.SetColor(&color(c));
            self.target
                .DrawRoundedRectangle(&r.rounded(radius), &self.brush, 1., None);
        }
    }
    fn dot(&self, x: f32, y: f32, r: f32, c: u32) {
        unsafe {
            self.brush.SetColor(&color(c));
            self.target.FillEllipse(
                &D2D1_ELLIPSE {
                    point: Vector2 { X: x, Y: y },
                    radiusX: r,
                    radiusY: r,
                },
                &self.brush,
            );
        }
    }
    fn label(&self, r: Rect, s: &str, fmt: &IDWriteTextFormat, c: u32) {
        unsafe {
            self.brush.SetColor(&color(c));
            let mut local = [0u16; 128];
            let owned;
            let units = if s.len() <= local.len() {
                let mut count = 0;
                for unit in s.encode_utf16() {
                    local[count] = unit;
                    count += 1;
                }
                &local[..count]
            } else {
                owned = s.encode_utf16().collect::<Vec<_>>();
                &owned[..]
            };
            self.target.DrawText(
                units,
                fmt,
                &r.native(),
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    pub fn paint(&self, dc: HDC, rect: &RECT, scale: f32, p: &Panel) -> Result<()> {
        unsafe {
            self.target.BindDC(dc, rect)?;
            self.target.SetDpi(scale * 96., scale * 96.);
            self.target.BeginDraw();
            self.target
                .SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            self.target
                .Clear(Some(&color(p.theme.palette().background)));
        }
        if p.page == Page::Home {
            self.content(p);
        } else {
            self.subpage(p);
        }
        if let Some(i) = p.focus {
            let Rect(x, y, w, h) = p.bounds(i);
            self.outline(
                Rect(x - 1., y - 1., w + 2., h + 2.),
                9.,
                p.theme.palette().accent,
            );
        }
        unsafe {
            self.target.EndDraw(None, None)?;
        }
        if p.page == Page::Mixer {
            if let Some(m) = &p.state.mix {
                use windows::Win32::Graphics::Gdi::{IntersectClipRect, RestoreDC, SaveDC};
                let v = crate::panel::APP_VIEW;
                let px = |n: f32| (n * scale).round() as i32;
                let saved = unsafe { SaveDC(dc) };
                if saved == 0 {
                    return Ok(());
                }
                unsafe {
                    let _ = IntersectClipRect(dc, 0, px(v.1), rect.right, px(v.1 + v.3));
                }
                for (row, s) in m.sessions.iter().enumerate() {
                    let i = AppMute(s.id, row);
                    let y = p.bounds(i).center_y();
                    if y + 16. < v.1 || y - 16. > v.1 + v.3 {
                        continue;
                    }
                    if !s.system {
                        p.state.icons.draw(&s.path, dc, scale, 31.5, y - 11.5);
                    }
                }
                unsafe {
                    let _ = RestoreDC(dc, saved);
                }
            }
        }
        Ok(())
    }

    fn update_dot(&self, x: f32, y: f32, bg: u32) {
        self.dot(x, y, 5.5, bg);
        self.dot(x, y, 4., 0xF04452);
    }
    fn header_actions(&self, p: &Panel) {
        let palette = p.theme.palette();
        if p.theme == crate::theme::Theme::Dark {
            self.label(Appearance.bounds(), "\u{e706}", &self.icon, palette.text);
        } else {
            let rect = Appearance.bounds();
            let (x, y) = (rect.0 + rect.2 / 2., rect.center_y());
            self.dot(x, y, 8., palette.accent);
            self.dot(
                x + 3.5,
                y - 3.,
                7.,
                if p.hover == Some(Appearance) || p.pressed == Some(Appearance) {
                    palette.hover
                } else {
                    palette.background
                },
            );
        }
        self.label(Settings.bounds(), "\u{e713}", &self.icon, palette.text);
        if p.update.available() {
            self.update_dot(355., 24., palette.background);
        }
    }

    fn draw_art(&self, pixels: &[u8], dest: Rect, opacity: f32) -> bool {
        use crate::media::SIDE;
        if pixels.len() != (SIDE * SIDE * 4) as usize {
            return false;
        }
        unsafe {
            let Ok(bitmap) = self.target.CreateBitmap(
                D2D_SIZE_U {
                    width: SIDE,
                    height: SIDE,
                },
                Some(pixels.as_ptr().cast()),
                SIDE * 4,
                &D2D1_BITMAP_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.,
                    dpiY: 96.,
                },
            ) else {
                return false;
            };
            self.target.DrawBitmap(
                &bitmap,
                Some(&dest.native()),
                opacity,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        }
        true
    }

    fn content(&self, p: &Panel) {
        let palette = p.theme.palette();
        let hot = |i| p.hover == Some(i) || p.pressed == Some(i);
        // Two faders repeat the shape of the tray icon.
        for (x, y) in [(28., 28.), (40., 39.)] {
            self.fill(Rect(x - 1., 23., 2., 21.), 1., palette.accent);
            self.dot(x, y, 4.8, palette.background);
            self.dot(x, y, 3.3, palette.accent);
        }
        self.label(
            Rect(56., 14., 140., 38.),
            "快捷设置",
            &self.header,
            palette.text,
        );
        for i in [Settings, Appearance, Power] {
            if hot(i) {
                self.fill(i.bounds(), 9., palette.hover);
            }
        }
        if let Some(msg) = p.notice {
            self.label(
                Rect(153., 14., 130., 38.),
                msg,
                &self.subtitle,
                palette.warning,
            );
        } else if let Some((Some(n), _)) = p.state.power {
            let c = if n <= 20 {
                palette.warning
            } else {
                palette.accent
            };
            self.outline(Rect(208., 28., 20., 11.), 2.5, c);
            self.fill(Rect(229.5, 31., 2., 5.), 1., c);
            self.fill(Rect(210., 30., 16. * n as f32 / 100., 7.), 1., c);
            self.label(
                Rect(233., 14., 39., 38.),
                &format!("{n}%"),
                &self.value,
                palette.text,
            );
        } else {
            self.label(
                Rect(212., 14., 68., 38.),
                "电源设置",
                &self.body,
                palette.secondary,
            );
        }
        self.header_actions(p);

        self.surface(MEDIA_CARD, palette);
        for button in [Previous, Next] {
            if hot(button) {
                self.dot(
                    button.bounds().0 + 18.,
                    MEDIA_CARD.center_y(),
                    16.,
                    palette.hover,
                );
            }
        }
        if hot(OpenTrack) && p.enabled(OpenTrack) {
            self.fill(OpenTrack.bounds().inset(2.), 13., palette.hover);
        }
        let media_y = MEDIA_CARD.center_y();

        let track = p.state.track.as_ref();
        let dest = Rect(32., media_y - 26., 52., 52.);
        let alpha = if let Some((start, previous)) = &p.art_transition {
            let t = (start.elapsed().as_secs_f32() / 0.2).min(1.);
            if let Some(previous) = previous {
                self.draw_art(previous, dest, 1. - t);
            }
            t
        } else {
            1.
        };
        if !track
            .and_then(|t| t.art.as_ref())
            .is_some_and(|art| self.draw_art(art, dest, alpha))
        {
            self.fill(dest, 13., palette.artwork);
            for (i, h) in [7., 15., 23., 13., 29., 18., 9.].into_iter().enumerate() {
                self.fill(
                    Rect(41.5 + i as f32 * 5., media_y - h / 2., 3., h),
                    1.5,
                    palette.accent,
                );
            }
        }
        let title = track.map_or("暂无播放", |t| t.title.as_str());
        let artist = track.map_or("媒体控制", |t| {
            if t.artist.is_empty() {
                if t.playing {
                    "正在播放"
                } else {
                    "已暂停"
                }
            } else {
                t.artist.as_str()
            }
        });
        self.label(
            Rect(96., media_y - 26., 136., 25.),
            title,
            &self.title,
            palette.text,
        );
        self.label(
            Rect(96., media_y + 2., 136., 23.),
            artist,
            &self.subtitle,
            palette.secondary,
        );
        let controls = if track.is_some() {
            palette.text
        } else {
            palette.disabled
        };
        self.label(Previous.bounds(), "\u{e892}", &self.icon, controls);
        self.label(Next.bounds(), "\u{e893}", &self.icon, controls);
        self.fill(
            if p.pressed == Some(Play) {
                Play.bounds().inset(2.)
            } else {
                Play.bounds()
            },
            21.,
            if hot(Play) {
                palette.accent_hover
            } else if track.is_some() {
                palette.accent
            } else {
                palette.track
            },
        );
        self.label(
            Play.bounds(),
            if track.is_some_and(|t| t.playing) {
                "\u{e769}"
            } else {
                "\u{e768}"
            },
            &self.icon,
            if track.is_some() {
                palette.on_accent
            } else {
                palette.secondary
            },
        );

        for (item, icon, text) in [
            (Wifi, "\u{e701}", "WLAN"),
            (Bluetooth, "\u{e702}", "蓝牙"),
            (Sound, "\u{e767}", "声音"),
        ] {
            let r = item.bounds();
            let ink = if hot(item) {
                palette.accent
            } else {
                palette.text
            };
            self.fill(
                r,
                15.,
                if hot(item) {
                    palette.hover
                } else {
                    palette.card
                },
            );
            self.outline(
                r.inset(0.5),
                14.5,
                if p.pressed == Some(item) {
                    palette.accent
                } else {
                    palette.edge
                },
            );
            self.label(Rect(r.0 + 8., r.1, 32., r.3), icon, &self.icon, ink);
            self.label(
                Rect(r.0 + 42., r.1, 50., r.3),
                text,
                &self.body,
                palette.text,
            );
            self.label(
                Rect(r.0 + 89., r.1, 14., r.3),
                "\u{e76c}",
                &self.small,
                palette.secondary,
            );
        }
        self.surface(SLIDERS_CARD, palette);
        for item in [Mute, Display] {
            if hot(item) {
                self.fill(item.bounds(), 10., palette.hover);
            }
        }
        self.fill(
            Rect(36., SLIDERS_CARD.center_y(), 310., 1.),
            0.,
            palette.divider,
        );
        let audio = p.state.audio.as_ref();
        let muted = audio.is_some_and(|s| s.muted);
        let name = audio.map_or("无音频输出", |s| {
            if s.muted { "已静音" } else { &s.name }
        });
        self.label(
            Mute.bounds(),
            if muted { "\u{e74f}" } else { "\u{e767}" },
            &self.icon,
            if audio.is_some() {
                palette.accent
            } else {
                palette.disabled
            },
        );
        if hot(OpenMixer) {
            self.fill(OpenMixer.bounds(), 8., palette.hover);
        }
        self.label(
            Rect(65., OpenMixer.bounds().1, 196., 34.),
            name,
            &self.body,
            palette.text,
        );
        self.label(
            Rect(326., OpenMixer.bounds().1, 22., 34.),
            "\u{e76c}",
            &self.small,
            palette.secondary,
        );
        let brightness = p.brightness();
        let color = if brightness.is_some() {
            palette.accent
        } else {
            palette.disabled
        };
        self.label(Display.bounds(), "\u{e706}", &self.icon, color);
        self.label(
            Rect(65., Display.bounds().1, 200., 34.),
            "屏幕亮度",
            &self.body,
            if brightness.is_some() {
                palette.text
            } else {
                color
            },
        );
        for (item, level) in [
            (Volume, audio.map(|s| s.position(p.curve))),
            (Brightness, brightness),
        ] {
            let y = item.bounds().center_y();
            let label_y = if item == Volume {
                OpenMixer.bounds().1
            } else {
                Display.bounds().1
            };
            self.fill(
                Rect(LEFT - 3., y - 3., RIGHT - LEFT + 6., 6.),
                3.,
                palette.track,
            );
            if let Some(n) = level {
                let c = if item == Volume && muted {
                    palette.secondary
                } else {
                    palette.accent
                };
                self.label(
                    Rect(if item == Volume { 265. } else { 286. }, label_y, 58., 34.),
                    &format!("{n}%"),
                    &self.value,
                    c,
                );
                let x = LEFT + (RIGHT - LEFT) * n as f32 / 100.;
                self.fill(Rect(LEFT - 3., y - 3., x - LEFT + 4., 6.), 3., c);
                self.thumb(x, y, c, hot(item), palette);
            } else {
                if item == Brightness {
                    self.dot(LEFT, y, 7., palette.disabled);
                }
                self.label(
                    Rect(if item == Volume { 280. } else { 306. }, label_y, 46., 34.),
                    "不可用",
                    &self.subtitle,
                    palette.secondary,
                );
            }
        }
    }
}

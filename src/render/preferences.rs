use super::*;
use crate::{
    integration::Startup,
    lyrics::{Direction, Entrance, Parameter},
    panel::{Curve, Item},
    theme::Theme,
};

pub const W: i32 = 744;
pub const H: i32 = 580;
pub const LYRICS: usize = 4;
pub const ABOUT: usize = 5;
const SECTIONS: [(&str, &str); 6] = [
    ("\u{e790}", "常规"),
    ("\u{e765}", "快捷入口"),
    ("\u{e767}", "音量"),
    ("\u{e7f4}", "显示器适配"),
    ("\u{e8d6}", "歌词显示"),
    ("\u{e946}", "关于"),
];
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Tab(usize),
    RecordShortcut,
    ResetShortcut,
    ToggleLyrics,
    LyricEntrance(Entrance),
    LyricSlider(Parameter),
    LyricColor(usize),
    LyricDirection(Direction),
    CheckUpdate,
    AutoCheck,
    Releases,
    Repository,
    Style(Option<Theme>),
    VolumeMode(Curve),
    Control(Item),
}
use Action::*;
#[derive(Default)]
pub struct View {
    pub tab: usize,

    pub indicator: Option<f32>,
    pub hover: Option<Action>,
    pub down: Option<Action>,
    pub focus: Option<Action>,
    pub origin: Page,
    pub wheel: i32,
    pub recording: bool,
}
pub const RAIL: Rect = Rect(324., 169., 300., 6.);
pub const LEVEL: Action = Control(Brightness);
const LYRIC_START: f32 = 346.;
const LYRIC_WIDTH: f32 = 275.;
const LYRIC_ROW_TOP: f32 = 260.;
const LYRIC_ROW_STEP: f32 = 39.;
const LYRIC_ROW_HEIGHT: f32 = 34.;
pub fn lyric_value_at(param: Parameter, pointer: f32) -> i32 {
    let (min, max) = param.bounds();
    let fraction = ((pointer - LYRIC_START) / LYRIC_WIDTH).clamp(0., 1.);
    i32::from(min) + (fraction * f32::from(max - min)).round() as i32
}
pub fn level_at(x: f32) -> u8 {
    (((x - RAIL.0) / RAIL.2) * 100.).round().clamp(0., 100.) as u8
}
impl View {
    pub fn layout(&self) -> Vec<(Action, Rect)> {
        let mut v: Vec<_> = (0..SECTIONS.len())
            .map(|i| (Tab(i), Rect(14., 86. + i as f32 * 48., 162., 42.)))
            .collect();
        match self.tab {
            0 => {
                for (i, s) in [None, Some(Theme::Light), Some(Theme::Dark)]
                    .into_iter()
                    .enumerate()
                {
                    v.push((Style(s), Rect(222. + i as f32 * 166., 98., 154., 126.)));
                }
                v.push((Control(OptionRow(1)), Rect(222., 266., 486., 76.)));
                v.push((Control(OptionRow(5)), Rect(222., 342., 486., 76.)));
            }
            1 => {
                v.push((Control(OptionRow(4)), Rect(222., 98., 486., 72.)));
                v.push((RecordShortcut, Rect(242., 176., 292., 40.)));
                v.push((ResetShortcut, Rect(542., 176., 146., 40.)));
                for i in 0..2 {
                    v.push((
                        Control(OptionRow(i + 2)),
                        Rect(222., 250. + 82. * i as f32, 486., 82.),
                    ));
                }
            }
            2 => {
                for (i, m) in [Curve::System, Curve::Perceptual, Curve::Log]
                    .into_iter()
                    .enumerate()
                {
                    v.push((VolumeMode(m), Rect(222., 98. + i as f32 * 98., 486., 86.)));
                }
            }
            LYRICS => {
                v.extend([
                    (ToggleLyrics, Rect(565., 16., 143., 42.)),
                    (RecordShortcut, Rect(338., 103., 248., 38.)),
                    (ResetShortcut, Rect(596., 103., 96., 38.)),
                    (LyricEntrance(Entrance::Rise), Rect(222., 166., 237., 76.)),
                    (LyricEntrance(Entrance::Meteor), Rect(471., 166., 237., 76.)),
                ]);
                for (index, param) in Parameter::ALL.into_iter().enumerate() {
                    v.push((
                        LyricSlider(param),
                        Rect(
                            LYRIC_START - 12.,
                            LYRIC_ROW_TOP + LYRIC_ROW_STEP * index as f32,
                            LYRIC_WIDTH + 24.,
                            LYRIC_ROW_HEIGHT,
                        ),
                    ));
                }
                for (index, direction) in Direction::ALL.into_iter().enumerate() {
                    v.push((
                        LyricDirection(direction),
                        Rect(338. + 88. * index as f32, 431., 86., 34.),
                    ));
                }
                v.extend([
                    (LyricColor(0), Rect(240., 474., 146., 38.)),
                    (LyricColor(1), Rect(544., 474., 146., 38.)),
                ]);
            }
            ABOUT => v.extend([
                (CheckUpdate, Rect(556., 235., 130., 42.)),
                (AutoCheck, Rect(222., 300., 486., 60.)),
                (Repository, Rect(222., 376., 236., 54.)),
                (Releases, Rect(472., 376., 236., 54.)),
            ]),
            _ => v.extend([
                (LEVEL, RAIL.inset(-12.)),
                (Control(ProfileReload), Rect(585., 114., 106., 34.)),
                (Control(ProfilePrev), Rect(618., 237., 36., 34.)),
                (Control(ProfileNext), Rect(656., 237., 36., 34.)),
                (Control(ProfileEdit), Rect(232., 275., 466., 72.)),
                (Control(ProfileNew), Rect(222., 376., 154., 44.)),
                (Control(ProfileGuide), Rect(388., 376., 154., 44.)),
                (Control(ProfileFolder), Rect(554., 376., 154., 44.)),
            ]),
        }
        v.push((Control(SystemLink), Rect(14., 517., 162., 42.)));
        v
    }
    pub fn hit(&self, p: &Panel, x: f32, y: f32) -> Option<Action> {
        self.layout()
            .into_iter()
            .find(|(a, r)| r.contains(x, y) && a.enabled(p))
            .map(|v| v.0)
    }
}
impl Action {
    pub fn is_slider(self) -> bool {
        matches!(self, LEVEL | LyricSlider(_))
    }

    pub fn enabled(self, p: &Panel) -> bool {
        match self {
            LyricColor(1) => p.lyrics.direction != Direction::Solid,
            CheckUpdate => !matches!(
                p.update,
                crate::update::Status::Checking
                    | crate::update::Status::Downloading(_)
                    | crate::update::Status::Verifying
            ),
            Control(i) => p.enabled(i),
            _ => true,
        }
    }
}
impl Canvas {
    pub fn preferences(&self, dc: HDC, rect: &RECT, scale: f32, p: &Panel, v: &View) -> Result<()> {
        let c = p.theme.palette();
        unsafe {
            self.target.BindDC(dc, rect)?;
            self.target.SetDpi(scale * 96., scale * 96.);
            self.target.BeginDraw();
            self.target
                .SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            self.target.Clear(Some(&color(c.background)));
        }
        self.fill(Rect(0., 0., 190., H as f32), 0., c.card);
        self.fill(Rect(189., 0., 1., H as f32), 0., c.divider);
        self.fill(Rect(24., 25., 34., 34.), 10., c.accent);
        for (x, y) in [(36., 38.), (46., 46.)] {
            self.fill(Rect(x - 1., 32., 2., 20.), 1., c.on_accent);
            self.dot(x, y, 4.5, c.accent);
            self.dot(x, y, 3.3, c.on_accent);
        }
        self.label(Rect(69., 23., 116., 38.), "SwiftPane", &self.header, c.text);
        self.label(
            Rect(222., 22., 396., 32.),
            SECTIONS[v.tab].1,
            &self.header,
            c.text,
        );
        self.label(
            Rect(222., 54., 490., 24.),
            [
                "选择外观，设置托盘操作和登录启动方式。",
                "Ctrl + Alt + Q 打开快捷设置，合成器快捷键可单独设置。",
                "选择主音量和应用音量的调节曲线。",
                "查看当前屏幕的亮度接口，管理本地适配方案。",
                if v.recording {
                    "按下新的组合键，按 Esc 取消。"
                } else {
                    "每句在主屏随机显示，译文跟随原文。"
                },
                "查看应用版本，获取 GitHub 上的最新正式版。",
            ][v.tab],
            &self.body,
            c.secondary,
        );
        match v.tab {
            0 => {
                self.label(
                    Rect(224., 234., 260., 26.),
                    "启动与托盘",
                    &self.subtitle,
                    c.secondary,
                );
                self.surface(Rect(222., 266., 486., 152.), c);
                self.fill(Rect(242., 342., 446., 1.), 0., c.divider);
            }
            1 => {
                self.surface(Rect(222., 98., 486., 136.), c);
                self.surface(Rect(222., 250., 486., 164.), c);
                self.fill(Rect(242., 332., 446., 1.), 0., c.divider);
            }
            2 => self.label(
                Rect(224., 403., 480., 28.),
                "切换曲线只改变调节方式，当前播放音量保持不变。",
                &self.subtitle,
                c.secondary,
            ),
            LYRICS => {
                self.surface(Rect(222., 90., 486., 64.), c);
                self.label(Rect(242., 102., 94., 40.), "显示快捷键", &self.body, c.text);
                self.surface(Rect(222., 254., 486., 158.), c);
                for top in [294., 333., 372.] {
                    self.fill(Rect(242., top, 446., 1.), 0., c.divider);
                }
                self.surface(Rect(222., 420., 486., 103.), c);
                self.label(Rect(242., 431., 94., 34.), "渐变方向", &self.body, c.text);
                self.fill(Rect(336., 429., 356., 38.), 10., c.background);
                let bar = Rect(398., 486., 134., 14.);
                if let Ok(brush) = gradient(
                    &self.target,
                    p.lyrics.gradient_colors(),
                    Vector2 { X: bar.0, Y: bar.1 },
                    p.lyrics.direction.vector(bar.2, bar.3),
                ) {
                    unsafe {
                        self.target.FillRoundedRectangle(&bar.rounded(7.), &brush);
                    }
                }
                self.outline(bar, 7., c.edge);
            }
            ABOUT => {
                use crate::update::{Status, VERSION};
                self.surface(Rect(222., 98., 486., 100.), c);
                self.fill(Rect(244., 120., 56., 56.), 15., c.accent);
                for (x, y) in [(264., 141.), (280., 155.)] {
                    self.fill(Rect(x - 1.5, 132., 3., 32.), 1.5, c.on_accent);
                    self.dot(x, y, 7., c.accent);
                    self.dot(x, y, 5., c.on_accent);
                }
                self.label(
                    Rect(320., 117., 219., 32.),
                    "SwiftPane",
                    &self.header,
                    c.text,
                );
                self.label(
                    Rect(320., 149., 275., 26.),
                    "Windows 11   ·   x64",
                    &self.body,
                    c.secondary,
                );
                self.label(
                    Rect(543., 126., 141., 44.),
                    &format!("v{VERSION}"),
                    &self.value,
                    c.accent,
                );
                self.surface(Rect(222., 211., 486., 149.), c);
                let detail = match &p.update {
                    Status::Ready => "从 GitHub 获取最新正式版".to_owned(),
                    Status::Checking => "正在获取最新版本信息…".into(),
                    Status::Downloading(n) => format!("正在下载  {n}%  ·  完成后自动重启"),
                    Status::Verifying => "正在校验更新文件…".into(),
                    Status::Current => format!("已是最新版本  ·  v{VERSION}"),
                    Status::Ahead(ver) => format!("当前版本高于已发布的 v{ver}"),
                    Status::New(ver) => format!("发现新版本 v{ver}"),
                    Status::Failed(msg) => msg.to_string(),
                };
                self.label(Rect(244., 230., 285., 24.), "软件更新", &self.title, c.text);
                self.label(
                    Rect(244., 257., 304., 24.),
                    &detail,
                    &self.subtitle,
                    if matches!(p.update, Status::Failed(_)) {
                        c.warning
                    } else {
                        c.secondary
                    },
                );
                if let Status::Downloading(n) = p.update {
                    self.fill(Rect(244., 286., 282., 4.), 2., c.track);
                    if n > 0 {
                        self.fill(Rect(244., 286., 282. * n as f32 / 100., 4.), 2., c.accent);
                    }
                }
                if p.update.available() {
                    self.update_dot(315., 242., c.card);
                }
                self.fill(Rect(244., 299., 442., 1.), 0., c.divider);
            }
            _ => {
                self.surface(Rect(222., 98., 486., 112.), c);
                let id = p
                    .display_instance
                    .as_deref()
                    .and_then(crate::profiles::model)
                    .unwrap_or("未知");
                let data = p.state.screen_info.filter(|_| p.brightness().is_some());
                self.label(
                    Rect(242., 113., 330., 31.),
                    &format!(
                        "当前屏幕   ·   {id}   ·   {}",
                        data.map_or_else(
                            || "无读数".into(),
                            |(m, n)| format!("{}  ·  硬件 {n}%", m.label())
                        )
                    ),
                    &self.title,
                    c.text,
                );
                self.label(
                    Rect(242., 157., 82., 30.),
                    "屏幕亮度",
                    &self.body,
                    c.secondary,
                );
                self.fill(RAIL, 3., c.track);
                if let Some(n) = p.brightness() {
                    let x = RAIL.0 + RAIL.2 * n as f32 / 100.;
                    if n > 0 {
                        self.fill(Rect(RAIL.0, RAIL.1, x - RAIL.0, RAIL.3), 3., c.accent);
                    }
                    self.thumb(
                        x,
                        RAIL.center_y(),
                        c.accent,
                        v.hover == Some(LEVEL) || v.down == Some(LEVEL),
                        c,
                    );
                    self.label(
                        Rect(630., 157., 58., 30.),
                        &format!("{n}%"),
                        &self.value,
                        c.text,
                    );
                } else {
                    self.label(
                        Rect(630., 157., 58., 30.),
                        "不可用",
                        &self.small_right,
                        c.disabled,
                    );
                }
                self.surface(Rect(222., 226., 486., 132.), c);
                let n = p.library.entries.len();
                self.label(
                    Rect(242., 237., 320., 34.),
                    &format!("本地方案     {} / {n}", (p.library.index + 1).min(n)),
                    &self.title,
                    c.text,
                );
            }
        }
        let row = v.indicator.unwrap_or(v.tab as f32);
        let top = 86. + row * 48.;
        self.fill(
            Rect(14., top, 162., 42.),
            10.,
            subpages::blend(c.card, c.accent, 0.13),
        );
        self.fill(Rect(14., top + 12., 3., 18.), 1.5, c.accent);
        for (a, r) in v.layout() {
            let hot = v.hover == Some(a) || v.down == Some(a);
            let text = if a.enabled(p) { c.text } else { c.disabled };
            let y = r.center_y();
            match a {
                ToggleLyrics => {
                    if hot {
                        self.fill(r, 10., c.hover);
                    }
                    self.label(Rect(578., r.1, 73., r.3), "显示歌词", &self.body, c.text);
                    let on = p.lyrics.visible;
                    self.fill(
                        Rect(650., y - 12., 44., 24.),
                        12.,
                        if on { c.accent } else { c.track },
                    );
                    self.dot(
                        if on { 682. } else { 662. },
                        y,
                        8.,
                        if on { c.on_accent } else { c.secondary },
                    );
                }
                LyricEntrance(entrance) => {
                    let selected = p.lyrics.entrance == entrance;
                    let (title, detail) = match entrance {
                        Entrance::Rise => ("轻盈上浮", "从下方逐字浮现"),
                        Entrance::Meteor => ("流星坠入", "沿随机轨迹下坠，带短拖尾"),
                    };
                    self.surface(r, c);
                    if selected || hot {
                        let tint =
                            subpages::blend(c.card, c.accent, if selected { 0.09 } else { 0.04 });
                        self.fill(r.inset(1.), 15., tint);
                        self.outline(r.inset(0.5), 15., if selected { c.accent } else { c.edge });
                    }
                    let ink = if selected { c.accent } else { c.secondary };
                    self.dot(r.0 + 24., y, 8., ink);
                    self.dot(r.0 + 24., y, if selected { 3. } else { 6.5 }, c.card);
                    self.label(
                        Rect(r.0 + 44., y - 23., 180., 24.),
                        title,
                        &self.title,
                        c.text,
                    );
                    self.label(
                        Rect(r.0 + 44., y + 2., 184., 21.),
                        detail,
                        &self.subtitle,
                        c.secondary,
                    );
                }
                LyricSlider(param) => {
                    let value = param.value(&p.lyrics);
                    let (name, label) = match param {
                        Parameter::Shake => (
                            "抖动频率",
                            if value == 0 {
                                "关闭".into()
                            } else {
                                format!("{:.1}×", f32::from(value) / 10.)
                            },
                        ),
                        Parameter::Opacity => ("不透明度", format!("{value}%")),
                        Parameter::Size => ("歌词大小", format!("{value} px")),
                        Parameter::Linger => {
                            ("歌词停留时间", format!("{} 秒", f32::from(value) / 4.))
                        }
                    };
                    self.label(Rect(242., r.1, 90., r.3), name, &self.body, c.text);
                    let (min, max) = param.bounds();
                    let width = LYRIC_WIDTH * f32::from(value - min) / f32::from(max - min);
                    self.fill(Rect(LYRIC_START, y - 3., LYRIC_WIDTH, 6.), 3., c.track);
                    if width > 0. {
                        self.fill(Rect(LYRIC_START, y - 3., width, 6.), 3., c.accent);
                    }
                    if param == Parameter::Linger {
                        for step in 0..=max - min {
                            let offset = LYRIC_WIDTH * f32::from(step) / f32::from(max - min);
                            let ink = if offset <= width {
                                c.on_accent
                            } else {
                                c.secondary
                            };
                            self.dot(LYRIC_START + offset, y, 1.2, ink);
                        }
                    }
                    self.thumb(LYRIC_START + width, y, c.accent, hot, c);
                    self.label(Rect(633., r.1, 55., r.3), &label, &self.value, c.text);
                }
                LyricDirection(direction) => {
                    let selected = p.lyrics.direction == direction;
                    if hot || selected {
                        self.fill(r, 8., if selected { c.card } else { c.hover });
                    }
                    if selected {
                        self.outline(r.inset(0.5), 8., c.edge);
                    }
                    self.label(
                        r,
                        direction.label(),
                        &self.center_title,
                        if selected { c.accent } else { c.secondary },
                    );
                }
                LyricColor(index) => {
                    let rgb = p.lyrics.colors[index];
                    self.fill(r, 9., if hot { c.hover } else { c.background });
                    self.outline(r.inset(0.5), 9., if hot { c.accent } else { c.edge });
                    let enabled = a.enabled(p);
                    self.dot(r.0 + 18., y, 10., c.track);
                    self.dot(r.0 + 18., y, 9., if enabled { rgb } else { c.disabled });
                    let name = if index == 0 { "起点" } else { "终点" };
                    self.label(
                        Rect(r.0 + 35., r.1, 38., r.3),
                        name,
                        &self.subtitle,
                        if enabled { c.secondary } else { c.disabled },
                    );
                    self.label(
                        Rect(r.0 + 65., r.1, 70., r.3),
                        &format!("#{rgb:06X}"),
                        &self.small_right,
                        text,
                    );
                }
                RecordShortcut => {
                    self.fill(
                        r,
                        10.,
                        if hot || v.recording {
                            c.hover
                        } else {
                            c.background
                        },
                    );
                    self.outline(
                        r.inset(0.5),
                        10.,
                        if v.recording || hot { c.accent } else { c.edge },
                    );
                    let label = if v.recording {
                        "请按快捷键…".to_string()
                    } else if v.tab == LYRICS {
                        p.lyrics.shortcut.label()
                    } else {
                        p.mixer_shortcut.label()
                    };
                    self.label(r, &label, &self.center_title, c.accent);
                }
                ResetShortcut => {
                    if hot {
                        self.fill(r, 10., c.hover);
                    }
                    self.label(r, "恢复默认", &self.center, c.secondary);
                }
                CheckUpdate => {
                    use crate::update::Status;
                    let busy = !a.enabled(p);
                    self.fill(
                        r,
                        11.,
                        if busy {
                            c.track
                        } else if hot {
                            c.accent_hover
                        } else {
                            c.accent
                        },
                    );
                    self.label(
                        r,
                        match p.update {
                            Status::Checking => "检查中…",
                            Status::Downloading(_) => "下载中…",
                            Status::Verifying => "校验中…",
                            Status::New(_) => "更新并重启",
                            Status::Failed(_) => "重试",
                            _ => "检查更新",
                        },
                        &self.center_title,
                        if busy { c.secondary } else { c.on_accent },
                    );
                }
                AutoCheck => {
                    if hot {
                        self.fill(r.inset(4.), 11., c.hover);
                    }
                    self.label(
                        Rect(244., y - 22., 340., 22.),
                        "启动时自动检查更新",
                        &self.body,
                        c.text,
                    );
                    self.label(
                        Rect(244., y + 1., 360., 22.),
                        "发现新版时显示红点，不自动下载",
                        &self.subtitle,
                        c.secondary,
                    );
                    self.fill(
                        Rect(642., y - 12., 44., 24.),
                        12.,
                        if p.auto_check { c.accent } else { c.track },
                    );
                    self.dot(
                        if p.auto_check { 674. } else { 654. },
                        y,
                        8.,
                        if p.auto_check {
                            c.on_accent
                        } else {
                            c.secondary
                        },
                    );
                }
                Releases | Repository => {
                    self.surface(r, c);
                    if hot {
                        self.fill(r.inset(4.), 11., c.hover);
                    }
                    self.label(
                        Rect(r.0 + 22., r.1, 166., r.3),
                        if a == Repository {
                            "GitHub 项目主页"
                        } else {
                            "发布记录与下载"
                        },
                        &self.body,
                        c.text,
                    );
                    self.label(
                        Rect(r.0 + 182., r.1, 40., r.3),
                        "\u{e8a7}",
                        &self.icon,
                        c.secondary,
                    );
                }
                LEVEL => {}
                Tab(i) => {
                    let selected = v.tab == i;
                    if hot && !selected && v.indicator.is_none() {
                        self.fill(r, 10., c.hover);
                    }
                    let ink = if selected { c.accent } else { c.text };
                    self.label(Rect(24., r.1, 32., r.3), SECTIONS[i].0, &self.icon, ink);
                    self.label(Rect(66., r.1, 108., r.3), SECTIONS[i].1, &self.body, ink);
                    if i == ABOUT && p.update.available() {
                        self.update_dot(156., y, c.card);
                    }
                }
                Style(mode) => {
                    let selected = if p.follow_system {
                        mode.is_none()
                    } else {
                        mode == Some(p.theme)
                    };
                    self.surface(r, c);
                    if selected || hot {
                        self.outline(
                            r.inset(1.),
                            15.,
                            if selected { c.accent } else { c.secondary },
                        );
                    }
                    let x = r.0 + 14.;
                    let bg = mode.unwrap_or(Theme::Light).palette();
                    let tile = mode.unwrap_or(Theme::Dark).palette();
                    self.fill(Rect(x, 111., 126., 67.), 8., bg.background);
                    self.outline(Rect(x, 111., 126., 67.), 8., c.divider);
                    self.fill(Rect(x + 12., 121., 102., 47.), 6., tile.card);
                    self.dot(x + 26., 135., 6., tile.accent);
                    self.fill(Rect(x + 38., 132., 51., 5.), 2., tile.secondary);
                    self.fill(Rect(x + 21., 152., 82., 4.), 2., tile.track);
                    self.fill(Rect(x + 21., 152., 54., 4.), 2., tile.accent);
                    self.label(
                        Rect(x, 181., 99., 38.),
                        match mode {
                            None => "跟随系统",
                            Some(Theme::Dark) => "深色",
                            _ => "浅色",
                        },
                        &self.body,
                        c.text,
                    );
                    self.dot(
                        x + 117.,
                        200.,
                        8.,
                        if selected { c.accent } else { c.track },
                    );
                    self.dot(x + 117., 200., if selected { 3.5 } else { 6. }, c.card);
                }
                Control(OptionRow(i)) => {
                    if hot {
                        self.fill(r.inset(4.), 10., c.hover);
                    }
                    let (title, detail, on) = match i {
                        1 => (
                            "托盘左键打开合成器",
                            "关闭后左键打开快捷设置，中键始终打开合成器。",
                            p.mixer_default,
                        ),
                        2 => (
                            "任务栏快捷设置",
                            "点击任务栏的网络、音量或电池图标打开面板。",
                            p.takeover[0],
                        ),
                        3 => ("Win + A", "打开或收起快捷设置。", p.takeover[1]),
                        4 => (
                            "音量合成器快捷键",
                            if v.recording {
                                "按下新的组合键，Esc 取消"
                            } else if p.takeover[2] {
                                "按下方快捷键打开或收起合成器，点击可修改。"
                            } else {
                                "当前已关闭，开启后使用下方快捷键。"
                            },
                            p.takeover[2],
                        ),
                        _ => (
                            "开机自启",
                            match p.startup {
                                Some(Startup::Missing) => "旧路径已失效，点击修复并开启。",
                                Some(Startup::Other) => "已有其他启动项，点击查看。",
                                None => "无法读取启动项，请检查权限。",
                                _ => "登录 Windows 后在托盘运行。",
                            },
                            p.startup == Some(Startup::On),
                        ),
                    };
                    self.label(Rect(242., y - 25., 370., 24.), title, &self.title, c.text);
                    self.label(
                        Rect(242., y + 2., 380., 22.),
                        detail,
                        &self.subtitle,
                        c.secondary,
                    );
                    self.fill(
                        Rect(644., y - 12., 44., 24.),
                        12.,
                        if on { c.accent } else { c.track },
                    );
                    self.dot(
                        if on { 676. } else { 656. },
                        y,
                        8.,
                        if on { c.on_accent } else { c.secondary },
                    );
                }
                VolumeMode(m) => {
                    self.surface(r, c);
                    let active = p.curve == m;
                    if hot || active {
                        self.outline(
                            r.inset(1.),
                            15.,
                            if active { c.accent } else { c.secondary },
                        );
                    }
                    let ink = if active { c.accent } else { c.secondary };
                    for j in 0..12 {
                        let x = j as f32 / 11.;
                        let h = 3.
                            + 36.
                                * match m {
                                    Curve::System => x,
                                    Curve::Perceptual => x * x,
                                    Curve::Log => 10f32.powf(3. * (x - 1.)),
                                };
                        self.fill(Rect(244. + j as f32 * 5., y + 19. - h, 3., h), 1.5, ink);
                    }
                    self.label(
                        Rect(326., y - 25., 300., 24.),
                        m.name(),
                        &self.title,
                        c.text,
                    );
                    self.label(
                        Rect(326., y + 2., 320., 22.),
                        match m {
                            Curve::System => "使用 Windows 默认的音量调节方式。",
                            Curve::Perceptual => "平方曲线，低音量区域调节更细。",
                            Curve::Log => "按分贝等步长调节，适合精细控制。",
                        },
                        &self.subtitle,
                        c.secondary,
                    );
                    self.dot(672., y, 9., if active { c.accent } else { c.track });
                    self.dot(672., y, if active { 4. } else { 7. }, c.card);
                }
                Control(SystemLink) => {
                    if hot {
                        self.fill(r, 10., c.hover);
                    }
                    self.label(
                        Rect(24., r.1, 32., r.3),
                        "\u{e8a7}",
                        &self.icon,
                        c.secondary,
                    );
                    self.label(
                        Rect(64., r.1, 112., r.3),
                        match v.origin {
                            Page::Wifi => "WLAN 设置",
                            Page::Bluetooth => "蓝牙设置",
                            Page::Mixer | Page::Outputs => "声音设置",
                            _ => "Windows 设置",
                        },
                        &self.body,
                        c.secondary,
                    );
                }
                Control(ProfileEdit) => {
                    if hot {
                        self.fill(r, 10., c.hover);
                    }
                    if let Some((id, entry)) = p.library.entries.get(p.library.index) {
                        let current = p
                            .display_instance
                            .as_deref()
                            .and_then(crate::profiles::model)
                            == Some(id);
                        let (name, detail) = match entry {
                            Ok(d) => (
                                d.name.as_str(),
                                format!(
                                    "{id}    ·    {}    ·    {}–{}%    ·    {}",
                                    d.mode.label(),
                                    d.min,
                                    d.max,
                                    if current { "当前型号" } else { "未匹配" }
                                ),
                            ),
                            Err(e) => (id.as_str(), format!("配置错误 · {e}")),
                        };
                        self.label(Rect(242., y - 25., 390., 24.), name, &self.body, c.text);
                        self.label(
                            Rect(242., y + 2., 410., 22.),
                            &detail,
                            &self.subtitle,
                            c.secondary,
                        );
                        self.label(
                            Rect(648., y - 16., 35., 32.),
                            "\u{e70f}",
                            &self.icon,
                            c.accent,
                        );
                    } else {
                        self.label(
                            r,
                            "暂无方案，点击下方「当前模板」开始。",
                            &self.center,
                            c.secondary,
                        );
                    }
                }
                Control(i) => {
                    let (name, fmt) = match i {
                        ProfilePrev => ("\u{e76b}", &self.small),
                        ProfileNext => ("\u{e76c}", &self.small),
                        ProfileNew => ("当前模板", &self.center_title),
                        ProfileGuide => ("AI 适配指南", &self.center_title),
                        ProfileFolder => ("方案目录", &self.center_title),
                        _ => ("重新检测", &self.center),
                    };
                    if r.1 > 370. {
                        self.surface(r, c);
                    }
                    if hot || i == ProfileReload {
                        self.fill(r, 10., if hot { c.hover } else { c.background });
                    }
                    self.label(r, name, fmt, text);
                }
            }
            if v.focus == Some(a) {
                self.outline(r.inset(3.), 9., c.accent);
            }
        }
        let message = p
            .notice
            .or_else(|| (v.tab == LYRICS).then_some(p.lyric_warning).flatten());
        if let Some(msg) = message {
            self.label(Rect(222., 527., 485., 30.), msg, &self.body, c.warning);
        }
        unsafe { self.target.EndDraw(None, None) }
    }
}

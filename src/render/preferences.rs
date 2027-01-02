mod devices;
mod lyrics;

use std::sync::OnceLock;

use super::*;
use crate::{
    integration::Startup,
    lyrics::{Direction, Entrance, Exit, Movement, Parameter},
    panel::{Curve, Item},
    theme::{Palette, Theme},
    update::Source,
};

#[cfg(test)]
pub use lyrics::{dropdown_option, effect_rect};

pub const W: i32 = 848;
pub const H: i32 = 766;
pub const GENERAL: usize = 0;
pub const DEVICES: usize = 1;
pub const LYRICS: usize = 2;
pub const ABOUT: usize = 3;

const SECTIONS: [(&str, &str, &str); 4] = [
    ("\u{e80f}", "面板", "面板与操作"),
    ("\u{e767}", "设备", "声音与显示"),
    ("\u{e8d6}", "歌词", "桌面歌词"),
    ("\u{e713}", "应用", "应用与更新"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Binding {
    Mixer,
    Lyrics,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Enter(Entrance),
    Sing(Movement),
    Leave(Exit),
    Color(Direction),
}

impl Effect {
    pub const ROWS: [&'static [Self]; 4] = [
        &[
            Self::Enter(Entrance::Rise),
            Self::Enter(Entrance::Meteor),
            Self::Enter(Entrance::Fade),
            Self::Enter(Entrance::Particles),
        ],
        &[
            Self::Sing(Movement::Shake),
            Self::Sing(Movement::Wave),
            Self::Sing(Movement::Still),
        ],
        &[
            Self::Leave(Exit::Fall),
            Self::Leave(Exit::Fade),
            Self::Leave(Exit::Rise),
            Self::Leave(Exit::Particles),
        ],
        &[
            Self::Color(Direction::Horizontal),
            Self::Color(Direction::Vertical),
            Self::Color(Direction::Diagonal),
            Self::Color(Direction::Solid),
        ],
    ];

    pub fn apply(self, prefs: &mut crate::lyrics::Preferences) {
        match self {
            Self::Enter(value) => prefs.entrance = value,
            Self::Sing(value) => prefs.movement = value,
            Self::Leave(value) => prefs.exit = value,
            Self::Color(value) => prefs.direction = value,
        }
    }

    pub fn selected(self, prefs: &crate::lyrics::Preferences) -> bool {
        match self {
            Self::Enter(value) => prefs.entrance == value,
            Self::Sing(value) => prefs.movement == value,
            Self::Leave(value) => prefs.exit == value,
            Self::Color(value) => prefs.direction == value,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Enter(Entrance::Rise) => "轻盈上浮",
            Self::Enter(Entrance::Meteor) => "流星坠入",
            Self::Enter(Entrance::Fade) => "淡入",
            Self::Enter(Entrance::Particles) => "粒子重组",
            Self::Sing(Movement::Still) => "静止",
            Self::Sing(Movement::Shake) => "抖动",
            Self::Sing(Movement::Wave) => "波浪",
            Self::Leave(Exit::Fall) => "碎落",
            Self::Leave(Exit::Fade) => "淡出",
            Self::Leave(Exit::Rise) => "上浮",
            Self::Leave(Exit::Particles) => "粒子溃散",
            Self::Color(Direction::Horizontal) => "横向渐变",
            Self::Color(Direction::Vertical) => "纵向渐变",
            Self::Color(Direction::Diagonal) => "斜向渐变",
            Self::Color(Direction::Solid) => "纯色",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Tab(usize),
    RecordShortcut(Binding),
    ResetShortcut(Binding),
    ToggleLyrics,
    LyricRate(crate::lyrics::FrameRate),
    LyricEffect(usize),
    LyricOption(usize, usize),
    DismissDropdown,
    PreviewLyrics,
    LyricSlider(Parameter),
    LyricColor(usize),
    CheckUpdate,
    UpdateSource(Source),
    AutoCheck,
    Releases,
    Repository,
    Style(Option<Theme>),
    VolumeMode(Curve),
    Control(Item),
    TrayLeft(bool),
    Minimize,
    Close,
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
    pub recording: Option<Binding>,
    pub dropdown: Option<usize>,
    pub dropdown_index: Option<usize>,
}

pub const RAIL: Rect = Rect(476., 457., 268., 4.);
pub const LEVEL: Action = Control(Brightness);

const LYRIC_START: f32 = 464.;
const LYRIC_WIDTH: f32 = 268.;
const SYSTEM_LINK: Rect = Rect(681., 66., 138., 39.);
const MINIMIZE: Rect = Rect(742., 10., 44., 40.);
const CLOSE: Rect = Rect(790., 10., 44., 40.);

const TRAY_PANEL: Rect = Rect(653., 358., 76., 34.);
const TRAY_MIXER: Rect = Rect(729., 358., 80., 34.);

pub const UPDATE_SOURCE_PANEL: Rect = Rect(222., 420., 414., 34.);
pub const UPDATE_SOURCES: [(Source, Rect); 4] = [
    (Source::Auto, Rect(226., 423., 68., 28.)),
    (Source::GitHub, Rect(300., 423., 78., 28.)),
    (Source::GhProxy, Rect(384., 423., 110., 28.)),
    (Source::GhProxyNet, Rect(500., 423., 130., 28.)),
];

const STYLES: [(Option<Theme>, Rect, &str); 3] = [
    (None, Rect(545., 165., 85., 34.), "跟随系统"),
    (Some(Theme::Light), Rect(634., 165., 85., 34.), "浅色"),
    (Some(Theme::Dark), Rect(723., 165., 85., 34.), "深色"),
];

fn tab_rect(index: usize) -> Rect {
    Rect(9., 106. + 89. * index as f32, 78., 79.)
}

fn record_rect(target: Binding) -> Rect {
    Rect(
        616.,
        if target == Binding::Mixer { 532. } else { 596. },
        144.,
        38.,
    )
}

fn reset_rect(target: Binding) -> Rect {
    Rect(
        766.,
        if target == Binding::Mixer { 532. } else { 596. },
        52.,
        38.,
    )
}

pub fn lyric_value_at(param: Parameter, pointer: f32) -> i32 {
    let (min, max) = param.bounds();
    let fraction = ((pointer - LYRIC_START) / LYRIC_WIDTH).clamp(0., 1.);
    i32::from(min) + (fraction * f32::from(max - min)).round() as i32
}

pub fn level_at(x: f32) -> u8 {
    (((x - RAIL.0) / RAIL.2) * 100.).round().clamp(0., 100.) as u8
}

fn build_controls(tab: usize) -> Vec<(Action, Rect)> {
    let mut items = Vec::with_capacity(24);
    for index in 0..SECTIONS.len() {
        items.push((Tab(index), tab_rect(index)));
    }
    items.extend([(Minimize, MINIMIZE), (Close, CLOSE)]);
    match tab {
        GENERAL => {
            items.extend([
                (Control(SystemLink), SYSTEM_LINK),
                (Control(OptionRow(3)), Rect(125., 215., 694., 64.)),
                (Control(OptionRow(2)), Rect(125., 279., 694., 64.)),
                (TrayLeft(false), TRAY_PANEL),
                (TrayLeft(true), TRAY_MIXER),
                (Control(OptionRow(4)), Rect(125., 455., 694., 64.)),
                (RecordShortcut(Binding::Mixer), record_rect(Binding::Mixer)),
                (ResetShortcut(Binding::Mixer), reset_rect(Binding::Mixer)),
                (
                    RecordShortcut(Binding::Lyrics),
                    record_rect(Binding::Lyrics),
                ),
                (ResetShortcut(Binding::Lyrics), reset_rect(Binding::Lyrics)),
            ]);
        }
        DEVICES => {
            items.push((Control(SystemLink), SYSTEM_LINK));
            devices::layout(&mut items);
        }
        LYRICS => lyrics::layout(&mut items),
        _ => {
            for (mode, rect, _) in STYLES {
                items.push((Style(mode), rect));
            }
            items.extend([
                (Control(OptionRow(5)), Rect(125., 214., 694., 64.)),
                (CheckUpdate, Rect(677., 362., 114., 46.)),
            ]);
            items.extend(
                UPDATE_SOURCES
                    .iter()
                    .map(|(source, rect)| (UpdateSource(*source), *rect)),
            );
            items.extend([
                (AutoCheck, Rect(125., 470., 694., 64.)),
                (Repository, Rect(125., 582., 694., 64.)),
                (Releases, Rect(125., 646., 694., 64.)),
            ]);
        }
    }
    items
}

static PAGE_CONTROLS: [OnceLock<Vec<(Action, Rect)>>; 4] = [const { OnceLock::new() }; 4];

fn controls_for(tab: usize) -> &'static [(Action, Rect)] {
    let tab = tab.min(SECTIONS.len() - 1);
    PAGE_CONTROLS[tab]
        .get_or_init(|| build_controls(tab))
        .as_slice()
}

impl View {
    pub fn layout(&self) -> Vec<(Action, Rect)> {
        controls_for(self.tab).to_vec()
    }

    pub fn hit(&self, p: &Panel, x: f32, y: f32) -> Option<Action> {
        if let Some(row) = self.dropdown {
            if let Some(options) = Effect::ROWS.get(row) {
                for column in 0..options.len() {
                    if lyrics::dropdown_option(row, column).contains(x, y) {
                        return Some(LyricOption(row, column));
                    }
                }
                if lyrics::effect_rect(row).contains(x, y) {
                    return Some(LyricEffect(row));
                }
            }
            return Some(DismissDropdown);
        }
        controls_for(self.tab)
            .iter()
            .copied()
            .find(|(action, rect)| rect.contains(x, y) && action.enabled(p))
            .map(|item| item.0)
    }
}

impl Action {
    pub fn is_slider(self) -> bool {
        matches!(self, LEVEL | LyricSlider(_))
    }

    pub fn enabled(self, p: &Panel) -> bool {
        match self {
            LyricColor(1) => p.lyrics.direction != Direction::Solid,
            CheckUpdate | UpdateSource(_) => !p.update.busy(),
            Control(item) => p.enabled(item),
            _ => true,
        }
    }
}

const SETTINGS_DARK: Palette = Palette {
    background: 0x1B1E24,
    card: 0x282D35,
    hover: 0x343C49,
    text: 0xF3F5FA,
    secondary: 0xA5ADBA,
    disabled: 0x66707E,
    accent: 0x84BDFF,
    accent_hover: 0x9DCAFF,
    on_accent: 0x0F2239,
    artwork: 0x263344,
    divider: 0x31353D,
    track: 0x404854,
    warning: 0xFFB58A,
    edge: 0x3A404A,
};

const SETTINGS_LIGHT: Palette = Palette {
    background: 0xFFFFFF,
    card: 0xFFFFFF,
    hover: 0xEEF3FA,
    text: 0x152031,
    secondary: 0x59697E,
    disabled: 0x9AA4B2,
    accent: 0x1065CC,
    accent_hover: 0x0A57B5,
    on_accent: 0xFFFFFF,
    artwork: 0xEAF2FB,
    divider: 0xE4E9F0,
    track: 0xDFE6EF,
    warning: 0xB14B16,
    edge: 0xD5DCE5,
};

pub(crate) fn settings_palette(theme: Theme) -> &'static Palette {
    match theme {
        Theme::Dark => &SETTINGS_DARK,
        Theme::Light => &SETTINGS_LIGHT,
    }
}

impl Canvas {
    fn settings_line(&self, start: Vector2, end: Vector2, ink: u32, width: f32) {
        unsafe {
            self.brush.SetColor(&color(ink));
            self.target.DrawLine(start, end, &self.brush, width, None);
        }
    }

    fn settings_logo(&self, left: f32, top: f32, size: f32, accent: u32) {
        let scale = size / 40.;
        self.fill(Rect(left, top, size, size), 12. * scale, accent);
        let ink = 0x152239;
        for horizontal in [14., 26.] {
            self.fill(
                Rect(
                    left + (horizontal - 1.25) * scale,
                    top + 9. * scale,
                    2.5 * scale,
                    22. * scale,
                ),
                1.25 * scale,
                ink,
            );
        }
        for (horizontal, vertical) in [(14., 16.), (26., 24.)] {
            let x = left + horizontal * scale;
            let y = top + vertical * scale;
            self.dot(x, y, 5.5 * scale, ink);
            self.dot(x, y, 3.5 * scale, accent);
        }
    }

    pub(super) fn setting_toggle(&self, rect: Rect, on: bool, hot: bool, c: &Palette) {
        let track = Rect(rect.0 + rect.2 - 44., rect.center_y() - 11., 44., 22.);
        self.fill(
            track,
            11.,
            if on {
                if hot { c.accent_hover } else { c.accent }
            } else {
                c.track
            },
        );
        let x = if on {
            track.0 + track.2 - 11.
        } else {
            track.0 + 11.
        };
        self.dot(
            x,
            track.center_y(),
            if hot { 9. } else { 8. },
            if on {
                c.on_accent
            } else if c.background == 0xFFFFFF {
                0xFFFFFF
            } else {
                0xD9DFE8
            },
        );
    }

    fn settings_nav_icon(&self, index: usize, rect: Rect, ink: u32) {
        let cx = rect.0 + rect.2 / 2.;
        let cy = rect.1 + 25.;
        match index {
            0 => {
                self.outline(Rect(cx - 9., cy - 7., 18., 14.), 3., ink);
                self.fill(Rect(cx - 9., cy - 3., 18., 1.3), 0.65, ink);
                self.fill(Rect(cx - 3., cy - 3., 1.3, 9.), 0.65, ink);
            }
            3 => {
                for (offset, knob) in [(-8., -4.), (0., 4.), (8., -1.)] {
                    self.fill(Rect(cx + offset - 0.7, cy - 9., 1.4, 18.), 0.7, ink);
                    self.fill(Rect(cx + offset - 3., cy + knob - 1., 6., 2.), 1., ink);
                }
            }
            _ => self.label(
                Rect(rect.0, rect.1 + 10., rect.2, 30.),
                SECTIONS[index].0,
                &self.setting_icon,
                ink,
            ),
        }
    }

    fn settings_window_button(&self, rect: Rect, close: bool, hot: bool, c: &Palette) {
        if hot {
            self.fill(rect.inset(3.), 8., c.hover);
        }
        let x = rect.0 + rect.2 / 2.;
        let y = rect.center_y();
        if close {
            self.settings_line(
                Vector2 {
                    X: x - 5.,
                    Y: y - 5.,
                },
                Vector2 {
                    X: x + 5.,
                    Y: y + 5.,
                },
                c.text,
                1.5,
            );
            self.settings_line(
                Vector2 {
                    X: x + 5.,
                    Y: y - 5.,
                },
                Vector2 {
                    X: x - 5.,
                    Y: y + 5.,
                },
                c.text,
                1.5,
            );
        } else {
            self.fill(Rect(x - 6., y - 0.75, 12., 1.5), 0.75, c.text);
        }
    }

    fn settings_copy(&self, top: f32, title: &str, note: &str, c: &Palette) {
        self.label(
            Rect(132., top + 9., 470., 26.),
            title,
            &self.setting_body,
            c.text,
        );
        self.label(
            Rect(132., top + 35., 500., 22.),
            note,
            &self.setting_small,
            c.secondary,
        );
    }

    fn settings_tabs(&self, panel: &Panel, view: &View, c: &Palette, dark: bool) {
        let sidebar = if dark { 0x16181D } else { 0xF3F6FA };
        let selected = if dark { 0x253955 } else { 0xDDEBFA };
        for index in 0..SECTIONS.len() {
            let rect = tab_rect(index);
            let action = Tab(index);
            let active = view.tab == index;
            let hot = view.hover == Some(action) || view.down == Some(action);
            if hot && !active {
                self.fill(rect, 12., if dark { 0x20242B } else { 0xE7EFF8 });
            }
            let ink = if active { c.accent } else { c.secondary };
            self.settings_nav_icon(index, rect, ink);
            self.label(
                Rect(rect.0, rect.1 + 43., rect.2, 25.),
                SECTIONS[index].1,
                &self.center_title,
                ink,
            );
            if index == ABOUT && panel.update.available() {
                self.update_dot(
                    rect.0 + rect.2 - 15.,
                    rect.1 + 19.,
                    if active { selected } else { sidebar },
                );
            }
        }
    }

    fn settings_actions(&self, panel: &Panel, view: &View, c: &Palette, dark: bool) {
        self.settings_tabs(panel, view, c, dark);
        for (action, rect) in [(Minimize, MINIMIZE), (Close, CLOSE)] {
            self.settings_window_button(
                rect,
                action == Close,
                view.hover == Some(action) || view.down == Some(action),
                c,
            );
        }
        if matches!(view.tab, GENERAL | DEVICES) {
            let action = Control(SystemLink);
            let hot = view.hover == Some(action) || view.down == Some(action);
            if hot {
                self.fill(SYSTEM_LINK, 8., c.hover);
            }
            self.label(
                SYSTEM_LINK,
                if view.tab == GENERAL {
                    "Windows 设置  ↗"
                } else {
                    "声音设置  ↗"
                },
                &self.small_right,
                c.accent,
            );
        }
    }

    fn general_page(&self, panel: &Panel, view: &View, c: &Palette) {
        let hot = |action| view.hover == Some(action) || view.down == Some(action);
        self.label(
            Rect(132., 119., 320., 26.),
            "打开快捷面板",
            &self.body,
            c.accent,
        );
        self.label(
            Rect(132., 166., 410., 26.),
            "面板快捷键",
            &self.setting_body,
            c.text,
        );
        self.label(
            Rect(132., 193., 410., 22.),
            "固定组合键",
            &self.setting_small,
            c.secondary,
        );
        let fixed_key = Rect(614., 166., 136., 38.);
        self.fill(fixed_key, 7., c.card);
        self.outline(fixed_key.inset(0.5), 7., c.edge);
        self.label(fixed_key, "Ctrl + Alt + Q", &self.center_title, c.text);
        self.fill(Rect(132., 214., 680., 1.), 0., c.divider);

        self.settings_copy(
            215.,
            "接管 Windows 快捷设置",
            "按 Win + A 打开或收起 SwiftPane",
            c,
        );
        self.setting_toggle(
            Rect(740., 225., 70., 44.),
            panel.takeover[1],
            hot(Control(OptionRow(3))),
            c,
        );
        self.fill(Rect(132., 279., 680., 1.), 0., c.divider);

        self.settings_copy(279., "点击任务栏状态区", "网络、音量或电池图标", c);
        self.setting_toggle(
            Rect(740., 289., 70., 44.),
            panel.takeover[0],
            hot(Control(OptionRow(2))),
            c,
        );
        self.fill(Rect(132., 343., 680., 1.), 0., c.divider);

        self.settings_copy(343., "托盘左键", "中键始终打开音量合成器", c);
        self.fill(
            Rect(645., 352., 167., 46.),
            10.,
            if panel.theme == Theme::Dark {
                0x111419
            } else {
                0xEBEFF5
            },
        );
        for (mixer, rect, label) in [
            (false, TRAY_PANEL, "快捷面板"),
            (true, TRAY_MIXER, "音量合成器"),
        ] {
            let selected = panel.mixer_default == mixer;
            let action = TrayLeft(mixer);
            if selected {
                self.fill(
                    rect,
                    7.,
                    if panel.theme == Theme::Dark {
                        0x323E50
                    } else {
                        0xFFFFFF
                    },
                );
            } else if hot(action) {
                self.fill(rect, 7., c.hover);
            }
            self.label(
                rect,
                label,
                &self.center_title,
                if selected { c.accent } else { c.secondary },
            );
        }
        self.fill(Rect(132., 407., 680., 1.), 0., c.divider);

        self.label(
            Rect(132., 412., 320., 26.),
            "自定义快捷键",
            &self.body,
            c.accent,
        );
        self.settings_copy(455., "启用音量合成器快捷键", "控制下方快捷键是否生效", c);
        self.setting_toggle(
            Rect(740., 465., 70., 44.),
            panel.takeover[2],
            hot(Control(OptionRow(4))),
            c,
        );
        self.fill(Rect(132., 519., 680., 1.), 0., c.divider);

        for (target, top, name) in [
            (Binding::Mixer, 519., "打开或收起合成器"),
            (Binding::Lyrics, 583., "显示或隐藏歌词"),
        ] {
            self.label(Rect(132., top, 430., 64.), name, &self.setting_body, c.text);
            let key = record_rect(target);
            let reset = reset_rect(target);
            let recording = view.recording == Some(target);
            let key_hot = hot(RecordShortcut(target)) || recording;
            self.fill(key, 7., if key_hot { c.hover } else { c.card });
            self.outline(key.inset(0.5), 7., if key_hot { c.accent } else { c.edge });
            let label = if recording {
                "请按快捷键…".to_string()
            } else if target == Binding::Lyrics {
                panel.lyrics.shortcut.label()
            } else {
                panel.mixer_shortcut.label()
            };
            self.label(
                key,
                &label,
                &self.center_title,
                if recording { c.accent } else { c.text },
            );
            let reset_hot = hot(ResetShortcut(target));
            if reset_hot {
                self.fill(reset, 7., c.hover);
            }
            self.label(
                reset,
                "重置",
                &self.center,
                if reset_hot { c.accent } else { c.secondary },
            );
        }
        self.fill(Rect(132., 583., 680., 1.), 0., c.divider);
        self.fill(Rect(132., 651., 680., 1.), 0., c.divider);
        if panel.notice.is_none() && panel.lyric_warning.is_none() {
            self.label(
                Rect(132., 664., 680., 28.),
                "点击键位后按下新组合，按 Esc 取消。",
                &self.setting_small,
                c.secondary,
            );
        }
    }

    fn about_page(&self, panel: &Panel, view: &View, c: &Palette, dark: bool) {
        use crate::update::{Status, VERSION};

        let hot = |action| view.hover == Some(action) || view.down == Some(action);
        self.label(Rect(132., 119., 320., 26.), "个性化", &self.body, c.accent);
        self.label(
            Rect(132., 153., 360., 64.),
            "窗口主题",
            &self.setting_body,
            c.text,
        );
        self.fill(
            Rect(541., 161., 271., 42.),
            10.,
            if dark { 0x111419 } else { 0xEBEFF5 },
        );
        for (mode, rect, label) in STYLES {
            let selected = if panel.follow_system {
                mode.is_none()
            } else {
                mode == Some(panel.theme)
            };
            if selected {
                self.fill(rect, 7., if dark { 0x323E50 } else { 0xFFFFFF });
            } else if hot(Style(mode)) {
                self.fill(rect, 7., c.hover);
            }
            self.label(
                rect,
                label,
                &self.center_title,
                if selected { c.accent } else { c.secondary },
            );
        }
        self.fill(Rect(132., 214., 680., 1.), 0., c.divider);

        let (startup_note, startup_on) = match panel.startup {
            Some(Startup::Missing) => ("旧路径已失效，点击修复并开启。", false),
            Some(Startup::Other) => ("已有其他启动项，点击查看。", false),
            None => ("无法读取启动项，请检查权限。", false),
            Some(Startup::On) => ("登录 Windows 后在托盘运行。", true),
            Some(Startup::Off) => ("登录 Windows 后在托盘运行。", false),
        };
        self.settings_copy(214., "开机自启", startup_note, c);
        self.setting_toggle(
            Rect(740., 224., 70., 44.),
            startup_on,
            hot(Control(OptionRow(5))),
            c,
        );
        self.fill(Rect(132., 278., 680., 1.), 0., c.divider);

        self.label(
            Rect(132., 288., 320., 26.),
            "版本管理",
            &self.body,
            c.accent,
        );
        let banner = Rect(132., 324., 680., 138.);
        if let Ok(brush) = gradient(
            &self.target,
            [c.artwork, c.background],
            Vector2 {
                X: banner.0,
                Y: banner.1,
            },
            (banner.2, banner.3),
        ) {
            unsafe {
                self.target
                    .FillRoundedRectangle(&banner.rounded(13.), &brush);
            }
        } else {
            self.fill(banner, 13., c.artwork);
        }
        self.outline(banner.inset(0.5), 13., c.edge);
        self.settings_logo(154., 353., 46., if dark { 0x89BFFF } else { 0x84BDFF });
        self.label(
            Rect(216., 341., 380., 40.),
            "SwiftPane",
            &self.setting_heading,
            c.text,
        );
        let (detail, detail_color) = match &panel.update {
            Status::Ready => (format!("v{VERSION}　 /　 Windows 11 x64"), c.secondary),
            Status::Checking => ("正在获取最新版本信息…".to_string(), c.secondary),
            Status::Downloading(n) => (format!("正在下载 {n}%　·　完成后自动重启"), c.secondary),
            Status::Verifying => ("正在校验更新文件…".to_string(), c.secondary),
            Status::Current => (format!("已是最新版本　·　v{VERSION}"), c.secondary),
            Status::Ahead(version) => (format!("当前版本高于已发布的 v{version}"), c.secondary),
            Status::New(version) => (format!("发现新版本 v{version}，可立即更新并重启"), c.accent),
            Status::Failed(message) => (message.to_string(), c.warning),
        };
        self.label(
            Rect(216., 380., 420., 24.),
            &detail,
            &self.setting_small,
            detail_color,
        );
        if let Status::Downloading(progress) = panel.update {
            self.fill(Rect(216., 410., 300., 3.), 1.5, c.track);
            if progress > 0 {
                self.fill(
                    Rect(216., 410., 300. * progress as f32 / 100., 3.),
                    1.5,
                    c.accent,
                );
            }
        }
        if panel.update.available() {
            self.update_dot(374., 364., if dark { 0x273646 } else { 0xEDF4FC });
        }
        let update_enabled = CheckUpdate.enabled(panel);
        let update_hot = hot(CheckUpdate) && update_enabled;
        self.fill(
            Rect(677., 362., 114., 46.),
            8.,
            if !update_enabled {
                c.track
            } else if update_hot {
                c.accent_hover
            } else {
                c.accent
            },
        );
        self.label(
            Rect(677., 362., 114., 46.),
            match panel.update {
                Status::Checking => "检查中…",
                Status::Downloading(_) => "下载中…",
                Status::Verifying => "校验中…",
                Status::New(_) => "更新并重启",
                Status::Failed(_) => "重试",
                _ => "检查更新",
            },
            &self.center_title,
            if update_enabled {
                c.on_accent
            } else {
                c.secondary
            },
        );
        self.label(
            Rect(154., 420., 64., 34.),
            "更新源",
            &self.setting_small,
            c.secondary,
        );
        self.fill(
            UPDATE_SOURCE_PANEL,
            10.,
            if dark { 0x111419 } else { 0xEBEFF5 },
        );
        let source_enabled = !panel.update.busy();
        for (source, rect) in UPDATE_SOURCES {
            let selected = panel.update_source == source;
            let action = UpdateSource(source);
            if selected {
                self.fill(rect, 7., if dark { 0x323E50 } else { 0xFFFFFF });
            } else if source_enabled && hot(action) {
                self.fill(rect, 7., c.hover);
            }
            self.label(
                rect,
                source.label(),
                &self.center_title,
                if !source_enabled {
                    c.disabled
                } else if selected {
                    c.accent
                } else {
                    c.secondary
                },
            );
        }
        self.fill(Rect(132., 470., 680., 1.), 0., c.divider);
        self.settings_copy(
            470.,
            "启动时自动检查更新",
            "发现新版本时显示红点，手动确认后下载",
            c,
        );
        self.setting_toggle(
            Rect(740., 480., 70., 44.),
            panel.auto_check,
            hot(AutoCheck),
            c,
        );
        self.fill(Rect(132., 534., 680., 1.), 0., c.divider);

        self.label(
            Rect(132., 544., 320., 26.),
            "项目资源",
            &self.body,
            c.accent,
        );
        for (action, rect, label) in [
            (Repository, Rect(125., 582., 694., 64.), "GitHub 项目主页"),
            (Releases, Rect(125., 646., 694., 64.), "发布记录与下载"),
        ] {
            let hot = hot(action);
            if hot {
                self.fill(rect.inset(4.), 8., c.hover);
            }
            self.label(
                Rect(132., rect.1, 560., rect.3),
                label,
                &self.setting_body,
                c.text,
            );
            self.label(
                Rect(788., rect.1, 24., rect.3),
                "\u{e8a7}",
                &self.small,
                if hot { c.accent } else { c.secondary },
            );
        }
        self.fill(Rect(132., 582., 680., 1.), 0., c.divider);
        self.fill(Rect(132., 646., 680., 1.), 0., c.divider);
        self.fill(Rect(132., 710., 680., 1.), 0., c.divider);
        if panel.notice.is_none() {
            self.label(
                Rect(132., 724., 680., 34.),
                "自动源优先镜像并回退 GitHub；更新文件始终校验 SHA-256 与 x64 头。",
                &self.setting_small,
                c.secondary,
            );
        }
    }

    pub fn preferences(&self, dc: HDC, rect: &RECT, scale: f32, p: &Panel, v: &View) -> Result<()> {
        let c = settings_palette(p.theme);
        let dark = p.theme == Theme::Dark;
        let sidebar = if dark { 0x16181D } else { 0xF3F6FA };
        let selected = if dark { 0x253955 } else { 0xDDEBFA };
        unsafe {
            self.target.BindDC(dc, rect)?;
            self.target.SetDpi(scale * 96., scale * 96.);
            self.target.BeginDraw();
            self.target
                .SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            self.target.Clear(Some(&color(c.background)));
        }
        self.fill(Rect(0., 0., 96., H as f32), 0., sidebar);
        self.fill(Rect(96., 0., 1., H as f32), 0., c.divider);
        self.settings_logo(28., 24., 40., if dark { 0x89BFFF } else { 0x84BDFF });
        let row = v.indicator.unwrap_or(v.tab as f32);
        self.fill(Rect(9., 106. + row * 89., 78., 79.), 12., selected);
        self.label(
            Rect(132., 18., 360., 34.),
            "SwiftPane　 /　 设置",
            &self.setting_body,
            c.secondary,
        );
        self.label(
            Rect(132., 54., 500., 48.),
            SECTIONS[v.tab.min(SECTIONS.len() - 1)].2,
            &self.setting_heading,
            c.text,
        );
        match v.tab {
            GENERAL => self.general_page(p, v, c),
            DEVICES => self.devices_page(p, v, c),
            LYRICS => self.lyrics_page(p, v, c),
            _ => self.about_page(p, v, c, dark),
        }
        self.settings_actions(p, v, c, dark);
        if let Some(focus) = v.focus.filter(|action| !action.is_slider()) {
            if let Some((_, control)) = controls_for(v.tab).iter().find(|(a, _)| *a == focus) {
                self.outline(control.inset(3.), 8., c.accent);
            }
        }
        let message = p.notice.or_else(|| {
            matches!(v.tab, GENERAL | LYRICS)
                .then_some(p.lyric_warning)
                .flatten()
        });
        if let Some(message) = message {
            self.label(
                Rect(
                    132.,
                    match v.tab {
                        LYRICS => 727.,
                        ABOUT => 724.,
                        _ => 708.,
                    },
                    680.,
                    32.,
                ),
                message,
                &self.setting_small,
                c.warning,
            );
        }
        self.outline(Rect(0.5, 0.5, W as f32 - 1., H as f32 - 1.), 18., c.edge);
        unsafe { self.target.EndDraw(None, None) }
    }
}

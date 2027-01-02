use crate::{
    devices::{Change, State},
    media::Action,
};

// All layout measurements are logical pixels. Scale once at the window boundary.
pub const WIDTH: i32 = 382;
pub const HEIGHT: i32 = 448;
pub const MEDIA_CARD: Rect = Rect(18., 66., 346., 98.);
pub const SLIDERS_CARD: Rect = Rect(18., 260., 346., 170.);
pub const MIXER_CARD: Rect = Rect(18., 66., 346., 96.);
pub const APPS_CARD: Rect = Rect(18., 176., 346., 254.);
pub const RADIO_CARD: Rect = Rect(18., 66., 346., 66.);
pub const DEVICES_CARD: Rect = Rect(18., 146., 346., 284.);

pub const APP_ROW: f32 = 60.;
pub const APP_VIEW: Rect = Rect(
    APPS_CARD.0,
    APPS_CARD.1 + 7.,
    APPS_CARD.2,
    APPS_CARD.3 - 14.,
);
pub const LEFT: f32 = 40.0;
pub const RIGHT: f32 = WIDTH as f32 - LEFT;

pub const MIX_LEFT: f32 = 74.;
pub const MIX_RIGHT: f32 = 300.;

#[derive(Default, Clone, Copy, Debug, Eq, PartialEq)]
pub enum Page {
    #[default]
    Home,

    Mixer,
    Outputs,
    Bluetooth,
    Wifi,
}

impl Page {
    pub fn back(self) -> Page {
        if self == Page::Outputs {
            Page::Mixer
        } else {
            Page::Home
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            Page::Home => "快捷设置",
            Page::Mixer => "音量合成器",
            Page::Outputs => "输出设备",
            Page::Bluetooth => "蓝牙",
            Page::Wifi => "WLAN",
        }
    }
    pub fn capacity(self) -> usize {
        if self == Page::Mixer { 4 } else { 5 }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Item {
    Power,
    Appearance,
    Settings,
    OptionRow(u8),

    ProfilePrev,
    ProfileNext,
    ProfileEdit,
    ProfileGuide,
    ProfileFolder,
    ProfileNew,
    ProfileReload,

    SystemLink,
    Previous,
    Play,
    OpenTrack,
    Next,
    Wifi,
    Bluetooth,
    Sound,
    Mute,
    Volume,
    Display,
    Brightness,
    OpenMixer,
    Back,
    PageUp,
    PageDown,
    Outputs,
    MasterMute,
    MasterVolume,
    AppMute(u64, usize),
    AppVolume(u64, usize),
    ChooseOutput(u64, usize),
    Radio,
    Scan,
    ManageBlocked,
    BlockDevice(u64, usize, bool),
    LinkBluetooth(u64, usize),
    Pair(u64, usize, bool),
    LinkWifi(u64, usize),
}
use Item::*;

pub const ITEMS: [Item; 15] = [
    Power, Appearance, Settings, OpenTrack, Previous, Play, Next, Wifi, Bluetooth, Sound, Mute,
    OpenMixer, Volume, Display, Brightness,
];

#[derive(Clone, Copy, Debug, Default)]
pub struct Rect(pub f32, pub f32, pub f32, pub f32);

impl Rect {
    pub fn center_y(self) -> f32 {
        self.1 + self.3 / 2.
    }
    pub fn inset(self, amount: f32) -> Self {
        Self(
            self.0 + amount,
            self.1 + amount,
            self.2 - amount * 2.,
            self.3 - amount * 2.,
        )
    }
    pub(crate) fn contains(self, x: f32, y: f32) -> bool {
        x >= self.0 && x < self.0 + self.2 && y >= self.1 && y < self.1 + self.3
    }
}

impl Item {
    pub fn bounds(self) -> Rect {
        match self {
            OpenMixer => Rect(62., 269., 290., 34.),
            OptionRow(_) | ProfilePrev | ProfileNext | ProfileEdit | ProfileGuide
            | ProfileFolder | ProfileNew | ProfileReload | SystemLink => Rect(0., 0., 0., 0.),
            Back => Rect(15., 14., 38., 38.),
            PageUp => Rect(175., 14., 30., 38.),
            PageDown => Rect(245., 14., 30., 38.),
            Outputs => Rect(25., 73., 332., 36.),
            MasterMute => Rect(25., 110., 36., 40.),
            MasterVolume => Rect(62., 110., 252., 40.),
            AppMute(_, row) => Rect(25., APPS_CARD.1 + 11. + row as f32 * APP_ROW, 36., 50.),
            AppVolume(_, row) => Rect(62., APPS_CARD.1 + 34. + row as f32 * APP_ROW, 252., 28.),
            Radio => Rect(292., 79., 60., 40.),
            ManageBlocked => Rect(166., 79., 78., 40.),
            Scan => Rect(246., 79., 40., 40.),
            LinkBluetooth(_, row) => Rect(24., DEVICES_CARD.1 + 7. + row as f32 * 54., 269., 52.),
            Pair(_, row, true) => Rect(238., DEVICES_CARD.1 + 7. + row as f32 * 54., 55., 52.),
            BlockDevice(_, row, _) | Pair(_, row, false) => {
                Rect(294., DEVICES_CARD.1 + 7. + row as f32 * 54., 62., 52.)
            }
            ChooseOutput(_, row) | LinkWifi(_, row) => {
                Rect(24., DEVICES_CARD.1 + 7. + row as f32 * 54., 334., 52.)
            }
            Power => Rect(198., 14., 80., 38.),
            Appearance => Rect(286., 14., 36., 38.),
            Settings => Rect(328., 14., 36., 38.),
            Previous => Rect(232., MEDIA_CARD.center_y() - 21., 36., 42.),
            OpenTrack => Rect(24., MEDIA_CARD.1 + 6., 208., MEDIA_CARD.3 - 12.),
            Play => Rect(271., MEDIA_CARD.center_y() - 21., 42., 42.),
            Next => Rect(316., MEDIA_CARD.center_y() - 21., 36., 42.),
            Wifi => Rect(18., 180., 110., 64.),
            Bluetooth => Rect(136., 180., 110., 64.),
            Sound => Rect(254., 180., 110., 64.),
            Mute => Rect(25., 269., 36., 34.),
            Volume => Rect(26., 303., 330., 34.),
            Display => Rect(25., 354., 36., 34.),
            Brightness => Rect(26., 388., 330., 34.),
        }
    }
    pub fn uri(self, page: Page) -> Option<&'static str> {
        Some(match self {
            Power => "ms-settings:powersleep",
            SystemLink => match page {
                Page::Home => "ms-settings:",
                Page::Mixer | Page::Outputs => "ms-settings:sound",
                Page::Bluetooth => "ms-settings:bluetooth",
                Page::Wifi => "ms-settings:network-wifi",
            },
            Display => "ms-settings:display",
            _ => return None,
        })
    }
    pub fn is_slider(self) -> bool {
        matches!(self, Volume | Brightness | MasterVolume | AppVolume(..))
    }
}

#[derive(Default)]
pub struct Panel {
    pub mixer_shortcut: crate::shortcut::Shortcut,
    pub lyrics: crate::lyrics::Preferences,
    pub lyric_warning: Option<&'static str>,

    pub auto_check: bool,
    pub update_source: crate::update::Source,
    pub update: crate::update::Status,
    pub curve: Curve,
    pub(crate) mute_frames: std::collections::HashMap<u64, (f32, std::time::Instant)>,
    pub page: Page,

    pub mixer_default: bool,
    pub takeover: [bool; 3],
    pub blocked: crate::blocklist::Blocklist,
    pub startup: Option<crate::integration::Startup>,
    pub offset: usize,
    pub scroll: f32,
    pub art_transition: Option<(std::time::Instant, Option<crate::media::Art>)>,
    pub library: crate::profiles::Library,
    pub display_instance: Option<String>,
    pub follow_system: bool,
    pub theme: crate::theme::Theme,
    pub state: State,
    pub hover: Option<Item>,
    pub pressed: Option<Item>,
    pub focus: Option<Item>,
    pub notice: Option<&'static str>,
    pub pending: Option<Change>,
    pub link_started: Option<std::time::Instant>,
}

impl Panel {
    pub fn fading(&self) -> bool {
        self.page == Page::Home
            && self
                .art_transition
                .as_ref()
                .is_some_and(|(start, _)| start.elapsed().as_millis() < 200)
    }

    pub fn link_animation(&self) -> Option<(u64, f32)> {
        let id = match (self.page, self.pending) {
            (Page::Wifi, Some(Change::WifiLink(id, _)))
            | (Page::Bluetooth, Some(Change::BluetoothLink(id, _))) => id,
            _ => return None,
        };
        Some((id, self.link_started?.elapsed().as_secs_f32()))
    }

    pub fn animate_mutes(&mut self, now: std::time::Instant) -> bool {
        let Some(m) = self.state.mix.as_ref().filter(|_| self.page == Page::Mixer) else {
            self.mute_frames.clear();
            return false;
        };
        self.mute_frames
            .retain(|id, _| m.sessions.iter().any(|s| s.id == *id));
        let mut moving = false;
        for s in &m.sessions {
            let goal = s.muted as u8 as f32;
            let entry = self.mute_frames.entry(s.id).or_insert((goal, now));
            let step = now
                .saturating_duration_since(entry.1)
                .as_secs_f32()
                .min(0.033)
                / 0.52;
            entry.0 += (goal - entry.0).clamp(-step, step);
            entry.1 = now;
            moving |= entry.0 != goal;
        }
        moving
    }
    pub fn mute_progress(&self, id: u64, muted: bool) -> f32 {
        let t = self
            .mute_frames
            .get(&id)
            .map_or(muted as u8 as f32, |x| x.0);
        t * t * (3. - 2. * t)
    }
    pub fn navigate(&mut self, page: Page) {
        self.mute_frames.clear();
        self.page = page;
        self.offset = 0;
        self.scroll = 0.;
        self.pressed = None;
        self.hover = None;
        self.focus = None;
        self.notice = None;
        self.pending = None;
    }
    // WLAN and device changes can complete after their request is accepted.
    // Keep the progress text until a fresh snapshot actually shows the target.
    pub fn reconcile(&mut self) {
        let done = match self.pending {
            Some(Change::Output(id)) => self
                .state
                .mix
                .as_ref()
                .is_some_and(|m| m.devices.iter().any(|d| d.id == id && d.current)),
            Some(Change::BluetoothPower(on)) => self
                .state
                .bluetooth
                .as_ref()
                .is_some_and(|b| b.enabled == on),
            Some(Change::BluetoothLink(id, on)) => self
                .state
                .bluetooth
                .as_ref()
                .is_some_and(|b| b.devices.iter().any(|d| d.id == id && d.connected == on)),
            Some(Change::WifiPower(on)) => {
                self.state.wifi.as_ref().is_some_and(|w| w.enabled == on)
            }
            Some(Change::WifiLink(id, on)) => self
                .state
                .wifi
                .as_ref()
                .is_some_and(|w| w.networks.iter().any(|n| n.id == id && n.connected == on)),
            _ => false,
        };
        if done {
            self.notice = None;
            self.pending = None;
        }
        self.turn(0);
        if self.focus.is_some_and(|i| !self.items().contains(&i)) {
            self.focus = None;
        }
    }
    pub fn len(&self) -> usize {
        match self.page {
            Page::Home => 0,
            Page::Mixer => self.state.mix.as_ref().map_or(0, |m| m.sessions.len()),
            Page::Outputs => self.state.mix.as_ref().map_or(0, |m| m.devices.len()),
            Page::Bluetooth => self
                .state
                .bluetooth
                .as_ref()
                .filter(|b| b.enabled)
                .map_or(0, |b| b.devices.len()),
            Page::Wifi => self
                .state
                .wifi
                .as_ref()
                .filter(|w| w.enabled && !w.denied)
                .map_or(0, |w| w.networks.len()),
        }
    }
    pub fn max_scroll(&self) -> f32 {
        (self.len() as f32 * APP_ROW - APP_VIEW.3).max(0.)
    }
    pub fn scroll_by(&mut self, delta: f32) {
        let pos = (self.scroll + delta).clamp(0., self.max_scroll());
        if pos != self.scroll {
            self.scroll = pos;
            self.hover = None;
            self.focus = None;
            self.pressed = None;
        }
    }
    pub fn bounds(&self, i: Item) -> Rect {
        let mut r = i.bounds();
        if matches!(i, AppMute(..) | AppVolume(..)) {
            r.1 -= self.scroll;
        }
        r
    }
    pub fn pages(&self) -> usize {
        if self.page == Page::Mixer {
            return 1;
        }
        self.len().div_ceil(self.page.capacity()).max(1)
    }
    pub fn page_no(&self) -> usize {
        self.offset / self.page.capacity()
    }
    pub fn turn(&mut self, delta: i32) {
        if self.page == Page::Mixer {
            self.scroll_by(delta as f32 * APP_ROW * 3.);
            return;
        }
        let target = (self.page_no() as i32 + delta).clamp(0, self.pages() as i32 - 1) as usize;
        if target != self.page_no() {
            self.offset = target * self.page.capacity();
            self.hover = None;
            self.focus = None;
            self.pressed = None;
        }
    }
    pub fn items(&self) -> Vec<Item> {
        if self.page == Page::Home {
            return ITEMS.to_vec();
        }
        let mut items = vec![Back];
        if self.pages() > 1 && self.notice.is_none() {
            items.extend([PageUp, PageDown]);
        }
        items.extend([Appearance, Settings]);
        match self.page {
            Page::Mixer => {
                items.extend([Outputs, MasterMute, MasterVolume]);
                if let Some(m) = &self.state.mix {
                    for (row, s) in m.sessions.iter().enumerate() {
                        items.extend([AppMute(s.id, row), AppVolume(s.id, row)]);
                    }
                }
            }
            Page::Outputs => {
                if let Some(m) = &self.state.mix {
                    for (row, d) in m.devices.iter().skip(self.offset).take(5).enumerate() {
                        items.push(ChooseOutput(d.id, row));
                    }
                }
            }
            Page::Bluetooth => {
                items.push(ManageBlocked);
                if let Some(b) = &self.state.bluetooth {
                    if b.can_toggle {
                        items.push(Radio);
                    }
                    if b.enabled {
                        items.push(Scan);
                        for (row, d) in b.devices.iter().skip(self.offset).take(5).enumerate() {
                            if !d.nearby || !self.blocked.contains(d.address) {
                                items.push(Pair(d.id, row, d.nearby));
                            }
                            if d.nearby {
                                if let Some(mac) = d.address {
                                    items.push(BlockDevice(
                                        mac,
                                        row,
                                        self.blocked.contains(d.address),
                                    ));
                                }
                            } else if d.can_connect {
                                items.push(LinkBluetooth(d.id, row));
                            }
                        }
                    }
                }
            }
            Page::Wifi => {
                if let Some(w) = &self.state.wifi {
                    if w.can_toggle {
                        items.push(Radio);
                    }
                    if w.enabled && !w.denied {
                        items.push(Scan);
                        for (row, n) in w.networks.iter().skip(self.offset).take(5).enumerate() {
                            if n.connected || n.saved {
                                items.push(LinkWifi(n.id, row));
                            }
                        }
                    }
                }
            }
            Page::Home => {}
        }
        items
    }
    pub fn brightness(&self) -> Option<u8> {
        if self.display_instance != self.state.brightness_source {
            return None;
        }
        self.state.brightness
    }

    pub fn enabled(&self, item: Item) -> bool {
        match item {
            OpenTrack => self
                .state
                .track
                .as_ref()
                .is_some_and(|t| !t.source.is_empty()),
            Play | Previous | Next => self.state.track.is_some(),
            Mute | Volume | MasterMute | MasterVolume => self.state.audio.is_some(),
            ProfilePrev => self.library.index > 0,
            ProfileNext => self.library.index + 1 < self.library.entries.len(),
            ProfileEdit => !self.library.entries.is_empty(),
            ProfileNew => self
                .display_instance
                .as_deref()
                .and_then(crate::profiles::model)
                .is_some(),
            PageUp => self.offset > 0,
            PageDown => self.page_no() + 1 < self.pages(),
            Brightness => self.brightness().is_some(),
            _ => true,
        }
    }
    pub fn hit(&self, x: f32, y: f32) -> Option<Item> {
        self.items().into_iter().find(|i| {
            self.enabled(*i)
                && (!matches!(i, AppMute(..) | AppVolume(..)) || APP_VIEW.contains(x, y))
                && self.bounds(*i).contains(x, y)
        })
    }
    pub fn tab(&mut self, reverse: bool) {
        let mut items: Vec<_> = self
            .items()
            .into_iter()
            .filter(|i| self.enabled(*i))
            .collect();
        if reverse {
            items.reverse();
        }
        let next = items
            .iter()
            .position(|i| Some(*i) == self.focus)
            .map_or(0, |i| (i + 1) % items.len());
        if let AppMute(_, row) | AppVolume(_, row) = items[next] {
            let top = row as f32 * APP_ROW;
            self.scroll = self.scroll.clamp(top + APP_ROW - APP_VIEW.3, top);
        }
        self.focus = Some(items[next]);
    }

    pub fn click(&mut self, item: Item) -> Option<Change> {
        if !self.enabled(item) {
            return None;
        }
        Some(match item {
            Mute | MasterMute => {
                let sound = self.state.audio.as_mut()?;
                sound.muted = !sound.muted;
                Change::Mute
            }
            Previous => Change::Media(Action::Previous),
            Play => return self.state.toggle_playback(),
            AppMute(id, _) => {
                let s = self
                    .state
                    .mix
                    .as_mut()?
                    .sessions
                    .iter_mut()
                    .find(|s| s.id == id)?;
                s.muted = !s.muted;
                Change::AppMute(id)
            }
            ChooseOutput(id, _) => Change::Output(id),
            Radio => match self.page {
                Page::Bluetooth => Change::BluetoothPower(!self.state.bluetooth.as_ref()?.enabled),
                Page::Wifi => Change::WifiPower(!self.state.wifi.as_ref()?.enabled),
                _ => return None,
            },
            Scan if self.page == Page::Bluetooth => Change::Discover(true),
            Pair(id, _, on) => Change::Pair(id, on),
            Scan => Change::Scan,
            LinkBluetooth(id, _) => {
                let d = self
                    .state
                    .bluetooth
                    .as_ref()?
                    .devices
                    .iter()
                    .find(|d| d.id == id && d.can_connect)?;
                Change::BluetoothLink(id, !d.connected)
            }
            LinkWifi(id, _) => {
                let n = self
                    .state
                    .wifi
                    .as_ref()?
                    .networks
                    .iter()
                    .find(|n| n.id == id && (n.connected || n.saved))?;
                Change::WifiLink(id, !n.connected)
            }
            Next => Change::Media(Action::Next),
            _ => return None,
        })
    }

    pub fn step(&mut self, item: Item, delta: i32) -> Option<Change> {
        let level = match item {
            Volume | Mute | MasterVolume | MasterMute => {
                self.state.audio.as_ref()?.position(self.curve)
            }
            AppVolume(id, _) | AppMute(id, _) => self.curve.position(
                self.state
                    .mix
                    .as_ref()?
                    .sessions
                    .iter()
                    .find(|s| s.id == id)?
                    .level,
            ),
            Brightness | Display => self.brightness()?,
            _ => return None,
        };
        self.set(item, (i32::from(level) + delta).clamp(0, 100) as u8)
    }

    pub fn drag(&mut self, item: Item, x: f32) -> Option<Change> {
        let (left, right) = if matches!(item, MasterVolume | AppVolume(..)) {
            (MIX_LEFT, MIX_RIGHT)
        } else {
            (LEFT, RIGHT)
        };
        self.set(
            item,
            ((x - left) / (right - left) * 100.).round().clamp(0., 100.) as u8,
        )
    }

    fn set(&mut self, item: Item, n: u8) -> Option<Change> {
        match item {
            AppVolume(id, _) | AppMute(id, _) => {
                let s = self
                    .state
                    .mix
                    .as_mut()?
                    .sessions
                    .iter_mut()
                    .find(|s| s.id == id)?;
                let n = self.curve.gain(n);
                if s.level == n && !(s.muted && n > 0) {
                    return None;
                }
                s.level = n;
                if n > 0 {
                    s.muted = false;
                }
                Some(Change::AppLevel(id, n))
            }
            Volume | Mute | MasterVolume | MasterMute => {
                let sound = self.state.audio.as_mut()?;
                if sound.position(self.curve) == n && !(sound.muted && n > 0) {
                    return None;
                }
                let mode = if sound.range_db == 0 {
                    Curve::System
                } else {
                    self.curve
                };
                sound.preview(mode, n);
                if n > 0 {
                    sound.muted = false;
                }
                Some(Change::Volume(n, mode))
            }
            Brightness | Display => {
                if self.brightness()? == n {
                    return None;
                }
                self.state.brightness = Some(n);
                Some(Change::Brightness(n))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixer_scroll_and_session_identity() {
        let mut p = Panel::default();
        p.state.mix = Some(crate::mixer::Mix {
            sessions: (10..15)
                .map(|id| crate::mixer::Session {
                    id,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        });
        assert_eq!(p.hit(157., 286.), Some(OpenMixer));
        p.navigate(Page::Mixer);
        assert_eq!(p.hit(120., 197.), None);
        assert_eq!(p.hit(100., 224.), Some(AppVolume(10, 0)));
        assert_eq!(p.hit(43., 212.), Some(AppMute(10, 0)));
        assert_eq!(p.pages(), 1);
        p.scroll_by(24.);
        assert_eq!(p.hit(100., 200.), Some(AppVolume(10, 0)));
        assert_eq!(p.hit(100., 260.), Some(AppVolume(11, 1)));
        p.scroll_by(200.);
        assert_eq!(p.scroll, 60.);
        assert_eq!(p.hit(100., 404.), Some(AppVolume(14, 4)));
        assert_eq!(
            p.drag(AppVolume(14, 4), MIX_RIGHT),
            Some(Change::AppLevel(14, 1_000_000))
        );
        assert_eq!(p.click(AppMute(14, 4)), Some(Change::AppMute(14)));
        p.state.mix.as_mut().unwrap().sessions.pop();
        p.turn(0);
        assert_eq!(p.scroll, 0.);
        assert_eq!(p.drag(AppVolume(14, 4), MIX_LEFT), None);
        assert_eq!(p.state.mix.unwrap().sessions[0].level, 0);
    }
    #[test]
    fn primary_tiles_do_not_launch_settings() {
        for i in [Settings, Sound, OpenMixer, Wifi, Bluetooth] {
            assert_eq!(i.uri(Page::Home), None);
        }
        assert_eq!(Page::Outputs.back(), Page::Mixer);
        assert_eq!(Page::Mixer.back(), Page::Home);
    }
    #[test]
    fn settings_links_keep_context() {
        assert_eq!(SystemLink.uri(Page::Outputs), Some("ms-settings:sound"));
        assert_eq!(SystemLink.uri(Page::Wifi), Some("ms-settings:network-wifi"));
    }
    #[test]
    fn external_display_cannot_adjust_internal_brightness() {
        let mut p = Panel::default();
        p.state.brightness = Some(70);
        p.state.brightness_source = Some("internal".into());
        p.display_instance = Some("external".into());
        assert!(!p.enabled(Brightness));
        assert_eq!(p.drag(Brightness, 100.), None);
        assert_eq!(p.step(Display, -5), None);
        assert_eq!(p.step(Brightness, 5), None);
        assert_eq!(p.state.brightness, Some(70));
        p.display_instance = Some("internal".into());
        assert!(p.enabled(Brightness));
    }
    #[test]
    fn slider_clamps_and_skips_repeats() {
        let mut p = Panel::default();
        p.state.brightness = Some(25);
        assert_eq!(p.drag(Brightness, -10.), Some(Change::Brightness(0)));
        assert_eq!(
            p.drag(Brightness, WIDTH as f32 / 2.),
            Some(Change::Brightness(50))
        );
        assert_eq!(p.drag(Brightness, WIDTH as f32 / 2.), None);
        assert_eq!(p.drag(Brightness, 390.), Some(Change::Brightness(100)));
        assert_eq!(p.step(Brightness, 5), None);
    }
    #[test]
    fn unsupported_devices_are_skipped() {
        let mut p = Panel::default();
        assert_eq!(p.hit(150., 405.), None);
        assert_eq!(p.hit(290., 115.), None);
        assert_eq!(p.step(Volume, 5), None);
        p.tab(true);
        assert_eq!(p.focus, Some(Display));
        p.tab(false);
        assert_eq!(p.focus, Some(Power));
    }
}
#[test]
fn mute_motion_reverses_without_jumping() {
    use std::time::{Duration, Instant};
    let mut p = Panel::default();
    p.navigate(Page::Mixer);
    p.state.mix = Some(crate::mixer::Mix {
        sessions: vec![crate::mixer::Session {
            id: 1,
            ..Default::default()
        }],
        ..Default::default()
    });
    let t = Instant::now();
    assert!(!p.animate_mutes(t));
    p.click(AppMute(1, 0));
    for n in 1..=10 {
        assert!(p.animate_mutes(t + Duration::from_millis(n * 26)));
    }
    let v = p.mute_progress(1, true);
    assert!((v - 0.5).abs() < 0.01);
    p.click(AppMute(1, 0));
    assert_eq!(p.mute_progress(1, false), v);
    for n in 11..=22 {
        p.animate_mutes(t + Duration::from_millis(n * 26));
    }
    assert_eq!(p.mute_progress(1, false), 0.);
}
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Curve {
    #[default]
    System,
    Perceptual,
    Log,
}
impl Curve {
    pub fn key(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Perceptual => "perceptual",
            Self::Log => "log",
        }
    }
    pub fn load(path: &std::path::Path) -> Self {
        match std::fs::read_to_string(path.with_file_name("curve.txt"))
            .unwrap_or_default()
            .trim()
        {
            "perceptual" => Self::Perceptual,
            "log" | "db" => Self::Log,
            _ => Self::System,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::System => "系统默认",
            Self::Perceptual => "感知音量",
            Self::Log => "对数音量",
        }
    }
    #[cfg(test)]
    pub fn next(self) -> Self {
        match self {
            Self::System => Self::Perceptual,
            Self::Perceptual => Self::Log,
            Self::Log => Self::System,
        }
    }
    // Millionths of linear gain preserve sub-percent steps across Core Audio reads.
    pub fn gain(self, n: u8) -> u32 {
        if n == 0 {
            return 0;
        }
        let x = n.min(100) as f64 / 100.;
        let g = match self {
            Self::System => x,
            Self::Perceptual => x * x,
            Self::Log => 10f64.powf(3. * (x - 1.)),
        };
        (g * 1e6).round() as u32
    }
    pub fn position(self, g: u32) -> u8 {
        if g == 0 {
            return 0;
        }
        let x = g as f64 / 1e6;
        let v = match self {
            Self::System => x,
            Self::Perceptual => x.sqrt(),
            Self::Log => 1. + x.log10() / 3.,
        };
        (v * 100.).round().clamp(1., 100.) as u8
    }
}
#[test]
fn curves_round_trip() {
    for mode in [Curve::System, Curve::Perceptual, Curve::Log] {
        for n in 0..=100 {
            assert_eq!(mode.position(mode.gain(n)), n);
        }
    }
    assert_eq!(Curve::Log.gain(50), 31623);
    assert_eq!(Curve::System.next().next().next(), Curve::System);
}

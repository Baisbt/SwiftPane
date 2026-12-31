use crate::{
    audio::{Audio, Sound},
    bluetooth::{Bluetooth, BluetoothInfo},
    brightness::Screen,
    icons::Icons,
    media::{Action, Media, Track},
    mixer::{Mix, Mixer},
    panel::Page,
    wifi::{Wifi, WifiInfo},
};
use std::{
    sync::mpsc::{Receiver, Sender, channel},
    thread,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    System::{
        Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS},
        WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    },
    UI::WindowsAndMessaging::{PostMessageW, WM_APP},
};

pub const UPDATED: u32 = WM_APP + 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Volume(u8, crate::panel::Curve),
    Mute,
    Brightness(u8),
    Screen(usize),
    Media(Action),
    AppLevel(u64, u32),
    AppMute(u64),
    Output(u64),
    Discover(bool),
    Pair(u64, bool),
    BluetoothPower(bool),
    BluetoothLink(u64, bool),
    WifiPower(bool),
    WifiLink(u64, bool),
    Scan,
}

impl Change {
    fn replaces(self, earlier: Self) -> bool {
        use Change::*;
        if let (AppLevel(a, _), AppLevel(b, _)) = (self, earlier) {
            return a == b;
        }
        matches!(
            (self, earlier),
            (Volume(..), Volume(..)) | (Brightness(_), Brightness(_))
        )
    }
}

// Keep slider feedback local. A slow WMI reply must never jump the thumb
// back to an earlier position or hold up Core Audio or media controls.
struct Worker {
    // Keep the receiver dormant until the first request for this device.
    launch: Option<Box<dyn FnOnce() + Send>>,
    requests: Sender<Option<Change>>,
    pending: usize,
}

enum Sample {
    Audio(Option<Sound>),
    Brightness(Option<(u8, String, crate::profiles::Mode, u8)>),
    Media(Option<Track>),
    Mixer(Option<Mix>, Icons),
    Bluetooth(Option<BluetoothInfo>),
    Wifi(Option<WifiInfo>),
}
struct Reply {
    count: usize,
    sample: Sample,
    failed: bool,
}

impl Worker {
    fn start<D: 'static>(
        window: HWND,
        results: &Sender<Reply>,
        create: fn() -> Option<D>,
        update: fn(&D, Change) -> bool,
        read: impl FnMut(Option<&D>) -> Sample + Send + 'static,
    ) -> Self {
        Self::start_targeted(window, results, move |_| create(), update, read)
    }

    fn start_targeted<D: 'static>(
        window: HWND,
        results: &Sender<Reply>,
        create: impl Fn(usize) -> Option<D> + Send + 'static,
        update: fn(&D, Change) -> bool,
        mut read: impl FnMut(Option<&D>) -> Sample + Send + 'static,
    ) -> Self {
        let (requests, queue) = channel::<Option<Change>>();
        let results = results.clone();
        let hwnd = window.0 as usize;
        let run = move || {
            let initialized = unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_ok();
            let mut device = None;
            let mut retry_at = None;
            let mut target = 0;
            while let Ok(first) = queue.recv() {
                let mut count = 0;
                let mut batch: Vec<Change> = Vec::new();
                for command in std::iter::once(first).chain(queue.try_iter()) {
                    count += 1;
                    if let Some(Change::Screen(id)) = command {
                        batch.clear();
                        target = id;
                        device = None;
                        retry_at = None;
                    } else if let Some(command) = command {
                        if batch.last().is_some_and(|&prev| command.replaces(prev)) {
                            batch.pop();
                        }
                        batch.push(command);
                    }
                }
                let waiting = retry_at.is_some_and(|t| std::time::Instant::now() < t);
                if device.is_none() && initialized && !waiting {
                    device = create(target);
                }
                let mut failed = false;
                for change in batch {
                    failed |= !device.as_ref().is_some_and(|d| update(d, change));
                }
                let mut sample = read(device.as_ref());
                if matches!(sample, Sample::Brightness(_))
                    && device.is_some()
                    && (failed || matches!(sample, Sample::Brightness(None)))
                {
                    sample = Sample::Brightness(None);
                    retry_at = Some(std::time::Instant::now() + std::time::Duration::from_secs(30));
                }
                if matches!(
                    sample,
                    Sample::Brightness(None)
                        | Sample::Audio(None)
                        | Sample::Bluetooth(None)
                        | Sample::Wifi(None)
                        | Sample::Mixer(None, _)
                ) {
                    device = None;
                }
                if results
                    .send(Reply {
                        sample,
                        count,
                        failed,
                    })
                    .is_err()
                {
                    break;
                }
                unsafe {
                    let _ = PostMessageW(Some(HWND(hwnd as _)), UPDATED, WPARAM(0), LPARAM(0));
                }
            }
            drop(device);
            if initialized {
                unsafe { RoUninitialize() };
            }
        };
        Self {
            launch: Some(Box::new(run)),
            requests,
            pending: 0,
        }
    }
    fn send(&mut self, command: Option<Change>) {
        if (self.pending == 0 || command.is_some()) && self.requests.send(command).is_ok() {
            self.pending += 1;
            if let Some(run) = self.launch.take() {
                thread::spawn(run);
            }
        }
    }
}

#[derive(Default, PartialEq, Eq, Clone)]
pub struct State {
    pub audio: Option<Sound>,
    pub brightness: Option<u8>,
    pub screen_info: Option<(crate::profiles::Mode, u8)>,
    pub brightness_source: Option<String>,
    pub track: Option<Track>,
    pub power: Option<(Option<u8>, bool)>,
    pub mix: Option<Mix>,
    pub icons: Icons,
    pub bluetooth: Option<BluetoothInfo>,
    pub wifi: Option<WifiInfo>,
    pub mixer_ready: bool,
    pub bluetooth_ready: bool,
    pub wifi_ready: bool,
    pub playback_intent: Option<(bool, Instant)>,
}

impl State {
    pub fn toggle_playback(&mut self) -> Option<Change> {
        let track = self.track.as_mut()?;
        track.playing = !track.playing;
        self.playback_intent = Some((track.playing, Instant::now()));
        Some(Change::Media(Action::Toggle))
    }

    // Some players acknowledge the command before publishing the new status.
    // Keep the immediate icon through that short gap, never through a failed command.
    fn accept_track(&mut self, mut track: Option<Track>, failed: bool) {
        if let (Some((desired, at)), Some(t)) = (self.playback_intent, track.as_mut()) {
            if !failed
                && t.playing != desired
                && at.elapsed() < Duration::from_millis(850)
                && self
                    .track
                    .as_ref()
                    .is_some_and(|old| old.title == t.title && old.artist == t.artist)
            {
                t.playing = desired;
                self.track = track;
                return;
            }
        }
        self.playback_intent = None;
        self.track = track;
    }
}

pub struct Devices {
    audio: Worker,
    screen: Worker,
    player: Worker,
    mixer: Worker,
    bluetooth: Worker,
    wifi: Worker,
    replies: Receiver<Reply>,
    tx: Sender<Reply>,
}

impl Devices {
    pub fn new(window: HWND) -> Self {
        let (tx, replies) = channel();
        Self::with_channel(window, tx, replies)
    }

    // Replace idle senders with lazy workers without moving COM handles to
    // the GUI thread. All pending replies must have been applied first.
    pub fn release_idle(&mut self, window: HWND, keep_screen: bool) {
        debug_assert!(self.idle());
        let (_, empty) = channel();
        let rx = std::mem::replace(&mut self.replies, empty);
        let mut fresh = Self::with_channel(window, self.tx.clone(), rx);
        if keep_screen {
            std::mem::swap(&mut self.screen, &mut fresh.screen);
        }
        *self = fresh;
    }

    fn with_channel(window: HWND, tx: Sender<Reply>, replies: Receiver<Reply>) -> Self {
        let mut icons = Icons::default();
        Self {
            audio: Worker::start(
                window,
                &tx,
                Audio::new,
                |d, c| match c {
                    Change::Volume(n, mode) => d.set(n, mode),
                    Change::Mute => d.toggle(),
                    _ => false,
                },
                |d| Sample::Audio(d.and_then(Audio::read)),
            ),
            screen: Worker::start_targeted(
                window,
                &tx,
                Screen::open,
                |d, c| matches!(c, Change::Brightness(n) if d.set(n)),
                |d| Sample::Brightness(d.and_then(Screen::sample)),
            ),
            player: Worker::start_targeted(
                window,
                &tx,
                {
                    let hwnd = window.0 as usize;
                    move |_| Media::watching(hwnd)
                },
                |d, c| matches!(c, Change::Media(a) if d.control(a)),
                |d| Sample::Media(d.and_then(Media::read)),
            ),
            mixer: Worker::start(
                window,
                &tx,
                Mixer::new,
                |d, c| match c {
                    Change::AppLevel(id, n) => d.set(id, n),
                    Change::AppMute(id) => d.toggle(id),
                    Change::Output(id) => d.select(id),
                    _ => false,
                },
                move |d| {
                    let mix = d.and_then(Mixer::read);
                    if let Some(m) = &mix {
                        icons.update(m);
                    }
                    Sample::Mixer(mix, icons.clone())
                },
            ),
            bluetooth: Worker::start(
                window,
                &tx,
                Bluetooth::new,
                |d, c| match c {
                    Change::Discover(on) => d.discover(on),
                    Change::Pair(id, on) => d.pair(id, on),
                    Change::BluetoothPower(on) => d.power(on),
                    Change::BluetoothLink(id, on) => d.connect(id, on),
                    _ => false,
                },
                |d| Sample::Bluetooth(d.and_then(Bluetooth::read)),
            ),
            wifi: Worker::start(
                window,
                &tx,
                Wifi::new,
                |d, c| match c {
                    Change::WifiPower(on) => d.power(on),
                    Change::WifiLink(id, on) => d.connect(id, on),
                    Change::Scan => d.scan(),
                    _ => false,
                },
                |d| Sample::Wifi(d.and_then(Wifi::read)),
            ),
            replies,
            tx,
        }
    }

    pub fn refresh_brightness(&mut self) {
        self.screen.send(None);
    }

    pub fn refresh_media(&mut self) {
        self.player.send(None);
    }

    pub fn idle(&self) -> bool {
        [
            &self.audio,
            &self.screen,
            &self.player,
            &self.mixer,
            &self.bluetooth,
            &self.wifi,
        ]
        .iter()
        .all(|w| w.pending == 0)
    }

    pub fn refresh(&mut self, page: Page, full: bool, playback_pending: bool) {
        match page {
            Page::Home => {
                self.audio.send(None);
                if full {
                    self.screen.send(None);
                }
                if full || playback_pending {
                    self.player.send(None);
                }
            }
            Page::Mixer | Page::Outputs => {
                self.audio.send(None);
                self.mixer.send(None);
            }

            Page::Bluetooth if full => self.bluetooth.send(None),
            Page::Wifi if full => self.wifi.send(None),
            _ => {}
        }
    }

    pub fn change(&mut self, command: Change) {
        match command {
            Change::Volume(..) | Change::Mute => &mut self.audio,
            Change::Brightness(_) | Change::Screen(_) => &mut self.screen,
            Change::Media(_) => &mut self.player,
            Change::AppLevel(..) | Change::AppMute(_) | Change::Output(_) => &mut self.mixer,
            Change::Pair(..)
            | Change::Discover(_)
            | Change::BluetoothPower(_)
            | Change::BluetoothLink(..) => &mut self.bluetooth,
            Change::WifiPower(_) | Change::WifiLink(..) | Change::Scan => &mut self.wifi,
        }
        .send(Some(command));
    }

    pub fn apply(&mut self, state: &mut State) -> (Option<&'static str>, bool) {
        let mut error = None;
        let mut changed = false;
        for reply in self.replies.try_iter() {
            let (worker, msg) = match reply.sample {
                Sample::Audio(_) => (&mut self.audio, "音量调整失败"),
                Sample::Brightness(_) => (&mut self.screen, "亮度调整失败"),
                Sample::Media(_) => (&mut self.player, "播放器未响应"),
                Sample::Mixer(..) => (&mut self.mixer, "音频操作失败"),
                Sample::Bluetooth(_) => (&mut self.bluetooth, "蓝牙操作失败"),
                Sample::Wifi(_) => (&mut self.wifi, "WLAN 操作失败"),
            };
            worker.pending -= reply.count;
            if worker.pending != 0 {
                continue;
            }
            if reply.failed {
                error = Some(msg);
            }
            match reply.sample {
                Sample::Audio(v) => {
                    changed |= state.audio != v;
                    state.audio = v;
                }
                Sample::Brightness(v) => {
                    let info = v.as_ref().map(|s| (s.2, s.3));
                    let (brightness, source) = v.map(|(n, id, _, _)| (n, id)).unzip();
                    changed |= state.screen_info != info
                        || state.brightness != brightness
                        || state.brightness_source != source;
                    state.screen_info = info;
                    state.brightness = brightness;
                    state.brightness_source = source;
                }
                Sample::Media(v) => {
                    let before = state.track.clone();
                    let intent = state.playback_intent;
                    state.accept_track(v, reply.failed);
                    changed |= before != state.track || intent != state.playback_intent;
                }
                Sample::Mixer(v, icons) => {
                    let current = |mix: &Option<Mix>| {
                        mix.as_ref()
                            .and_then(|m| m.devices.iter().find(|d| d.current).map(|d| d.id))
                    };
                    if current(&state.mix) != current(&v) {
                        self.audio.send(None);
                    }
                    changed |= !state.mixer_ready || state.mix != v || state.icons != icons;
                    state.mix = v;
                    state.icons = icons;
                    state.mixer_ready = true;
                }
                Sample::Bluetooth(v) => {
                    changed |= !state.bluetooth_ready || state.bluetooth != v;
                    state.bluetooth = v;
                    state.bluetooth_ready = true;
                }
                Sample::Wifi(v) => {
                    changed |= !state.wifi_ready || state.wifi != v;
                    state.wifi = v;
                    state.wifi_ready = true;
                }
            }
        }
        (error, changed)
    }
}

pub fn power() -> Option<(Option<u8>, bool)> {
    let mut status = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut status) }.ok()?;
    let level = status.BatteryLifePercent;
    Some(((level <= 100).then_some(level), status.ACLineStatus == 1))
}

#[cfg(test)]
mod tests {
    use super::Change::*;
    #[test]
    fn play_is_immediate_and_ignores_a_stale_success_but_not_failure() {
        let old = super::Track {
            source: String::new(),
            art: None,
            title: "track".into(),
            artist: "".into(),
            playing: false,
        };
        let mut panel = crate::panel::Panel::default();
        panel.state.track = Some(old.clone());
        assert_eq!(
            panel.click(crate::panel::Item::Play),
            Some(Media(super::Action::Toggle))
        );
        assert!(panel.state.track.as_ref().unwrap().playing);
        panel.state.accept_track(Some(old.clone()), false);
        assert!(panel.state.track.as_ref().unwrap().playing);
        panel.state.accept_track(Some(old.clone()), true);
        assert!(!panel.state.track.as_ref().unwrap().playing);
        panel.state.toggle_playback();
        panel.state.playback_intent.as_mut().unwrap().1 -= super::Duration::from_secs(1);
        panel.state.accept_track(Some(old), false);
        assert!(!panel.state.track.as_ref().unwrap().playing);
        assert!(panel.state.playback_intent.is_none());
    }
    #[test]
    fn drag_does_not_cancel_mute_or_skip() {
        assert!(
            Volume(25, crate::panel::Curve::System)
                .replaces(Volume(1, crate::panel::Curve::System))
        );
        assert!(Brightness(10).replaces(Brightness(90)));
        assert!(!Mute.replaces(Mute));
        assert!(AppLevel(1, 65).replaces(AppLevel(1, 10)));
        assert!(!AppLevel(2, 65).replaces(AppLevel(1, 10)));
        assert!(!Volume(2, crate::panel::Curve::System).replaces(Mute));
        assert!(!Media(super::Action::Next).replaces(Media(super::Action::Next)));
    }
}

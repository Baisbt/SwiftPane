//! Desktop lyric animation driven by Windows SMTC (covers most music players).
//!
//! Sync model: SMTC gives `Position` + `LastUpdatedTime` anchors and the play/pause state.
//! While playing, the lyric clock interpolates `Position + (now - LastUpdatedTime) * rate`
//! so it advances with the music. Pausing plays the current lines' exit animation and then
//! hides them; resuming or seeking re-anchors to the real position. Track changes reload lyrics.
//! Animation runs at about 25 fps for entry/exit and 20 fps while shaking;
//! static holds skip redraws, and idle loops sleep.

mod config;
mod engine;
mod krc;
mod layout;
mod netease;
mod overlay;
mod player;
mod progress;
mod qq;
mod soda;
mod source;
mod text;

pub(crate) use config::{Direction, Entrance, Parameter, Preferences};

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Media::Control::GlobalSystemMediaTransportControlsSession as Session;
use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager as SessionManager;
use windows::Media::Control::GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
};

use engine::{ActiveLine, LyricDocument, MotionConfig};
use overlay::Overlay;
use player::Player;

const FPS_INTERVAL_MS: u64 = 40;
const HOLD_INTERVAL_MS: u64 = 50;
const STATIC_INTERVAL_MS: u64 = 100;
const IDLE_INTERVAL_MS: u64 = 200;
const PLAYBACK_INTERVAL_MS: u64 = 80;
const SCAN_INTERVAL_MS: u64 = 500;
const META_INTERVAL_MS: u64 = 1000;

pub fn start(initial: Preferences) -> Option<Sender<Preferences>> {
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name("swiftpane-lyrics".into())
        .spawn(move || run(initial, receiver))
        .ok()?;
    Some(sender)
}

fn filetime_now() -> i64 {
    let d = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    (d.as_secs() as i64 + 11_644_473_600) * 10_000_000 + i64::from(d.subsec_nanos() / 100)
}

struct Chosen {
    session: Session,
    app: String,
    player: Player,
}

#[derive(Clone, Copy, Default)]
struct Timeline {
    position_ms: f64,
    duration_ms: f64,
    last_updated_ft: i64,
}

impl Timeline {
    fn read(session: &Session) -> Option<Self> {
        let timeline = session.GetTimelineProperties().ok()?;
        let start = timeline.StartTime().map_or(0, |time| time.Duration);
        let mut end = timeline.EndTime().map_or(0, |time| time.Duration);
        if end <= start {
            end = timeline.MaxSeekTime().map_or(0, |time| time.Duration);
        }
        Some(Self::from_ticks(
            start,
            end,
            timeline.Position().map_or(i64::MIN, |time| time.Duration),
            timeline
                .LastUpdatedTime()
                .map_or(0, |time| time.UniversalTime),
        ))
    }

    fn from_ticks(start: i64, end: i64, position: i64, updated: i64) -> Self {
        Self {
            position_ms: position.saturating_sub(start) as f64 / 10_000.,
            duration_ms: end.saturating_sub(start).max(0) as f64 / 10_000.,
            last_updated_ft: updated,
        }
    }

    fn has_position(&self) -> bool {
        self.position_ms > 0.
            || (self.position_ms == 0. && self.duration_ms > 0. && self.last_updated_ft > 0)
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
struct Track {
    title: String,
    artist: String,
    netease_id: Option<u64>,
}

struct Smtc {
    manager: SessionManager,
    chosen: Option<Chosen>,
    last_poll: Option<Instant>,
    last_scan: Option<Instant>,
    last_meta: Option<Instant>,
    track: Track,
    timeline: Timeline,
    progress: progress::SeekBar,
    playing: bool,
    rate: f64,
    valid: bool,
}

impl Smtc {
    fn new() -> Option<Self> {
        Some(Self {
            manager: SessionManager::RequestAsync().ok()?.join().ok()?,
            chosen: None,
            last_poll: None,
            last_scan: None,
            last_meta: None,
            track: Track::default(),
            timeline: Timeline::default(),
            progress: progress::SeekBar::default(),
            playing: false,
            rate: 1.0,
            valid: false,
        })
    }

    fn pick_session(&self) -> Option<Chosen> {
        let sessions = self.manager.GetSessions().ok()?;
        let current = self.manager.GetCurrentSession().ok();
        let mut best = None;
        for index in 0..sessions.Size().unwrap_or(0) {
            let Ok(session) = sessions.GetAt(index) else {
                continue;
            };
            let Ok(info) = session.GetPlaybackInfo() else {
                continue;
            };
            let Ok(status @ (PlaybackStatus::Playing | PlaybackStatus::Paused)) =
                info.PlaybackStatus()
            else {
                continue;
            };
            let app = session
                .SourceAppUserModelId()
                .unwrap_or_default()
                .to_string_lossy();
            let kind = info.PlaybackType().and_then(|value| value.Value()).ok();
            let Some(player) = Player::identify(&app, kind) else {
                continue;
            };
            let rank = (
                status == PlaybackStatus::Playing,
                current.as_ref() == Some(&session),
                Timeline::read(&session).is_some_and(|sample| sample.has_position()),
                self.chosen
                    .as_ref()
                    .is_some_and(|previous| previous.session == session),
            );
            if best.as_ref().is_none_or(|(previous, _)| rank > *previous) {
                best = Some((
                    rank,
                    Chosen {
                        session,
                        app,
                        player,
                    },
                ));
            }
        }
        best.map(|(_, chosen)| chosen)
    }

    fn poll(&mut self) {
        let now = Instant::now();
        if self.last_poll.is_some_and(|last| {
            now.duration_since(last) < Duration::from_millis(PLAYBACK_INTERVAL_MS)
        }) {
            return;
        }
        self.last_poll = Some(now);
        if self
            .last_scan
            .is_none_or(|last| now.duration_since(last) >= Duration::from_millis(SCAN_INTERVAL_MS))
        {
            self.last_scan = Some(now);
            let next = self.pick_session();
            if next.as_ref().map(|item| &item.app) != self.chosen.as_ref().map(|item| &item.app) {
                self.track = Track::default();
                self.last_meta = None;
                self.progress = progress::SeekBar::default();
            } else if next.as_ref().map(|item| &item.session)
                != self.chosen.as_ref().map(|item| &item.session)
            {
                self.last_meta = None;
            }
            self.chosen = next;
        }
        self.valid = false;
        let Some(chosen) = self.chosen.as_ref() else {
            return;
        };
        let Ok(info) = chosen.session.GetPlaybackInfo() else {
            self.chosen = None;
            return;
        };
        let Ok(status @ (PlaybackStatus::Playing | PlaybackStatus::Paused)) = info.PlaybackStatus()
        else {
            return;
        };
        let timeline = Timeline::read(&chosen.session).unwrap_or_default();
        let restarted = timeline.has_position()
            && ((self.timeline.duration_ms - timeline.duration_ms).abs() > 1.
                || (timeline.position_ms < 1000. && self.timeline.position_ms >= 1000.));
        if restarted
            || self.last_meta.is_none_or(|last| {
                now.duration_since(last) >= Duration::from_millis(META_INTERVAL_MS)
            })
        {
            let Ok(props) = chosen
                .session
                .TryGetMediaPropertiesAsync()
                .and_then(|op| op.join())
            else {
                return;
            };
            self.last_meta = Some(now);
            let title = props.Title().unwrap_or_default().to_string_lossy();
            let nonempty = |value: windows::core::HSTRING| {
                let text = value.to_string_lossy();
                (!text.trim().is_empty()).then_some(text)
            };
            let artist = props
                .Artist()
                .ok()
                .and_then(nonempty)
                .or_else(|| props.AlbumArtist().ok().and_then(nonempty))
                .or_else(|| props.Subtitle().ok().and_then(nonempty))
                .unwrap_or_default();
            let track = Track {
                title: title.trim().to_owned(),
                artist: artist.trim().to_owned(),
                netease_id: if chosen.player == Player::NetEase {
                    props.Genres().ok().and_then(|genres| {
                        genres
                            .into_iter()
                            .find_map(|genre| netease::genre_id(&genre.to_string_lossy()))
                    })
                } else {
                    None
                },
            };
            if self.track != track {
                self.track = track;
                self.progress = progress::SeekBar::default();
            }
        }
        if self.track.title.is_empty() {
            return;
        }
        self.playing = status == PlaybackStatus::Playing;
        self.rate = info
            .PlaybackRate()
            .and_then(|rate| rate.Value())
            .unwrap_or(1.);
        if timeline.has_position() {
            self.progress = progress::SeekBar::default();
            self.timeline = timeline;
            self.valid = true;
        } else if let Some(sample) = self.progress.sample(
            chosen.player,
            &self.track,
            self.playing,
            (timeline.duration_ms > 0.).then_some(timeline.duration_ms),
        ) {
            self.timeline = sample;
            self.valid = true;
        }
    }
}

#[derive(Clone, Copy)]
struct Clock {
    anchor_pos_ms: f64,
    anchor_updated_ft: i64,
    anchor_wall_ft: i64,
    last_reported_pos_ms: f64,
    last_updated_ft: i64,
    playing: bool,
    rate: f64,
    duration_ms: f64,
    valid: bool,
}

struct ClockSample {
    position_ms: f64,
    duration_ms: f64,
    last_updated_ft: i64,
    playing: bool,
    rate: f64,
    valid: bool,
}

impl Clock {
    fn new() -> Self {
        Self {
            anchor_pos_ms: 0.0,
            anchor_updated_ft: 0,
            anchor_wall_ft: 0,
            last_reported_pos_ms: 0.0,
            last_updated_ft: 0,
            playing: false,
            rate: 1.0,
            duration_ms: 0.0,
            valid: false,
        }
    }

    fn update(&mut self, s: &ClockSample, wall_ft: i64) {
        if !s.valid {
            self.valid = false;
            return;
        }
        let rate = if s.playing && s.rate.is_finite() && s.rate > 0.05 && s.rate < 8.0 {
            s.rate
        } else {
            1.0
        };
        let same_timestamp = self.valid && self.last_updated_ft == s.last_updated_ft;
        let moved = (self.last_reported_pos_ms - s.position_ms).abs() > 0.5;
        let changed = !same_timestamp
            || self.playing != s.playing
            || moved
            || (self.rate - rate).abs() > 0.01;
        if changed {
            self.anchor_pos_ms = if same_timestamp && !moved {
                self.position_ms(wall_ft)
            } else {
                s.position_ms.max(0.0)
            };
            self.anchor_updated_ft = if same_timestamp {
                wall_ft
            } else {
                s.last_updated_ft
            };
            self.anchor_wall_ft = wall_ft;
            self.last_reported_pos_ms = s.position_ms;
            self.last_updated_ft = s.last_updated_ft;
            self.playing = s.playing;
            self.rate = rate;
            self.valid = true;
        }
        self.duration_ms = s.duration_ms;
    }

    fn position_ms(&self, now_ft: i64) -> f64 {
        if !self.valid {
            return 0.0;
        }
        let mut pos = if self.playing {
            let delta = now_ft.saturating_sub(self.anchor_updated_ft);
            // Soda Music only refreshes the SMTC timeline on play/pause/seek, so a valid
            // anchor can legitimately be minutes old while the track keeps playing.
            let max_delta_ft = if self.duration_ms > 0.0 {
                (self.duration_ms + 60_000.0) * 10_000.0
            } else {
                86_400.0 * 10_000_000.0
            };
            let use_updated =
                self.anchor_updated_ft > 0 && delta >= -50_000 && (delta as f64) <= max_delta_ft;
            let base = if use_updated {
                self.anchor_updated_ft
            } else {
                self.anchor_wall_ft
            };
            self.anchor_pos_ms + (now_ft - base) as f64 / 10_000.0 * self.rate
        } else {
            self.anchor_pos_ms
        };
        if self.duration_ms > 0.0 {
            pos = pos.min(self.duration_ms + 1500.0);
        }
        pos.max(0.0)
    }
}

impl Smtc {
    fn clock_sample(&self) -> ClockSample {
        ClockSample {
            position_ms: self.timeline.position_ms,
            duration_ms: self.timeline.duration_ms,
            last_updated_ft: self.timeline.last_updated_ft,
            playing: self.playing,
            rate: self.rate,
            valid: self.valid,
        }
    }
}

fn pump_messages() {
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[derive(Clone, Copy)]
struct PauseExit {
    position: f64,
    started: Instant,
    done: bool,
}

/// Lines that are still holding when playback pauses are forced to start their exit
/// animation at the frozen position. Lines already exiting keep their original timing.
fn pause_exit_active<'a>(
    document: &'a LyricDocument,
    position: f64,
    config: &MotionConfig,
) -> Vec<ActiveLine<'a>> {
    let exit_duration = config.exit_duration_ms();
    let mut active = engine::evaluate(document, position, config);
    for item in &mut active {
        if item.hold_end_ms >= position {
            item.hold_end_ms = position;
            item.visible_end_ms = position + exit_duration;
        }
    }
    active
}

fn motion_config(prefs: &Preferences) -> MotionConfig {
    MotionConfig {
        entrance: prefs.entrance,
        shake_frequency: f32::from(prefs.shake_tenths) / 10.,
        post_sing_linger_ms: i32::from(prefs.linger_quarters) * 250,
        ..Default::default()
    }
}

fn run(mut prefs: Preferences, updates: Receiver<Preferences>) {
    unsafe {
        if RoInitialize(RO_INIT_MULTITHREADED).is_err() {
            return;
        }
    }
    let mut overlay: Option<Overlay> = None;
    let mut smtc = None;
    let mut clock = Clock::new();
    let mut current: Option<(String, Track)> = None;
    let mut doc = None;
    let mut last_position = None;
    let mut load_attempt = Instant::now();
    let mut load_tries = 0;
    let mut loaders: [Option<source::Loader>; 2] = [None, None];
    let mut pending: Option<source::Pending> = None;
    let mut next_screen_check = Instant::now();
    let mut pause_exit: Option<PauseExit> = None;
    let mut was_playing = false;

    loop {
        while !prefs.visible || prefs.opacity == 0 {
            if pending.take().is_some() {
                load_tries = 0;
            }
            overlay = None;
            smtc = None;
            clock = Clock::new();
            last_position = None;
            pause_exit = None;
            was_playing = false;
            let Ok(next) = updates.recv() else { return };
            prefs = next;
        }

        let frame_start = Instant::now();
        let mut interval = IDLE_INTERVAL_MS;
        if smtc.is_none() {
            smtc = Smtc::new();
        }
        if let Some(source) = smtc.as_mut() {
            source.poll();
            if let Some(chosen) = source.chosen.as_ref().filter(|_| source.valid) {
                let changed = current
                    .as_ref()
                    .is_none_or(|(app, track)| *app != chosen.app || *track != source.track);
                if changed {
                    current = Some((chosen.app.clone(), source.track.clone()));
                    overlay = None;
                    doc = None;
                    clock = Clock::new();
                    last_position = None;
                    load_tries = 0;
                    pending = None;
                    pause_exit = None;
                    was_playing = false;
                }
                if let Some(request) = pending.as_ref() {
                    match request.reply.try_recv() {
                        Ok(result) => {
                            doc = result;
                            pending = None;
                            last_position = None;
                        }
                        Err(mpsc::TryRecvError::Disconnected) => pending = None,
                        Err(mpsc::TryRecvError::Empty) => {}
                    }
                }
                if source.playing
                    && pending.is_none()
                    && doc.is_none()
                    && load_tries < 5
                    && (load_tries == 0 || load_attempt.elapsed() >= Duration::from_secs(6))
                {
                    let loader = loaders[usize::from(chosen.player == Player::Qq)]
                        .get_or_insert_with(source::Loader::new);
                    pending = Some(loader.request(
                        chosen.player,
                        &source.track,
                        source.timeline.duration_ms,
                    ));
                    load_attempt = Instant::now();
                    load_tries += 1;
                }
                clock.update(&source.clock_sample(), filetime_now());
            } else {
                pending = None;
                current = None;
                doc = None;
                clock = Clock::new();
                pause_exit = None;
                was_playing = false;
            }
        } else {
            interval = 2000;
        }

        if frame_start >= next_screen_check {
            next_screen_check = frame_start + Duration::from_secs(1);
            if overlay.as_ref().is_some_and(Overlay::screen_changed) {
                overlay = None;
                last_position = None;
            }
        }
        let position = clock.position_ms(filetime_now());
        let playing = clock.valid && clock.playing;
        let mut fresh_start = false;
        if playing {
            if !was_playing {
                // Resume from the current line with a clean layer set instead of
                // flashing the lines that were on screen before the pause.
                if let Some(view) = overlay.as_mut() {
                    view.hide();
                }
                last_position = None;
                fresh_start = true;
            }
            pause_exit = None;
        } else if clock.valid {
            let restart = match pause_exit {
                None => was_playing,
                Some(exit) => (exit.position - position).abs() > 0.5,
            };
            if restart {
                pause_exit = Some(PauseExit {
                    position,
                    started: Instant::now(),
                    done: false,
                });
                last_position = None;
            } else if pause_exit.is_none() {
                // Starting SwiftPane while playback is already paused should not flash lyrics.
                pause_exit = Some(PauseExit {
                    position,
                    started: Instant::now(),
                    done: true,
                });
            }
        }
        was_playing = playing;

        let config = motion_config(&prefs);
        if let Some(document) = doc.as_ref().filter(|_| clock.valid) {
            if clock.playing {
                let mut steady_hold = false;
                if last_position != Some(position) {
                    let mut active = engine::evaluate(document, position, &config);
                    if fresh_start {
                        // On resume show only the current line; never replay older lines
                        // that are already fading out or were kept alive before the pause.
                        let current = active
                            .last()
                            .copied()
                            .filter(|item| item.hold_end_ms > position);
                        active.clear();
                        if let Some(item) = current {
                            active.push(item);
                        }
                    }
                    steady_hold = engine::hold_phase(&active, position, &config);
                    if active.is_empty() {
                        if let Some(view) = overlay.as_mut() {
                            view.hide();
                        }
                    } else {
                        if overlay.is_none() {
                            overlay = Overlay::new(&prefs);
                        }
                        if let Some(view) = overlay.as_mut()
                            && !view.render(position, &active, &config, &prefs)
                        {
                            overlay = None;
                        }
                    }
                    last_position = overlay.as_ref().map(|_| position);
                }
                if overlay.as_ref().is_some_and(Overlay::has_layers) {
                    interval = if steady_hold {
                        if prefs.shake_tenths == 0 {
                            STATIC_INTERVAL_MS
                        } else {
                            HOLD_INTERVAL_MS
                        }
                    } else {
                        FPS_INTERVAL_MS
                    };
                }
            } else if let Some(exit) = pause_exit {
                if exit.done {
                    if let Some(view) = overlay.as_mut() {
                        view.hide();
                    }
                    last_position = None;
                } else {
                    let elapsed = exit.started.elapsed().as_secs_f64() * 1000.0;
                    let virtual_position = exit.position + elapsed;
                    let active = pause_exit_active(document, exit.position, &config);
                    let visible_end = active
                        .iter()
                        .map(|item| item.visible_end_ms)
                        .fold(f64::NEG_INFINITY, f64::max);
                    if active.is_empty() || virtual_position >= visible_end {
                        if let Some(view) = overlay.as_mut() {
                            view.hide();
                        }
                        overlay = None;
                        if let Some(state) = pause_exit.as_mut() {
                            state.done = true;
                        }
                        last_position = None;
                    } else {
                        if overlay.is_none() {
                            overlay = Overlay::new(&prefs);
                        }
                        if let Some(view) = overlay.as_mut()
                            && !view.render(virtual_position, &active, &config, &prefs)
                        {
                            overlay = None;
                        }
                        interval = FPS_INTERVAL_MS;
                        last_position = Some(virtual_position);
                    }
                }
            }
        } else {
            overlay = None;
            last_position = None;
        }

        pump_messages();
        let remaining = Duration::from_millis(interval).saturating_sub(frame_start.elapsed());
        match updates.recv_timeout(remaining) {
            Ok(next) => {
                let delay =
                    Duration::from_millis(FPS_INTERVAL_MS).saturating_sub(frame_start.elapsed());
                std::thread::sleep(delay);
                let next = updates.try_iter().last().unwrap_or(next);
                if prefs.size != next.size
                    || prefs.colors != next.colors
                    || prefs.entrance != next.entrance
                    || prefs.direction != next.direction
                {
                    overlay = None;
                }
                prefs = next;
                last_position = None;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Requires both players already playing and QQ lyric network access"]
    fn live_qq_kugou() {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED).unwrap() };
        let sessions = Smtc::new().unwrap().manager.GetSessions().unwrap();
        let loader = source::Loader::new();
        let mut passed = 0;
        for session in sessions {
            let app = session.SourceAppUserModelId().unwrap().to_string_lossy();
            let Some(player @ (Player::Qq | Player::KuGou)) = Player::identify(&app, None) else {
                continue;
            };
            let mut source = Smtc::new().unwrap();
            source.chosen = Some(Chosen {
                session: session.clone(),
                app,
                player,
            });
            source.last_scan = Some(Instant::now());
            source.poll();
            let start = source.timeline.position_ms;
            println!(
                "{} {} valid={} start={start}",
                source.track.title, source.track.artist, source.valid
            );
            let before = Instant::now();
            let receive = loader.request(player, &source.track, source.timeline.duration_ms);
            let result = receive
                .reply
                .recv_timeout(Duration::from_secs(18))
                .ok()
                .flatten();
            println!(
                "load={:?} lines/trans={:?}",
                before.elapsed(),
                result.as_ref().map(|doc| (
                    doc.lines.len(),
                    doc.lines
                        .iter()
                        .filter(|line| !line.secondary_text.is_empty())
                        .count()
                ))
            );
            std::thread::sleep(Duration::from_millis(1300));
            source.last_scan = Some(Instant::now());
            source.poll();
            println!(
                "position={} duration={}",
                source.timeline.position_ms, source.timeline.duration_ms
            );
            if source.chosen.is_some_and(|chosen| chosen.player == player)
                && result.is_some()
                && source.valid
                && source.timeline.position_ms > start
            {
                passed += 1;
            }
        }
        assert_eq!(passed, 2);
    }

    #[test]
    #[ignore = "Read the active NetEase session and its local timed lyrics"]
    fn live_netease_sync() {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED).unwrap() };
        let mut source = Smtc::new().unwrap();
        source.poll();
        assert_eq!(
            source.chosen.as_ref().map(|chosen| chosen.player),
            Some(Player::NetEase)
        );
        assert!(source.playing, "NetEase is paused");
        let duration = netease::duration(&source.track).expect("match queue");
        let document = netease::load(&source.track, duration).expect("cached lyrics");
        println!(
            "duration={duration} lines={} translations={}",
            document.lines.len(),
            document
                .lines
                .iter()
                .filter(|line| !line.secondary_text.is_empty())
                .count()
        );
        assert!(source.valid, "missing timeline");
        let initial = source.timeline.position_ms;
        for _ in 0..4 {
            std::thread::sleep(Duration::from_millis(620));
            source.poll();
            println!("position={}", source.timeline.position_ms);
            assert!(source.valid);
        }
        assert!(source.timeline.position_ms > initial);
    }

    fn sample(pos: f64, updated_ft: i64, playing: bool, rate: f64, duration: f64) -> ClockSample {
        ClockSample {
            position_ms: pos,
            duration_ms: duration,
            last_updated_ft: updated_ft,
            playing,
            rate,
            valid: true,
        }
    }

    #[test]
    fn timeline_uses_relative_position_and_rejects_empty_sessions() {
        let sample = Timeline::from_ticks(50_000_000, 850_000_000, 60_000_000, 9);
        assert_eq!(sample.position_ms, 1000.);
        assert_eq!(sample.duration_ms, 80000.);
        assert!(!Timeline::from_ticks(0, 0, 0, 0).has_position());
        assert!(!Timeline::from_ticks(0, 300_000_000, 0, 0).has_position());
        assert!(Timeline::from_ticks(0, 300_000_000, 0, 9).has_position());
        assert!(Timeline::from_ticks(0, 0, 100_000, 0).has_position());
    }

    #[test]
    fn clock_advances_while_playing_and_freezes_when_paused() {
        let base = 10_000_000_000i64;
        let mut clock = Clock::new();
        let s = sample(1000.0, base, true, 1.0, 200_000.0);
        clock.update(&s, base);
        assert!((clock.position_ms(base + 2_000 * 10_000) - 3000.0).abs() < 1.0);
        let paused = sample(3000.0, base + 2_000 * 10_000, false, 0.0, 200_000.0);
        clock.update(&paused, base + 2_000 * 10_000);
        assert!((clock.position_ms(base + 9_000 * 10_000) - 3000.0).abs() < 1.0);
    }

    #[test]
    fn unchanged_timestamp_does_not_replay_elapsed_time_after_a_seek_or_pause() {
        let base = 20_000_000_000;
        let mut clock = Clock::new();
        let mut snapshot = sample(500., base, true, 1., 200_000.);
        clock.update(&snapshot, base);
        snapshot.playing = false;
        clock.update(&snapshot, base + 30_000_000);
        assert_eq!(clock.position_ms(base + 80_000_000), 3500.);
        snapshot.playing = true;
        clock.update(&snapshot, base + 80_000_000);
        assert_eq!(clock.position_ms(base + 90_000_000), 4500.);
        snapshot.position_ms = 60_000.;
        clock.update(&snapshot, base + 100_000_000);
        assert_eq!(clock.position_ms(base + 110_000_000), 61_000.);
    }

    #[test]
    fn clock_reanchors_on_seek() {
        let base = 20_000_000_000i64;
        let mut clock = Clock::new();
        let s = sample(1000.0, base, true, 1.0, 200_000.0);
        clock.update(&s, base);
        let seeked = sample(60_000.0, base + 5_000 * 10_000, true, 1.0, 200_000.0);
        clock.update(&seeked, base + 5_000 * 10_000);
        assert!((clock.position_ms(base + 6_000 * 10_000) - 61_000.0).abs() < 1.0);
    }

    #[test]
    fn clock_respects_playback_rate() {
        let base = 30_000_000_000i64;
        let mut clock = Clock::new();
        let s = sample(0.0, base, true, 1.5, 200_000.0);
        clock.update(&s, base);
        assert!((clock.position_ms(base + 2_000 * 10_000) - 3000.0).abs() < 1.0);
    }

    #[test]
    fn clock_interpolates_from_old_smtc_anchor() {
        let base = 40_000_000_000i64;
        let mut clock = Clock::new();
        let s = sample(74.0, base - 49 * 10_000_000, true, 1.0, 176_413.0);
        clock.update(&s, base);
        assert!((clock.position_ms(base) - 49_074.0).abs() < 1.0);
        assert!((clock.position_ms(base + 2_000 * 10_000) - 51_074.0).abs() < 1.0);
    }

    #[test]
    fn clock_falls_back_when_anchor_is_future_or_stale() {
        let base = 50_000_000_000i64;
        let mut clock = Clock::new();
        let future = sample(1000.0, base + 60 * 10_000_000, true, 1.0, 200_000.0);
        clock.update(&future, base);
        assert!((clock.position_ms(base) - 1000.0).abs() < 1.0);
        let mut clock = Clock::new();
        let stale = sample(1000.0, base - 3600 * 10_000_000, true, 1.0, 10_000.0);
        clock.update(&stale, base);
        assert!((clock.position_ms(base) - 1000.0).abs() < 1.0);
    }

    #[test]
    fn pause_exit_starts_holding_lines_and_fades_to_zero() {
        let doc = engine::parse_lrc("[00:00.00]Hello world\n[00:03.00]Next line\n");
        let config = MotionConfig::default();
        let active = pause_exit_active(&doc, 500.0, &config);
        assert_eq!(active.len(), 1);
        let item = active[0];
        assert_eq!(item.hold_end_ms, 500.0);
        assert!((item.visible_end_ms - (500.0 + config.exit_duration_ms())).abs() < 0.01);

        let total = item.line.primary_text.chars().count();
        let start = engine::glyph_state(500.0, &item, &config, 0, total, false);
        assert!(start.opacity > 0.0);
        let last = total - 1;
        let mid = engine::glyph_state(
            500.0 + config.exit_duration_ms() * 0.7,
            &item,
            &config,
            last,
            total,
            false,
        );
        let start_last = engine::glyph_state(500.0, &item, &config, last, total, false);
        assert!(mid.opacity < start_last.opacity);
        assert_eq!(
            engine::glyph_state(item.visible_end_ms, &item, &config, last, total, false).opacity,
            0.0
        );
    }

    #[test]
    fn pause_exit_keeps_already_exiting_lines_and_starts_holding_lines() {
        let doc = engine::parse_lrc("[00:00.00]First\n[00:00.30]Second\n");
        let config = MotionConfig {
            ..Default::default()
        };
        let active = pause_exit_active(&doc, 1400.0, &config);
        let first = active
            .iter()
            .find(|item| item.line.line_index == 0)
            .expect("first line is still exiting");
        assert_eq!(first.hold_end_ms, 1300.0);
        assert!((first.visible_end_ms - 2250.0).abs() < 0.01);
        let second = active
            .iter()
            .find(|item| item.line.line_index == 1)
            .expect("second line is holding");
        assert_eq!(second.hold_end_ms, 1400.0);
        assert!((second.visible_end_ms - 2350.0).abs() < 0.01);
    }

    #[test]
    fn motion_config_maps_linger_time_from_preferences() {
        let config = motion_config(&Preferences {
            shake_tenths: 15,
            linger_quarters: 10,
            ..Default::default()
        });
        assert_eq!(config.shake_frequency, 1.5);
        assert_eq!(config.post_sing_linger_ms, 2500);
    }
}

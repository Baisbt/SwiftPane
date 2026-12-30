//! Desktop lyric animation driven by Windows SMTC (covers most music players).
//!
//! Sync model: SMTC gives `Position` + `LastUpdatedTime` anchors and the play/pause state.
//! While playing, the lyric clock interpolates `Position + (now - LastUpdatedTime) * rate`
//! so it advances with the music. Pausing plays the current lines' exit animation and then
//! hides them; resuming or seeking re-anchors to the real position. Track changes reload lyrics.
//! Rendering runs while a line is active or exiting (30 fps); idle loops sleep.

mod config;
mod engine;
mod layout;
mod overlay;
mod soda;
mod text;

pub(crate) use config::{Direction, Parameter, Preferences};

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

const FPS_INTERVAL_MS: u64 = 40;
const IDLE_INTERVAL_MS: u64 = 200;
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

fn is_browser(lower: &str) -> bool {
    [
        "msedge",
        "microsoft-edge",
        "chrome",
        "firefox",
        "opera",
        "brave",
        "vivaldi",
        "browser",
    ]
    .iter()
    .any(|k| lower.contains(k))
}

fn is_music_app(lower: &str) -> bool {
    [
        "汽水",
        "soda",
        "云音乐",
        "cloudmusic",
        "netease",
        "网易",
        "qq音乐",
        "qqmusic",
        "kugou",
        "酷狗",
        "kuwo",
        "酷我",
        "spotify",
        "apple",
        "itunes",
        "foobar",
        "musicbee",
        "aimp",
        "potplayer",
        "tidal",
        "deezer",
        "amazon",
        "migu",
        "咪咕",
        "千千",
        "music",
    ]
    .iter()
    .any(|k| lower.contains(k))
}

fn is_soda_app(app: &str) -> bool {
    let lower = app.to_lowercase();
    lower.contains("汽水") || lower.contains("soda")
}

struct Chosen {
    session: Session,
    app: String,
}

struct Smtc {
    manager: SessionManager,
    chosen: Option<Chosen>,
    last_scan: Option<Instant>,
    last_meta: Option<Instant>,
    title: String,
    artist: String,
    position_ms: f64,
    duration_ms: f64,
    last_updated_ft: i64,
    playing: bool,
    rate: f64,
    valid: bool,
}

impl Smtc {
    fn new() -> Option<Self> {
        let manager = SessionManager::RequestAsync().ok()?.join().ok()?;
        Some(Self {
            manager,
            chosen: None,
            last_scan: None,
            last_meta: None,
            title: String::new(),
            artist: String::new(),
            position_ms: 0.0,
            duration_ms: 0.0,
            last_updated_ft: 0,
            playing: false,
            rate: 1.0,
            valid: false,
        })
    }

    fn app(&self) -> &str {
        self.chosen.as_ref().map(|c| c.app.as_str()).unwrap_or("")
    }

    fn pick_session(manager: &SessionManager) -> Option<Chosen> {
        let sessions = manager.GetSessions().ok()?;
        let mut best: Option<(i32, Chosen)> = None;
        for i in 0..sessions.Size().unwrap_or(0) {
            let Ok(session) = sessions.GetAt(i) else {
                continue;
            };
            let app = session
                .SourceAppUserModelId()
                .map(|h| h.to_string_lossy())
                .unwrap_or_default();
            let lower = app.to_lowercase();
            if is_browser(&lower) {
                continue;
            }
            let status = session
                .GetPlaybackInfo()
                .ok()
                .and_then(|info| info.PlaybackStatus().ok())
                .map(|s| s.0)
                .unwrap_or(0);
            let playing = status == PlaybackStatus::Playing.0;
            let paused = status == PlaybackStatus::Paused.0;
            let known = is_music_app(&lower);
            if !playing && !(known && paused) {
                continue;
            }
            let mut score = if known { 20 } else { 0 };
            if playing {
                score += 50;
            } else if paused {
                score += 10;
            }
            if best.as_ref().map_or(true, |(b, _)| score > *b) {
                best = Some((score, Chosen { session, app }));
            }
        }
        best.map(|(_, c)| c)
    }

    fn poll(&mut self) {
        let now = Instant::now();
        let rescan = self.last_scan.map_or(true, |t| {
            now.duration_since(t) >= Duration::from_millis(SCAN_INTERVAL_MS)
        });
        if rescan {
            self.last_scan = Some(now);
            let next = Self::pick_session(&self.manager);
            if next.as_ref().map(|item| item.app.as_str())
                != self.chosen.as_ref().map(|item| item.app.as_str())
            {
                self.title.clear();
                self.artist.clear();
                self.last_meta = None;
            }
            self.chosen = next;
        }
        let Some(chosen) = self.chosen.as_ref() else {
            self.valid = false;
            return;
        };
        let Ok(info) = chosen.session.GetPlaybackInfo() else {
            self.chosen = None;
            self.valid = false;
            return;
        };
        let status = info.PlaybackStatus().map(|s| s.0).unwrap_or(0);
        let rate = info
            .PlaybackRate()
            .ok()
            .and_then(|r| r.Value().ok())
            .unwrap_or(1.0);
        let Ok(tl) = chosen.session.GetTimelineProperties() else {
            self.valid = false;
            return;
        };
        let position_ms = tl
            .Position()
            .map(|t| t.Duration as f64 / 10_000.0)
            .unwrap_or(0.0);
        let end_ms = tl
            .EndTime()
            .map(|t| t.Duration as f64 / 10_000.0)
            .unwrap_or(0.0);
        let start_ms = tl
            .StartTime()
            .map(|t| t.Duration as f64 / 10_000.0)
            .unwrap_or(0.0);
        let last_updated_ft = tl.LastUpdatedTime().map(|d| d.UniversalTime).unwrap_or(0);

        if (self.duration_ms - (end_ms - start_ms)).abs() > 1.
            || (position_ms < 1000. && self.last_updated_ft != last_updated_ft)
            || self.last_meta.map_or(true, |t| {
                now.duration_since(t) >= Duration::from_millis(META_INTERVAL_MS)
            })
        {
            self.last_meta = Some(now);
            if let Ok(props) = chosen
                .session
                .TryGetMediaPropertiesAsync()
                .and_then(|op| op.join())
            {
                if let Ok(t) = props.Title() {
                    self.title = t.to_string_lossy();
                }
                if let Ok(a) = props.Artist() {
                    self.artist = a.to_string_lossy();
                }
            }
        }

        self.position_ms = position_ms.max(0.0);
        self.duration_ms = (end_ms - start_ms).max(0.0);
        self.last_updated_ft = last_updated_ft;
        self.playing = status == PlaybackStatus::Playing.0;
        self.rate = rate;
        self.valid = matches!(status, value if value == PlaybackStatus::Playing.0 || value == PlaybackStatus::Paused.0)
            && (self.duration_ms > 0. || self.position_ms > 0.);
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
        let changed = !self.valid
            || self.playing != s.playing
            || (self.last_reported_pos_ms - s.position_ms).abs() > 0.5
            || self.last_updated_ft != s.last_updated_ft
            || (self.rate - rate).abs() > 0.01;
        if changed {
            self.anchor_pos_ms = s.position_ms.max(0.0);
            self.anchor_updated_ft = s.last_updated_ft;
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
            let delta = now_ft - self.anchor_updated_ft;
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
            position_ms: self.position_ms,
            duration_ms: self.duration_ms,
            last_updated_ft: self.last_updated_ft,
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
    engine::evaluate(document, position, config)
        .into_iter()
        .map(|mut item| {
            if item.hold_end_ms >= position {
                item.hold_end_ms = position;
                item.visible_end_ms = position + exit_duration;
            }
            item
        })
        .collect()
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
    let mut current: Option<(String, String, String)> = None;
    let mut doc: Option<LyricDocument> = None;
    let mut last_position = None;
    let mut load_attempt = Instant::now();
    let mut load_tries = 0;
    let mut next_screen_check = Instant::now();
    let mut pause_exit: Option<PauseExit> = None;
    let mut was_playing = false;

    loop {
        while !prefs.visible || prefs.opacity == 0 {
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
            if source.valid && !source.title.trim().is_empty() {
                let changed = current.as_ref().is_none_or(|(app, title, artist)| {
                    app != source.app() || *title != source.title || *artist != source.artist
                });
                if changed {
                    current = Some((
                        source.app().to_owned(),
                        source.title.clone(),
                        source.artist.clone(),
                    ));
                    overlay = None;
                    doc = None;
                    clock = Clock::new();
                    last_position = None;
                    load_tries = 0;
                    pause_exit = None;
                    was_playing = false;
                }
                if changed
                    || (doc.is_none()
                        && load_tries < 5
                        && source.playing
                        && load_attempt.elapsed() >= Duration::from_secs(6))
                {
                    load_attempt = Instant::now();
                    load_tries += 1;
                    doc = soda::load(&source.title, &source.artist, is_soda_app(source.app()));
                }
                clock.update(&source.clock_sample(), filetime_now());
            } else {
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
                overlay = None;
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

        let config = MotionConfig {
            shake_frequency: f32::from(prefs.shake_tenths) / 10.,
            ..Default::default()
        };
        if let Some(document) = doc.as_ref().filter(|_| clock.valid) {
            if clock.playing {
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
                    if active.is_empty() {
                        if let Some(view) = overlay.as_mut() {
                            view.hide();
                        }
                    } else if !(overlay.is_some()
                        && engine::hold_is_static(&active, position, &config))
                    {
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
                    interval = FPS_INTERVAL_MS;
                }
            } else if let Some(exit) = pause_exit {
                if exit.done {
                    if let Some(view) = overlay.as_mut() {
                        view.hide();
                    }
                    overlay = None;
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
}

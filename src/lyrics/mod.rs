//! Desktop lyric animation driven by Windows SMTC (covers most music players).
//!
//! Sync model: SMTC gives `Position` + `LastUpdatedTime` anchors and the play/pause state.
//! While playing, the lyric clock interpolates `Position + (now - LastUpdatedTime) * rate`
//! so it advances with the music. Pausing plays the current lines' exit animation and then
//! hides them; resuming or seeking re-anchors to the real position. Track changes reload lyrics.
//! Entry, exit and active movement default to 60 fps; static holds skip redraws,
//! high-resolution timer precision is scoped to animation, and idle loops sleep.

mod config;
mod engine;
mod krc;
mod layout;
mod netease;
mod overlay;
mod particles;
mod player;
mod progress;
mod qq;
mod soda;
mod source;
mod text;

pub(crate) use config::{Direction, Entrance, Exit, FrameRate, Movement, Parameter, Preferences};

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Media::Control::GlobalSystemMediaTransportControlsSession as Session;
use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager as SessionManager;
use windows::Media::Control::GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus;
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
};

use engine::{ActiveLine, LyricDocument, MotionConfig};
use overlay::Overlay;
use player::Player;

const ANIMATION_HZ: u32 = 60;
const ANIMATION_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / ANIMATION_HZ as u64);
const STATIC_INTERVAL: Duration = Duration::from_millis(100);
const IDLE_INTERVAL: Duration = Duration::from_millis(200);
const INACTIVE_INTERVAL: Duration = Duration::from_secs(2);
const PLAYBACK_INTERVAL_MS: u64 = 80;
const SCAN_INTERVAL_MS: u64 = 500;
const META_INTERVAL_MS: u64 = 1000;

struct HighResolutionTimer {
    active: bool,
}

impl HighResolutionTimer {
    fn acquire() -> Self {
        Self {
            active: unsafe { timeBeginPeriod(1) } == 0,
        }
    }
}

impl Drop for HighResolutionTimer {
    fn drop(&mut self) {
        if self.active {
            unsafe {
                timeEndPeriod(1);
            }
        }
    }
}

fn update_frame_timer(timer: &mut Option<HighResolutionTimer>, animated: bool) {
    if animated {
        if timer.is_none() {
            *timer = Some(HighResolutionTimer::acquire());
        }
    } else {
        *timer = None;
    }
}

fn next_deadline(previous: Option<Instant>, interval: Duration, now: Instant) -> Instant {
    match previous.and_then(|last| last.checked_add(interval)) {
        Some(deadline) if deadline > now => deadline,
        Some(_) => now,
        None => now + interval,
    }
}

#[derive(Default)]
struct FramePacer {
    deadline: Option<Instant>,
}

impl FrameRate {
    fn interval(self) -> Duration {
        match self {
            Self::Low => Duration::from_nanos(33_333_333),
            Self::High => Duration::from_nanos(8_333_333),
            Self::Standard | Self::Vsync => ANIMATION_INTERVAL,
        }
    }
}

impl FramePacer {
    fn wait_time(
        &mut self,
        rate: FrameRate,
        interval: Duration,
        start: Instant,
        timer: &mut Option<HighResolutionTimer>,
    ) -> Duration {
        let animated = interval == rate.interval();
        let sync = animated && rate == FrameRate::Vsync;
        update_frame_timer(timer, animated && !sync);
        if sync && unsafe { windows::Win32::Graphics::Dwm::DwmFlush() }.is_ok() {
            self.reset();
            return Duration::from_millis(1).saturating_sub(start.elapsed());
        }
        self.next(interval, start)
            .saturating_duration_since(Instant::now())
    }

    fn next(&mut self, interval: Duration, frame_start: Instant) -> Instant {
        let deadline = next_deadline(self.deadline, interval, frame_start);
        self.deadline = Some(deadline);
        deadline
    }

    fn reset(&mut self) {
        self.deadline = None;
    }
}

pub struct Command {
    pub prefs: Preferences,
    pub preview: bool,
}

pub fn start(initial: Preferences) -> Option<Sender<Command>> {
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
        movement: prefs.movement,
        exit: prefs.exit,
        shake_frequency: f32::from(prefs.shake_tenths) / 10.,
        post_sing_linger_ms: i32::from(prefs.linger_quarters) * 250,
        ..Default::default()
    }
}

fn preview_document() -> LyricDocument {
    engine::parse_lrc(
        "[00:00.00]We follow the stars across the sky\n[00:00.00]我们追着星光，穿过夜空\n[00:02.50]",
    )
}

fn preview(prefs: &Preferences, updates: &Receiver<Command>) -> Result<Option<Command>, ()> {
    let Some(mut view) = Overlay::new(prefs) else {
        return Ok(None);
    };
    let document = preview_document();
    let config = motion_config(prefs);
    let started = Instant::now();
    let mut frame_pacer = FramePacer::default();
    let mut frame_timer = None;
    loop {
        let frame_start = Instant::now();
        let position = started.elapsed().as_secs_f64() * 1000.;
        let active = engine::evaluate(&document, position, &config);
        if active.is_empty() || !view.render(position, &active, &config, prefs) {
            return Ok(None);
        }
        pump_messages();
        let interval = if view.is_static() {
            STATIC_INTERVAL
        } else {
            prefs.frame_rate.interval()
        };
        let remaining =
            frame_pacer.wait_time(prefs.frame_rate, interval, frame_start, &mut frame_timer);
        match updates.recv_timeout(remaining) {
            Ok(command) => return Ok(Some(command)),
            Err(RecvTimeoutError::Disconnected) => return Err(()),
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

fn run(mut prefs: Preferences, updates: Receiver<Command>) {
    unsafe {
        if RoInitialize(RO_INIT_MULTITHREADED).is_err() {
            return;
        }
    }
    let mut overlay: Option<Overlay> = None;
    let mut overlay_idle_since: Option<Instant> = None;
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
    let mut frame_pacer = FramePacer::default();
    let mut frame_timer = None;

    let mut command: Option<Command> = None;
    loop {
        if let Some(next) = command.take() {
            last_position = None;
            if next.preview
                || prefs.size != next.prefs.size
                || prefs.colors != next.prefs.colors
                || prefs.entrance != next.prefs.entrance
                || prefs.exit != next.prefs.exit
                || prefs.direction != next.prefs.direction
            {
                overlay = None;
            }
            prefs = next.prefs;
            if next.preview {
                frame_timer = None;
                pause_exit = None;
                was_playing = false;
                smtc = None;
                clock = Clock::new();
                let Ok(next) = preview(&prefs, &updates) else {
                    return;
                };
                frame_pacer.reset();
                command = next;
                continue;
            }
        }
        if !prefs.visible || prefs.opacity == 0 {
            if pending.take().is_some() {
                load_tries = 0;
            }
            loaders = [None, None];
            overlay = None;
            smtc = None;
            clock = Clock::new();
            last_position = None;
            pause_exit = None;
            was_playing = false;
            frame_timer = None;
            let Ok(next) = updates.recv() else { return };
            frame_pacer.reset();
            command = Some(next);
            continue;
        }

        let frame_start = Instant::now();
        let mut interval = IDLE_INTERVAL;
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
            interval = INACTIVE_INTERVAL;
        }

        if frame_start >= next_screen_check {
            next_screen_check = frame_start + Duration::from_secs(1);
            if overlay.as_ref().is_some_and(Overlay::screen_changed) {
                overlay = None;
                last_position = None;
            }
        }
        let position = prefs.lyric_position(clock.position_ms(filetime_now()));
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
                        let now = Instant::now();
                        let idle_since = *overlay_idle_since.get_or_insert(now);
                        if now.saturating_duration_since(idle_since) >= Duration::from_secs(10) {
                            overlay = None;
                        }
                    } else {
                        overlay_idle_since = None;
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
                if let Some(view) = overlay.as_ref().filter(|view| view.has_layers()) {
                    interval = if view.is_static() {
                        STATIC_INTERVAL
                    } else {
                        prefs.frame_rate.interval()
                    };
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
                        interval = prefs.frame_rate.interval();
                        last_position = Some(virtual_position);
                    }
                }
            }
        } else {
            overlay = None;
            last_position = None;
        }

        pump_messages();
        let remaining =
            frame_pacer.wait_time(prefs.frame_rate, interval, frame_start, &mut frame_timer);
        match updates.recv_timeout(remaining) {
            Ok(next) => {
                let delay = (frame_start + prefs.frame_rate.interval())
                    .saturating_duration_since(Instant::now());
                if !delay.is_zero() {
                    std::thread::sleep(delay);
                }
                frame_pacer.reset();
                command = Some(updates.try_iter().last().unwrap_or(next));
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
    fn animation_pacing_targets_60_frames_per_second_and_drops_late_frames() {
        for (rate, hz) in [
            (FrameRate::Low, 30.),
            (FrameRate::Standard, 60.),
            (FrameRate::High, 120.),
        ] {
            assert!((rate.interval().as_secs_f64() * hz - 1.).abs() < 1e-6);
        }
        assert_eq!(ANIMATION_HZ, 60);
        assert_eq!(ANIMATION_INTERVAL, Duration::from_nanos(16_666_666));
        assert!((ANIMATION_INTERVAL.as_secs_f64() * f64::from(ANIMATION_HZ) - 1.0).abs() < 1e-6);

        let base = Instant::now();
        assert_eq!(
            next_deadline(Some(base), ANIMATION_INTERVAL, base),
            base + ANIMATION_INTERVAL
        );
        let late = base + Duration::from_millis(25);
        assert_eq!(next_deadline(Some(base), ANIMATION_INTERVAL, late), late);

        let mut pacer = FramePacer::default();
        let first = pacer.next(ANIMATION_INTERVAL, base);
        assert_eq!(
            pacer.next(ANIMATION_INTERVAL, base),
            first + ANIMATION_INTERVAL
        );
    }

    #[test]
    #[ignore = "Measures Windows timer pacing for one second"]
    fn animation_timer_paces_60_frames_per_second() {
        let _timer = HighResolutionTimer::acquire();
        let (_sender, receiver) = mpsc::channel::<()>();
        let mut pacer = FramePacer::default();
        let started = Instant::now();
        for _ in 0..ANIMATION_HZ {
            let deadline = pacer.next(ANIMATION_INTERVAL, Instant::now());
            let _ = receiver.recv_timeout(deadline.saturating_duration_since(Instant::now()));
        }
        let elapsed = started.elapsed();
        eprintln!(
            "60 timer waits: {:.1} ms ({:.1} fps)",
            elapsed.as_secs_f64() * 1000.,
            f64::from(ANIMATION_HZ) / elapsed.as_secs_f64()
        );
        assert!(elapsed >= Duration::from_millis(950));
        assert!(elapsed <= Duration::from_millis(1250));
    }

    #[test]
    fn preview_covers_display_and_exit_without_playback() {
        let document = preview_document();
        let config = motion_config(&Preferences::default());
        let active = engine::evaluate(&document, 0., &config);
        assert_eq!(active.len(), 1);
        assert!(!active[0].line.secondary_text.is_empty());
        assert_eq!(active[0].hold_end_ms, 3500.);
        assert_eq!(engine::evaluate(&document, 3800., &config).len(), 1);
        assert!(engine::evaluate(&document, 4500., &config).is_empty());
    }

    #[test]
    #[ignore = "Displays a sample on the desktop with normal lyrics disabled"]
    fn desktop_preview_without_music() {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED).unwrap() };
        let (_sender, receiver) = mpsc::channel();
        let prefs = Preferences {
            visible: false,
            entrance: Entrance::Meteor,
            movement: Movement::Wave,
            exit: Exit::Fade,
            ..Default::default()
        };
        let started = Instant::now();
        assert!(matches!(preview(&prefs, &receiver), Ok(None)));
        assert!(started.elapsed() >= Duration::from_millis(4400));
    }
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

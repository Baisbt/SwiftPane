use super::{Player, Timeline, Track, filetime_now, netease};
use std::time::{Duration, Instant};
use windows::Win32::{
    System::{
        Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        Variant::VARIANT,
    },
    UI::Accessibility::*,
};

#[derive(Default)]
pub(super) struct SeekBar {
    range: Option<IUIAutomationRangeValuePattern>,
    bar: Option<netease::Bar>,
    missed_bar: bool,
    next_probe: Option<Instant>,
    last: Option<Timeline>,
    playing: bool,
    duration_ms: f64,
    precision_ms: f64,
}

impl SeekBar {
    pub fn sample(
        &mut self,
        player: Player,
        track: &Track,
        playing: bool,
        hint: Option<f64>,
    ) -> Option<Timeline> {
        let exe = match player {
            Player::NetEase => "cloudmusic",
            Player::Qq => "qqmusic",
            Player::KuGou => "kugou",
            Player::KuWo => "kwmusic",
            _ => return None,
        };
        let now = Instant::now();
        if self.playing == playing && self.next_probe.is_some_and(|next| now < next) {
            return self
                .last
                .filter(|last| fresh(last, playing, filetime_now(), self.precision_ms));
        }
        let changed = self.playing != playing;
        self.playing = playing;
        if self.bar.is_some() && !playing {
            self.bar = None;
            self.missed_bar = false;
            return self.last;
        }
        if self.range.is_none() && self.bar.is_none() {
            if !playing {
                return self.last;
            }
            self.next_probe = Some(now + Duration::from_secs(4));
            self.last = None;
            let windows = crate::media_open::windows_for(exe);
            if windows.is_empty() {
                return None;
            }
            let hint = hint
                .or_else(|| (self.duration_ms > 0.).then_some(self.duration_ms))
                .or_else(|| match player {
                    Player::NetEase => netease::duration(track),
                    _ => None,
                });
            self.duration_ms = hint.unwrap_or_default();
            if let Some((range, duration)) = find_range(&windows, player, hint) {
                self.range = Some(range);
                self.duration_ms = duration;
            } else if player == Player::NetEase && self.duration_ms > 0. {
                self.bar = windows.into_iter().find_map(netease::Bar::new);
                self.bar.as_ref()?;
            } else {
                return None;
            }
        }
        let interval = if self.bar.is_some() {
            550
        } else if playing && player == Player::KuGou {
            350
        } else if playing {
            250
        } else {
            750
        };
        self.next_probe = Some(now + Duration::from_millis(interval));
        let position = self
            .range
            .as_ref()
            .and_then(|range| unsafe {
                let value = range.CurrentValue().ok()?;
                let max = range.CurrentMaximum().ok()?;
                (max > 0. && max.is_finite() && (0.0..=max).contains(&value))
                    .then_some((value, max))
            })
            .or_else(|| self.bar.as_mut()?.position());
        let Some((value, max)) = position else {
            if self.bar.is_some() && !self.missed_bar {
                self.missed_bar = true;
                self.next_probe = Some(now + Duration::from_millis(300));
                return self
                    .last
                    .filter(|last| fresh(last, playing, filetime_now(), self.precision_ms));
            }
            let at_boundary = self.bar.is_some()
                && self
                    .last
                    .is_some_and(|last| last.duration_ms - last.position_ms < 2500.);
            self.missed_bar = false;
            self.bar = None;
            self.range = None;
            self.last = None;
            self.next_probe =
                Some(now + Duration::from_millis(if at_boundary { 700 } else { 4000 }));
            return None;
        };
        if player == Player::KuGou {
            self.duration_ms = max * 10.;
        }
        let position_ms = value / max * self.duration_ms;
        self.missed_bar = false;
        self.precision_ms = if value.fract() == 0. {
            self.duration_ms / max
        } else {
            0.
        };
        let updated = filetime_now();
        if changed
            || self
                .last
                .is_none_or(|last| (last.position_ms - position_ms).abs() > 0.5)
        {
            self.last = Some(Timeline {
                position_ms,
                duration_ms: self.duration_ms,
                last_updated_ft: updated,
            });
        }
        self.last
            .filter(|last| fresh(last, playing, updated, self.precision_ms))
    }
}

fn fresh(last: &Timeline, playing: bool, now: i64, precision_ms: f64) -> bool {
    let timeout = (precision_ms + 500.).clamp(1500., 4000.) as i64 * 10_000;
    !playing || (0..=timeout).contains(&now.saturating_sub(last.last_updated_ft))
}

fn range_duration(label: &str, maximum: f64, hint: Option<f64>) -> Option<f64> {
    let label = label.to_lowercase();
    let has = |names: &[&str]| names.iter().any(|name| label.contains(name));
    if !maximum.is_finite()
        || maximum <= 0.
        || has(&[
            "音量", "volume", "倍速", "speed", "下载", "download", "缓存", "buffer",
        ])
    {
        return None;
    }
    let named = has(&[
        "播放进度",
        "播放位置",
        "时间轴",
        "seek",
        "timeline",
        "progress",
        "playback position",
    ]);
    if matches!(maximum, 1. | 100. | 1000. | 10000.) {
        return hint.filter(|_| named);
    }
    if let Some(duration) = hint {
        if (maximum * 1000. - duration).abs() <= 1000. || (maximum - duration).abs() <= 1000. {
            return Some(duration);
        }
        return None;
    }
    if !named {
        return None;
    }
    match maximum {
        10.0..=7200.0 => Some(maximum * 1000.),
        10001.0..=7_200_000.0 => Some(maximum),
        _ => None,
    }
}

fn player_duration(player: Player, label: &str, maximum: f64, hint: Option<f64>) -> Option<f64> {
    if player == Player::KuGou {
        return (label.split_whitespace().next() == Some("进度")
            && (500.0..=8_640_000.0).contains(&maximum))
        .then_some(maximum * 10.);
    }
    range_duration(label, maximum, hint)
}

fn find_range(
    windows: &[windows::Win32::Foundation::HWND],
    player: Player,
    hint: Option<f64>,
) -> Option<(IUIAutomationRangeValuePattern, f64)> {
    unsafe {
        let ui: IUIAutomation2 =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
        ui.SetConnectionTimeout(100).ok()?;
        ui.SetTransactionTimeout(100).ok()?;
        let control = |id| {
            ui.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(id))
                .ok()
        };
        let condition = ui
            .CreateOrCondition(
                &control(UIA_SliderControlTypeId.0)?,
                &control(UIA_ProgressBarControlTypeId.0)?,
            )
            .ok()?;
        for &hwnd in windows {
            let Ok(controls) = ui
                .ElementFromHandle(hwnd)
                .and_then(|window| window.FindAll(TreeScope_Descendants, &condition))
            else {
                continue;
            };
            for index in 0..controls.Length().unwrap_or(0).min(20) {
                let Ok(element) = controls.GetElement(index) else {
                    continue;
                };
                let Ok(range) = element
                    .GetCurrentPatternAs::<IUIAutomationRangeValuePattern>(UIA_RangeValuePatternId)
                else {
                    continue;
                };
                if range.CurrentMinimum().ok() != Some(0.) {
                    continue;
                }
                let label = format!(
                    "{} {}",
                    element.CurrentName().unwrap_or_default(),
                    element.CurrentAutomationId().unwrap_or_default()
                );
                if let Ok(maximum) = range.CurrentMaximum()
                    && let Some(duration) = player_duration(player, &label, maximum, hint)
                {
                    return Some((range, duration));
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_volume_and_never_guesses_percentage_duration() {
        assert_eq!(
            player_duration(Player::KuGou, "进度 ", 20730., None),
            Some(207300.)
        );
        assert_eq!(
            player_duration(Player::KuGou, "下载进度", 20730., None),
            None
        );
        assert_eq!(range_duration("播放器音量", 100., Some(180000.)), None);
        assert_eq!(
            range_duration("DownloadProgress", 180., Some(180000.)),
            None
        );
        assert_eq!(range_duration("播放进度", 100., None), None);
        assert_eq!(range_duration("", 100., Some(100000.)), None);
        assert_eq!(
            range_duration("播放进度", 100., Some(180000.)),
            Some(180000.)
        );
        assert_eq!(range_duration("", 180., Some(180000.)), Some(180000.));
        assert_eq!(range_duration("", 180., None), None);
        assert_eq!(range_duration("seekBar", 182.5, None), Some(182500.));
        assert_eq!(
            range_duration("playback position", 182500., None),
            Some(182500.)
        );
        assert_eq!(range_duration("播放进度", 120., Some(180000.)), None);
    }

    #[test]
    fn stale_progress_never_drives_playback_indefinitely() {
        let sample = Timeline {
            last_updated_ft: 1000,
            ..Default::default()
        };
        assert!(fresh(&sample, true, 10_001_000, 0.));
        assert!(!fresh(&sample, true, 20_001_000, 0.));
        assert!(fresh(&sample, false, 20_001_000, 0.));
        assert!(fresh(&sample, true, 20_001_000, 2000.));
        assert!(!fresh(&sample, true, 41_001_000, 5000.));
    }
}

#[test]
#[ignore = "Exercise Windows UI Automation against a hidden local seek bar"]
fn reads_native_progress_without_moving_the_slider() {
    use windows::Win32::{
        Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
        UI::{Controls::*, WindowsAndMessaging::*},
    };
    use windows::core::w;
    const TBM_GETPOS: u32 = WM_USER;

    unsafe extern "system" fn host_proc(
        hwnd: HWND,
        message: u32,
        wp: WPARAM,
        lp: LPARAM,
    ) -> LRESULT {
        unsafe { DefWindowProcW(hwnd, message, wp, lp) }
    }

    unsafe {
        let controls = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_BAR_CLASSES,
        };
        InitCommonControlsEx(&controls).ok().unwrap();
        let name = w!("SwiftPane.Lyrics.TestPlayer");
        let instance = HINSTANCE(GetModuleHandleW(None).unwrap().0);
        let class = WNDCLASSW {
            hInstance: instance,
            lpszClassName: name,
            lpfnWndProc: Some(host_proc),
            ..Default::default()
        };
        assert_ne!(RegisterClassW(&class), 0);
        let host = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT,
            name,
            w!("Test player"),
            WS_POPUP,
            -32000,
            -32000,
            600,
            100,
            None,
            None,
            Some(instance),
            None,
        )
        .unwrap();
        SetLayeredWindowAttributes(host, COLORREF(0), 0, LWA_ALPHA).unwrap();
        let _ = ShowWindow(host, SW_SHOWNOACTIVATE);
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("STATIC"),
            w!("播放进度"),
            WS_CHILD | WS_VISIBLE,
            0,
            0,
            100,
            35,
            Some(host),
            None,
            None,
            None,
        )
        .unwrap();
        let slider = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            TRACKBAR_CLASSW,
            w!("播放进度"),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP,
            100,
            0,
            500,
            35,
            Some(host),
            None,
            None,
            None,
        )
        .unwrap();
        SendMessageW(slider, TBM_SETRANGEMAX, Some(WPARAM(0)), Some(LPARAM(180)));
        SendMessageW(slider, TBM_SETPOS, Some(WPARAM(1)), Some(LPARAM(36)));
        let handle = host.0 as usize;
        let reader = std::thread::spawn(move || {
            RoInitialize(RO_INIT_MULTITHREADED).unwrap();
            let sample = find_range(&[HWND(handle as _)], Player::Qq, Some(180000.)).and_then(
                |(range, duration_ms)| {
                    let mut progress = SeekBar {
                        range: Some(range),
                        duration_ms,
                        ..SeekBar::default()
                    };
                    progress
                        .sample(Player::Qq, &Track::default(), true, None)
                        .map(|sample| sample.position_ms)
                },
            );
            RoUninitialize();
            sample
        });
        while !reader.is_finished() {
            super::pump_messages();
            std::thread::sleep(Duration::from_millis(2));
        }
        let value = SendMessageW(slider, TBM_GETPOS, None, None);
        DestroyWindow(host).unwrap();
        UnregisterClassW(name, Some(instance)).unwrap();
        assert_eq!(reader.join().unwrap(), Some(36000.));
        assert_eq!(value.0, 36);
    }
}

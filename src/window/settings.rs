use super::*;
use crate::lyrics::{Parameter, Preferences};
use crate::render::preferences::{
    Action, Binding, DEVICES, Effect, GENERAL, H, LEVEL, View, W, level_at, lyric_value_at,
};
use crate::shortcut::Shortcut;
const CLASS_NAME: PCWSTR = w!("SwiftPane.Settings.1");
const STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_POPUP.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0);

fn settings_size(work: RECT, dpi: u32) -> (i32, i32) {
    let scale = (dpi.max(96) as f32 / 96.)
        .min((work.right - work.left - 32).max(1) as f32 / W as f32)
        .min((work.bottom - work.top - 32).max(1) as f32 / H as f32);
    (
        (W as f32 * scale).round() as i32,
        (H as f32 * scale).round() as i32,
    )
}
pub(super) struct Settings {
    pub hwnd: HWND,
    host: HWND,
    pub(super) view: View,
    canvas: Option<Canvas>,
    transition: Option<Transition>,
}
const ANIMATE: usize = 2;
const DURATION_MS: f32 = 200.;

struct Transition {
    old: Surface,
    frame: Surface,
    size: (i32, i32),
    from: f32,
    start: Instant,
}

fn progress(elapsed: Duration) -> f32 {
    let t = (elapsed.as_secs_f32() * 1000. / DURATION_MS).min(1.);
    1. - (1. - t).powi(3)
}

impl Transition {
    fn begin(s: &mut Settings, p: &Panel) -> Option<Self> {
        if !animations_enabled() {
            return None;
        }
        let mut r = RECT::default();
        unsafe {
            GetClientRect(s.hwnd, &mut r).ok()?;
        }
        let size = (r.right, r.bottom);
        let canvas = s.canvas.as_ref()?;
        // On interruption the composited frame becomes the next source. Keep
        // the same pair of bitmaps, even when clicking faster than one frame.
        let (old, frame) = if let Some(prev) = s.transition.take().filter(|t| t.size == size) {
            (prev.frame, prev.old)
        } else {
            let pair = unsafe {
                let dc = GetDC(Some(s.hwnd));
                if dc.is_invalid() {
                    return None;
                }
                let pair = (Surface::new(dc, r), Surface::new(dc, r));
                ReleaseDC(Some(s.hwnd), dc);
                (pair.0?, pair.1?)
            };
            canvas
                .preferences(pair.0.dc, &r, r.right as f32 / W as f32, p, &s.view)
                .ok()?;
            pair
        };
        unsafe {
            BitBlt(
                frame.dc,
                0,
                0,
                r.right,
                r.bottom,
                Some(old.dc),
                0,
                0,
                SRCCOPY,
            )
            .ok()?;
        }
        Some(Self {
            old,
            frame,
            size: (r.right, r.bottom),
            from: s.view.indicator.unwrap_or(s.view.tab as f32),
            start: Instant::now(),
        })
    }

    fn draw(&self, dc: HDC, r: &RECT, canvas: &Canvas, p: &Panel, v: &mut View) -> bool {
        let (w, h) = self.size;
        let t = progress(self.start.elapsed());
        if t >= 1. || (w, h) != (r.right, r.bottom) {
            return false;
        }
        let scale = w as f32 / W as f32;
        let target = v.tab as f32;
        v.indicator = Some(self.from + (target - self.from) * t);
        let buf = self.frame.dc;
        if canvas.preferences(buf, r, scale, p, v).is_err() {
            return false;
        }
        let x = (96. * scale).round() as i32;
        let top = (60. * scale).round() as i32;
        let dy = ((target - self.from).signum() * 16. * scale * (1. - t)).round() as i32;
        unsafe {
            if dy != 0
                && BitBlt(
                    buf,
                    x,
                    top + dy.max(0),
                    w - x,
                    h - top - dy.abs(),
                    Some(buf),
                    x,
                    top + (-dy).max(0),
                    SRCCOPY,
                )
                .is_err()
            {
                return false;
            }
            let blend = BLENDFUNCTION {
                SourceConstantAlpha: ((1. - t) * 255.).round() as u8,
                ..Default::default()
            };
            if !GdiAlphaBlend(
                buf,
                x,
                top,
                w - x,
                h - top,
                self.old.dc,
                x,
                top,
                w - x,
                h - top,
                blend,
            )
            .as_bool()
            {
                return false;
            }
            BitBlt(dc, 0, 0, w, h, Some(buf), 0, 0, SRCCOPY).is_ok()
        }
    }
}

impl Settings {
    fn stop(&mut self) {
        self.transition = None;
        self.view.indicator = None;
        unsafe {
            let _ = KillTimer(Some(self.hwnd), ANIMATE);
        }
    }
}

pub(super) fn current() -> HWND {
    app(|a| a.settings.as_ref().map(|s| s.hwnd)).unwrap_or_default()
}
pub(super) fn repaint() {
    let h = current();
    if h.0.is_null() {
        return;
    }
    let dark = i32::from(app(|a| a.panel.theme == Theme::Dark));
    unsafe {
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark as *const i32).cast(),
            4,
        );
    }
    redraw(h);
}
// A launcher can supply STARTF_USESHOWWINDOW with SW_HIDE. Verify the
// actual state instead of interpreting ShowWindow's previous-state return.
fn present(host: HWND, hwnd: HWND) -> Result<()> {
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return Err(E_FAIL.into());
        }
        // Transfer focus after the popup is gone, so its deactivation cannot
        // take the settings window out of the foreground.
        hide(host);
        let _ = ShowWindow(hwnd, SW_RESTORE);
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            show(host);
            return Err(E_FAIL.into());
        }
        let _ = SetForegroundWindow(hwnd);
        if GetForegroundWindow() != hwnd {
            // A tray launch may not have foreground permission. Place the
            // requested window above normal windows without keeping it pinned.
            for order in [HWND_TOPMOST, HWND_NOTOPMOST] {
                let _ = SetWindowPos(
                    hwnd,
                    Some(order),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                );
            }
        }
        repaint();
        let _ = UpdateWindow(hwnd);
        SetTimer(Some(host), IDLE_RELEASE, 350, None);
    }
    Ok(())
}

pub(super) fn show_settings(host: HWND) -> Result<()> {
    let origin = app(|a| a.panel.page);
    let existing = current();
    if !existing.0.is_null() {
        app(|a| {
            if let Some(s) = a.settings.as_mut() {
                s.view.origin = origin;
            }
        });
        present(host, existing)?;
        app(|a| a.paint = None);
        return Ok(());
    }
    // The hidden panel can lend its render target to the settings window.
    let canvas = match app(|a| a.paint.take()) {
        Some(c) => c,
        None => Canvas::new()?,
    };
    unsafe {
        let instance = HINSTANCE(GetModuleHandleW(None)?.0);
        let wc = WNDCLASSW {
            hInstance: instance,
            lpszClassName: CLASS_NAME,
            lpfnWndProc: Some(proc),
            hIcon: LoadIconW(Some(instance), PCWSTR(1 as _)).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        GetMonitorInfoW(MonitorFromWindow(host, MONITOR_DEFAULTTONEAREST), &mut info).ok()?;
        let work = info.rcWork;
        let (width, height) = settings_size(work, GetDpiForWindow(host));
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            CLASS_NAME,
            w!("SwiftPane 设置"),
            STYLE,
            (work.left + work.right - width) / 2,
            (work.top + work.bottom - height) / 2,
            width,
            height,
            None,
            None,
            Some(instance),
            None,
        )?;
        let corner = DWMWCP_ROUND.0;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&corner as *const i32).cast(),
            4,
        );
        let initial = if matches!(origin, Page::Mixer | Page::Outputs) {
            DEVICES
        } else {
            GENERAL
        };
        app(|a| {
            a.panel.startup = crate::integration::startup().ok();
            a.panel.takeover = a.integration.enabled();
            a.settings = Some(Settings {
                host,
                hwnd,
                canvas: Some(canvas),
                transition: None,

                view: View {
                    origin,
                    tab: initial,
                    ..Default::default()
                },
            });
        });
        if let Err(error) = present(host, hwnd) {
            let _ = DestroyWindow(hwnd);
            return Err(error);
        }
        if initial == DEVICES {
            SetTimer(Some(hwnd), 1, 1500, None);
        }
    }
    Ok(())
}

fn open_site(hwnd: HWND, url: &str) {
    let result = unsafe {
        ShellExecuteW(
            Some(hwnd),
            w!("open"),
            &HSTRING::from(url),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    if result.0 as isize <= 32 {
        app(|a| a.panel.notice = Some("无法打开浏览器"));
    }
}

fn check_version(host: HWND) {
    use crate::update::{self, Status};
    app(|a| {
        if a.update_rx.is_some() {
            return;
        }
        let tag = match &a.panel.update {
            Status::New(v) => Some(v.clone()),
            _ => None,
        };
        let downloading = tag.is_some();
        let source = a.panel.update_source;
        a.update_rx = update::start(host, tag, source);
        a.panel.update = if a.update_rx.is_none() {
            Status::Failed("无法启动更新任务")
        } else if downloading {
            Status::Downloading(0)
        } else {
            Status::Checking
        };
    });
}
pub(super) fn recording() -> bool {
    app(|a| {
        a.settings
            .as_ref()
            .is_some_and(|s| s.view.recording.is_some())
    })
}

pub(super) fn start_lyrics(host: HWND) {
    app(|state| {
        if std::env::args_os().any(|arg| arg == "--no-lyrics") {
            state.panel.lyric_warning =
                Some("本次启动已禁用歌词，移除 --no-lyrics 后重新启动即可。");
            return;
        }
        let prefs = state.panel.lyrics;
        state.lyric_updates = crate::lyrics::start(prefs);
        if state.lyric_updates.is_none() {
            state.panel.lyric_warning = Some("歌词线程启动失败，请重新启动 SwiftPane。");
        } else if prefs.shortcut == state.panel.mixer_shortcut
            || !prefs.shortcut.register(host, LYRIC_KEY)
        {
            state.panel.lyric_warning = Some("歌词快捷键已被占用，请点击快捷键重新设置。");
        } else {
            state.lyric_key = Some(LYRIC_KEY);
        }
    });
}

impl App {
    fn apply_lyrics(&mut self, next: Preferences, save: bool) {
        if next != self.panel.lyrics {
            self.panel.lyrics = next;
            self.panel.notice = None;
            if let Some(sender) = &self.lyric_updates
                && sender
                    .send(crate::lyrics::Command {
                        prefs: next,
                        preview: false,
                    })
                    .is_err()
            {
                self.panel.lyric_warning = Some("歌词线程已停止，请重新启动 SwiftPane。");
            }
        }
        if save
            && !self
                .preference
                .as_deref()
                .is_some_and(|path| next.save(path).is_ok())
        {
            self.panel.notice = Some("歌词设置未能保存，本次修改仅在当前运行期间生效。");
        }
    }

    fn set_lyric_key(&mut self, host: HWND, next: Shortcut) -> &'static str {
        if next == self.panel.mixer_shortcut {
            return "该组合已用于音量合成器";
        }
        if next == self.panel.lyrics.shortcut && self.lyric_key.is_some() {
            return "已使用此快捷键";
        }
        let Some(path) = self.preference.as_deref() else {
            return "无法保存快捷键";
        };
        let id = if self.lyric_key == Some(LYRIC_KEY) {
            LYRIC_KEY + 1
        } else {
            LYRIC_KEY
        };
        if self.lyric_updates.is_some() && !next.register(host, id) {
            return "快捷键已被占用或系统保留";
        }
        let prefs = Preferences {
            shortcut: next,
            ..self.panel.lyrics
        };
        if prefs.save(path).is_err() {
            if self.lyric_updates.is_some() {
                unsafe {
                    let _ = UnregisterHotKey(Some(host), id);
                }
            }
            return "无法保存快捷键";
        }
        self.panel.lyrics = prefs;
        if self.lyric_updates.is_none() {
            return "已保存，下次启用歌词时生效";
        }
        if let Some(old) = self.lyric_key.replace(id) {
            unsafe {
                let _ = UnregisterHotKey(Some(host), old);
            }
        }
        self.panel.lyric_warning = None;
        "快捷键已生效"
    }
}

pub(super) fn toggle_lyrics() {
    app(|state| {
        let mut prefs = state.panel.lyrics;
        prefs.visible = !prefs.visible;
        state.apply_lyrics(prefs, true);
    });
}

fn choose_lyric_color(hwnd: HWND, index: usize) {
    use windows::Win32::UI::Controls::Dialogs::{
        CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW, ChooseColorW,
    };
    let swap = |rgb: u32| rgb.swap_bytes() >> 8;
    let colors = app(|state| state.panel.lyrics.colors);
    let mut custom = [COLORREF(0xFFFFFF); 16];
    for (slot, rgb) in custom
        .iter_mut()
        .zip(colors.into_iter().chain(Preferences::default().colors))
    {
        *slot = COLORREF(swap(rgb));
    }
    let mut dialog = CHOOSECOLORW {
        lStructSize: size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: hwnd,
        rgbResult: COLORREF(swap(colors[index])),
        lpCustColors: custom.as_mut_ptr(),
        Flags: CC_RGBINIT | CC_FULLOPEN,
        ..Default::default()
    };
    if unsafe { ChooseColorW(&mut dialog) }.as_bool() {
        app(|state| {
            let mut prefs = state.panel.lyrics;
            prefs.colors[index] = swap(dialog.rgbResult.0);
            state.apply_lyrics(prefs, true);
        });
    }
}

pub(super) fn reserved_key(id: i32) {
    app(|a| {
        let mut same = id == crate::integration::MIXER_KEY;
        if let Some(s) = a.settings.as_mut() {
            if s.view.recording == Some(Binding::Lyrics) {
                same = a.lyric_key == Some(id);
            }
            s.view.recording = None;
        }
        a.panel.notice = Some(if same {
            "已使用此快捷键"
        } else {
            "该快捷键已用于其他入口"
        });
    });
    repaint();
}

fn bind_shortcut(target: Binding, candidate: std::result::Result<Shortcut, &'static str>) {
    app(|a| {
        let Some(s) = a.settings.as_mut() else { return };
        s.view.recording = None;
        let key = match candidate {
            Ok(key) => key,
            Err(msg) => {
                a.panel.notice = Some(msg);
                return;
            }
        };
        if target == Binding::Lyrics {
            let host = s.host;
            a.panel.notice = Some(a.set_lyric_key(host, key));
            return;
        }
        if key == a.panel.lyrics.shortcut {
            a.panel.notice = Some("该组合已用于歌词显示");
            return;
        }
        if key == a.panel.mixer_shortcut {
            a.panel.notice = Some("已使用此快捷键");
            return;
        }
        let Some(path) = a.preference.as_deref() else {
            a.panel.notice = Some("无法保存快捷键");
            return;
        };
        let result = a.integration.change_shortcut(s.host, path, key);
        a.panel.mixer_shortcut = a.integration.shortcut();
        a.panel.takeover = a.integration.enabled();
        a.tray
            .mixer_tip(a.panel.takeover[2].then_some(a.panel.mixer_shortcut));
        a.panel.notice = Some(match result {
            Ok(()) if a.panel.takeover[2] => "快捷键已生效",
            Ok(()) => "已保存，打开合成器快捷键开关后生效",
            Err(msg) => msg,
        });
    });
    repaint();
}

fn invoke(hwnd: HWND, action: Action) {
    let Some((host, origin)) = app(|a| {
        let s = a.settings.as_ref()?;
        if !action.enabled(&a.panel) {
            return None;
        }
        a.panel.notice = None;
        let origin = if s.view.tab == DEVICES {
            Page::Mixer
        } else {
            s.view.origin
        };
        Some((s.host, origin))
    }) else {
        return;
    };
    match action {
        Action::Minimize => unsafe {
            let _ = ShowWindow(hwnd, SW_MINIMIZE);
            return;
        },
        Action::Close => unsafe {
            let _ = DestroyWindow(hwnd);
            return;
        },
        Action::TrayLeft(mixer) => {
            if app(|state| state.panel.mixer_default != mixer) {
                activate(host, Item::OptionRow(1));
            }
        }
        Action::AutoCheck => app(|a| {
            let on = !a.panel.auto_check;
            if a.preference
                .as_deref()
                .is_some_and(|path| crate::update::save_auto_check(path, on).is_ok())
            {
                a.panel.auto_check = on;
            } else {
                a.panel.notice = Some("无法保存更新设置");
            }
        }),
        Action::RecordShortcut(target) => app(|a| {
            if let Some(s) = a.settings.as_mut() {
                s.view.recording = (s.view.recording != Some(target)).then_some(target);
            }
        }),
        Action::ResetShortcut(target) => bind_shortcut(
            target,
            Ok(match target {
                Binding::Lyrics => Shortcut::lyrics(),
                Binding::Mixer => Shortcut::default(),
            }),
        ),
        Action::LyricRate(frame_rate) => app(|state| {
            if state.panel.lyrics.frame_rate != frame_rate {
                state.apply_lyrics(
                    Preferences {
                        frame_rate,
                        ..state.panel.lyrics
                    },
                    true,
                );
            }
        }),
        Action::ToggleLyrics => toggle_lyrics(),
        Action::LyricColor(index) => choose_lyric_color(hwnd, index),
        Action::LyricEffect(row) => {
            app(|state| {
                let lyrics = state.panel.lyrics;
                if let Some(settings) = state.settings.as_mut() {
                    let view = &mut settings.view;
                    view.dropdown = (view.dropdown != Some(row)).then_some(row);
                    view.dropdown_index = view.dropdown.and_then(|_| {
                        Effect::ROWS
                            .get(row)?
                            .iter()
                            .position(|effect| effect.selected(&lyrics))
                    });
                    view.hover = None;
                    view.focus = Some(Action::LyricEffect(row));
                }
            });
            redraw(hwnd);
        }
        Action::LyricOption(row, column) => {
            if let Some(effect) = Effect::ROWS
                .get(row)
                .and_then(|choices| choices.get(column))
                .copied()
            {
                app(|state| {
                    if let Some(settings) = state.settings.as_mut() {
                        settings.view.dropdown = None;
                        settings.view.dropdown_index = None;
                        settings.view.focus = Some(Action::LyricEffect(row));
                    }
                    let mut next = state.panel.lyrics;
                    effect.apply(&mut next);
                    if next != state.panel.lyrics {
                        state.apply_lyrics(next, true);
                    }
                });
                redraw(hwnd);
            }
        }
        Action::DismissDropdown => {
            app(|state| {
                if let Some(settings) = state.settings.as_mut() {
                    settings.view.dropdown = None;
                    settings.view.dropdown_index = None;
                }
            });
            redraw(hwnd);
        }
        Action::PreviewLyrics => app(|state| {
            if state.panel.lyrics.opacity == 0 {
                state.panel.notice = Some("请先调高歌词不透明度。");
            } else if !state.lyric_updates.as_ref().is_some_and(|sender| {
                sender
                    .send(crate::lyrics::Command {
                        prefs: state.panel.lyrics,
                        preview: true,
                    })
                    .is_ok()
            }) {
                state.panel.notice = Some("歌词服务未启用，无法预览。");
            }
        }),
        Action::LyricSlider(_) => return,
        Action::CheckUpdate => check_version(host),
        Action::UpdateSource(source) => app(|a| {
            if a.panel.update_source == source {
                return;
            }
            if a.preference
                .as_deref()
                .is_some_and(|path| crate::update::save_source(path, source).is_ok())
            {
                a.panel.update_source = source;
                a.panel.update = crate::update::Status::Ready;
            } else {
                a.panel.notice = Some("无法保存更新源");
            }
        }),
        Action::Repository => open_site(hwnd, crate::update::REPO),
        Action::Releases => open_site(hwnd, crate::update::RELEASES),
        Action::Tab(index) => {
            if app(|a| a.settings.as_ref().is_some_and(|s| s.view.tab == index)) {
                return;
            }
            app(|a| {
                if let Some(s) = a.settings.as_mut() {
                    let next = Transition::begin(s, &a.panel);
                    s.stop();
                    if let Some(next) = next {
                        if unsafe { SetTimer(Some(hwnd), ANIMATE, 15, None) } != 0 {
                            s.transition = Some(next);
                        }
                    }
                    if !matches!(s.view.focus, Some(Action::Tab(_))) {
                        s.view.focus = None;
                    }
                    s.view.recording = None;
                    s.view.dropdown = None;
                    s.view.dropdown_index = None;
                    s.view.wheel = 0;
                    s.view.tab = index;
                    s.view.hover = None;
                }
            });
            unsafe {
                let _ = KillTimer(Some(hwnd), 1);
            }
            if index == DEVICES {
                unsafe {
                    SetTimer(Some(hwnd), 1, 1500, None);
                }
                reload_displays(hwnd);
            }
        }
        Action::Style(mode) => apply_theme(
            host,
            mode.unwrap_or_else(Theme::system),
            mode.is_none(),
            true,
        ),
        Action::VolumeMode(curve) => set_curve(host, curve),
        LEVEL => return,
        Action::Control(Item::SystemLink) => {
            if let Some(uri) = Item::SystemLink.uri(origin) {
                let result = unsafe {
                    ShellExecuteW(
                        Some(hwnd),
                        w!("open"),
                        &HSTRING::from(uri),
                        None,
                        None,
                        SW_SHOWNORMAL,
                    )
                };
                if result.0 as isize <= 32 {
                    app(|a| a.panel.notice = Some("无法打开系统设置"));
                }
            }
        }
        Action::Control(i) => activate(
            if matches!(i, Item::OptionRow(1..=4)) {
                host
            } else {
                hwnd
            },
            i,
        ),
    }
    repaint();
}

fn adjust(hwnd: HWND, action: Action, delta: i32) {
    if delta == 0 {
        return;
    }
    app(|a| {
        if let Action::LyricSlider(param) = action {
            let mut prefs = a.panel.lyrics;
            let value = i32::from(param.value(&prefs)) + delta;
            param.set(&mut prefs, value);
            a.apply_lyrics(prefs, true);
        } else {
            let change = a.panel.step(Item::Brightness, delta);
            a.submit(change);
        }
    });
    redraw(hwnd);
}
fn displays() -> bool {
    app(|a| a.settings.as_ref().is_some_and(|s| s.view.tab == DEVICES))
}
fn dropdown_open() -> bool {
    app(|a| {
        a.settings
            .as_ref()
            .is_some_and(|s| s.view.dropdown.is_some())
    })
}
fn close_dropdown() -> bool {
    app(|a| {
        let Some(view) = a.settings.as_mut().map(|s| &mut s.view) else {
            return false;
        };
        let open = view.dropdown.take().is_some();
        view.dropdown_index = None;
        open
    })
}
fn move_focus(hwnd: HWND, reverse: bool) {
    app(|a| {
        if let Some(s) = a.settings.as_mut() {
            let v = &mut s.view;
            let mut items: Vec<_> = v
                .layout()
                .into_iter()
                .map(|(i, _)| i)
                .filter(|i| i.enabled(&a.panel))
                .collect();
            if reverse {
                items.reverse();
            }
            let index = items
                .iter()
                .position(|i| Some(*i) == v.focus)
                .map_or(0, |i| (i + 1) % items.len());
            v.focus = Some(items[index]);
        }
    });
    redraw(hwnd);
}
unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NCHITTEST => {
                let mut point = POINT {
                    x: lp.0 as i16 as i32,
                    y: (lp.0 >> 16) as i16 as i32,
                };
                let mut rect = RECT::default();
                let _ = GetClientRect(hwnd, &mut rect);
                let scale = rect.right.max(1) as f32 / W as f32;
                if ScreenToClient(hwnd, &mut point).as_bool()
                    && (100.0..730.0).contains(&(point.x as f32 / scale))
                    && (0.0..58.0).contains(&(point.y as f32 / scale))
                {
                    return LRESULT(HTCAPTION as isize);
                }
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            WM_TIMER if wp.0 == ANIMATE => {
                if IsIconic(hwnd).as_bool() {
                    app(|a| {
                        if let Some(s) = a.settings.as_mut() {
                            s.stop();
                        }
                    });
                } else {
                    redraw(hwnd);
                }
            }
            WM_TIMER if wp.0 == 1 && displays() && GetForegroundWindow() == hwnd => {
                app(|a| {
                    if a.settings
                        .as_ref()
                        .is_some_and(|s| s.view.down != Some(LEVEL))
                    {
                        a.devices.refresh_brightness();
                    }
                });
            }
            WM_SIZE if wp.0 == SIZE_MINIMIZED as usize => {
                app(|a| {
                    if let Some(s) = a.settings.as_mut() {
                        s.stop();
                        s.canvas = None;
                    }
                });
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let mut r = RECT::default();
                let _ = GetClientRect(hwnd, &mut r);
                app(|a| {
                    if let Some(s) = a.settings.as_mut() {
                        if r.right <= 0 || r.bottom <= 0 {
                            return;
                        }
                        if s.canvas.is_none() {
                            s.canvas = Canvas::new().ok();
                        }
                        let Some(canvas) = s.canvas.as_ref() else {
                            return;
                        };
                        if let Some(t) = &s.transition {
                            if t.draw(dc, &r, canvas, &a.panel, &mut s.view) {
                                return;
                            }
                            s.stop();
                        }
                        let scale = r.right as f32 / W as f32;
                        if scale > 0.
                            && s.canvas
                                .as_ref()
                                .unwrap()
                                .preferences(dc, &r, scale, &a.panel, &s.view)
                                .is_err()
                        {
                            if let Ok(new) = Canvas::new() {
                                let _ = new.preferences(dc, &r, scale, &a.panel, &s.view);
                                s.canvas = Some(new);
                            }
                        }
                    }
                });
                let _ = EndPaint(hwnd, &ps);
            }
            WM_DPICHANGED => {
                let r = &*(lp.0 as *const RECT);
                let mut info = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                let monitor = MonitorFromRect(r, MONITOR_DEFAULTTONEAREST);
                let (width, height) = if GetMonitorInfoW(monitor, &mut info).as_bool() {
                    settings_size(info.rcWork, wp.0 as u16 as u32)
                } else {
                    (r.right - r.left, r.bottom - r.top)
                };
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    r.left,
                    r.top,
                    width,
                    height,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                redraw(hwnd);
            }
            WM_EXITSIZEMOVE | WM_DISPLAYCHANGE if displays() => reload_displays(hwnd),
            WM_ACTIVATE if wp.0 as u16 == WA_INACTIVE as u16 => {
                app(|a| {
                    if let Some(s) = a.settings.as_mut() {
                        s.view.recording = None;
                        s.view.dropdown = None;
                        s.view.dropdown_index = None;
                    }
                });
                redraw(hwnd);
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            WM_ACTIVATE if wp.0 as u16 != WA_INACTIVE as u16 => {
                app(|a| a.panel.startup = crate::integration::startup().ok());
                if displays() {
                    reload_displays(hwnd);
                }
                redraw(hwnd);
            }
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEWHEEL => {
                let mut r = RECT::default();
                let _ = GetClientRect(hwnd, &mut r);
                let scale = r.right.max(1) as f32 / W as f32;
                let mut pt = POINT {
                    x: lp.0 as i16 as i32,
                    y: (lp.0 >> 16) as i16 as i32,
                };
                if msg == WM_MOUSEWHEEL {
                    let _ = ScreenToClient(hwnd, &mut pt);
                }
                let x = pt.x as f32 / scale;
                if x >= 96. && matches!(msg, WM_LBUTTONDOWN | WM_MOUSEWHEEL) {
                    app(|a| {
                        if let Some(s) = a.settings.as_mut() {
                            if s.transition.is_some() {
                                s.stop();
                                redraw(hwnd);
                            }
                        }
                    });
                }
                let hit = app(|a| {
                    a.settings
                        .as_ref()?
                        .view
                        .hit(&a.panel, x, pt.y as f32 / scale)
                });
                if msg == WM_MOUSEWHEEL {
                    if let Some(action) = hit.filter(|action| action.is_slider()) {
                        let steps = app(|a| {
                            let v = &mut a.settings.as_mut().unwrap().view;
                            v.wheel += (wp.0 >> 16) as i16 as i32;
                            let ticks = v.wheel / 120;
                            v.wheel %= 120;
                            ticks
                        });
                        let step = if matches!(
                            action,
                            Action::LyricSlider(
                                Parameter::Shake | Parameter::Linger | Parameter::Timing
                            )
                        ) {
                            1
                        } else {
                            2
                        };
                        adjust(hwnd, action, steps * step);
                    }
                    return LRESULT(0);
                }
                if msg == WM_MOUSEMOVE {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        ..Default::default()
                    };
                    let _ = TrackMouseEvent(&mut track);
                    if hit.is_some_and(|action| action != Action::DismissDropdown) {
                        let _ = SetCursor(LoadCursorW(None, IDC_HAND).ok());
                    }
                }
                if msg == WM_LBUTTONDOWN {
                    SetCapture(hwnd);
                }
                let fire = app(|a| {
                    let v = &mut a.settings.as_mut()?.view;
                    if v.hover != hit || msg != WM_MOUSEMOVE {
                        redraw(hwnd);
                    }
                    v.hover = hit;
                    if msg == WM_LBUTTONDOWN {
                        if !matches!(hit, Some(Action::RecordShortcut(_))) {
                            v.recording = None;
                        }
                        v.down = hit;
                        v.focus = hit.filter(|action| action.is_slider());
                    }
                    if let Some(Action::LyricSlider(param)) = v.down {
                        let commit = msg == WM_LBUTTONUP;
                        if commit {
                            v.down = None;
                        }
                        let mut prefs = a.panel.lyrics;
                        param.set(&mut prefs, lyric_value_at(param, x));
                        if commit || prefs != a.panel.lyrics {
                            a.apply_lyrics(prefs, commit);
                            redraw(hwnd);
                        }
                        return None;
                    }
                    if v.down == Some(LEVEL) {
                        if msg == WM_LBUTTONUP {
                            v.down = None;
                        }
                        let delta = i32::from(level_at(x)) - i32::from(a.panel.brightness()?);
                        if delta != 0 {
                            let change = a.panel.step(Item::Brightness, delta);
                            a.submit(change);
                            redraw(hwnd);
                        }
                        return None;
                    }
                    if msg == WM_LBUTTONUP && v.down.take() == hit {
                        hit
                    } else {
                        None
                    }
                });
                if msg == WM_LBUTTONUP && GetCapture() == hwnd {
                    let _ = ReleaseCapture();
                }
                if let Some(action) = fire {
                    invoke(hwnd, action);
                }
            }
            WM_CAPTURECHANGED | MOUSE_LEAVE => {
                app(|a| {
                    if let Some(s) = a.settings.as_mut() {
                        s.view.hover = None;
                        if msg == WM_CAPTURECHANGED {
                            if matches!(s.view.down.take(), Some(Action::LyricSlider(_))) {
                                a.apply_lyrics(a.panel.lyrics, true);
                            }
                        }
                    }
                });
                redraw(hwnd);
            }
            WM_KEYDOWN | WM_SYSKEYDOWN if recording() => {
                if lp.0 & (1 << 30) != 0 {
                    return LRESULT(0);
                }
                let key = VIRTUAL_KEY(wp.0 as u16);
                if key == VK_ESCAPE {
                    app(|a| {
                        if let Some(s) = a.settings.as_mut() {
                            s.view.recording = None;
                        }
                    });
                    redraw(hwnd);
                } else if let Some(result) = Shortcut::capture(key) {
                    if let Some(target) = app(|state| state.settings.as_ref()?.view.recording) {
                        bind_shortcut(target, result);
                    }
                }
            }
            WM_KEYDOWN
                if dropdown_open()
                    && matches!(
                        VIRTUAL_KEY(wp.0 as u16),
                        VK_ESCAPE | VK_UP | VK_DOWN | VK_RETURN | VK_SPACE
                    ) =>
            {
                let key = VIRTUAL_KEY(wp.0 as u16);
                app(|state| {
                    let Some(row) = state
                        .settings
                        .as_ref()
                        .and_then(|settings| settings.view.dropdown)
                    else {
                        return;
                    };
                    let len = Effect::ROWS[row].len();
                    if matches!(key, VK_ESCAPE) {
                        if let Some(settings) = state.settings.as_mut() {
                            settings.view.dropdown = None;
                            settings.view.dropdown_index = None;
                        }
                    } else if matches!(key, VK_UP | VK_DOWN) {
                        if let Some(settings) = state.settings.as_mut() {
                            let current = settings.view.dropdown_index.unwrap_or(0);
                            let next = if matches!(key, VK_UP) {
                                (current + len - 1) % len
                            } else {
                                (current + 1) % len
                            };
                            settings.view.dropdown_index = Some(next);
                            settings.view.hover = None;
                        }
                    } else {
                        let column = state
                            .settings
                            .as_ref()
                            .and_then(|settings| settings.view.dropdown_index);
                        let Some(effect) = column
                            .and_then(|column| Effect::ROWS[row].get(column))
                            .copied()
                        else {
                            return;
                        };
                        if let Some(settings) = state.settings.as_mut() {
                            settings.view.dropdown = None;
                            settings.view.dropdown_index = None;
                        }
                        let mut next = state.panel.lyrics;
                        effect.apply(&mut next);
                        if next != state.panel.lyrics {
                            state.apply_lyrics(next, true);
                        }
                    }
                });
                redraw(hwnd);
            }
            WM_KEYDOWN if VIRTUAL_KEY(wp.0 as u16) == VK_TAB && close_dropdown() => {
                move_focus(hwnd, GetKeyState(VK_SHIFT.0 as i32) < 0);
            }
            WM_KEYDOWN => match VIRTUAL_KEY(wp.0 as u16) {
                VK_ESCAPE => {
                    let _ = DestroyWindow(hwnd);
                }
                key @ (VK_LEFT | VK_RIGHT | VK_DOWN | VK_UP)
                    if app(|a| {
                        a.settings
                            .as_ref()
                            .is_some_and(|s| s.view.focus.is_some_and(Action::is_slider))
                    }) =>
                {
                    adjust(
                        hwnd,
                        app(|state| state.settings.as_ref()?.view.focus).unwrap_or(LEVEL),
                        if matches!(key, VK_LEFT | VK_DOWN) {
                            -1
                        } else {
                            1
                        },
                    );
                }
                VK_TAB | VK_DOWN | VK_UP => {
                    let reverse = wp.0 == VK_UP.0 as usize
                        || (wp.0 == VK_TAB.0 as usize && GetKeyState(VK_SHIFT.0 as i32) < 0);
                    move_focus(hwnd, reverse);
                }
                VK_RETURN | VK_SPACE => {
                    if let Some(act) = app(|a| a.settings.as_ref()?.view.focus) {
                        invoke(hwnd, act);
                    }
                }
                _ => {}
            },
            WM_DESTROY => {
                if let Some(host) = app(|state| state.settings.take().map(|settings| settings.host))
                {
                    if !IsWindowVisible(host).as_bool() {
                        SetTimer(Some(host), IDLE_RELEASE, 500, None);
                    }
                }
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        LRESULT(0)
    }
}

#[test]
fn settings_size_fits_the_monitor_work_area() {
    for (width, height, dpi) in [(1920, 1040, 96), (1366, 720, 120), (3840, 2080, 192)] {
        let work = RECT {
            left: -width,
            top: 40,
            right: 0,
            bottom: height + 40,
        };
        let (client_width, client_height) = settings_size(work, dpi);
        assert!(client_width <= width - 32 && client_height <= height - 32);
        assert!((client_width * H - client_height * W).abs() <= W);
        if dpi == 96 {
            assert_eq!((client_width, client_height), (W, H));
        }
    }
}

#[test]
fn settings_motion_settles() {
    let at = |ms| progress(Duration::from_millis(ms));
    assert_eq!(at(0), 0.);
    assert!(at(20) < at(90) && at(90) < at(180));
    assert_eq!(at(200), 1.);
    assert_eq!(at(500), 1.);
}

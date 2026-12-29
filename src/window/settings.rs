use super::*;
use crate::render::preferences::{Action, H, View, W};
use crate::render::preferences::{LEVEL, level_at};
const CLASS_NAME: PCWSTR = w!("SwiftPane.Settings.1");
const STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0);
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
        let x = (190. * scale).round() as i32;
        let dy = ((target - self.from).signum() * 16. * scale * (1. - t)).round() as i32;
        unsafe {
            if dy != 0
                && BitBlt(
                    buf,
                    x,
                    dy.max(0),
                    w - x,
                    h - dy.abs(),
                    Some(buf),
                    x,
                    (-dy).max(0),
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
            if !GdiAlphaBlend(buf, x, 0, w - x, h, self.old.dc, x, 0, w - x, h, blend).as_bool() {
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
pub(super) fn show_settings(host: HWND) -> Result<()> {
    let origin = app(|a| a.panel.page);
    let existing = current();
    if !existing.0.is_null() {
        app(|a| {
            if let Some(s) = a.settings.as_mut() {
                s.view.origin = origin;
            }
        });
        hide(host);
        app(|a| a.paint = None);
        unsafe {
            let _ = ShowWindow(existing, SW_RESTORE);
            let _ = SetForegroundWindow(existing);
        }
        repaint();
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
        let dpi = GetDpiForWindow(host).max(96);
        let scale = (dpi as f32 / 96.)
            .min((work.right - work.left - 32) as f32 / W as f32)
            .min((work.bottom - work.top - 90) as f32 / H as f32);
        let mut r = RECT {
            right: (W as f32 * scale).round() as i32,
            bottom: (H as f32 * scale).round() as i32,
            ..Default::default()
        };
        AdjustWindowRectExForDpi(&mut r, STYLE, false, WS_EX_APPWINDOW, dpi)?;
        let (width, height) = (r.right - r.left, r.bottom - r.top);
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
        hide(host);
        SetTimer(Some(host), IDLE_RELEASE, 350, None);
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
                    tab: if matches!(origin, Page::Mixer | Page::Outputs) {
                        2
                    } else {
                        0
                    },
                    ..Default::default()
                },
            });
        });
        repaint();
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = UpdateWindow(hwnd);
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
        a.update_rx = update::start(host, tag);
        a.panel.update = if a.update_rx.is_none() {
            Status::Failed("无法启动更新任务")
        } else if downloading {
            Status::Downloading(0)
        } else {
            Status::Checking
        };
    });
}
fn invoke(hwnd: HWND, action: Action) {
    let Some((host, origin)) = app(|a| {
        let s = a.settings.as_ref()?;
        if !action.enabled(&a.panel) {
            return None;
        }
        a.panel.notice = None;
        Some((s.host, s.view.origin))
    }) else {
        return;
    };
    match action {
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
        Action::CheckUpdate => check_version(host),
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
                    if s.view.focus == Some(LEVEL) {
                        s.view.focus = None;
                    }
                    s.view.tab = index;
                    s.view.hover = None;
                }
            });
            unsafe {
                let _ = KillTimer(Some(hwnd), 1);
            }
            if index == 3 {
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

fn adjust(hwnd: HWND, delta: i32) {
    app(|a| {
        let change = a.panel.step(Item::Brightness, delta);
        a.submit(change);
    });
    redraw(hwnd);
}
fn displays() -> bool {
    app(|a| a.settings.as_ref().is_some_and(|s| s.view.tab == 3))
}
unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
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
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                redraw(hwnd);
            }
            WM_EXITSIZEMOVE | WM_DISPLAYCHANGE if displays() => reload_displays(hwnd),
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
                if x >= 190. && matches!(msg, WM_LBUTTONDOWN | WM_MOUSEWHEEL) {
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
                    if hit == Some(LEVEL) {
                        let steps = app(|a| {
                            let v = &mut a.settings.as_mut().unwrap().view;
                            v.wheel += (wp.0 >> 16) as i16 as i32;
                            let ticks = v.wheel / 120;
                            v.wheel %= 120;
                            ticks
                        });
                        adjust(hwnd, steps * 2);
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
                    if hit.is_some() {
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
                        v.down = hit;
                        v.focus = hit.filter(|i| *i == LEVEL);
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
                            s.view.down = None;
                        }
                    }
                });
                redraw(hwnd);
            }
            WM_KEYDOWN => match VIRTUAL_KEY(wp.0 as u16) {
                VK_ESCAPE => {
                    let _ = DestroyWindow(hwnd);
                }
                key @ (VK_LEFT | VK_RIGHT | VK_DOWN | VK_UP)
                    if app(|a| {
                        a.settings
                            .as_ref()
                            .is_some_and(|s| s.view.tab == 3 && s.view.focus == Some(LEVEL))
                    }) =>
                {
                    adjust(
                        hwnd,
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
                VK_RETURN | VK_SPACE => {
                    if let Some(act) = app(|a| a.settings.as_ref()?.view.focus) {
                        invoke(hwnd, act);
                    }
                }
                _ => {}
            },
            WM_DESTROY => {
                if let Some(host) = app(|a| a.settings.take().map(|s| s.host)) {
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
fn settings_motion_settles() {
    let at = |ms| progress(Duration::from_millis(ms));
    assert_eq!(at(0), 0.);
    assert!(at(20) < at(90) && at(90) < at(180));
    assert_eq!(at(200), 1.);
    assert_eq!(at(500), 1.);
}

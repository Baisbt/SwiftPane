mod settings;
use crate::{
    devices::{self, Change, Devices},
    panel::{HEIGHT, Item, Page, Panel, WIDTH},
    render::Canvas,
    theme::Theme,
    tray::{self, Tray},
};
use std::{
    cell::RefCell,
    time::{Duration, Instant},
};
use windows::{
    Devices::Radios::{Radio, RadioAccessStatus},
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::{
            LibraryLoader::GetModuleHandleW,
            WinRT::{RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize},
        },
        UI::{HiDpi::*, Input::KeyboardAndMouse::*, Shell::ShellExecuteW, WindowsAndMessaging::*},
    },
    core::{Error, HSTRING, PCWSTR, Result, w},
};

const CLASS: PCWSTR = w!("SwiftPane.Rust.Panel.1");
const WATCH_FOCUS: usize = 3;
const REFRESH: usize = 1;
const TRAY_RETRY: usize = 2;
const IDLE_RELEASE: usize = 4;
const MEDIA_RETRY: usize = 5;
const MEDIA_DELAYS: [u32; 5] = [160, 260, 420, 650, 900];
const KEEP_WARM_MS: u32 = 4_000;
const MOUSE_LEAVE: u32 = 0x02a3; // WM_MOUSELEAVE
const HOTKEY: i32 = 1;
const LYRIC_KEY: i32 = 4;

const RADIO_PERMISSION: u32 = WM_APP + 8;

const FRAME: u32 = WM_APP + 9;

// Wait for the compositor off the UI thread, only while a scroll is moving.
fn frame_clock(hwnd: HWND) -> Option<std::sync::mpsc::SyncSender<()>> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let handle = hwnd.0 as usize;
    std::thread::Builder::new()
        .name("swiftpane-frame".into())
        .stack_size(128 * 1024)
        .spawn(move || {
            while rx.recv().is_ok() {
                let start = Instant::now();
                if unsafe { DwmFlush() }.is_err() || start.elapsed() < Duration::from_millis(1) {
                    std::thread::sleep(Duration::from_millis(7));
                }
                if unsafe { PostMessageW(Some(HWND(handle as _)), FRAME, WPARAM(0), LPARAM(0)) }
                    .is_err()
                {
                    break;
                }
            }
        })
        .ok()?;
    Some(tx)
}

#[derive(Default)]
struct Motion {
    target: f32,
    velocity: f32,
    last: Option<Instant>,
}
impl Motion {
    fn push(&mut self, pos: f32, max: f32, delta: f32) {
        if self.last.is_none() || (self.target - pos) * delta < 0. {
            self.target = pos;
            self.velocity = 0.;
        }
        self.target = (self.target + delta).clamp(0., max);
        self.last.get_or_insert_with(Instant::now);
    }
    fn advance(&mut self, pos: f32, max: f32, now: Instant) -> f32 {
        let Some(last) = self.last else { return pos };
        self.last = Some(now);
        self.target = self.target.min(max);
        let dt = (now - last).as_secs_f32();
        // Exact critically damped spring step, independent of refresh rate.
        let w = 38.;
        let gap = self.target - pos;
        let decay = (-w * dt).exp();
        let b = w * gap - self.velocity;
        let left = (gap + b * dt) * decay;
        self.velocity = (self.velocity + w * b * dt) * decay;
        if left.abs() < 0.15 || left * gap <= 0. {
            self.last = None;
            self.velocity = 0.;
            self.target
        } else {
            self.target - left
        }
    }
}
struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            RoUninitialize();
        }
    }
}

struct App {
    hwnd: HWND,
    lyric_updates: Option<std::sync::mpsc::Sender<crate::lyrics::Command>>,
    lyric_key: Option<i32>,
    update_rx: Option<std::sync::mpsc::Receiver<crate::update::Event>>,
    settings: Option<settings::Settings>,
    panel: Panel,
    preference: Option<std::path::PathBuf>,
    integration: crate::integration::Integration,
    requesting_radio: bool,
    devices: Devices,
    paint: Option<Canvas>,
    tray: Tray,
    scale: f32,
    tick: u32,
    overlay_target: Option<HWND>,
    watched_foreground: Option<HWND>,
    lost_focus: Option<Instant>,
    wheel: i32,
    motion: Motion,
    frames: Option<std::sync::mpsc::SyncSender<()>>,
    media_retry: usize,
    frame_pending: bool,
    entrance: Option<Entrance>,
    slide: Option<PageSlide>,
}

impl App {
    fn request_frame(&mut self) -> bool {
        if self.frame_pending {
            return true;
        }
        if self.frames.is_none() {
            self.frames = frame_clock(self.hwnd);
        }
        self.frame_pending = self
            .frames
            .as_ref()
            .is_some_and(|sender| sender.try_send(()).is_ok());
        self.frame_pending
    }
    fn schedule(&mut self) {
        if !self.frame_pending
            && (self.motion.last.is_some() || self.entrance.is_some() || self.slide.is_some())
        {
            self.request_frame();
        }
    }
    fn submit(&mut self, change: Option<Change>) {
        if let Some(command) = change {
            self.devices.change(command);
        }
    }
}

// The window and all its UI resources belong to a single message thread.
// Drop the borrow before calls that dispatch nested messages (e.g. ShowWindow).
thread_local!(static APP:RefCell<Option<App>>=const {RefCell::new(None)});
fn app<T: Default>(f: impl FnOnce(&mut App) -> T) -> T {
    APP.with(|cell| {
        cell.try_borrow_mut()
            .ok()
            .and_then(|mut a| a.as_mut().map(f))
            .unwrap_or_default()
    })
}

pub fn run(tray_only: bool, mixer: bool) -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        if let Ok(window) = FindWindowW(CLASS, None) {
            if !tray_only {
                let mut pid = 0;
                GetWindowThreadProcessId(window, Some(&mut pid));
                if pid != 0 {
                    let _ = AllowSetForegroundWindow(pid);
                }
                PostMessageW(
                    Some(window),
                    if mixer { tray::MIXER } else { tray::OPEN },
                    WPARAM(0),
                    LPARAM(0),
                )?;
            }
            return Ok(());
        }
        RoInitialize(RO_INIT_SINGLETHREADED)?;
        let _apartment = Apartment;
        let hwnd = create(Theme::path())?;
        settings::start_lyrics(hwnd);
        if !tray_only {
            if mixer {
                navigate(hwnd, Page::Mixer);
            }
            show(hwnd);
        }
        let mut msg = MSG::default();
        loop {
            match GetMessageW(&mut msg, None, 0, 0).0 {
                0 => return Ok(()),
                -1 => return Err(Error::from_thread()),
                _ => {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
    }
}

fn create(preference: Option<std::path::PathBuf>) -> Result<HWND> {
    let manual = preference.as_deref().and_then(Theme::load);
    let follow_system = preference.is_some() && manual.is_none();
    let theme = if follow_system {
        Theme::system()
    } else {
        manual.unwrap_or_default()
    };
    let mixer_default = preference.as_ref().is_some_and(|p| {
        std::fs::read_to_string(p.with_file_name("tray.txt")).is_ok_and(|s| s.trim() == "mixer")
    });
    unsafe {
        let instance = HINSTANCE(GetModuleHandleW(None)?.0);
        let class = WNDCLASSW {
            hInstance: instance,
            lpszClassName: CLASS,
            lpfnWndProc: Some(window_proc),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(Error::from_thread());
        }
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            CLASS,
            w!("SwiftPane"),
            WS_POPUP,
            0,
            0,
            WIDTH,
            HEIGHT,
            None,
            None,
            Some(instance),
            None,
        )?;
        for (attr, n) in [
            (DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0),
            (
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                i32::from(theme == Theme::Dark),
            ),
            (DWMWA_TRANSITIONS_FORCEDISABLED, 1),
        ] {
            let _ = DwmSetWindowAttribute(hwnd, attr, (&n as *const i32).cast(), 4);
        }
        let hotkey = RegisterHotKey(
            Some(hwnd),
            HOTKEY,
            MOD_ALT | MOD_CONTROL | MOD_NOREPEAT,
            b'Q' as u32,
        )
        .is_ok();
        let mut integration = crate::integration::Integration::default();
        let restored = preference
            .as_deref()
            .is_none_or(|path| integration.load(hwnd, path));
        let shortcut = integration.shortcut();
        let mixer_key = integration.enabled()[2];
        let tray = Tray::new(hwnd, hotkey, mixer_key.then_some(shortcut), theme)?;
        let tray_added = tray.add();
        #[cfg(test)]
        println!(
            "Tray added: {tray_added}, registered Ctrl+Alt+Q: {hotkey}, mixer shortcut: {mixer_key}"
        );
        if !tray_added {
            SetTimer(Some(hwnd), TRAY_RETRY, 3000, None);
        }
        let devices = Devices::new(hwnd);
        let auto_check = preference.as_deref().is_some_and(crate::update::auto_check);
        let update_source = preference
            .as_deref()
            .map(crate::update::source)
            .unwrap_or_default();
        // Startup is check-only. A download always requires a separate user action.
        let update_rx = if auto_check {
            crate::update::start(hwnd, None, update_source)
        } else {
            None
        };
        let update = if update_rx.is_some() {
            crate::update::Status::Checking
        } else if auto_check {
            crate::update::Status::Failed("无法启动更新检查")
        } else {
            crate::update::Status::Ready
        };
        let state = App {
            hwnd,
            lyric_updates: None,
            lyric_key: None,
            update_rx,
            settings: None,
            panel: Panel {
                mixer_shortcut: shortcut,
                lyrics: preference
                    .as_deref()
                    .map(crate::lyrics::Preferences::load)
                    .unwrap_or_default(),

                auto_check,
                update_source,
                update,
                curve: preference
                    .as_deref()
                    .map(crate::panel::Curve::load)
                    .unwrap_or_default(),
                mixer_default,
                takeover: integration.enabled(),
                blocked: crate::blocklist::Blocklist::load(preference.as_deref()),
                startup: crate::integration::startup().ok(),
                notice: (!restored).then_some("接管启动失败"),
                theme,
                follow_system,
                ..Default::default()
            },
            preference,
            integration,
            requesting_radio: false,
            devices,
            paint: None,
            tray,
            scale: 1.,
            tick: 0,
            overlay_target: None,
            watched_foreground: None,
            lost_focus: None,
            wheel: 0,
            motion: Motion::default(),
            frames: None,
            media_retry: 0,
            frame_pending: false,
            entrance: None,
            slide: None,
        };
        APP.with(|cell| cell.replace(Some(state)));
        Ok(hwnd)
    }
}

// Compare client bounds, since maximized window frames can extend past the screen.
fn fullscreen_target(panel: HWND) -> Option<HWND> {
    fullscreen_window(panel, unsafe { GetForegroundWindow() })
}
fn fullscreen_window(panel: HWND, target: HWND) -> Option<HWND> {
    unsafe {
        if target.0.is_null()
            || target == panel
            || target == GetDesktopWindow()
            || target == GetShellWindow()
            || !IsWindowVisible(target).as_bool()
            || IsIconic(target).as_bool()
        {
            return None;
        }
        let mut class = [0u16; 64];
        let len = GetClassNameW(target, &mut class) as usize;
        if matches!(
            String::from_utf16_lossy(&class[..len]).as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
        ) {
            return None;
        }
        let monitor = MonitorFromWindow(target, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        GetMonitorInfoW(monitor, &mut info).ok().ok()?;
        let mut r = RECT::default();
        GetClientRect(target, &mut r).ok()?;
        let mut p = POINT::default();
        ClientToScreen(target, &mut p).ok().ok()?;
        let m = info.rcMonitor;
        (p.x <= m.left && p.y <= m.top && p.x + r.right >= m.right && p.y + r.bottom >= m.bottom)
            .then_some(target)
    }
}

#[derive(Clone, Copy)]
struct Entrance {
    start: Instant,
    right: i32,
    bottom: i32,
    scale: f32,
}
fn pop_scale(t: f32) -> f32 {
    let u = 1. - t.clamp(0., 1.);
    1. + 0.16 * u * u * (1.65 - 2.65 * u)
}
fn pop_frame(hwnd: HWND) {
    // Keep the gear under the pointer until release, even during the entrance.
    let Some(e) = app(|a| {
        a.entrance
            .filter(|_| a.panel.pressed != Some(Item::Settings))
    }) else {
        return;
    };
    let t = e.start.elapsed().as_secs_f32() / 0.245;
    let factor = pop_scale(t);
    let scale = e.scale * factor;
    let w = (WIDTH as f32 * scale).round() as i32;
    let h = (HEIGHT as f32 * scale).round() as i32;
    let lift = ((1. - factor) * 72. * e.scale).round() as i32;
    app(|a| {
        a.scale = scale;
        if t >= 1. {
            a.entrance = None;
        }
        a.schedule();
    });
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            e.right - w,
            e.bottom - h + lift,
            w,
            h,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOCOPYBITS,
        );
        redraw(hwnd);
        if IsWindowVisible(hwnd).as_bool() {
            let _ = UpdateWindow(hwnd);
        }
    }
}
// Match the monitor interface path to WMI's DISPLAY\...\..._0 instance.
pub(crate) fn display_instance(monitor: HMONITOR) -> Option<String> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let mut device = DISPLAY_DEVICEW {
        cb: size_of::<DISPLAY_DEVICEW>() as u32,
        ..Default::default()
    };
    unsafe {
        GetMonitorInfoW(monitor, &mut info.monitorInfo).ok().ok()?;
        EnumDisplayDevicesW(
            PCWSTR(info.szDevice.as_ptr()),
            0,
            &mut device,
            EDD_GET_DEVICE_INTERFACE_NAME,
        )
        .ok()
        .ok()?;
    }
    let path = String::from_utf16_lossy(&device.DeviceID);
    let (id, _) = path.strip_prefix("\\\\?\\")?.split_once("#{")?;
    Some(format!("{}_0", id.replace('#', "\\").to_ascii_uppercase()))
}

fn position(hwnd: HWND) {
    unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let target = app(|a| a.overlay_target);
        let monitor = if let Some(window) = target {
            MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST)
        } else {
            MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST)
        };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return;
        }
        let work = if target.is_some() {
            info.rcMonitor
        } else {
            info.rcWork
        };
        let (mut dx, mut dy) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let (margin_x, margin_y) = (20, 14);
        let scale = (dx as f32 / 96.)
            .min((work.right - work.left) as f32 / (WIDTH + 2 * margin_x) as f32)
            .min((work.bottom - work.top) as f32 / (HEIGHT + 2 * margin_y) as f32);
        let px = |v: i32| (v as f32 * scale).round() as i32;
        let instance = display_instance(monitor);
        app(|a| {
            a.panel.display_instance = instance;
            a.devices.change(Change::Screen(monitor.0 as usize));
            a.scale = scale;
            a.entrance = None;
        });
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            work.right - px(WIDTH + margin_x),
            work.bottom - px(HEIGHT + margin_y),
            px(WIDTH),
            px(HEIGHT),
            SWP_NOACTIVATE,
        );
    }
}

fn redraw(hwnd: HWND) {
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}
fn show(hwnd: HWND) {
    show_for(hwnd, None)
}
fn show_for(hwnd: HWND, target: Option<HWND>) {
    unsafe {
        let _ = KillTimer(Some(hwnd), IDLE_RELEASE);
    }
    sync_theme(hwnd);
    app(|a| a.overlay_target = target);
    let entering = unsafe { !IsWindowVisible(hwnd).as_bool() };
    position(hwnd);
    if entering {
        unsafe {
            let mut rect = RECT::default();
            if animations_enabled() && GetWindowRect(hwnd, &mut rect).is_ok() {
                app(|a| {
                    a.entrance = Some(Entrance {
                        start: Instant::now(),
                        right: rect.right,
                        bottom: rect.bottom,
                        scale: a.scale,
                    })
                });
                pop_frame(hwnd);
            }
        }
    }
    app(|a| {
        a.lost_focus = None;
        a.tick = 0;
        a.panel.notice = None;
        a.devices.refresh(a.panel.page, true, false);
    });
    unsafe {
        redraw(hwnd);
        if target.is_some() {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_SHOWWINDOW | SWP_NOMOVE | SWP_NOSIZE,
            );
        } else {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        if SetForegroundWindow(hwnd).as_bool() {
            let _ = SetFocus(Some(hwnd));
        }
        let _ = UpdateWindow(hwnd);
        SetTimer(Some(hwnd), REFRESH, 500, None);
    }
    // Read the battery only after the first paint.
    let power = devices::power();
    if app(|a| {
        let changed = a.panel.state.power != power;
        a.panel.state.power = power;
        changed
    }) {
        redraw(hwnd);
    }
}
// Explorer can refuse foreground activation for a hook-triggered popup.
// In that case WA_INACTIVE never comes, even when clicking the previous app.
fn watch_focus(hwnd: HWND) {
    unsafe {
        let fg = GetForegroundWindow();
        app(|a| a.watched_foreground = Some(fg));
        SetTimer(
            Some(hwnd),
            WATCH_FOCUS,
            if fg == hwnd { 100 } else { 16 },
            None,
        );
    }
}
fn check_focus(hwnd: HWND) {
    unsafe {
        let Some(previous) = app(|a| a.watched_foreground) else {
            return;
        };
        let fg = GetForegroundWindow();
        if fg == hwnd {
            if previous != hwnd {
                watch_focus(hwnd);
            }
            return;
        }
        if !fg.0.is_null() && GetAncestor(fg, GA_ROOTOWNER) == hwnd {
            return;
        }
        if GetCapture() == hwnd {
            return;
        }
        let outside_click = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON]
            .iter()
            .any(|key| GetAsyncKeyState(key.0 as i32) < 0)
            && {
                let mut pt = POINT::default();
                GetCursorPos(&mut pt).is_ok()
                    && GetAncestor(WindowFromPoint(pt), GA_ROOTOWNER) != hwnd
            };
        if outside_click || (!fg.0.is_null() && fg != previous) {
            app(|a| a.lost_focus = Some(Instant::now()));
            hide(hwnd);
        }
    }
}
fn hide(hwnd: HWND) {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return;
        }
        let _ = KillTimer(Some(hwnd), WATCH_FOCUS);
        app(|a| a.watched_foreground = None);
        let _ = KillTimer(Some(hwnd), REFRESH);
        let _ = KillTimer(Some(hwnd), MEDIA_RETRY);
        if GetCapture() == hwnd {
            let _ = ReleaseCapture();
        }
        app(|a| {
            if a.panel.page == Page::Bluetooth {
                a.devices.change(Change::Discover(false));
            }
            a.entrance = None;
            a.slide = None;
            a.overlay_target = None;
            a.panel.navigate(Page::Home);
            a.wheel = 0;
            a.motion = Motion::default();
            a.frames = None;
            a.frame_pending = false;
        });
        let _ = ShowWindow(hwnd, SW_HIDE);
        SetTimer(Some(hwnd), IDLE_RELEASE, KEEP_WARM_MS, None);
    }
}
fn toggle(hwnd: HWND) {
    if unsafe { IsWindowVisible(hwnd).as_bool() } {
        hide(hwnd);
    } else {
        show(hwnd);
    }
}

fn set_theme(hwnd: HWND, theme: Theme) {
    apply_theme(hwnd, theme, false, true);
}

fn sync_theme(hwnd: HWND) {
    if app(|a| a.panel.follow_system) {
        let theme = Theme::system();
        if app(|a| a.panel.theme != theme) {
            apply_theme(hwnd, theme, true, false);
        }
    }
}

fn apply_theme(hwnd: HWND, theme: Theme, follow: bool, save: bool) {
    app(|a| {
        a.panel.follow_system = follow;
        a.panel.theme = theme;
        a.tray.update(theme);
        if let Some(path) = a.preference.as_deref() {
            if save && Theme::save((!follow).then_some(theme), path).is_err() {
                a.panel.notice = Some("无法保存主题");
            }
        }
    });
    let dark = i32::from(theme == Theme::Dark);
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark as *const i32).cast(),
            4,
        );
    }
    redraw(hwnd);
    settings::repaint();
}

// Both pages are rendered offscreen so GDI application icons and Direct2D
// content move together, with one final copy into the fixed window.
struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
}
impl Surface {
    fn new(dc: HDC, r: RECT) -> Option<Self> {
        unsafe {
            let mem = CreateCompatibleDC(Some(dc));
            if mem.is_invalid() {
                return None;
            }
            let bitmap = CreateCompatibleBitmap(dc, r.right, r.bottom);
            if bitmap.is_invalid() {
                let _ = DeleteDC(mem);
                return None;
            }
            let previous = SelectObject(mem, bitmap.into());
            Some(Self {
                dc: mem,
                bitmap,
                previous,
            })
        }
    }
}
impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}
fn animations_enabled() -> bool {
    unsafe {
        let mut enabled = windows::core::BOOL::default();
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&mut enabled as *mut windows::core::BOOL).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
            && enabled.as_bool()
    }
}
struct PageSlide {
    old: Surface,
    frame: Surface,
    rect: RECT,
    back: bool,
    start: Instant,
}
impl PageSlide {
    fn begin(hwnd: HWND, a: &App, page: Page) -> Option<Self> {
        unsafe {
            let from = a.panel.page;
            if from == page || !IsWindowVisible(hwnd).as_bool() || !animations_enabled() {
                return None;
            }
            let mut rect = RECT::default();
            GetClientRect(hwnd, &mut rect).ok()?;
            let dc = GetDC(Some(hwnd));
            if dc.is_invalid() {
                return None;
            }
            let old = Surface::new(dc, rect);
            let frame = Surface::new(dc, rect);
            ReleaseDC(Some(hwnd), dc);
            let old = old?;
            a.paint
                .as_ref()?
                .paint(old.dc, &rect, a.scale, &a.panel)
                .ok()?;
            let back = page == Page::Home || from == Page::Outputs && page == Page::Mixer;
            Some(Self {
                old,
                frame: frame?,
                rect,
                back,
                start: Instant::now(),
            })
        }
    }
    fn draw(&self, dc: HDC, r: RECT, canvas: &Canvas, p: &Panel, scale: f32) -> bool {
        let t = self.start.elapsed().as_secs_f32() / 0.235;
        if t >= 1. || r != self.rect {
            return false;
        }
        let w = r.right;
        let h = r.bottom;
        let cut = (w as f32 * (1. - t).powi(3)).round() as i32;
        if cut == 0 || canvas.paint(self.frame.dc, &r, scale, p).is_err() {
            return false;
        }
        let (src, dest, old_x, old_dest) = if self.back {
            (cut / 4, 0, 0, w - cut)
        } else {
            (0, cut, (w - cut) / 4, 0)
        };
        unsafe {
            let buf = self.frame.dc;
            if w > cut && BitBlt(buf, dest, 0, w - cut, h, Some(buf), src, 0, SRCCOPY).is_err() {
                return false;
            }
            if BitBlt(
                buf,
                old_dest,
                0,
                cut,
                h,
                Some(self.old.dc),
                old_x,
                0,
                SRCCOPY,
            )
            .is_err()
            {
                return false;
            }
            BitBlt(dc, 0, 0, w, h, Some(buf), 0, 0, SRCCOPY).is_ok()
        }
    }
}
fn reload_displays(hwnd: HWND) {
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let instance = display_instance(monitor);
    app(|a| {
        let p = &mut a.panel;
        p.display_instance = instance;
        p.state.screen_info = None;
        p.state.brightness = None;
        p.notice = if crate::profiles::dir().is_some_and(|root| p.library.refresh(&root).is_ok()) {
            None
        } else {
            Some("目录读取失败")
        };
        a.devices.change(Change::Screen(monitor.0 as usize));
    });
    redraw(hwnd);
}

fn navigate(hwnd: HWND, page: Page) {
    app(|a| {
        a.slide = PageSlide::begin(hwnd, a, page);
        a.wheel = 0;
        a.motion = Motion::default();
        if page == Page::Bluetooth || a.panel.page == Page::Bluetooth {
            a.devices.change(Change::Discover(page == Page::Bluetooth));
        }
        a.panel.navigate(page);
        a.devices.refresh(page, true, false);
    });
    redraw(hwnd);
}

fn open_mixer(hwnd: HWND) {
    if unsafe { IsWindowVisible(hwnd).as_bool() } && app(|a| a.panel.page) == Page::Mixer {
        let target = app(|a| a.overlay_target);
        hide(hwnd);
        if let Some(t) = target {
            unsafe {
                if IsWindow(Some(t)).as_bool() {
                    let _ = SetForegroundWindow(t);
                }
            }
        }
    } else {
        let target = fullscreen_target(hwnd);
        navigate(hwnd, Page::Mixer);
        show_for(hwnd, target);
    }
}

// Start consent on the foreground thread, but perform the actual change and
// state verification on the Bluetooth worker. No access request on page open.
fn request_radio(hwnd: HWND, on: bool) {
    if app(|a| std::mem::replace(&mut a.requesting_radio, true)) {
        return;
    }
    let handle = hwnd.0 as usize;
    let operation = Radio::RequestAccessAsync().and_then(|op| {
        op.when(move |status| {
            let allowed = status.is_ok_and(|s| s == RadioAccessStatus::Allowed);
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(handle as _)),
                    RADIO_PERMISSION,
                    WPARAM(on as usize),
                    LPARAM(allowed as isize),
                );
            }
        })
    });
    if operation.is_err() {
        app(|a| {
            a.requesting_radio = false;
            a.panel.notice = Some("蓝牙权限不可用");
        });
        redraw(hwnd);
    }
}

fn toggle_mixer_default() {
    app(|a| {
        let on = !a.panel.mixer_default;
        if let Some(path) = &a.preference {
            if std::fs::create_dir_all(path.parent().unwrap())
                .and_then(|_| {
                    std::fs::write(
                        path.with_file_name("tray.txt"),
                        if on { "mixer" } else { "home" },
                    )
                })
                .is_err()
            {
                a.panel.notice = Some("托盘设置失败");
                return;
            }
        }
        a.panel.mixer_default = on;
    })
}
fn set_curve(hwnd: HWND, next: crate::panel::Curve) {
    app(|a| {
        if a.preference.as_ref().is_some_and(|path| {
            std::fs::create_dir_all(path.parent().unwrap())
                .and_then(|_| std::fs::write(path.with_file_name("curve.txt"), next.key()))
                .is_err()
        }) {
            a.panel.notice = Some("保存失败");
            return;
        }
        a.panel.curve = next;
    });
    redraw(hwnd);
}

fn activate(hwnd: HWND, item: Item) {
    use crate::profiles;
    match item {
        Item::ProfileReload => {
            reload_displays(hwnd);
            return;
        }
        Item::ProfileNext | Item::ProfilePrev => {
            app(|a| {
                if a.panel.enabled(item) {
                    if item == Item::ProfileNext {
                        a.panel.library.index += 1
                    } else {
                        a.panel.library.index -= 1
                    }
                }
            });
            redraw(hwnd);
            return;
        }
        Item::ProfileEdit | Item::ProfileGuide | Item::ProfileNew | Item::ProfileFolder => {
            let path = app(|a| {
                let root = profiles::dir()?;
                profiles::prepare(&root).ok()?;
                let p = &a.panel;
                match item {
                    Item::ProfileEdit => Some(profiles::file(
                        &root,
                        &p.library.entries.get(p.library.index)?.0,
                    )),
                    Item::ProfileGuide => Some(root.join("AI-Guide.txt")),
                    Item::ProfileNew => {
                        profiles::template(&root, profiles::model(p.display_instance.as_deref()?)?)
                            .ok()
                    }
                    _ => Some(root),
                }
            });
            let opened = path.is_some_and(|path| unsafe {
                let result = if item == Item::ProfileFolder {
                    ShellExecuteW(
                        None,
                        w!("open"),
                        &HSTRING::from(path.as_os_str()),
                        None,
                        None,
                        SW_SHOWNORMAL,
                    )
                } else {
                    ShellExecuteW(
                        None,
                        w!("open"),
                        &HSTRING::from(
                            std::env::var_os("SystemRoot")
                                .map(std::path::PathBuf::from)
                                .unwrap_or_default()
                                .join("System32")
                                .join("notepad.exe")
                                .as_os_str(),
                        ),
                        &HSTRING::from(format!("\"{}\"", path.display())),
                        None,
                        SW_SHOWNORMAL,
                    )
                };
                result.0 as isize > 32
            });
            if !opened {
                app(|a| a.panel.notice = Some("打开失败"));
                redraw(hwnd)
            }
            return;
        }
        _ => {}
    }
    if let Item::BlockDevice(mac, _, remove) = item {
        let Some(name) = app(|a| {
            a.panel
                .state
                .bluetooth
                .as_ref()?
                .devices
                .iter()
                .find(|d| d.nearby && d.address == Some(mac))
                .map(|d| d.name.clone())
        }) else {
            return;
        };
        if remove || crate::blocklist::confirm(hwnd, mac, &name) {
            app(|a| {
                a.panel.notice = Some(a.panel.blocked.update(mac, name, remove));
                a.tick = 0;
            });
            redraw(hwnd);
        }
        return;
    }
    if item == Item::ManageBlocked {
        let choices = app(|a| {
            a.panel.blocked.retry();
            a.panel.blocked.choices()
        });
        if choices.is_empty() {
            app(|a| a.panel.notice = Some("黑名单为空"));
        } else if let Some(index) = crate::blocklist::select(hwnd, &choices) {
            let (mac, name) = choices[index].clone();
            let remove = true;
            app(|a| {
                a.panel.notice = Some(a.panel.blocked.update(mac, name, remove));
                a.tick = 0;
            });
        }
        redraw(hwnd);
        return;
    }
    if let Item::Pair(id, _, false) = item {
        let Some(name) = app(|a| {
            a.panel
                .state
                .bluetooth
                .as_ref()?
                .devices
                .iter()
                .find(|d| d.id == id && !d.nearby)
                .map(|d| d.name.clone())
        }) else {
            return;
        };
        let confirm = unsafe {
            MessageBoxW(
                Some(hwnd),
                &HSTRING::from(format!(
                    "确定取消与「{name}」的配对吗？再次使用需要重新配对。"
                )),
                w!("取消配对"),
                MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING,
            )
        };
        if confirm != IDYES {
            return;
        }
    }
    let page = app(|a| a.panel.page);
    if item == Item::Settings {
        if settings::show_settings(hwnd).is_err() {
            app(|a| a.panel.notice = Some("设置窗口打开失败"));
            redraw(hwnd);
        }
        return;
    }
    if let Item::OptionRow(row) = item {
        app(|a| a.panel.notice = None);
        match row {
            0 => {
                let follow = app(|a| !a.panel.follow_system);
                let theme = if follow {
                    Theme::system()
                } else {
                    app(|a| a.panel.theme)
                };
                apply_theme(hwnd, theme, follow, true);
            }
            1 => toggle_mixer_default(),
            2..=4 => app(|a| {
                if !a.preference.as_deref().is_some_and(|path| {
                    a.integration.toggle(hwnd, (row - 2) as usize, path).is_ok()
                }) {
                    a.panel.notice = Some("接管设置失败");
                }
                a.panel.takeover = a.integration.enabled();
                if row == 4 {
                    a.tray
                        .mixer_tip(a.panel.takeover[2].then_some(a.panel.mixer_shortcut));
                    if a.panel.notice.is_some() {
                        a.panel.notice = Some("设置失败，请检查快捷键冲突或保存权限");
                    }
                }
            }),
            5 => match crate::integration::toggle_startup(hwnd) {
                Ok(on) => app(|a| a.panel.startup = Some(on)),
                Err(message) => app(|a| {
                    a.panel.startup = crate::integration::startup().ok();
                    a.panel.notice = Some(message);
                }),
            },
            _ => {}
        }
        redraw(hwnd);
        return;
    }
    let target = match item {
        Item::Back => Some(page.back()),
        Item::OpenMixer | Item::Sound => Some(Page::Mixer),
        Item::Outputs => Some(Page::Outputs),
        Item::Wifi => Some(Page::Wifi),
        Item::Bluetooth => Some(Page::Bluetooth),
        _ => None,
    };
    if let Some(page) = target {
        navigate(hwnd, page);
        return;
    }
    if matches!(item, Item::PageUp | Item::PageDown) {
        app(|a| a.panel.turn(if item == Item::PageUp { -1 } else { 1 }));
        redraw(hwnd);
        return;
    }
    if item == Item::OpenTrack {
        if let Some(track) = app(|a| a.panel.state.track.clone()) {
            app(|a| {
                a.panel.notice = Some("正在定位…");
                a.tick = 0;
            });
            redraw(hwnd);
            crate::media_open::open(hwnd, track);
        }
        return;
    }
    if item == Item::Appearance {
        set_theme(hwnd, app(|a| a.panel.theme.opposite()));
        return;
    }
    if let Some(uri) = item.uri(page) {
        hide(hwnd);
        unsafe {
            let result = ShellExecuteW(
                None,
                w!("open"),
                &HSTRING::from(uri),
                None,
                None,
                SW_SHOWNORMAL,
            );
            if (result.0 as usize) <= 32 {
                show(hwnd);
                app(|a| a.panel.notice = Some("无法打开系统设置"));
                redraw(hwnd);
            }
        }
    } else {
        let command = app(|a| a.panel.click(item));
        if let Some(command) = command {
            if matches!(item, Item::ChooseOutput(..)) {
                navigate(hwnd, Page::Mixer);
            }
            app(|a| {
                a.tick = 0;
                a.panel.notice = match command {
                    Change::Output(_) => Some("正在切换输出"),
                    Change::BluetoothPower(_) | Change::WifiPower(_) => Some("切换中…"),
                    Change::BluetoothLink(_, true) | Change::WifiLink(_, true) => Some("正在连接…"),
                    Change::BluetoothLink(_, false) | Change::WifiLink(_, false) => {
                        Some("正在断开…")
                    }
                    Change::Discover(_) => Some("重新扫描中…"),
                    Change::Pair(_, true) => Some("正在配对…"),
                    Change::Pair(_, false) => Some("正在移除…"),
                    Change::Scan => Some("正在刷新…"),
                    _ => None,
                };
                a.panel.pending = a.panel.notice.map(|_| command);
                a.panel.link_started =
                    (matches!(command, Change::WifiLink(..) | Change::BluetoothLink(..))
                        && animations_enabled())
                    .then(Instant::now);
            });
            redraw(hwnd);
            if matches!(item, Item::Previous | Item::Next) {
                retry_media(hwnd);
            }
            if item == Item::Play {
                // Commit the new icon before a slow or unusually fast player can reply.
                unsafe {
                    let _ = UpdateWindow(hwnd);
                }
            }
            if let Change::BluetoothPower(on) = command {
                request_radio(hwnd, on);
            } else {
                app(|a| a.devices.change(command));
            }
        }
    }
}

fn mouse(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) {
    let mut pt = POINT {
        x: lp.0 as i16 as i32,
        y: (lp.0 >> 16) as i16 as i32,
    };
    unsafe {
        if msg == WM_LBUTTONDOWN || msg == WM_MOUSEWHEEL {
            app(|a| a.slide = None);
        }
        if msg == WM_MOUSEWHEEL {
            let _ = ScreenToClient(hwnd, &mut pt);
        }
        if msg == WM_LBUTTONDOWN {
            SetCapture(hwnd);
        }
        if msg == WM_MOUSEMOVE {
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                ..Default::default()
            };
            let _ = TrackMouseEvent(&mut track);
        }
    }
    let mut fire = None;
    let mut dirty = msg != WM_MOUSEMOVE;
    let hand = app(|a| {
        let p = &mut a.panel;
        let (x, y) = (pt.x as f32 / a.scale, pt.y as f32 / a.scale);
        let item = p.hit(x, y);
        dirty |= p.hover != item;
        p.hover = item;
        if msg == WM_LBUTTONDOWN {
            a.motion = Motion::default();
            p.focus = None;
            p.pressed = item;
        }
        let mut change = None;
        if msg == WM_MOUSEWHEEL {
            let delta = (wp.0 >> 16) as i16 as i32;
            if p.page == Page::Mixer
                && y >= crate::panel::APPS_CARD.1
                && !(wp.0 & 4 != 0 && matches!(item, Some(Item::AppVolume(..) | Item::AppMute(..))))
            {
                if p.pressed.is_none() {
                    a.motion.push(p.scroll, p.max_scroll(), -delta as f32 * 0.4);
                    dirty = false;
                }
                return p.hover.is_some();
            }
            a.wheel += delta;
            let ticks = a.wheel / 120;
            a.wheel %= 120;
            if ticks != 0 {
                let list = crate::panel::DEVICES_CARD;
                if p.pages() > 1 && y >= list.1 && y < list.1 + list.3 {
                    p.turn(-ticks.signum());
                } else if let Some(i) = item {
                    change = p.step(i, ticks * 2);
                }
            }
        } else if let Some(i) = p.pressed {
            if i.is_slider() {
                change = p.drag(i, x);
            } else if msg == WM_LBUTTONUP && item == Some(i) {
                fire = Some(i);
            }
        }
        if msg == WM_LBUTTONUP {
            p.pressed = None;
        }
        dirty |= change.is_some();
        a.submit(change);
        item.is_some()
    });
    unsafe {
        if msg == WM_LBUTTONUP {
            let _ = ReleaseCapture();
        }
        if hand {
            SetCursor(LoadCursorW(None, IDC_HAND).ok());
        }
    }
    if msg == WM_MOUSEWHEEL {
        app(App::schedule);
    }
    if dirty {
        redraw(hwnd);
    }
    if let Some(item) = fire {
        activate(hwnd, item);
    }
}

fn scroll_frame(hwnd: HWND) {
    app(|a| a.frame_pending = false);
    // The first paint can outlast the entrance animation. Do not advance the
    // geometry past a press that arrived while Direct2D was initializing.
    if app(|a| a.entrance.is_some())
        && unsafe {
            PeekMessageW(
                &mut MSG::default(),
                Some(hwnd),
                WM_LBUTTONDOWN,
                WM_LBUTTONDOWN,
                PM_NOREMOVE,
            )
            .as_bool()
        }
    {
        app(App::schedule);
        return;
    }
    pop_frame(hwnd);
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
        let _ = ScreenToClient(hwnd, &mut pt);
    }
    let changed = app(|a| {
        let p = &mut a.panel;
        if p.page != Page::Mixer || a.motion.last.is_none() {
            return p.page == Page::Mixer
                || a.slide.is_some()
                || p.link_animation().is_some()
                || p.art_transition.is_some();
        }
        let next = a.motion.advance(p.scroll, p.max_scroll(), Instant::now());
        let moved = (next * a.scale).round() != (p.scroll * a.scale).round();
        p.scroll = next;
        p.focus = None;
        p.hover = p.hit(pt.x as f32 / a.scale, pt.y as f32 / a.scale);
        a.schedule();
        moved || a.slide.is_some()
    });
    if changed {
        redraw(hwnd);
        unsafe {
            let _ = UpdateWindow(hwnd);
        }
    }
}

fn key(hwnd: HWND, key: VIRTUAL_KEY) {
    app(|a| a.motion = Motion::default());
    match key {
        VK_ESCAPE | VK_BACK => {
            let page = app(|a| a.panel.page);
            if page == Page::Home {
                hide(hwnd);
            } else {
                activate(hwnd, Item::Back);
            }
        }
        VK_PRIOR | VK_NEXT => app(|a| a.panel.turn(if key == VK_PRIOR { -1 } else { 1 })),
        VK_TAB => {
            let reverse = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
            app(|a| a.panel.tab(reverse));
        }
        VK_SPACE | VK_RETURN => {
            if let Some(item) = app(|a| a.panel.focus) {
                activate(hwnd, item);
            }
        }
        VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT => {
            app(|a| {
                let step = if matches!(key, VK_UP | VK_RIGHT) {
                    2
                } else {
                    -2
                };
                if let Some(item) = a.panel.focus {
                    let change = a.panel.step(item, step);
                    a.submit(change);
                }
            });
        }
        _ => return,
    }
    redraw(hwnd);
}

fn retry_media(hwnd: HWND) {
    app(|a| a.media_retry = 0);
    unsafe {
        SetTimer(Some(hwnd), MEDIA_RETRY, MEDIA_DELAYS[0], None);
    }
}

fn refresh(hwnd: HWND) {
    if let Some(target) = app(|a| a.overlay_target) {
        let fg = unsafe { GetForegroundWindow() };
        if fg != hwnd && fg != target && !fg.0.is_null() {
            hide(hwnd);
            return;
        }
    }
    let dirty = app(|a| {
        a.tick = a.tick.wrapping_add(1);
        a.devices.refresh(
            a.panel.page,
            a.tick.is_multiple_of(3),
            a.panel.state.playback_intent.is_some(),
        );
        let mut dirty = false;
        if a.tick.is_multiple_of(10) {
            let power = devices::power();
            dirty = power != a.panel.state.power || a.panel.notice.is_some();
            a.panel.notice = None;
            a.panel.pending = None;
            a.panel.state.power = power;
        }
        dirty
    });
    if dirty {
        redraw(hwnd);
    }
}

fn paint(hwnd: HWND) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        let mut rect = RECT::default();
        let _ = GetClientRect(hwnd, &mut rect);
        app(|a| {
            if a.paint.is_none() {
                a.paint = Canvas::new().ok();
            }
            if !a.panel.fading() {
                a.panel.art_transition = None;
            }
            if (a.panel.animate_mutes(Instant::now())
                || a.panel.link_animation().is_some()
                || a.panel.fading())
                && !a.frame_pending
                && IsWindowVisible(hwnd).as_bool()
            {
                a.request_frame();
            }
            let Some(canvas) = a.paint.as_ref() else {
                return;
            };
            if a.slide
                .as_ref()
                .is_some_and(|s| s.draw(dc, rect, canvas, &a.panel, a.scale))
            {
                a.schedule();
                return;
            }
            a.slide = None;
            if canvas.paint(dc, &rect, a.scale, &a.panel).is_err() {
                if let Ok(new) = Canvas::new() {
                    let _ = new.paint(dc, &rect, a.scale, &a.panel);
                    a.paint = Some(new);
                }
            }
        });
        let _ = EndPaint(hwnd, &ps);
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_SETTINGCHANGE | WM_THEMECHANGED => sync_theme(hwnd),
            FRAME => scroll_frame(hwnd),
            WM_PAINT => paint(hwnd),
            WM_ERASEBKGND => return LRESULT(1),
            WM_HOTKEY if settings::recording() => {
                settings::reserved_key(wp.0 as i32);
            }
            WM_HOTKEY if wp.0 == HOTKEY as usize => toggle(hwnd),
            WM_HOTKEY if app(|state| state.lyric_key == Some(wp.0 as i32)) => {
                settings::toggle_lyrics();
                settings::repaint();
            }

            tray::MIXER => {
                navigate(hwnd, Page::Mixer);
                show(hwnd);
            }
            tray::TRAY => match lp.0 as u32 {
                WM_LBUTTONUP => {
                    // Explorer takes focus on button-down before delivering button-up.
                    let just_hidden = app(|a| {
                        a.lost_focus
                            .take()
                            .is_some_and(|t| t.elapsed() < Duration::from_millis(350))
                    });
                    if !just_hidden {
                        if app(|a| a.panel.mixer_default) && !IsWindowVisible(hwnd).as_bool() {
                            open_mixer(hwnd);
                        } else {
                            toggle(hwnd);
                        }
                    }
                }
                WM_MBUTTONUP => open_mixer(hwnd),
                WM_RBUTTONUP => {
                    hide(hwnd);
                    tray::menu(hwnd, app(|state| state.panel.theme));
                }
                _ => {}
            },
            tray::OPEN => {
                navigate(hwnd, Page::Home);
                show(hwnd);
            }
            tray::MIXER_DEFAULT => {
                toggle_mixer_default();
                redraw(hwnd);
            }
            WM_HOTKEY
                if wp.0 == crate::integration::MIXER_KEY as usize
                    && app(|a| a.integration.enabled()[2]) =>
            {
                open_mixer(hwnd)
            }
            crate::integration::MIXER if settings::recording() => {
                settings::reserved_key(crate::integration::MIXER_KEY)
            }
            crate::integration::MIXER
                if app(|a| a.panel.takeover[2] && a.panel.mixer_shortcut == Default::default()) =>
            {
                open_mixer(hwnd)
            }
            crate::integration::OPEN if settings::recording() => settings::reserved_key(HOTKEY),
            crate::integration::OPEN => {
                if IsWindowVisible(hwnd).as_bool() {
                    hide(hwnd)
                } else {
                    navigate(hwnd, Page::Home);
                    show(hwnd);
                    if IsWindowVisible(hwnd).as_bool() {
                        watch_focus(hwnd);
                    }
                }
            }
            crate::media_open::DONE => {
                if wp.0 != 0 {
                    hide(hwnd);
                } else {
                    app(|a| {
                        a.panel.notice = Some("未找到播放窗口");
                        a.tick = 0;
                    });
                    redraw(hwnd);
                }
            }
            RADIO_PERMISSION => {
                app(|a| {
                    if !a.requesting_radio {
                        return;
                    }
                    a.requesting_radio = false;
                    if lp.0 != 0 {
                        a.devices.change(Change::BluetoothPower(wp.0 != 0));
                    } else {
                        a.panel.notice = Some("蓝牙权限未授予");
                        a.panel.pending = None;
                    }
                });
                redraw(hwnd);
            }
            WM_DRAWITEM | WM_MEASUREITEM if wp.0 == 0 && lp.0 != 0 => {
                if app(|state| tray::owner_draw(msg, lp, &state.panel)) {
                    return LRESULT(1);
                }
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            tray::SETTINGS => activate(hwnd, Item::Settings),
            tray::LYRICS => {
                settings::toggle_lyrics();
                settings::repaint();
            }
            tray::LEFT_CLICK => {
                if app(|state| state.panel.mixer_default != (wp.0 == 12)) {
                    toggle_mixer_default();
                    settings::repaint();
                }
            }
            tray::SET_THEME => match wp.0 {
                3 => set_theme(hwnd, Theme::Light),
                4 => set_theme(hwnd, Theme::Dark),
                10 => apply_theme(hwnd, Theme::system(), true, true),
                _ => {}
            },
            crate::update::READY_MSG => {
                use crate::update::{Event, Status};
                let package = app(|a| {
                    let event = a.update_rx.as_ref()?.try_recv().ok()?;
                    match event {
                        Event::Progress(status) => a.panel.update = status,
                        Event::Done(status) => {
                            a.update_rx = None;
                            a.panel.update = status;
                        }
                        Event::Install(package) => {
                            a.update_rx = None;
                            return Some(package);
                        }
                    }
                    None
                });
                if let Some(package) = package {
                    match package.install() {
                        Ok(installed) => {
                            // Release the window class instance, tray icon and hotkeys
                            // before the new process performs its single-instance check.
                            SendMessageW(hwnd, WM_CLOSE, None, None);
                            installed.restart();
                            return LRESULT(0);
                        }
                        Err(reason) => app(|a| a.panel.update = Status::Failed(reason)),
                    }
                }
                if IsWindowVisible(hwnd).as_bool() {
                    redraw(hwnd);
                }
                settings::repaint();
            }
            tray::EXIT | WM_CLOSE => {
                let prefs = settings::current();
                if !prefs.0.is_null() {
                    let _ = DestroyWindow(prefs);
                }
                let _ = DestroyWindow(hwnd);
            }
            WM_DESTROY => {
                let _ = UnregisterHotKey(Some(hwnd), HOTKEY);
                if let Some(id) = app(|state| state.lyric_key.take()) {
                    let _ = UnregisterHotKey(Some(hwnd), id);
                }

                APP.with(|cell| cell.take());
                PostQuitMessage(0);
            }
            WM_ACTIVATE
                if wp.0 as u16 == WA_INACTIVE as u16
                    && IsWindowVisible(hwnd).as_bool()
                    && GetWindow(HWND(lp.0 as _), GW_OWNER).ok() != Some(hwnd) =>
            {
                app(|a| a.lost_focus = Some(Instant::now()));
                hide(hwnd);
            }
            WM_DISPLAYCHANGE if IsWindowVisible(hwnd).as_bool() => {
                position(hwnd);
                redraw(hwnd);
            }
            WM_DPICHANGED if IsWindowVisible(hwnd).as_bool() => {
                position(hwnd);
                redraw(hwnd);
            }
            WM_KEYDOWN => key(hwnd, VIRTUAL_KEY(wp.0 as u16)),
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEWHEEL => {
                mouse(hwnd, msg, wp, lp)
            }
            WM_CAPTURECHANGED => {
                app(|a| {
                    a.panel.pressed = None;
                    if a.entrance.is_some() {
                        a.schedule();
                    }
                });
                redraw(hwnd);
            }
            MOUSE_LEAVE => {
                app(|a| a.panel.hover = None);
                redraw(hwnd);
            }
            WM_TIMER if wp.0 == IDLE_RELEASE => {
                if IsWindowVisible(hwnd).as_bool()
                    || app(|a| {
                        // Keep the hooks, tray and Bluetooth registrations alive. Dropping
                        // idle channels releases each COM object on its owning worker.
                        a.paint = None;
                        if !a.devices.idle() {
                            return false;
                        }
                        // Leave the screen worker attached while the settings slider
                        // is active; it owns the selected monitor and its hardware handle.
                        let keep_screen = a
                            .settings
                            .as_ref()
                            .is_some_and(|s| s.view.tab == crate::render::preferences::DEVICES);
                        a.devices.release_idle(hwnd, keep_screen);
                        let state = &mut a.panel.state;
                        state.mix = None;
                        state.icons = Default::default();
                        state.wifi = None;
                        state.bluetooth = None;
                        state.mixer_ready = false;
                        state.wifi_ready = false;
                        state.bluetooth_ready = false;
                        state.track = None;
                        state.playback_intent = None;
                        a.panel.art_transition = None;
                        a.panel.mute_frames.clear();
                        if a.settings.is_none() {
                            a.panel.library = Default::default();
                        }
                        true
                    })
                {
                    let _ = KillTimer(Some(hwnd), IDLE_RELEASE);
                }
            }
            crate::media::CHANGED => {
                if IsWindowVisible(hwnd).as_bool() && app(|a| a.panel.page == Page::Home) {
                    app(|a| a.devices.refresh_media());
                    retry_media(hwnd);
                }
            }
            WM_TIMER if wp.0 == MEDIA_RETRY => {
                let _ = KillTimer(Some(hwnd), MEDIA_RETRY);
                if IsWindowVisible(hwnd).as_bool() {
                    app(|a| {
                        if a.panel.page != Page::Home {
                            return;
                        }
                        a.devices.refresh_media();
                        a.media_retry += 1;
                        if let Some(&delay) = MEDIA_DELAYS.get(a.media_retry) {
                            SetTimer(Some(hwnd), MEDIA_RETRY, delay, None);
                        }
                    });
                }
            }
            WM_TIMER if wp.0 == WATCH_FOCUS => check_focus(hwnd),
            WM_TIMER if wp.0 == REFRESH && IsWindowVisible(hwnd).as_bool() => refresh(hwnd),
            WM_TIMER if wp.0 == TRAY_RETRY => {
                if app(|a| a.tray.add()) {
                    let _ = KillTimer(Some(hwnd), TRAY_RETRY);
                }
            }
            devices::UPDATED => {
                let mut new_track = false;
                let dirty = app(|a| {
                    let old_track = a.panel.state.track.clone();
                    let notice = a.panel.notice;
                    let (error, changed) = a.devices.apply(&mut a.panel.state);
                    if let Some(error) = error {
                        a.panel.notice = Some(error);
                        a.panel.pending = None;
                        a.tick = 0;
                    }
                    new_track = a.panel.page == Page::Home
                        && a.panel.state.track.as_ref().is_some_and(|t| {
                            !old_track.as_ref().is_some_and(|o| {
                                o.source == t.source && o.title == t.title && o.artist == t.artist
                            })
                        });
                    let previous = old_track.as_ref().and_then(|t| t.art.as_ref());
                    let current = a.panel.state.track.as_ref().and_then(|t| t.art.as_ref());
                    if previous != current && a.panel.page == Page::Home && animations_enabled() {
                        a.panel.art_transition = Some((Instant::now(), previous.cloned()));
                    }
                    a.panel.reconcile();
                    changed || notice != a.panel.notice
                });
                if dirty && !settings::current().0.is_null() {
                    redraw(settings::current());
                }
                if dirty && IsWindowVisible(hwnd).as_bool() {
                    if new_track {
                        retry_media(hwnd);
                    }
                    redraw(hwnd);
                }
            }
            WM_POWERBROADCAST => {
                app(|a| a.integration.renew());
                return LRESULT(1);
            }
            _ if msg != 0 && app(|a| msg == a.tray.taskbar_created) => {
                app(|a| a.integration.renew());
                if !app(|a| a.tray.add()) {
                    SetTimer(Some(hwnd), TRAY_RETRY, 3000, None);
                }
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        LRESULT(0)
    }
}

#[test]
fn momentum_reverses_and_settles() {
    let mut m = Motion::default();
    m.push(0., 150., 48.);
    let t = m.last.unwrap();
    let p = m.advance(0., 150., t + Duration::from_millis(16));
    assert!(p > 0. && p < 48.);
    m.push(p, 150., 48.);
    assert_eq!(m.target, 96.);
    let q = m.advance(p, 150., t + Duration::from_millis(32));
    assert!(q > p && q < 96.);
    m.push(q, 150., -48.);
    let r = m.advance(q, 150., t + Duration::from_millis(48));
    assert!(r < q);
    assert_eq!(m.advance(r, 150., t + Duration::from_secs(1)), 0.);
    assert!(m.last.is_none());
}

#[test]
#[ignore = "Shows a temporary window twice on an interactive Windows desktop"]
fn window_smoke() {
    fn pump(ms: u64) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(ms) {
            let mut msg = MSG::default();
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hwnd = create(None).unwrap();
        pump(500);
        assert!(!IsWindowVisible(hwnd).as_bool());
        app(|a| {
            println!(
                "Audio present: {}, brightness present: {}, media present: {}",
                a.panel.state.audio.is_some(),
                a.panel.state.brightness.is_some(),
                a.panel.state.track.is_some()
            )
        });
        SendMessageW(hwnd, tray::TRAY, None, Some(LPARAM(WM_LBUTTONUP as isize)));
        assert!(IsWindowVisible(hwnd).as_bool());
        pump(400);
        SendMessageW(hwnd, WM_KEYDOWN, Some(WPARAM(VK_TAB.0 as usize)), None);
        assert_eq!(app(|a| a.panel.focus), Some(Item::Power));
        key(hwnd, VK_TAB);
        key(hwnd, VK_RETURN);
        assert_eq!(app(|a| a.panel.theme), Theme::Light);
        let _ = UpdateWindow(hwnd);
        SendMessageW(hwnd, tray::SET_THEME, Some(WPARAM(4)), None);
        assert_eq!(app(|a| a.panel.theme), Theme::Dark);
        SendMessageW(hwnd, WM_KEYDOWN, Some(WPARAM(VK_ESCAPE.0 as usize)), None);
        assert!(!IsWindowVisible(hwnd).as_bool());
        pump(400);
        SendMessageW(hwnd, crate::integration::OPEN, None, None);
        assert!(IsWindowVisible(hwnd).as_bool());
        assert!(app(|a| a.watched_foreground.is_some()));
        app(|a| a.watched_foreground = Some(hwnd));
        if GetForegroundWindow() != hwnd {
            check_focus(hwnd);
        } else {
            SendMessageW(hwnd, WM_ACTIVATE, Some(WPARAM(WA_INACTIVE as usize)), None);
        }
        assert!(!IsWindowVisible(hwnd).as_bool());
        assert!(app(|a| a.watched_foreground.is_none()));
        let t = Instant::now();
        SendMessageW(hwnd, WM_HOTKEY, Some(WPARAM(HOTKEY as usize)), None);
        let shown = t.elapsed();
        assert!(IsWindowVisible(hwnd).as_bool());
        DwmFlush().unwrap();
        println!(
            "Warm show returned in {shown:?}, through DwmFlush: {:?}",
            t.elapsed()
        );
        let click = |item: Item| {
            let crate::panel::Rect(x, y, w, h) = item.bounds();
            let scale = app(|a| a.scale);
            let coords = LPARAM(
                (((y + h / 2.) * scale).round() as isize) << 16
                    | (((x + w / 2.) * scale).round() as isize),
            );
            mouse(hwnd, WM_LBUTTONDOWN, WPARAM(0), coords);
            mouse(hwnd, WM_LBUTTONUP, WPARAM(0), coords);
        };
        pump(320);
        let verify_slide = |back: bool| {
            if animations_enabled() {
                pump(50);
                assert_eq!(app(|a| a.slide.as_ref().map(|s| s.back)), Some(back));
                pump(310);
                assert!(app(|a| a.slide.is_none()));
                println!("Page transition settled, back={back}");
            }
        };
        click(Item::Settings);
        let prefs = settings::current();
        assert!(IsWindowVisible(prefs).as_bool());
        assert!(!IsWindowVisible(hwnd).as_bool());
        SendMessageW(prefs, WM_CLOSE, None, None);
        assert!(settings::current().0.is_null());
        show(hwnd);
        pump(300);
        click(Item::Sound);
        verify_slide(false);
        assert_eq!(app(|a| a.panel.page), Page::Mixer);
        pump(500);
        println!(
            "Mixer worker ready: {}, pages: {}",
            app(|a| a.panel.state.mixer_ready),
            app(|a| a.panel.pages())
        );
        assert!(app(|a| a.panel.state.mix.is_some()));
        if app(|a| a.panel.max_scroll()) >= 48. {
            app(|a| {
                a.motion.push(0., a.panel.max_scroll(), 48.);
                a.schedule();
            });
            pump(400);
            assert_eq!(app(|a| a.panel.scroll), 48.);
            println!("Animated mixer scroll settled");
        }
        click(Item::Outputs);
        assert_eq!(app(|a| a.panel.page), Page::Outputs);
        key(hwnd, VK_ESCAPE);
        assert_eq!(app(|a| a.panel.page), Page::Mixer);
        click(Item::Back);
        assert_eq!(app(|a| a.panel.page), Page::Home);
        click(Item::Bluetooth);
        assert_eq!(app(|a| a.panel.page), Page::Bluetooth);
        pump(320);
        click(Item::Back);
        click(Item::OpenMixer);
        assert_eq!(app(|a| a.panel.page), Page::Mixer);
        open_mixer(hwnd);
        assert!(!IsWindowVisible(hwnd).as_bool());
        SendMessageW(hwnd, tray::MIXER_DEFAULT, None, None);
        SendMessageW(hwnd, tray::TRAY, None, Some(LPARAM(WM_LBUTTONUP as isize)));
        assert_eq!(app(|a| a.panel.page), Page::Mixer);
        assert!(IsWindowVisible(hwnd).as_bool());
        SendMessageW(hwnd, tray::EXIT, None, None);
        assert!(APP.with(|a| a.borrow().is_none()));
        UnregisterClassW(CLASS, Some(GetModuleHandleW(None).unwrap().into())).unwrap();
    }
}
#[test]
#[ignore = "Requires an interactive desktop"]
fn fullscreen_mixer() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hwnd = create(None).unwrap();
        let mon = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        GetMonitorInfoW(mon, &mut info).ok().unwrap();
        let r = info.rcMonitor;
        let game = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!("SwiftPane fullscreen test"),
            WS_POPUP,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        SetLayeredWindowAttributes(game, COLORREF(0), 1, LWA_ALPHA).unwrap();
        let _ = ShowWindow(game, SW_SHOWNOACTIVATE);
        assert_eq!(fullscreen_window(hwnd, game), Some(game));

        for _ in 0..2 {
            if fullscreen_target(hwnd).is_some() {
                open_mixer(hwnd);
                println!("Exercised shortcut on fullscreen foreground window");
            } else {
                navigate(hwnd, Page::Mixer);
                show_for(hwnd, Some(game));
                println!("Exercised overlay on simulated fullscreen window");
            }
            assert_eq!(app(|a| a.panel.page), Page::Mixer);
            assert!(IsWindowVisible(hwnd).as_bool());
            let mut rect = RECT::default();
            GetWindowRect(hwnd, &mut rect).unwrap();
            assert_eq!(
                WindowFromPoint(POINT {
                    x: rect.left + 40,
                    y: rect.top + 40
                }),
                hwnd
            );
            open_mixer(hwnd);
            assert!(!IsWindowVisible(hwnd).as_bool());
        }
        DestroyWindow(game).unwrap();
        DestroyWindow(hwnd).unwrap();
        UnregisterClassW(CLASS, Some(GetModuleHandleW(None).unwrap().into())).unwrap();
    }
}
#[test]
fn pop_is_anchored_and_settles() {
    assert!((pop_scale(0.) - 0.84).abs() < 0.001);
    assert!(pop_scale(0.6) > 1.);
    assert_eq!(pop_scale(1.), 1.);
    assert_eq!(pop_scale(2.), 1.);
}

use std::{
    cell::Cell,
    path::Path,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::*,
        System::{Com::*, LibraryLoader::GetModuleHandleW, Registry::*, Variant::VARIANT},
        UI::{Accessibility::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::{Error, PCWSTR, Result, w},
};

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const NAME: PCWSTR = w!("SwiftPane");
pub const MIXER_KEY: i32 = 3;
pub const MIXER: u32 = WM_APP + 11;
pub const OPEN: u32 = WM_APP + 10;

fn command() -> Result<Vec<u16>> {
    let path = std::env::current_exe().map_err(|_| Error::from(E_FAIL))?;
    let mut cmd = std::ffi::OsString::from("\"");
    cmd.push(path);
    cmd.push("\" --tray");
    use std::os::windows::ffi::OsStrExt;
    Ok(cmd.encode_wide().chain([0]).collect())
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Startup {
    Off,
    On,
    Missing,
    Other,
}

fn entry() -> Result<Option<String>> {
    let mut data = [0u16; 512];
    let mut size = size_of_val(&data) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN,
            NAME,
            RRF_RT_REG_SZ,
            None,
            Some(data.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    status.ok()?;
    let value = &data[..size as usize / 2];
    let value = value.strip_suffix(&[0]).unwrap_or(value);
    if value.contains(&0) {
        return Err(E_INVALIDARG.into());
    }
    String::from_utf16(value)
        .map(Some)
        .map_err(|_| E_INVALIDARG.into())
}

fn classify(value: Option<&str>, current: &str, missing: impl FnOnce(&Path) -> bool) -> Startup {
    let Some(value) = value else {
        return Startup::Off;
    };
    if value == current {
        return Startup::On;
    }
    // Only repair the exact command format written by SwiftPane on a local drive.
    if let Some(path) = value
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix("\" --tray"))
    {
        let file = Path::new(path);
        if !path.contains('"')
            && file.is_absolute()
            && matches!(file.components().next(), Some(std::path::Component::Prefix(p))
                if matches!(p.kind(), std::path::Prefix::Disk(_)))
            && file
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("SwiftPane.exe"))
            && missing(file)
        {
            return Startup::Missing;
        }
    }
    Startup::Other
}

fn state(value: Option<&str>) -> Result<Startup> {
    let cmd = command()?;
    let current =
        String::from_utf16(&cmd[..cmd.len() - 1]).map_err(|_| Error::from(E_INVALIDARG))?;
    Ok(classify(value, &current, |path| {
        matches!(path.try_exists(), Ok(false))
    }))
}

pub fn startup() -> Result<Startup> {
    state(entry()?.as_deref())
}

pub fn toggle_startup(hwnd: HWND) -> std::result::Result<Startup, &'static str> {
    let old = entry().map_err(|_| "无法读取启动项")?;
    let mode = state(old.as_deref()).map_err(|_| "程序路径异常")?;
    let cmd = command().map_err(|_| "程序路径异常")?;
    if mode != Startup::On && cmd.len() > 260 {
        return Err("自启路径过长");
    }
    if mode == Startup::Other {
        let text = windows::core::HSTRING::from(format!(
            "已存在其他 SwiftPane 启动命令：\n{}\n\n是否替换为当前程序？\n{}",
            old.as_deref().unwrap_or_default(),
            String::from_utf16_lossy(&cmd[..cmd.len() - 1])
        ));
        let answer = unsafe {
            MessageBoxW(
                Some(hwnd),
                &text,
                w!("替换开机启动项"),
                MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING,
            )
        };
        if answer != IDYES {
            return startup().map_err(|_| "无法读取启动项");
        }
    }
    if entry().map_err(|_| "无法读取启动项")? != old {
        return Err("启动项已变更");
    }
    let status = unsafe {
        if mode == Startup::On {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME)
        } else {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN,
                NAME,
                REG_SZ.0,
                Some(cmd.as_ptr().cast()),
                (cmd.len() * 2) as u32,
            )
        }
    };
    if status == ERROR_ACCESS_DENIED {
        return Err("无自启写入权限");
    }
    status.ok().map_err(|_| "启动项写入失败")?;
    let expected = if mode == Startup::On {
        Startup::Off
    } else {
        Startup::On
    };
    if startup().ok() != Some(expected) {
        return Err("启动项校验失败");
    }
    Ok(expected)
}

#[test]
fn startup_distinguishes_stale_and_conflicting_commands() {
    let current = r#""D:\App\SwiftPane.exe" --tray"#;
    let old = r#""D:\Old Apps\SwiftPane.exe" --tray"#;
    assert_eq!(classify(None, current, |_| false), Startup::Off);
    assert_eq!(classify(Some(current), current, |_| false), Startup::On);
    assert_eq!(classify(Some(old), current, |_| true), Startup::Missing);
    assert_eq!(classify(Some(old), current, |_| false), Startup::Other);
    for other in [
        r#""D:\Old\Other.exe" --tray"#,
        "unknown",
        r#""D:\Old\SwiftPane.exe" --other"#,
    ] {
        assert_eq!(classify(Some(other), current, |_| true), Startup::Other);
    }
}

type Cache = Mutex<Option<(Instant, Vec<RECT>)>>;
fn bounds(uia: &IUIAutomation) -> Result<Vec<RECT>> {
    unsafe {
        let bar = uia.ElementFromHandle(FindWindowW(w!("Shell_TrayWnd"), None)?)?;
        let cond = uia.CreatePropertyCondition(
            UIA_AutomationIdPropertyId,
            &VARIANT::from("SystemTrayIcon"),
        )?;
        let nodes = bar.FindAll(TreeScope_Descendants, &cond)?;
        let mut regions = vec![];
        for i in 0..nodes.Length()? {
            let Ok(node) = nodes.GetElement(i) else {
                continue;
            };
            if !matches!(
                node.CurrentClassName()
                    .unwrap_or_default()
                    .to_string()
                    .as_str(),
                "SystemTray.AccentButton"
                    | "SystemTray.OmniButtonCenter"
                    | "SystemTray.OmniButtonRight"
                    | "SystemTray.OmniButtonLeft"
            ) {
                continue;
            }
            let name = node.CurrentName().unwrap_or_default().to_string();
            if [
                "网络",
                "音量",
                "电源",
                "电池",
                "快速设置",
                "Network",
                "Volume",
                "Power",
                "Battery",
                "Quick settings",
            ]
            .iter()
            .any(|s| name.starts_with(s))
            {
                let Ok(r) = node.CurrentBoundingRectangle() else {
                    continue;
                };
                if r.right > r.left && r.bottom > r.top {
                    regions.push(r)
                }
            }
        }
        regions.sort_by_key(|r| r.left);
        for i in 1..regions.len() {
            let next = regions[i];
            let r = &mut regions[i - 1];
            if r.top == next.top
                && r.bottom == next.bottom
                && (0..=8).contains(&(next.left - r.right))
            {
                r.right = next.left;
            }
        }
        Ok(regions)
    }
}
// UI Automation can wait on Explorer. Never query it from an input callback.
fn monitor(cache: Weak<Cache>) {
    unsafe {
        if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
            return;
        }
        if let Ok(uia) =
            CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
        {
            while cache.strong_count() > 0 {
                let result = bounds(&uia).ok().map(|r| (Instant::now(), r));
                if result.as_ref().is_some_and(|(_, r)| !r.is_empty())
                    && let Some(c) = cache.upgrade()
                {
                    if let Ok(mut g) = c.lock() {
                        *g = result
                    }
                }
                std::thread::sleep(Duration::from_secs(2));
            }
        }
        CoUninitialize();
    }
}
thread_local! {
 static DEST:Cell<HWND>=Cell::default();
 static MOUSE:Cell<bool>=const{Cell::new(false)};
 static ENABLED:Cell<u8>=const{Cell::new(0)};
static HELD:Cell<u8>=const{Cell::new(0)};
 static REGION:std::cell::RefCell<Option<Arc<Cache>>>=const{std::cell::RefCell::new(None)};
}
fn request(message: u32) -> bool {
    unsafe { PostMessageW(Some(DEST.get()), message, WPARAM(0), LPARAM(0)).is_ok() }
}
fn inside(pt: POINT) -> bool {
    REGION.with_borrow(|c| {
        let Some(cache) = c else { return false };
        let Ok(g) = cache.try_lock() else {
            return false;
        };
        g.as_ref().is_some_and(|(time, rects)| {
            time.elapsed() < Duration::from_secs(8)
                && rects
                    .iter()
                    .any(|r| pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom)
        })
    })
}
unsafe extern "system" fn mouse(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if code == 0 {
            if w.0 as u32 == WM_LBUTTONDOWN {
                let pt = (*(l.0 as *const MSLLHOOKSTRUCT)).pt;
                if inside(pt)
                    && FindWindowW(w!("Shell_TrayWnd"), None)
                        .is_ok_and(|bar| GetAncestor(WindowFromPoint(pt), GA_ROOT) == bar)
                {
                    MOUSE.set(true);
                    return LRESULT(1);
                }
            } else if w.0 as u32 == WM_LBUTTONUP && MOUSE.replace(false) {
                request(OPEN);
                return LRESULT(1);
            }
        }
        CallNextHookEx(None, code, w, l)
    }
}
// Suppressing A alone leaves Explorer seeing a lone Win press. Mark the
// chord before Win is released, without changing any modifier state.
fn mask_start_menu() {
    let event = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0xe8), // unassigned, non-printing
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    unsafe {
        SendInput(
            &[event(KEYBD_EVENT_FLAGS(0)), event(KEYEVENTF_KEYUP)],
            size_of::<INPUT>() as i32,
        );
    }
}
unsafe extern "system" fn key(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if code == 0 {
            let vk = (*(l.0 as *const KBDLLHOOKSTRUCT)).vkCode;
            let (bit, msg) = if vk == VK_A.0 as u32 {
                (1, OPEN)
            } else if vk == VK_V.0 as u32 {
                (2, MIXER)
            } else {
                return CallNextHookEx(None, code, w, l);
            };
            let held = HELD.get();
            let down = |v: VIRTUAL_KEY| GetAsyncKeyState(v.0 as i32) < 0;
            match w.0 as u32 {
                WM_KEYDOWN | WM_SYSKEYDOWN if held & bit != 0 => return LRESULT(1),
                WM_KEYDOWN | WM_SYSKEYDOWN
                    if ENABLED.get() & bit != 0
                        && (down(VK_LWIN) || down(VK_RWIN))
                        && !down(VK_CONTROL)
                        && !down(VK_SHIFT)
                        && down(VK_MENU) == (msg == MIXER)
                        && request(msg) =>
                {
                    HELD.set(held | bit);
                    mask_start_menu();
                    return LRESULT(1);
                }
                WM_KEYUP | WM_SYSKEYUP if held & bit != 0 => {
                    HELD.set(held & !bit);
                    return LRESULT(1);
                }
                _ => {}
            }
        }
        CallNextHookEx(None, code, w, l)
    }
}

#[derive(Default)]
struct Hooks {
    hooks: [Option<HHOOK>; 2],
}
const CONFIG: u32 = WM_APP + 32;
const RENEW: u32 = WM_APP + 33;
struct Worker {
    id: u32,
    reply: std::sync::mpsc::Receiver<Result<()>>,
}
impl Worker {
    fn start(hwnd: HWND) -> Result<Self> {
        let dest = hwnd.0 as usize;
        let (ready, rx) = std::sync::mpsc::channel();
        let (tx, reply) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("SwiftPane input".into())
            .spawn(move || unsafe {
                let mut hooks = Hooks::default();
                let mut msg = MSG::default();
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                if ready
                    .send(windows::Win32::System::Threading::GetCurrentThreadId())
                    .is_err()
                {
                    return;
                }
                let timer = SetTimer(None, 0, 30000, None);
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    match msg.message {
                        CONFIG => {
                            if tx
                                .send(hooks.set_hook(
                                    HWND(dest as _),
                                    msg.wParam.0,
                                    msg.lParam.0 != 0,
                                ))
                                .is_err()
                            {
                                break;
                            }
                        }
                        RENEW | WM_TIMER => hooks.renew(),
                        _ => {
                            let _ = DispatchMessageW(&msg);
                        }
                    }
                }
                let _ = KillTimer(None, timer);
                for h in hooks.hooks.into_iter().flatten() {
                    let _ = UnhookWindowsHookEx(h);
                }
            })
            .map_err(|_| Error::from(E_FAIL))?;
        Ok(Self {
            id: rx.recv().map_err(|_| Error::from(E_FAIL))?,
            reply,
        })
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        unsafe {
            let _ = PostThreadMessageW(self.id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}
#[derive(Default)]
pub struct Integration {
    worker: Option<Worker>,
    flags: [bool; 3],
    registered: Option<HWND>,
    shortcut: crate::shortcut::Shortcut,
}
impl Integration {
    pub fn enabled(&self) -> [bool; 3] {
        self.flags
    }
    pub fn renew(&self) {
        if let Some(w) = &self.worker {
            unsafe {
                let _ = PostThreadMessageW(w.id, RENEW, WPARAM(0), LPARAM(0));
            }
        }
    }
    fn set(&mut self, hwnd: HWND, index: usize, on: bool) -> Result<()> {
        if self.flags[index] == on {
            return Ok(());
        }
        if index == 2 && self.shortcut != Default::default() {
            if on {
                if !self.shortcut.register(hwnd, MIXER_KEY) {
                    return Err(E_FAIL.into());
                }
                self.registered = Some(hwnd);
            } else {
                unsafe {
                    UnregisterHotKey(Some(hwnd), MIXER_KEY)?;
                }
                self.registered = None;
            }
            self.flags[2] = on;
            return Ok(());
        }
        if self.worker.is_none() {
            self.worker = Some(Worker::start(hwnd)?);
        }
        let w = self.worker.as_ref().unwrap();
        unsafe {
            PostThreadMessageW(w.id, CONFIG, WPARAM(index), LPARAM(on as isize))?;
        }
        if w.reply
            .recv_timeout(Duration::from_secs(2))
            .map_err(|_| Error::from(E_FAIL))?
            .is_err()
        {
            return Err(E_FAIL.into());
        }
        self.flags[index] = on;
        if !self.flags[0]
            && !self.flags[1]
            && !(self.flags[2] && self.shortcut == Default::default())
        {
            self.worker = None;
        }
        if index == 2 {
            unsafe {
                if on {
                    if RegisterHotKey(
                        Some(hwnd),
                        MIXER_KEY,
                        MOD_WIN | MOD_ALT | MOD_NOREPEAT,
                        VK_V.0 as u32,
                    )
                    .is_ok()
                    {
                        self.registered = Some(hwnd);
                    }
                } else if let Some(owner) = self.registered.take() {
                    let _ = UnregisterHotKey(Some(owner), MIXER_KEY);
                }
            }
        }
        Ok(())
    }
}
impl Hooks {
    // Replace live registrations atomically from the callback thread. Windows can
    // silently discard a low-level hook after a timeout.
    fn renew(&mut self) {
        unsafe {
            let Ok(module) = GetModuleHandleW(None) else {
                return;
            };
            for (i, slot) in self.hooks.iter_mut().enumerate() {
                if slot.is_none() {
                    continue;
                }
                let new = if i == 0 {
                    SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), Some(module.into()), 0)
                } else {
                    SetWindowsHookExW(WH_KEYBOARD_LL, Some(key), Some(module.into()), 0)
                };
                if let Ok(h) = new
                    && let Some(old) = slot.replace(h)
                {
                    let _ = UnhookWindowsHookEx(old);
                }
            }
            if GetAsyncKeyState(VK_A.0 as i32) >= 0 {
                HELD.set(HELD.get() & !1)
            }
            if GetAsyncKeyState(VK_V.0 as i32) >= 0 {
                HELD.set(HELD.get() & !2)
            }
        }
    }
    fn set_hook(&mut self, hwnd: HWND, index: usize, on: bool) -> Result<()> {
        unsafe {
            let mut flags = ENABLED.get();
            if index > 0 {
                let bit = 1 << (index - 1);
                flags = if on { flags | bit } else { flags & !bit };
                if (flags != 0) == self.hooks[1].is_some() {
                    ENABLED.set(flags);
                    return Ok(());
                }
            }
            let index = index.min(1);
            if on {
                DEST.set(hwnd);
                let module = Some(GetModuleHandleW(None)?.into());
                self.hooks[index] = Some(if index == 0 {
                    let h = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), module, 0)?;
                    let cache = Arc::new(Mutex::new(None));
                    let weak = Arc::downgrade(&cache);
                    REGION.replace(Some(cache));
                    std::thread::spawn(move || monitor(weak));
                    h
                } else {
                    SetWindowsHookExW(WH_KEYBOARD_LL, Some(key), module, 0)?
                });
            } else if let Some(h) = self.hooks[index] {
                UnhookWindowsHookEx(h)?;
                self.hooks[index] = None;
                if index == 0 {
                    REGION.replace(None);
                    MOUSE.set(false)
                } else {
                    HELD.set(0)
                }
            }
            ENABLED.set(flags);
            Ok(())
        }
    }
}
impl Integration {
    pub fn shortcut(&self) -> crate::shortcut::Shortcut {
        self.shortcut
    }

    pub fn change_shortcut(
        &mut self,
        hwnd: HWND,
        path: &Path,
        next: crate::shortcut::Shortcut,
    ) -> std::result::Result<(), &'static str> {
        let old = self.shortcut;
        let enabled = self.flags[2];
        if enabled {
            self.set(hwnd, 2, false).map_err(|_| "无法释放原快捷键")?;
        }
        self.shortcut = next;
        let error = if enabled && self.set(hwnd, 2, true).is_err() {
            "快捷键已被占用或系统保留"
        } else if next.save(path).is_err() {
            if enabled {
                self.set(hwnd, 2, false)
                    .map_err(|_| "保存失败，请重新设置")?;
            }
            "无法保存快捷键"
        } else {
            return Ok(());
        };
        self.shortcut = old;
        if enabled {
            self.set(hwnd, 2, true)
                .map_err(|_| "原快捷键恢复失败，请重新启用")?;
        }
        Err(error)
    }

    pub fn load(&mut self, hwnd: HWND, path: &Path) -> bool {
        self.shortcut = crate::shortcut::Shortcut::load(path).unwrap_or_default();
        let mut ok = true;
        for (i, name) in ["taskbar", "win_a", "win_alt_v"].iter().enumerate() {
            if std::fs::read_to_string(path.with_file_name(format!("{name}.txt")))
                .as_deref()
                .is_ok_and(|v| v == "on")
            {
                ok &= self.set(hwnd, i, true).is_ok();
            }
        }
        ok
    }
    pub fn toggle(&mut self, hwnd: HWND, i: usize, path: &Path) -> Result<()> {
        let on = !self.enabled()[i];
        let file = path.with_file_name(["taskbar.txt", "win_a.txt", "win_alt_v.txt"][i]);
        std::fs::create_dir_all(file.parent().unwrap()).map_err(|_| Error::from(E_FAIL))?;
        self.set(hwnd, i, on)?;
        if std::fs::write(file, if on { "on" } else { "off" }).is_err() {
            let _ = self.set(hwnd, i, !on);
            return Err(E_FAIL.into());
        }
        Ok(())
    }
}
impl Drop for Integration {
    fn drop(&mut self) {
        if let Some(h) = self.registered.take() {
            unsafe {
                let _ = UnregisterHotKey(Some(h), MIXER_KEY);
            }
        }
    }
}
#[test]
#[ignore]
fn taskbar_probe() {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
        let uia: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).unwrap();
        let regions = bounds(&uia).unwrap();
        println!("Quick settings regions: {regions:?}");
        assert!(!regions.is_empty());
        drop(uia);
        CoUninitialize();
    }
}

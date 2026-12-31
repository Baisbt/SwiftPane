use crate::media::Track;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::{
    Win32::{
        Foundation::*,
        System::{Com::*, Variant::VARIANT},
        UI::{Accessibility::*, Shell::ShellExecuteW, WindowsAndMessaging::*},
    },
    core::{BOOL, HSTRING, w},
};

pub const DONE: u32 = WM_APP + 41;
static BUSY: AtomicBool = AtomicBool::new(false);

fn target(source: &str) -> (String, bool) {
    let id = source.to_lowercase();
    let name = id.strip_suffix(".exe").unwrap_or(&id);
    for (marker, exe) in [
        ("msedge", "msedge"),
        ("microsoftedge", "msedge"),
        ("chrome", "chrome"),
        ("firefox", "firefox"),
        ("brave", "brave"),
        ("vivaldi", "vivaldi"),
        ("opera", "opera"),
    ] {
        if name.starts_with(marker) || name.starts_with(&format!("microsoft.{marker}")) {
            return (exe.into(), true);
        }
    }
    let exe = match name {
        "汽水音乐" | "com.soda.music" => "sodamusic",
        "网易云音乐" | "netease.cloudmusic" => "cloudmusic",
        "qq音乐" => "qqmusic",
        "酷狗音乐" => "kugou",
        n if n.starts_with("spotify") => "spotify",
        n => n,
    };
    (exe.into(), false)
}

fn score(title: &str, tab: &str) -> u8 {
    let title = title.trim().to_lowercase();
    let tab = tab.trim().to_lowercase();
    if title.is_empty() || title == "未知曲目" {
        return 0;
    }
    if tab == title {
        return 3;
    }
    if tab.starts_with(&title)
        && tab[title.len()..].starts_with([' ', '-', '_', '｜', '|', '·', '，', '【'])
    {
        return 2;
    }
    if title.chars().count() >= 4 && tab.contains(&title) {
        return 1;
    }
    0
}

unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> BOOL {
    unsafe {
        if IsWindowVisible(hwnd).as_bool() && GetWindow(hwnd, GW_OWNER).is_err() {
            (*(data.0 as *mut Vec<HWND>)).push(hwnd);
        }
    }
    true.into()
}

pub(crate) fn windows_for(exe: &str) -> Vec<HWND> {
    let mut list: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(
            Some(collect),
            LPARAM((&mut list as *mut Vec<HWND>) as isize),
        );
        list.retain(|&h| {
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            crate::mixer::executable(pid).is_some_and(|path| {
                std::path::Path::new(&path)
                    .file_stem()
                    .is_some_and(|s| s.eq_ignore_ascii_case(exe))
            })
        });
    }
    list
}

fn find_tab(windows: &[HWND], title: &str) -> Option<(HWND, IUIAutomationSelectionItemPattern)> {
    unsafe {
        let ui: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
        let cond = ui
            .CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &VARIANT::from(UIA_TabItemControlTypeId.0),
            )
            .ok()?;
        let walker = ui.RawViewWalker().ok()?;
        let mut best = 0;
        let mut found = None;
        for &h in windows {
            let Ok(root) = ui.ElementFromHandle(h) else {
                continue;
            };
            let Ok(tabs) = root.FindAll(TreeScope_Descendants, &cond) else {
                continue;
            };
            'tabs: for i in 0..tabs.Length().unwrap_or(0) {
                let Ok(tab) = tabs.GetElement(i) else {
                    continue;
                };
                let rank = score(title, &tab.CurrentName().unwrap_or_default().to_string());
                if rank == 0 || rank < best {
                    continue;
                }
                // Exclude tab controls belonging to a web page.
                let mut ancestor = tab.clone();
                loop {
                    if ui.CompareElements(&ancestor, &root).ok()?.as_bool() {
                        break;
                    }
                    let Ok(parent) = walker.GetParentElement(&ancestor) else {
                        continue 'tabs;
                    };
                    if parent.CurrentControlType().ok() == Some(UIA_DocumentControlTypeId) {
                        continue 'tabs;
                    }
                    ancestor = parent;
                }
                let Ok(pattern) = tab.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                    UIA_SelectionItemPatternId,
                ) else {
                    continue;
                };
                found = if rank > best {
                    Some((h, pattern))
                } else {
                    None
                };
                best = rank;
            }
        }
        found
    }
}

fn activate(track: &Track) -> bool {
    let (exe, browser) = target(&track.source);
    let windows = windows_for(&exe);
    unsafe {
        let mut selected = windows.first().copied();
        if browser {
            if let Some((hwnd, tab)) = find_tab(&windows, &track.title) {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindowAsync(hwnd, SW_RESTORE);
                }
                if tab.Select().is_ok() {
                    selected = Some(hwnd);
                }
            }
        }
        if let Some(hwnd) = selected {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindowAsync(hwnd, SW_RESTORE);
            }
            return SetForegroundWindow(hwnd).as_bool() || GetForegroundWindow() == hwnd;
        }
        // Resolve installed applications through the shell, never execute media metadata.
        let id = match exe.as_str() {
            "sodamusic" => "com.soda.music",
            _ if !browser
                && track.source.contains('!')
                && track
                    .source
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._!-".contains(c)) =>
            {
                &track.source
            }
            _ => return false,
        };
        let app = HSTRING::from(format!(r"shell:AppsFolder\{id}"));
        ShellExecuteW(None, w!("open"), &app, None, None, SW_SHOWNORMAL).0 as isize > 32
    }
}

pub fn open(hwnd: HWND, track: Track) {
    if BUSY.swap(true, Ordering::AcqRel) {
        return;
    }
    let handle = hwnd.0 as usize;
    std::thread::spawn(move || unsafe {
        let ok = if CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() {
            let result = activate(&track);
            CoUninitialize();
            result
        } else {
            false
        };
        BUSY.store(false, Ordering::Release);
        let _ = PostMessageW(
            Some(HWND(handle as _)),
            DONE,
            WPARAM(ok as usize),
            LPARAM(0),
        );
    });
}

#[test]
fn source_and_tab_matching() {
    assert_eq!(target("汽水音乐"), ("sodamusic".into(), false));
    assert_eq!(target("MSEdge.123"), ("msedge".into(), true));
    assert_eq!(target("Chrome"), ("chrome".into(), true));
    assert_eq!(score("心动时差", "心动时差_哔哩哔哩"), 2);
    assert_eq!(score("心动时差", "心动时差 - 抖音"), 2);
    assert_eq!(score("未知曲目", "未知曲目"), 0);
    assert_eq!(score("心动", "心动时差"), 0);
}

#[test]
#[ignore = "Read active browser tab match without switching tabs"]
fn active_tab_match() {
    use windows::Win32::System::WinRT::*;
    unsafe { RoInitialize(RO_INIT_MULTITHREADED).unwrap() };
    {
        let track = crate::media::Media::new().unwrap().read().unwrap();
        let (exe, browser) = target(&track.source);
        if browser {
            let windows = windows_for(&exe);
            println!("browser windows: {}", windows.len());
            let (_, pattern) = find_tab(&windows, &track.title).expect("no unique title match");
            println!("selected: {}", unsafe {
                pattern.CurrentIsSelected().unwrap().as_bool()
            });
        } else {
            println!("not a browser session");
        }
    }
    unsafe { RoUninitialize() };
}

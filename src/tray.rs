use crate::theme::Theme;
use windows::{
    Win32::{
        Foundation::*,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::{Result, w},
};

pub const TRAY: u32 = WM_APP + 1;
pub const OPEN: u32 = WM_APP + 3;
pub const EXIT: u32 = WM_APP + 4;
pub const SET_THEME: u32 = WM_APP + 5;

pub const MIXER: u32 = WM_APP + 6;
pub const MIXER_DEFAULT: u32 = WM_APP + 7;

pub struct Tray {
    data: NOTIFYICONDATAW,
    pub taskbar_created: u32,
}

impl Tray {
    fn icon(theme: Theme) -> Result<HICON> {
        // Opaque pixels on a transparent 32-bit icon, in bottom-up BGRA order.
        let mut pixels = [0u32; 32 * 32];
        for y in 0..32i32 {
            for x in 0..32i32 {
                for (cx, cy) in [(9, 10), (22, 21)] {
                    let r = (x - cx) * (x - cx) + (y - cy) * (y - cy);
                    if r <= 22 || ((x - cx).abs() <= 1 && (3..=28).contains(&y) && r > 36) {
                        pixels[((31 - y) * 32 + x) as usize] = 0xff000000 | theme.palette().accent;
                    }
                }
            }
        }
        unsafe {
            CreateIcon(
                None,
                32,
                32,
                1,
                32,
                [0xffu8; 128].as_ptr(),
                pixels.as_ptr().cast(),
            )
        }
    }
    pub fn update(&mut self, theme: Theme) {
        if let Ok(icon) = Self::icon(theme) {
            let previous = std::mem::replace(&mut self.data.hIcon, icon);
            unsafe {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &self.data);
                let _ = DestroyIcon(previous);
            }
        }
    }
    pub fn new(hwnd: HWND, hotkey: bool, mixer_key: bool, theme: Theme) -> Result<Self> {
        let icon = Self::icon(theme)?;
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: TRAY,
            hIcon: icon,
            ..Default::default()
        };
        let tip = format!(
            "SwiftPane · 快捷设置 {}\n音量合成器 {}",
            if hotkey {
                "Ctrl + Alt + Q"
            } else {
                "（快捷键被占用）"
            },
            if mixer_key {
                "Ctrl + Alt + M"
            } else {
                "（可用中键打开）"
            }
        );
        for (slot, ch) in data.szTip.iter_mut().zip(tip.encode_utf16()) {
            *slot = ch;
        }
        let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        Ok(Self {
            data,
            taskbar_created,
        })
    }
    pub fn add(&self) -> bool {
        unsafe { Shell_NotifyIconW(NIM_ADD, &self.data).as_bool() }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data);
            let _ = DestroyIcon(self.data.hIcon);
        }
    }
}

pub fn menu(hwnd: HWND, theme: Theme, mixer_default: bool) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(menu, MF_STRING, 1, w!("打开快捷设置"));
        let _ = AppendMenuW(menu, MF_STRING, 5, w!("音量合成器"));
        let _ = AppendMenuW(
            menu,
            if mixer_default {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING
            },
            6,
            w!("左键直接打开合成器"),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let flags = |t| {
            if t == theme {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING
            }
        };
        let _ = AppendMenuW(menu, flags(Theme::Light), 3, w!("浅色主题（蓝白）"));
        let _ = AppendMenuW(menu, flags(Theme::Dark), 4, w!("深色主题"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, 2, w!("退出 SwiftPane"));
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let command = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
            pt.x,
            pt.y,
            None,
            hwnd,
            None,
        )
        .0;
        let _ = DestroyMenu(menu);
        let message = match command {
            1 => OPEN,
            5 => MIXER,
            6 => MIXER_DEFAULT,
            2 => EXIT,
            3 | 4 => SET_THEME,
            _ => WM_NULL,
        };
        let _ = PostMessageW(Some(hwnd), message, WPARAM(command as usize), LPARAM(0));
    }
}

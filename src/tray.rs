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
    home_key: bool,
    pub taskbar_created: u32,
}

impl Tray {
    fn icon(theme: Theme) -> Result<HICON> {
        // Opaque pixels on a transparent 32-bit icon, in bottom-up BGRA order.
        let pixels = crate::glyph::pixels(32, theme.palette().accent);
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
    pub fn new(
        hwnd: HWND,
        hotkey: bool,
        mixer_key: Option<crate::shortcut::Shortcut>,
        theme: Theme,
    ) -> Result<Self> {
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
        Self::tip(&mut data, hotkey, mixer_key);
        let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        Ok(Self {
            data,
            home_key: hotkey,
            taskbar_created,
        })
    }
    fn tip(data: &mut NOTIFYICONDATAW, home: bool, mixer: Option<crate::shortcut::Shortcut>) {
        let text = format!(
            "SwiftPane · 快捷设置 {}\n音量合成器 {}",
            if home {
                "Ctrl + Alt + Q"
            } else {
                "（快捷键被占用）"
            },
            mixer
                .map(|m| m.label())
                .unwrap_or_else(|| "（可用中键打开）".into())
        );
        data.szTip.fill(0);
        for (slot, ch) in data.szTip.iter_mut().zip(text.encode_utf16()) {
            *slot = ch;
        }
    }
    pub fn mixer_tip(&mut self, key: Option<crate::shortcut::Shortcut>) {
        Self::tip(&mut self.data, self.home_key, key);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &self.data);
        }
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

use crate::panel::Panel;
use windows::Win32::{
    Graphics::Gdi::*,
    UI::{
        Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_SELECTED, ODT_MENU},
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
    },
};

pub const SETTINGS: u32 = WM_APP + 14;
pub const LYRICS: u32 = WM_APP + 15;
pub const LEFT_CLICK: u32 = WM_APP + 16;

const ROWS: [(&str, &str); 14] = [
    ("", ""),
    ("快捷面板", "\u{e8a9}"),
    ("退出", "\u{e7e8}"),
    ("浅色", ""),
    ("深色", ""),
    ("音量合成器", "\u{e767}"),
    ("歌词", "\u{e8d6}"),
    ("窗口主题", "\u{e790}"),
    ("托盘左键", "\u{e765}"),
    ("全部设置", "\u{e713}"),
    ("跟随系统", ""),
    ("快捷面板", ""),
    ("音量合成器", ""),
    ("偏好设置", "\u{e713}"),
];

fn command(id: i32) -> u32 {
    match id {
        1 => OPEN,
        2 => EXIT,
        3 | 4 | 10 => SET_THEME,
        5 => MIXER,
        6 => LYRICS,
        9 => SETTINGS,
        11 | 12 => LEFT_CLICK,
        _ => WM_NULL,
    }
}

fn rgb(value: u32) -> COLORREF {
    COLORREF(value.swap_bytes() >> 8)
}

fn theme_choice(panel: &Panel) -> usize {
    if panel.follow_system {
        10
    } else if panel.theme == Theme::Light {
        3
    } else {
        4
    }
}

const MARK: usize = 0x53500000;
fn menu_pixels(size: i32, dpi: i32) -> i32 {
    (size * dpi + 48) / 96
}

fn dimensions(data: usize) -> Option<(usize, i32)> {
    let id = data & 255;
    let dpi = ((data >> 8) & 0xfff) as i32;
    (data >> 20 == MARK >> 20 && id < ROWS.len() && (72..=960).contains(&dpi)).then_some((id, dpi))
}

pub unsafe fn owner_draw(msg: u32, param: LPARAM, panel: &Panel) -> bool {
    unsafe {
        if msg == WM_MEASUREITEM {
            let item = &mut *(param.0 as *mut MEASUREITEMSTRUCT);
            if item.CtlType != ODT_MENU {
                return false;
            }
            let Some((id, dpi)) = dimensions(item.itemData) else {
                return false;
            };
            let width = if matches!(id, 7 | 8) { 178 } else { 124 };
            item.itemWidth = menu_pixels(width, dpi) as u32;
            item.itemHeight = menu_pixels(if id == 0 { 6 } else { 25 }, dpi) as u32;
            return true;
        }
        let item = &*(param.0 as *const DRAWITEMSTRUCT);
        if item.CtlType != ODT_MENU {
            return false;
        }
        let Some((id, dpi)) = dimensions(item.itemData) else {
            return false;
        };
        let dc = item.hDC;
        let rect = item.rcItem;
        let px = |size| menu_pixels(size, dpi);
        let colors = crate::render::preferences::settings_palette(panel.theme);
        let selected = item.itemState.0 & ODS_SELECTED.0 != 0;
        let saved = SaveDC(dc);
        if saved == 0 {
            return false;
        }
        let brush = HBRUSH(GetStockObject(DC_BRUSH).0);
        SelectObject(dc, brush.into());
        SelectObject(dc, GetStockObject(NULL_PEN));
        SetDCBrushColor(dc, rgb(colors.background));
        FillRect(dc, &rect, brush);
        if id == 0 {
            let top = (rect.top + rect.bottom) / 2;
            SetDCBrushColor(dc, rgb(colors.divider));
            FillRect(
                dc,
                &RECT {
                    left: rect.left + px(9),
                    right: rect.right - px(9),
                    top,
                    bottom: top + px(1),
                },
                brush,
            );
            let _ = RestoreDC(dc, saved);
            return true;
        }
        if selected {
            SetDCBrushColor(dc, rgb(colors.hover));
            let _ = RoundRect(
                dc,
                rect.left + px(3),
                rect.top + px(1),
                rect.right - px(3),
                rect.bottom - px(1),
                px(9),
                px(9),
            );
        }
        SetBkMode(dc, TRANSPARENT);
        let draw = |text: &str,
                    left: i32,
                    right: i32,
                    size: i32,
                    icon: bool,
                    align: DRAW_TEXT_FORMAT,
                    ink: u32| {
            if text.is_empty() {
                return;
            }
            let font = CreateFontW(
                -px(size),
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                if icon {
                    w!("Segoe Fluent Icons")
                } else {
                    w!("Microsoft YaHei UI")
                },
            );
            let previous = SelectObject(dc, font.into());
            SetTextColor(dc, rgb(ink));
            let mut area = RECT {
                left: rect.left + px(left),
                right: rect.right - px(right),
                ..rect
            };
            let mut units: Vec<_> = text.encode_utf16().collect();
            DrawTextW(
                dc,
                &mut units,
                &mut area,
                align | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
            SelectObject(dc, previous);
            let _ = DeleteObject(font.into());
        };
        let (title, icon) = ROWS[id];
        let theme = theme_choice(panel);
        let left = 11 + usize::from(panel.mixer_default);
        let checked = id == theme || id == left;
        let ink = if selected && id == 2 {
            colors.warning
        } else if checked || selected {
            colors.accent
        } else {
            colors.text
        };
        draw(
            if checked { "\u{e73e}" } else { icon },
            9,
            0,
            13,
            true,
            DT_LEFT,
            if checked || selected || id == 6 && panel.lyrics.visible {
                if id == 2 { ink } else { colors.accent }
            } else {
                colors.secondary
            },
        );
        draw(
            if id == 6 {
                if panel.lyrics.visible {
                    "隐藏歌词"
                } else {
                    "显示歌词"
                }
            } else {
                title
            },
            30,
            8,
            12,
            false,
            DT_LEFT,
            ink,
        );
        let hint = match id {
            7 => ROWS[theme].0,
            8 => ROWS[left].0,
            9 | 13 if panel.update.available() => "•",
            _ => "",
        };
        draw(
            hint,
            82,
            if matches!(id, 7 | 8) { 24 } else { 17 },
            12,
            false,
            DT_RIGHT,
            if id == 9 {
                colors.accent
            } else {
                colors.secondary
            },
        );
        let _ = RestoreDC(dc, saved);
        true
    }
}

pub fn menu(hwnd: HWND, theme: Theme) {
    unsafe {
        let mut point = POINT::default();
        if GetCursorPos(&mut point).is_err() {
            return;
        }
        let mut dpi = 96;
        let mut vertical = 96;
        let _ = GetDpiForMonitor(
            MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST),
            MDT_EFFECTIVE_DPI,
            &mut dpi,
            &mut vertical,
        );
        let Ok(root) = CreatePopupMenu() else { return };
        let background = CreateSolidBrush(rgb(
            crate::render::preferences::settings_palette(theme).background
        ));
        let populate = |menu: HMENU, ids: &[usize]| -> Result<()> {
            SetMenuInfo(
                menu,
                &MENUINFO {
                    cbSize: size_of::<MENUINFO>() as u32,
                    fMask: MIM_BACKGROUND,
                    hbrBack: background,
                    ..Default::default()
                },
            )?;
            for &id in ids {
                let mut info = MENUITEMINFOW {
                    cbSize: size_of::<MENUITEMINFOW>() as u32,
                    fMask: MIIM_FTYPE | MIIM_ID | MIIM_DATA,
                    fType: MFT_OWNERDRAW,
                    wID: id as u32,
                    dwItemData: MARK | ((dpi as usize) << 8) | id,
                    ..Default::default()
                };
                if id == 0 {
                    info.fMask |= MIIM_STATE;
                    info.fState = MFS_DISABLED;
                }
                if matches!(id, 7 | 8 | 13) {
                    info.fMask |= MIIM_SUBMENU;
                    info.hSubMenu = CreatePopupMenu()?;
                }
                if let Err(error) = InsertMenuItemW(menu, u32::MAX, true, &info) {
                    if !info.hSubMenu.is_invalid() {
                        let _ = DestroyMenu(info.hSubMenu);
                    }
                    return Err(error);
                }
            }
            Ok(())
        };
        let ready = populate(root, &[1, 5, 6, 0, 13, 2]).and_then(|_| {
            let preferences = GetSubMenu(root, 4);
            populate(preferences, &[7, 8, 0, 9])?;
            populate(GetSubMenu(preferences, 0), &[10, 3, 4])?;
            populate(GetSubMenu(preferences, 1), &[11, 12])
        });
        let _ = SetForegroundWindow(hwnd);
        let id = if ready.is_ok() {
            TrackPopupMenu(
                root,
                TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_RIGHTALIGN,
                point.x,
                point.y,
                None,
                hwnd,
                None,
            )
            .0
        } else {
            0
        };
        let _ = DestroyMenu(root);
        let _ = DeleteObject(background.into());
        let _ = PostMessageW(Some(hwnd), command(id), WPARAM(id as usize), LPARAM(0));
    }
}
#[test]
fn tray_commands_and_selection() {
    let mut panel = Panel::default();
    panel.follow_system = true;
    assert_eq!(theme_choice(&panel), 10);
    panel.follow_system = false;
    for (theme, id) in [(Theme::Light, 3), (Theme::Dark, 4)] {
        panel.theme = theme;
        assert_eq!(theme_choice(&panel), id);
    }
    for dpi in [96, 120, 144, 192, 240] {
        for id in 0..ROWS.len() {
            assert_eq!(dimensions(MARK | (dpi << 8) | id), Some((id, dpi as i32)));
            assert_eq!(command(id as i32) == WM_NULL, matches!(id, 0 | 7 | 8 | 13));
        }
    }
    assert_eq!(dimensions(0), None);
}

#[test]
fn tray_rows_render_in_both_themes() {
    unsafe {
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, 300, 40);
        ReleaseDC(None, screen);
        let previous = SelectObject(dc, bitmap.into());
        let mut panel = Panel::default();
        for theme in [Theme::Light, Theme::Dark] {
            panel.theme = theme;
            let palette = crate::render::preferences::settings_palette(theme);
            for id in 0..ROWS.len() {
                let mut item = DRAWITEMSTRUCT {
                    hDC: dc,
                    CtlType: ODT_MENU,
                    itemData: MARK | (96 << 8) | id,
                    rcItem: RECT {
                        right: 124,
                        bottom: 25,
                        ..Default::default()
                    },
                    itemState: ODS_SELECTED,
                    ..Default::default()
                };
                assert!(owner_draw(
                    WM_DRAWITEM,
                    LPARAM((&mut item as *mut DRAWITEMSTRUCT) as isize),
                    &panel
                ));
                assert_eq!(GetPixel(dc, 1, 1), rgb(palette.background));
                if id != 0 {
                    assert_eq!(GetPixel(dc, 5, 12), rgb(palette.hover));
                }
            }
        }
        SelectObject(dc, previous);
        assert!(DeleteObject(bitmap.into()).as_bool());
        let _ = DeleteDC(dc);
    }
}

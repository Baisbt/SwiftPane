use std::{fs, path::Path};
use windows::Win32::{Foundation::HWND, UI::Input::KeyboardAndMouse::*};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shortcut {
    mods: u32,
    key: u16,
}

impl Default for Shortcut {
    fn default() -> Self {
        Self {
            mods: MOD_WIN.0 | MOD_ALT.0,
            key: VK_V.0,
        }
    }
}

impl Shortcut {
    pub const fn lyrics() -> Self {
        Self {
            mods: MOD_CONTROL.0 | MOD_ALT.0,
            key: VK_L.0,
        }
    }

    fn checked(mods: u32, key: u16) -> Result<Self, &'static str> {
        if mods & !(MOD_CONTROL.0 | MOD_ALT.0 | MOD_SHIFT.0 | MOD_WIN.0) != 0 {
            return Err("无效的修饰键");
        }
        if (mods == MOD_CONTROL.0 | MOD_ALT.0 && key == VK_Q.0)
            || (mods == MOD_WIN.0 && key == VK_A.0)
        {
            return Err("该组合已用于其他快捷入口");
        }
        if key == VK_F12.0 || (mods == MOD_ALT.0 && key == VK_F4.0) {
            return Err("该组合由系统保留");
        }
        if !(0x70..=0x87).contains(&key) {
            if !matches!(key,0x30..=0x39|0x41..=0x5a|0x60..=0x69|0x20|0x25..=0x28) {
                return Err("请选择字母、数字、空格、方向键或功能键");
            }
            if mods & (MOD_CONTROL.0 | MOD_ALT.0 | MOD_WIN.0) == 0 {
                return Err("请同时按住 Ctrl、Alt 或 Win");
            }
        }
        Ok(Self { mods, key })
    }
    pub fn capture(key: VIRTUAL_KEY) -> Option<Result<Self, &'static str>> {
        if matches!(
            key,
            VK_CONTROL
                | VK_LCONTROL
                | VK_RCONTROL
                | VK_MENU
                | VK_LMENU
                | VK_RMENU
                | VK_SHIFT
                | VK_LSHIFT
                | VK_RSHIFT
                | VK_LWIN
                | VK_RWIN
        ) {
            return None;
        }
        let mut mods = 0;
        for (vk, m) in [
            (VK_CONTROL, MOD_CONTROL),
            (VK_SHIFT, MOD_SHIFT),
            (VK_MENU, MOD_ALT),
            (VK_LWIN, MOD_WIN),
            (VK_RWIN, MOD_WIN),
        ] {
            if unsafe { GetKeyState(vk.0 as i32) } < 0 {
                mods |= m.0;
            }
        }
        Some(Self::checked(mods, key.0))
    }
    pub fn label(self) -> String {
        let mut label = String::new();
        for (m, name) in [
            (MOD_WIN, "Win"),
            (MOD_CONTROL, "Ctrl"),
            (MOD_ALT, "Alt"),
            (MOD_SHIFT, "Shift"),
        ] {
            if self.mods & m.0 != 0 {
                label.push_str(name);
                label.push_str(" + ");
            }
        }
        label.push_str(&match self.key {
            0x70..=0x87 => format!("F{}", self.key - 0x6f),
            0x60..=0x69 => format!("Num {}", self.key - 0x60),
            0x20 => "Space".into(),
            0x25 => "←".into(),
            0x26 => "↑".into(),
            0x27 => "→".into(),
            0x28 => "↓".into(),
            k => (k as u8 as char).to_string(),
        });
        label
    }
    pub fn register(self, hwnd: HWND, id: i32) -> bool {
        unsafe {
            RegisterHotKey(
                Some(hwnd),
                id,
                HOT_KEY_MODIFIERS(self.mods) | MOD_NOREPEAT,
                self.key as u32,
            )
            .is_ok()
        }
    }
    pub(crate) fn parse(s: &str) -> Option<Self> {
        let (m, k) = s.trim().split_once(' ')?;
        Self::checked(m.parse().ok()?, k.parse().ok()?).ok()
    }
    pub fn load(path: &Path) -> Option<Self> {
        Self::parse(&fs::read_to_string(path.with_file_name("mixer-hotkey.txt")).ok()?)
    }
    pub(crate) fn encode(self) -> String {
        format!("{} {}", self.mods, self.key)
    }
    pub fn save(self, path: &Path) -> std::io::Result<()> {
        let file = path.with_file_name("mixer-hotkey.txt");
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = file.with_extension("tmp");
        fs::write(&tmp, self.encode())?;
        fs::rename(tmp, file)
    }
}

#[test]
fn validate_shortcuts() {
    assert_eq!(Shortcut::default().label(), "Win + Alt + V");
    assert_eq!(Shortcut::parse("9 86"), Some(Shortcut::default()));
    assert_eq!(Shortcut::parse("6 75").unwrap().label(), "Ctrl + Shift + K");
    assert_eq!(Shortcut::parse("0 120").unwrap().label(), "F9");
    for bad in ["0 77", "4 65", "3 81", "0 123", "1 115", "99 76", "bad"] {
        assert_eq!(Shortcut::parse(bad), None);
    }
}

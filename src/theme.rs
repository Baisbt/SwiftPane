use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Copy, Clone, Default, PartialEq, Eq, Debug)]
pub enum Theme {
    #[default]
    Dark,
    Light,
}

impl Theme {
    pub fn opposite(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }

    pub fn path() -> Option<PathBuf> {
        std::env::var_os("LOCALAPPDATA")
            .map(|root| PathBuf::from(root).join("SwiftPane").join("theme.txt"))
    }

    pub fn system() -> Self {
        use windows::{Win32::System::Registry::*, core::w};
        let mut light = 0u32;
        let mut size = size_of_val(&light) as u32;
        let result = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
                w!("AppsUseLightTheme"),
                RRF_RT_REG_DWORD,
                None,
                Some((&mut light as *mut u32).cast()),
                Some(&mut size),
            )
        };
        if result.is_ok() && light != 0 {
            Self::Light
        } else {
            Self::Dark
        }
    }

    pub fn load(path: &Path) -> Option<Self> {
        match fs::read_to_string(path).as_deref().map(str::trim) {
            Ok("light") => Some(Self::Light),
            Ok("dark") => Some(Self::Dark),
            _ => None,
        }
    }

    pub fn save(mode: Option<Self>, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(
            path,
            match mode {
                Some(Self::Light) => "light",
                Some(Self::Dark) => "dark",
                None => "system",
            },
        )
    }

    pub fn palette(self) -> &'static Palette {
        match self {
            Self::Dark => &DARK,
            Self::Light => &LIGHT,
        }
    }
}

pub struct Palette {
    pub background: u32,
    pub card: u32,
    pub hover: u32,
    pub text: u32,
    pub secondary: u32,
    pub disabled: u32,
    pub accent: u32,
    pub accent_hover: u32,
    pub on_accent: u32,
    pub artwork: u32,
    pub divider: u32,
    pub track: u32,
    pub warning: u32,
    pub edge: u32,
}

const DARK: Palette = Palette {
    background: 0x151618,
    card: 0x212326,
    hover: 0x303337,
    text: 0xF4F5F7,
    secondary: 0xB4B8BF,
    disabled: 0x888D96,
    accent: 0x96BCF2,
    accent_hover: 0xB2CFF5,
    on_accent: 0x14253D,
    artwork: 0x32363B,
    divider: 0x34373B,
    track: 0x43474E,
    warning: 0xF3B48C,
    edge: 0x2C2F33,
};

const LIGHT: Palette = Palette {
    background: 0xF3F4F6,
    card: 0xFFFFFF,
    hover: 0xEEF1F5,
    text: 0x20242B,
    secondary: 0x58616E,
    disabled: 0x858D99,
    accent: crate::glyph::BLUE,
    accent_hover: 0x214FA5,
    on_accent: 0xFFFFFF,
    artwork: 0xECF1F8,
    divider: 0xE9EBEF,
    track: 0xDDE1E7,
    warning: 0x9D431C,
    edge: 0xE6E8EC,
};

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn readable_text_in_both_themes() {
        fn luminance(rgb: u32) -> f64 {
            let channel = |n: u32| {
                let c = ((rgb >> n) & 255) as f64 / 255.;
                if c <= 0.04045 {
                    c / 12.92
                } else {
                    ((c + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
        }
        for p in [&LIGHT, &DARK] {
            for (fg, bg) in [
                (p.text, p.card),
                (p.secondary, p.card),
                (p.accent, p.card),
                (p.on_accent, p.accent),
                (p.secondary, p.background),
                (p.text, p.hover),
            ] {
                let (a, b) = (luminance(fg), luminance(bg));
                assert!(
                    (a.max(b) + 0.05) / (a.min(b) + 0.05) >= 4.5,
                    "{fg:X} on {bg:X}"
                );
            }
        }
    }
    #[test]
    fn theme_survives_restart() {
        let path = PathBuf::from("target").join(format!("theme-test-{}.txt", std::process::id()));
        assert_eq!(Theme::load(&path), None);
        for expected in [Some(Theme::Light), Some(Theme::Dark), None] {
            Theme::save(expected, &path).unwrap();
            assert_eq!(Theme::load(&path), expected);
        }
        fs::remove_file(path).unwrap();
    }
}

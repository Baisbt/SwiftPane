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

    pub fn load(path: &Path) -> Self {
        match fs::read_to_string(path).as_deref().map(str::trim) {
            Ok("light") => Self::Light,
            _ => Self::Dark,
        }
    }

    pub fn save(self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(
            path,
            match self {
                Self::Light => "light",
                Self::Dark => "dark",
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
    pub media: u32,
    pub artwork: u32,
    pub divider: u32,
    pub track: u32,
    pub warning: u32,
}

const DARK: Palette = Palette {
    background: 0x101010,
    card: 0x222222,
    hover: 0x383838,
    text: 0xF8F8F8,
    secondary: 0xBCBCBC,
    disabled: 0x888888,
    accent: 0xFFFFFF,
    accent_hover: 0xDDDDDD,
    on_accent: 0x111111,
    media: 0x252525,
    artwork: 0x404040,
    divider: 0x404040,
    track: 0x525252,
    warning: 0xFFFFFF,
};

const LIGHT: Palette = Palette {
    background: 0xECF3FC,
    card: 0xFFFFFF,
    hover: 0xD9E8FB,
    text: 0x122A49,
    secondary: 0x4C6483,
    disabled: 0x8097AF,
    accent: 0x1165D4,
    accent_hover: 0x074DAA,
    on_accent: 0xFFFFFF,
    media: 0xFFFFFF,
    artwork: 0xDFEDFF,
    divider: 0xE2EBF6,
    track: 0xD4E2F3,
    warning: 0xAD440C,
};

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dark_palette_is_neutral() {
        for c in [
            DARK.background,
            DARK.card,
            DARK.hover,
            DARK.text,
            DARK.secondary,
            DARK.disabled,
            DARK.accent,
            DARK.accent_hover,
            DARK.on_accent,
            DARK.media,
            DARK.artwork,
            DARK.divider,
            DARK.track,
            DARK.warning,
        ] {
            let [_, r, g, b] = c.to_be_bytes();
            assert!(r == g && g == b);
        }
    }
    #[test]
    fn theme_survives_restart() {
        let path = PathBuf::from("target").join(format!("theme-test-{}.txt", std::process::id()));
        let mut theme = Theme::load(&path);
        assert_eq!(theme, Theme::Dark);
        for expected in [Theme::Light, Theme::Dark] {
            theme = theme.opposite();
            theme.save(&path).unwrap();
            assert_eq!(Theme::load(&path), expected);
        }
        fs::remove_file(path).unwrap();
    }
}

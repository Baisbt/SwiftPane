use crate::shortcut::Shortcut;
use std::{fs, io, path::Path};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Horizontal,
    Vertical,
    Diagonal,
    Solid,
}

impl Direction {
    pub const ALL: [Self; 4] = [
        Self::Horizontal,
        Self::Vertical,
        Self::Diagonal,
        Self::Solid,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Horizontal => "横向",
            Self::Vertical => "纵向",
            Self::Diagonal => "斜向",
            Self::Solid => "纯色",
        }
    }

    pub fn vector(self, width: f32, height: f32) -> (f32, f32) {
        match self {
            Self::Horizontal | Self::Solid => (width, 0.),
            Self::Vertical => (0., height),
            Self::Diagonal => {
                let factor = 2. * width * height / (width * width + height * height);
                (factor * height, factor * width)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Parameter {
    Shake,
    Opacity,
    Size,
}

impl Parameter {
    pub const ALL: [Self; 3] = [Self::Shake, Self::Opacity, Self::Size];

    pub fn bounds(self) -> (u8, u8) {
        match self {
            Self::Shake => (0, 30),
            Self::Opacity => (0, 100),
            Self::Size => (16, 96),
        }
    }

    pub fn value(self, prefs: &Preferences) -> u8 {
        match self {
            Self::Shake => prefs.shake_tenths,
            Self::Opacity => prefs.opacity,
            Self::Size => prefs.size,
        }
    }

    pub fn set(self, prefs: &mut Preferences, value: i32) {
        let (min, max) = self.bounds();
        let adjusted = value.clamp(i32::from(min), i32::from(max)) as u8;
        match self {
            Self::Shake => prefs.shake_tenths = adjusted,
            Self::Opacity => prefs.opacity = adjusted,
            Self::Size => prefs.size = adjusted,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preferences {
    pub visible: bool,
    pub shortcut: Shortcut,
    pub shake_tenths: u8,
    pub opacity: u8,
    pub size: u8,
    pub colors: [u32; 2],
    pub direction: Direction,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            visible: true,
            shortcut: Shortcut::lyrics(),
            shake_tenths: 10,
            opacity: 100,
            size: 40,
            colors: [0x79F1E7, 0xFFABDC],
            direction: Direction::Horizontal,
        }
    }
}

impl Preferences {
    pub fn gradient_colors(self) -> [u32; 2] {
        if self.direction == Direction::Solid {
            [self.colors[0]; 2]
        } else {
            self.colors
        }
    }

    pub fn load(path: &Path) -> Self {
        let Ok(text) = fs::read_to_string(path.with_file_name("lyrics.ini")) else {
            return Self::default();
        };
        Self::parse(&text)
    }

    fn parse(text: &str) -> Self {
        let mut prefs = Self::default();
        for line in text.lines() {
            let Some((name, raw)) = line.split_once('=') else {
                continue;
            };
            let value = raw.trim();
            match name.trim() {
                "visible" => prefs.visible = value.parse().unwrap_or(prefs.visible),
                "shortcut" => prefs.shortcut = Shortcut::parse(value).unwrap_or(prefs.shortcut),
                "direction" => {
                    if let Some(direction) =
                        Direction::ALL.into_iter().find(|dir| dir.label() == value)
                    {
                        prefs.direction = direction;
                    }
                }
                name @ ("start" | "end") => {
                    if value.len() == 6
                        && let Ok(rgb) = u32::from_str_radix(value, 16)
                    {
                        prefs.colors[usize::from(name == "end")] = rgb;
                    }
                }
                name => {
                    let param = match name {
                        "shake_tenths" => Parameter::Shake,
                        "opacity" => Parameter::Opacity,
                        "size" => Parameter::Size,
                        _ => continue,
                    };
                    if let Ok(number) = value.parse() {
                        param.set(&mut prefs, number);
                    }
                }
            }
        }
        prefs
    }

    fn encode(self) -> String {
        format!(
            "visible={}\nshortcut={}\nshake_tenths={}\nopacity={}\nsize={}\nstart={:06X}\nend={:06X}\ndirection={}\n",
            self.visible,
            self.shortcut.encode(),
            self.shake_tenths,
            self.opacity,
            self.size,
            self.colors[0],
            self.colors[1],
            self.direction.label()
        )
    }

    pub fn save(self, path: &Path) -> io::Result<()> {
        let file = path.with_file_name("lyrics.ini");
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir)?;
        }
        let temp = file.with_extension("tmp");
        fs::write(&temp, self.encode())?;
        fs::rename(temp, file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_settings_round_trip() {
        let prefs = Preferences {
            visible: false,
            shortcut: Shortcut::parse("6 75").unwrap(),
            shake_tenths: 0,
            opacity: 63,
            size: 54,
            colors: [0x0099FF, 0xF0AE05],
            direction: Direction::Diagonal,
        };
        assert_eq!(Preferences::parse(&prefs.encode()), prefs);
        assert_eq!(Preferences::default().shortcut.label(), "Ctrl + Alt + L");
    }

    #[test]
    fn malformed_fields_are_isolated_and_ranges_are_safe() {
        let prefs = Preferences::parse(
            "shortcut=3 81\nsize=-1\nshake_tenths=90\nopacity=bad\nstart=FF991100\nend=00BEEF\ndirection=unknown",
        );
        assert_eq!(
            prefs,
            Preferences {
                size: 16,
                shake_tenths: 30,
                colors: [Preferences::default().colors[0], 0x00BEEF],
                ..Preferences::default()
            }
        );
    }
}

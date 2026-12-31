use crate::shortcut::Shortcut;
use std::{fs, io, path::Path};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entrance {
    Rise,
    Meteor,
}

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
    Linger,
}

impl Parameter {
    pub const ALL: [Self; 4] = [Self::Shake, Self::Opacity, Self::Size, Self::Linger];

    pub fn bounds(self) -> (u8, u8) {
        match self {
            Self::Shake => (0, 30),
            Self::Opacity => (0, 100),
            Self::Size => (16, 96),
            Self::Linger => (2, 12),
        }
    }

    pub fn value(self, prefs: &Preferences) -> u8 {
        match self {
            Self::Shake => prefs.shake_tenths,
            Self::Opacity => prefs.opacity,
            Self::Size => prefs.size,
            Self::Linger => prefs.linger_quarters,
        }
    }

    pub fn set(self, prefs: &mut Preferences, value: i32) {
        let (min, max) = self.bounds();
        let adjusted = value.clamp(i32::from(min), i32::from(max)) as u8;
        match self {
            Self::Shake => prefs.shake_tenths = adjusted,
            Self::Opacity => prefs.opacity = adjusted,
            Self::Size => prefs.size = adjusted,
            Self::Linger => prefs.linger_quarters = adjusted,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preferences {
    pub visible: bool,
    pub shortcut: Shortcut,
    pub shake_tenths: u8,
    pub linger_quarters: u8,
    pub opacity: u8,
    pub size: u8,
    pub colors: [u32; 2],
    pub entrance: Entrance,
    pub direction: Direction,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            visible: true,
            shortcut: Shortcut::lyrics(),
            shake_tenths: 10,
            linger_quarters: 4,
            opacity: 100,
            size: 40,
            colors: [0x79F1E7, 0xFFABDC],
            entrance: Entrance::Rise,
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
                "entrance" => match value {
                    "meteor" => prefs.entrance = Entrance::Meteor,
                    "rise" => prefs.entrance = Entrance::Rise,
                    _ => {}
                },
                "visible" => prefs.visible = value.parse().unwrap_or(prefs.visible),
                "shortcut" => prefs.shortcut = Shortcut::parse(value).unwrap_or(prefs.shortcut),
                "linger_tenths" => {
                    if let Ok(tenths) = value.parse::<u16>() {
                        Parameter::Linger.set(&mut prefs, (i32::from(tenths) * 2 + 2) / 5);
                    }
                }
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
                        "linger_quarters" => Parameter::Linger,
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
            "entrance={}\nvisible={}\nshortcut={}\nshake_tenths={}\nlinger_quarters={}\nopacity={}\nsize={}\nstart={:06X}\nend={:06X}\ndirection={}\n",
            match self.entrance {
                Entrance::Rise => "rise",
                Entrance::Meteor => "meteor",
            },
            self.visible,
            self.shortcut.encode(),
            self.shake_tenths,
            self.linger_quarters,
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
            linger_quarters: 9,
            opacity: 63,
            size: 54,
            colors: [0x0099FF, 0xF0AE05],
            entrance: Entrance::Meteor,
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

    #[test]
    fn linger_migrates_and_round_trips_each_step() {
        assert_eq!(Preferences::parse("").linger_quarters, 4);
        for (old, expected) in [(0, 2), (12, 5), (13, 5), (15, 6), (6000, 12)] {
            let prefs = Preferences::parse(&format!("linger_tenths={old}"));
            assert_eq!(prefs.linger_quarters, expected);
        }
        let mut prefs = Preferences::default();
        for step in 2..=12 {
            Parameter::Linger.set(&mut prefs, step);
            assert_eq!(
                Preferences::parse(&prefs.encode()).linger_quarters,
                step as u8
            );
        }
    }
}

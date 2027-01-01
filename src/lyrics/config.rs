use crate::shortcut::Shortcut;
use std::{fs, io, path::Path};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entrance {
    Rise,
    Meteor,
    Fade,
    Particles,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Movement {
    Still,
    Shake,
    Wave,
}

impl Movement {
    fn key(self) -> &'static str {
        match self {
            Self::Still => "still",
            Self::Shake => "shake",
            Self::Wave => "wave",
        }
    }
    fn parse(value: &str) -> Self {
        match value {
            "still" => Self::Still,
            "wave" => Self::Wave,
            _ => Self::Shake,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    Fall,
    Fade,
    Rise,
    Particles,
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
    Timing,
}

impl Parameter {
    pub const ALL: [Self; 5] = [
        Self::Shake,
        Self::Opacity,
        Self::Size,
        Self::Linger,
        Self::Timing,
    ];

    pub fn bounds(self) -> (u8, u8) {
        match self {
            Self::Shake => (0, 30),
            Self::Opacity => (0, 100),
            Self::Size => (16, 96),
            Self::Linger => (4, 12),
            Self::Timing => (0, 8),
        }
    }

    pub fn value(self, prefs: &Preferences) -> u8 {
        match self {
            Self::Shake => prefs.shake_tenths,
            Self::Opacity => prefs.opacity,
            Self::Size => prefs.size,
            Self::Linger => prefs.linger_quarters,
            Self::Timing => (prefs.timing_halves + 4) as u8,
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
            Self::Timing => prefs.timing_halves = adjusted as i8 - 4,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameRate {
    Low,
    Standard,
    High,
    Vsync,
}

impl FrameRate {
    pub const ALL: [Self; 4] = [Self::Low, Self::Standard, Self::High, Self::Vsync];
    pub fn key(self) -> &'static str {
        match self {
            Self::Low => "30",
            Self::Standard => "60",
            Self::High => "120",
            Self::Vsync => "vsync",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preferences {
    pub frame_rate: FrameRate,
    pub visible: bool,
    pub shortcut: Shortcut,
    pub shake_tenths: u8,
    pub linger_quarters: u8,
    pub timing_halves: i8,
    pub opacity: u8,
    pub size: u8,
    pub colors: [u32; 2],
    pub entrance: Entrance,
    pub movement: Movement,
    pub exit: Exit,
    pub direction: Direction,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            visible: true,
            frame_rate: FrameRate::Standard,
            shortcut: Shortcut::lyrics(),
            shake_tenths: 10,
            linger_quarters: 4,
            timing_halves: 0,
            opacity: 100,
            size: 40,
            colors: [0x79F1E7, 0xFFABDC],
            entrance: Entrance::Rise,
            movement: Movement::Shake,
            exit: Exit::Fall,
            direction: Direction::Horizontal,
        }
    }
}

impl Preferences {
    pub fn lyric_position(&self, playback_ms: f64) -> f64 {
        playback_ms - f64::from(self.timing_halves) * 500.
    }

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
                "fps" => {
                    if let Some(rate) = FrameRate::ALL.into_iter().find(|rate| rate.key() == value)
                    {
                        prefs.frame_rate = rate;
                    }
                }
                "movement" => prefs.movement = Movement::parse(value),
                "exit" => {
                    prefs.exit = match value {
                        "fade" => Exit::Fade,
                        "rise" => Exit::Rise,
                        "particles" => Exit::Particles,
                        _ => Exit::Fall,
                    }
                }
                "entrance" => match value {
                    "fade" => prefs.entrance = Entrance::Fade,
                    "meteor" => prefs.entrance = Entrance::Meteor,
                    "particles" => prefs.entrance = Entrance::Particles,
                    "rise" => prefs.entrance = Entrance::Rise,
                    _ => {}
                },
                "visible" => prefs.visible = value.parse().unwrap_or(prefs.visible),
                "shortcut" => prefs.shortcut = Shortcut::parse(value).unwrap_or(prefs.shortcut),
                "timing_halves" => {
                    if let Ok(offset) = value.parse::<i32>() {
                        prefs.timing_halves = offset.clamp(-4, 4) as i8;
                    }
                }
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
            "fps={}\nentrance={}\nmovement={}\nexit={}\nvisible={}\nshortcut={}\nshake_tenths={}\nlinger_quarters={}\ntiming_halves={}\nopacity={}\nsize={}\nstart={:06X}\nend={:06X}\ndirection={}\n",
            self.frame_rate.key(),
            match self.entrance {
                Entrance::Rise => "rise",
                Entrance::Meteor => "meteor",
                Entrance::Fade => "fade",
                Entrance::Particles => "particles",
            },
            self.movement.key(),
            match self.exit {
                Exit::Fall => "fall",
                Exit::Fade => "fade",
                Exit::Rise => "rise",
                Exit::Particles => "particles",
            },
            self.visible,
            self.shortcut.encode(),
            self.shake_tenths,
            self.linger_quarters,
            self.timing_halves,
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
        assert_eq!(
            Preferences::parse("fps=invalid").frame_rate,
            FrameRate::Standard
        );
        for frame_rate in FrameRate::ALL {
            let saved = Preferences {
                frame_rate,
                ..Default::default()
            };
            assert_eq!(Preferences::parse(&saved.encode()), saved);
        }
        let prefs = Preferences {
            visible: false,
            frame_rate: FrameRate::Vsync,
            shortcut: Shortcut::parse("6 75").unwrap(),
            shake_tenths: 0,
            linger_quarters: 9,
            timing_halves: -3,
            opacity: 63,
            size: 54,
            colors: [0x0099FF, 0xF0AE05],
            entrance: Entrance::Meteor,
            movement: Movement::Wave,
            exit: Exit::Rise,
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
    fn stage_combinations_round_trip_and_old_settings_keep_defaults() {
        let old = Preferences::parse("entrance=meteor\nhold=still");
        assert_eq!(
            old,
            Preferences {
                entrance: Entrance::Meteor,
                ..Default::default()
            }
        );
        let motions = [Movement::Still, Movement::Shake, Movement::Wave];
        for entrance in [
            Entrance::Rise,
            Entrance::Meteor,
            Entrance::Fade,
            Entrance::Particles,
        ] {
            for movement in motions {
                for exit in [Exit::Fall, Exit::Fade, Exit::Rise, Exit::Particles] {
                    let prefs = Preferences {
                        entrance,
                        movement,
                        exit,
                        ..Default::default()
                    };
                    assert_eq!(Preferences::parse(&prefs.encode()), prefs);
                }
            }
        }
    }

    #[test]
    fn timing_shifts_only_the_lyric_clock() {
        let mut prefs = Preferences::parse("");
        assert_eq!(prefs.lyric_position(100.), 100.);
        for step in 0..=8 {
            Parameter::Timing.set(&mut prefs, step);
            let saved = Preferences::parse(&prefs.encode());
            assert_eq!(saved.lyric_position(100.), 2100. - f64::from(step) * 500.);
        }
    }

    #[test]
    fn linger_migrates_and_round_trips_each_step() {
        assert_eq!(Preferences::parse("linger_quarters=3").linger_quarters, 4);
        assert_eq!(Preferences::parse("").linger_quarters, 4);
        for (old, expected) in [(0, 4), (12, 5), (13, 5), (15, 6), (6000, 12)] {
            let prefs = Preferences::parse(&format!("linger_tenths={old}"));
            assert_eq!(prefs.linger_quarters, expected);
        }
        let mut prefs = Preferences::default();
        for step in 4..=12 {
            Parameter::Linger.set(&mut prefs, step);
            assert_eq!(
                Preferences::parse(&prefs.encode()).linger_quarters,
                step as u8
            );
        }
    }
}

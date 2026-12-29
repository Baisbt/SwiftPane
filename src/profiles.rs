use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

pub const EXAMPLE: &str = include_str!("../profiles/TRG0000.ini");
pub const GUIDE: &str = include_str!("../profiles/Guide.txt");

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Mode {
    #[default]
    Auto,
    Ddc,
    Vcp,
    Wmi,
    Off,
    Custom,
}
impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "自动检测",
            Self::Ddc => "DDC/CI",
            Self::Vcp => "VCP 0x10",
            Self::Wmi => "WMI",
            Self::Custom => "自定义驱动",
            Self::Off => "已禁用",
        }
    }
}
#[derive(Clone, Debug)]
pub struct Profile {
    pub name: String,
    pub mode: Mode,
    pub min: u8,
    pub max: u8,
}
impl Default for Profile {
    fn default() -> Self {
        Self {
            name: "系统默认".into(),
            mode: Mode::Auto,
            min: 0,
            max: 100,
        }
    }
}
pub fn valid(id: &str) -> bool {
    id.len() == 7
        && id.as_bytes()[..3].iter().all(u8::is_ascii_uppercase)
        && id.as_bytes()[3..].iter().all(u8::is_ascii_hexdigit)
}
pub fn model(instance: &str) -> Option<&str> {
    instance.split('\\').nth(1).filter(|id| valid(id))
}
type Parsed = Result<Profile, &'static str>;
pub(crate) fn parse(id: &str, text: &str) -> Parsed {
    let mut fields = std::collections::HashMap::new();
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (k, v) = line.split_once('=').ok_or("缺少等号")?;
        let k = k.trim();
        if !matches!(k, "version" | "model" | "name" | "backend" | "min" | "max") {
            return Err("未知字段");
        }
        if fields.insert(k, v.trim()).is_some() {
            return Err("重复字段");
        }
    }
    let field = |k: &str| fields.get(k).copied().ok_or("缺少字段");
    if field("version")? != "1" {
        return Err("版本不支持");
    }
    if !valid(id) || field("model")? != id {
        return Err("型号与文件名不符");
    }
    let name = field("name")?;
    if name.is_empty() || name.chars().count() > 48 || name.chars().any(char::is_control) {
        return Err("名称无效");
    }
    let mode = match field("backend")? {
        "auto" => Mode::Auto,
        "ddc" => Mode::Ddc,
        "vcp" => Mode::Vcp,
        "wmi" => Mode::Wmi,
        "custom" => Mode::Custom,
        "off" => Mode::Off,
        _ => return Err("接口不支持"),
    };
    let min = field("min")?.parse::<u8>().map_err(|_| "下限无效")?;
    let max = field("max")?.parse::<u8>().map_err(|_| "上限无效")?;
    if min >= max || max > 100 {
        return Err("范围无效");
    }
    Ok(Profile {
        name: name.into(),
        mode,
        min,
        max,
    })
}
impl Profile {
    pub fn output(&self, n: u8) -> u8 {
        self.min + (((self.max - self.min) as u16 * n.min(100) as u16 + 50) / 100) as u8
    }
    pub fn position(&self, n: u8) -> u8 {
        let span = (self.max - self.min) as u16;
        ((n.saturating_sub(self.min) as u16 * 100 + span / 2) / span).min(100) as u8
    }
}
pub fn dir() -> Option<PathBuf> {
    crate::theme::Theme::path().map(|p| p.with_file_name("Displays"))
}
pub fn file(root: &Path, id: &str) -> PathBuf {
    root.join(format!("{id}.ini"))
}
fn load(root: &Path, id: &str) -> Parsed {
    let p = file(root, id);
    if fs::metadata(&p).map_or(true, |m| !m.is_file() || m.len() > 8192) {
        return Err("无法读取或过大");
    }
    parse(id, &fs::read_to_string(p).map_err(|_| "需要 UTF-8")?)
}
pub fn resolve(instance: &str) -> Parsed {
    if let (Some(root), Some(id)) = (dir(), model(instance)) {
        if file(&root, id).try_exists().map_err(|_| "无法读取")? {
            return load(&root, id);
        }
    }
    Ok(Profile::default())
}
fn seed(p: &Path, data: &str) -> io::Result<()> {
    match fs::OpenOptions::new().write(true).create_new(true).open(p) {
        Ok(mut f) => f.write_all(data.as_bytes()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e),
    }
}
pub fn prepare(root: &Path) -> io::Result<()> {
    fs::create_dir_all(root)?;
    seed(&root.join("AI-Guide.txt"), GUIDE)
}
pub fn template(root: &Path, id: &str) -> io::Result<PathBuf> {
    if !valid(id) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let path = file(root, id);
    let data = format!("version=1\nmodel={id}\nname={id}\nbackend=auto\nmin=0\nmax=100\n");
    seed(&path, if id == "TRG0000" { EXAMPLE } else { &data })?;
    Ok(path)
}
#[derive(Default)]
pub struct Library {
    pub entries: Vec<(String, Parsed)>,
    pub index: usize,
}
impl Library {
    pub fn refresh(&mut self, root: &Path) -> io::Result<()> {
        prepare(root)?;
        let mut entries = Vec::new();
        for entry in fs::read_dir(root)? {
            let path = entry?.path();
            if !path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("ini"))
            {
                continue;
            }
            let id = path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .to_ascii_uppercase();
            if valid(&id) {
                entries.push((id.clone(), load(root, &id)))
            }
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        self.index = self.index.min(entries.len().saturating_sub(1));
        self.entries = entries;
        Ok(())
    }
}
#[test]
fn validate_profile() {
    assert_eq!(model(r"DISPLAY\TRG0000\UID_0"), Some("TRG0000"));
    assert_eq!(parse("TRG0000", EXAMPLE).unwrap().mode, Mode::Ddc);
    assert!(parse("BOE0B70", EXAMPLE).is_err());
    for bad in ["max=0", "max=101", "max=100\nrun=cmd", "max=100\nmin=0"] {
        assert!(parse("TRG0000", &EXAMPLE.replace("max=100", bad)).is_err());
    }
    let p = Profile {
        min: 10,
        max: 90,
        ..Default::default()
    };
    assert_eq!([p.output(0), p.output(50), p.output(100)], [10, 50, 90]);
    assert_eq!(
        [p.position(0), p.position(50), p.position(100)],
        [0, 50, 100]
    );
}

//! Explicit updates from pinned GitHub release assets. Only the user initiates a download.
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
};
use windows::{Win32::Networking::WinHttp::*, core::w};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const REPO: &str = "https://github.com/Baisbt/SwiftPane";
pub const RELEASES: &str = "https://github.com/Baisbt/SwiftPane/releases/latest";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    #[default]
    Auto,
    GitHub,
    GhProxy,
    GhProxyNet,
}

impl Source {
    #[cfg(test)]
    pub const ALL: [Self; 4] = [Self::Auto, Self::GitHub, Self::GhProxy, Self::GhProxyNet];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::GitHub => "github",
            Self::GhProxy => "gh-proxy.com",
            Self::GhProxyNet => "ghproxy.net",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "自动",
            Self::GitHub => "GitHub",
            Self::GhProxy => "gh-proxy.com",
            Self::GhProxyNet => "ghproxy.net",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "auto" => Some(Self::Auto),
            "github" => Some(Self::GitHub),
            "gh-proxy.com" => Some(Self::GhProxy),
            "ghproxy.net" => Some(Self::GhProxyNet),
            _ => None,
        }
    }

    fn attempts(self) -> &'static [Self] {
        const AUTO: &[Source] = &[Source::GhProxy, Source::GhProxyNet, Source::GitHub];
        const GITHUB: &[Source] = &[Source::GitHub];
        const GH_PROXY: &[Source] = &[Source::GhProxy];
        const GH_PROXY_NET: &[Source] = &[Source::GhProxyNet];
        match self {
            Self::Auto => AUTO,
            Self::GitHub => GITHUB,
            Self::GhProxy => GH_PROXY,
            Self::GhProxyNet => GH_PROXY_NET,
        }
    }
}

#[derive(Default, Debug, PartialEq)]
pub enum Status {
    #[default]
    Ready,
    Checking,
    Downloading(u32),
    Verifying,
    Current,
    Ahead(String),
    New(String),
    Failed(&'static str),
}

impl Status {
    pub fn available(&self) -> bool {
        matches!(self, Self::New(_))
    }

    pub fn busy(&self) -> bool {
        matches!(
            self,
            Self::Checking | Self::Downloading(_) | Self::Verifying
        )
    }
}

pub fn auto_check(path: &Path) -> bool {
    fs::read_to_string(path.with_file_name("check-updates.txt")).is_ok_and(|s| s.trim() == "on")
}
pub fn save_auto_check(path: &Path, enabled: bool) -> std::io::Result<()> {
    let file = path.with_file_name("check-updates.txt");
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(file, if enabled { "on" } else { "off" })
}

pub fn source(path: &Path) -> Source {
    fs::read_to_string(path.with_file_name("update-source.txt"))
        .ok()
        .and_then(|value| Source::parse(&value))
        .unwrap_or_default()
}

pub fn save_source(path: &Path, source: Source) -> std::io::Result<()> {
    let file = path.with_file_name("update-source.txt");
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(file, source.key())
}

#[test]
fn startup_check_preference_and_badge() {
    let root = std::env::temp_dir().join(format!("swiftpane-pref-{}", std::process::id()));
    let path = root.join("theme.txt");
    assert!(!auto_check(&path));
    for enabled in [true, false] {
        save_auto_check(&path, enabled).unwrap();
        assert_eq!(auto_check(&path), enabled);
    }
    assert_eq!(source(&path), Source::Auto);
    for wanted in Source::ALL {
        save_source(&path, wanted).unwrap();
        assert_eq!(source(&path), wanted);
    }
    fs::write(root.join("update-source.txt"), "unknown").unwrap();
    assert_eq!(source(&path), Source::Auto);
    fs::remove_file(root.join("check-updates.txt")).unwrap();
    fs::remove_file(root.join("update-source.txt")).unwrap();
    fs::remove_dir(root).unwrap();
    assert!(Status::New("0.4.0".into()).available());
    assert!(Status::Checking.busy());
    assert!(Status::Downloading(10).busy());
    assert!(Status::Verifying.busy());
    for status in [Status::Ready, Status::Current, Status::Failed("offline")] {
        assert!(!status.available());
        assert!(!status.busy());
    }
}

#[test]
fn update_sources_are_fixed_and_ordered() {
    assert_eq!(
        Source::Auto.attempts(),
        &[Source::GhProxy, Source::GhProxyNet, Source::GitHub]
    );
    assert_eq!(Source::GitHub.attempts(), &[Source::GitHub]);
    assert_eq!(Source::GhProxy.attempts(), &[Source::GhProxy]);
    assert_eq!(Source::GhProxyNet.attempts(), &[Source::GhProxyNet]);
    assert_eq!(
        endpoint(Source::GitHub, "github.com", "/Baisbt/file"),
        Some(("github.com".into(), "/Baisbt/file".into()))
    );
    assert_eq!(
        endpoint(Source::GhProxy, "github.com", "/Baisbt/file"),
        Some((
            "gh-proxy.com".into(),
            "/https://github.com/Baisbt/file".into()
        ))
    );
    assert_eq!(
        endpoint(Source::GhProxyNet, "github.com", "/Baisbt/file"),
        Some((
            "ghproxy.net".into(),
            "/https://github.com/Baisbt/file".into()
        ))
    );
    assert!(endpoint(Source::GitHub, "evil.invalid", "/file").is_none());
    assert!(endpoint(Source::GitHub, "github.com", "relative").is_none());
    assert!(endpoint(Source::Auto, "github.com", "/file").is_none());
}

struct Handle(*mut c_void);
impl Handle {
    fn new(p: *mut c_void) -> Option<Self> {
        if p.is_null() { None } else { Some(Self(p)) }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

struct Request {
    request: Handle,
    _connection: Handle,
    _session: Handle,
}

fn endpoint(source: Source, host: &str, path: &str) -> Option<(String, String)> {
    if !path.starts_with('/') || !matches!(host, "github.com" | "api.github.com") {
        return None;
    }
    match source {
        Source::GitHub => Some((host.to_owned(), path.to_owned())),
        Source::GhProxy => Some(("gh-proxy.com".into(), format!("/https://{host}{path}"))),
        Source::GhProxyNet => Some(("ghproxy.net".into(), format!("/https://{host}{path}"))),
        Source::Auto => None,
    }
}

fn request_from(source: Source, host: &str, path: &str, head: bool) -> Option<(Request, u32)> {
    let (host, path) = endpoint(source, host, path)?;
    https_request(&host, &path, head, None)
}

fn https_request(
    host: &str,
    path: &str,
    head: bool,
    headers: Option<&[u16]>,
) -> Option<(Request, u32)> {
    unsafe {
        let session = Handle::new(WinHttpOpen(
            w!("SwiftPane"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            None,
            None,
            0,
        ))?;
        WinHttpSetTimeouts(session.0, 4000, 5000, 5000, 7000).ok()?;
        let connection = Handle::new(WinHttpConnect(
            session.0,
            &windows::core::HSTRING::from(host),
            443,
            0,
        ))?;
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            if head { w!("HEAD") } else { w!("GET") },
            &windows::core::HSTRING::from(path),
            None,
            None,
            null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        if head {
            WinHttpSetOption(
                Some(request.0),
                WINHTTP_OPTION_DISABLE_FEATURE,
                Some(&WINHTTP_DISABLE_REDIRECTS.to_ne_bytes()),
            )
            .ok()?;
        } else {
            WinHttpSetOption(
                Some(request.0),
                WINHTTP_OPTION_REDIRECT_POLICY,
                Some(&WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP.to_ne_bytes()),
            )
            .ok()?;
        }
        WinHttpSendRequest(request.0, headers, None, 0, 0, 0).ok()?;
        WinHttpReceiveResponse(request.0, null_mut()).ok()?;
        let mut status = 0u32;
        let mut size = 4;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            None,
            Some((&mut status as *mut u32).cast()),
            &mut size,
            null_mut(),
        )
        .ok()?;
        Some((
            Request {
                request,
                _connection: connection,
                _session: session,
            },
            status,
        ))
    }
}

pub(crate) fn get_json(host: &str, path: &str, referer: &str) -> Option<String> {
    let headers: Vec<u16> = format!("Referer: {referer}\r\n").encode_utf16().collect();
    let (response, status) = https_request(host, path, false, Some(&headers))?;
    if status != 200 {
        return None;
    }
    let mut data = Vec::new();
    let mut chunk = [0u8; 8192];
    let start = std::time::Instant::now();
    while start.elapsed().as_secs() < 10 {
        let mut count = 0;
        unsafe {
            WinHttpReadData(
                response.request.0,
                chunk.as_mut_ptr().cast(),
                chunk.len() as u32,
                &mut count,
            )
            .ok()?;
        }
        if count == 0 {
            return String::from_utf8(data).ok();
        }
        if data.len() + count as usize > 1048576 {
            return None;
        }
        data.extend_from_slice(&chunk[..count as usize]);
    }
    None
}

fn redirect_location(source: Source, host: &str, path: &str) -> Option<String> {
    let (response, status) = request_from(source, host, path, true)?;
    let request = &response.request;
    let mut size;
    unsafe {
        if !matches!(status, 301 | 302 | 303 | 307 | 308) {
            return None;
        }
        let mut buf = [0u16; 512];
        size = size_of_val(&buf) as u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_LOCATION,
            None,
            Some(buf.as_mut_ptr().cast()),
            &mut size,
            null_mut(),
        )
        .ok()?;
        String::from_utf16(&buf[..size as usize / 2]).ok()
    }
}
fn version(v: &str) -> Option<[u64; 3]> {
    let mut fields = v.split('.');
    let mut parts = [0; 3];
    for n in &mut parts {
        let field = fields.next()?;
        if !field.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *n = field.parse().ok()?;
    }
    fields.next().is_none().then_some(parts)
}

fn release_tag(url: &str) -> Option<&str> {
    let url = url.trim().split(['?', '#']).next()?;
    let path = url
        .strip_prefix("https://github.com")
        .or_else(|| url.strip_prefix("/https://github.com"))?;
    let tag = path.strip_prefix("/Baisbt/SwiftPane/releases/tag/")?;
    (!tag.contains('/')).then_some(tag)
}

fn compare_tag(current: &str, value: &str) -> Option<Status> {
    let tag = value.trim().strip_prefix('v')?;
    if tag.contains('/') || tag.contains('?') || tag.contains('#') {
        return None;
    }
    Some(match version(tag)?.cmp(&version(current)?) {
        std::cmp::Ordering::Greater => Status::New(tag.to_owned()),
        std::cmp::Ordering::Equal => Status::Current,
        std::cmp::Ordering::Less => Status::Ahead(tag.to_owned()),
    })
}

#[cfg(test)]
fn compare(current: &str, url: &str) -> Option<Status> {
    compare_tag(current, release_tag(url)?)
}

fn api_tag(source: Source) -> Option<String> {
    let (host, path) = endpoint(
        source,
        "api.github.com",
        "/repos/Baisbt/SwiftPane/releases/latest",
    )?;
    let body = get_json(&host, &path, "https://github.com/Baisbt/SwiftPane/releases")?;
    let object = windows::Data::Json::JsonObject::Parse(&body.into()).ok()?;
    if object.GetNamedBoolean(&"draft".into()).ok().unwrap_or(true)
        || object
            .GetNamedBoolean(&"prerelease".into())
            .ok()
            .unwrap_or(true)
    {
        return None;
    }
    Some(
        object
            .GetNamedString(&"tag_name".into())
            .ok()?
            .to_string_lossy(),
    )
}

fn latest_tag(source: Source) -> Option<String> {
    match source {
        Source::GitHub | Source::GhProxyNet => {
            let location =
                redirect_location(source, "github.com", "/Baisbt/SwiftPane/releases/latest")?;
            Some(release_tag(&location)?.to_owned())
        }
        Source::GhProxy => api_tag(source),
        Source::Auto => None,
    }
}

fn failure(source: Source) -> &'static str {
    match source {
        Source::Auto => "所有更新源均无法连接，请切换更新源或稍后重试",
        Source::GitHub => "无法连接 GitHub，请改用镜像源或稍后重试",
        Source::GhProxy => "无法连接 gh-proxy.com，请切换更新源或稍后重试",
        Source::GhProxyNet => "无法连接 ghproxy.net，请切换更新源或稍后重试",
    }
}

pub fn check(source: Source) -> Status {
    for candidate in source.attempts() {
        if let Some(tag) = latest_tag(*candidate)
            && let Some(status) = compare_tag(VERSION, &tag)
        {
            return status;
        }
    }
    Status::Failed(failure(source))
}

#[test]
fn compare_release_tags() {
    let url = "https://github.com/Baisbt/SwiftPane/releases/tag/v0.10.0";
    assert_eq!(compare("0.2.0", url), Some(Status::New("0.10.0".into())));
    assert_eq!(compare("0.10.0", url), Some(Status::Current));
    assert_eq!(compare("0.11.0", url), Some(Status::Ahead("0.10.0".into())));
    assert_eq!(compare("0.2.0", &format!("{url}-beta")), None);
    assert_eq!(
        compare("0.2.0", "https://other.invalid/releases/tag/v1.0.0"),
        None
    );
    assert_eq!(
        compare(
            "0.2.0",
            "/https://github.com/Baisbt/SwiftPane/releases/tag/v0.10.0"
        ),
        Some(Status::New("0.10.0".into()))
    );
}
#[test]
#[ignore = "Read the public GitHub latest release"]
fn live_release() {
    let result = check(Source::Auto);
    println!("installed v{VERSION}, status {result:?}");
    assert!(!matches!(result, Status::Failed(_)));
}
#[test]
#[ignore = "Read the public release through each configured source"]
fn live_sources() {
    for source in [Source::GhProxy, Source::GhProxyNet, Source::GitHub] {
        let tag = latest_tag(source);
        println!("{}: {tag:?}", source.label());
        assert!(tag.is_some(), "{}", source.label());
    }
}

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash},
    Storage::FileSystem::MoveFileW,
    UI::WindowsAndMessaging::{PostMessageW, WM_APP},
};
use windows::core::HSTRING;

pub const READY_MSG: u32 = WM_APP + 43;
pub enum Event {
    Progress(Status),
    Done(Status),
    Install(Package),
}
type Outcome<T> = Result<T, &'static str>;

fn fetch_one(
    source: Source,
    path: &str,
    limit: usize,
    notify: &mut dyn FnMut(u32),
) -> Outcome<Vec<u8>> {
    let (host, path) = endpoint(source, "github.com", path).ok_or("更新源无效")?;
    let (r, status) = https_request(&host, &path, false, None).ok_or("连接失败，请检查网络")?;
    if status != 200 {
        return Err("发布附件不可用，请稍后重试");
    }
    let mut len = 0u32;
    let mut size = 4;
    unsafe {
        let _ = WinHttpQueryHeaders(
            r.request.0,
            WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER,
            None,
            Some((&mut len as *mut u32).cast()),
            &mut size,
            null_mut(),
        );
    }
    if len as usize > limit {
        return Err("附件大小异常");
    }
    let mut data = Vec::with_capacity(len as usize);
    let mut chunk = [0u8; 32768];
    let mut last = 0;
    let start = Instant::now();
    loop {
        let mut n = 0;
        unsafe {
            WinHttpReadData(
                r.request.0,
                chunk.as_mut_ptr().cast(),
                chunk.len() as u32,
                &mut n,
            )
        }
        .map_err(|_| "下载中断，请重试")?;
        if n == 0 {
            break;
        }
        if start.elapsed() > Duration::from_secs(120) || data.len() + n as usize > limit {
            return Err("下载超时或附件过大");
        }
        data.extend_from_slice(&chunk[..n as usize]);
        if len > 0 {
            let percent = (100 * data.len() / len as usize).min(100) as u32;
            if percent > last {
                notify(percent);
                last = percent;
            }
        }
    }
    if data.is_empty() || (len != 0 && data.len() != len as usize) {
        return Err("附件下载不完整");
    }
    Ok(data)
}

fn hash(bytes: &[u8]) -> Outcome<String> {
    let mut digest = [0u8; 32];
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, bytes, &mut digest) }
        .ok()
        .map_err(|_| "无法计算校验值")?;
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

fn validate(bytes: &[u8], expected: &str) -> Outcome<()> {
    if !hash(bytes)?.eq_ignore_ascii_case(expected) {
        return Err("SHA-256 不匹配，已取消更新");
    }
    let offset = bytes
        .get(60..64)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize)
        .unwrap_or(0);
    if !bytes.starts_with(b"MZ") || bytes.get(offset..offset + 6) != Some(b"PE\0\0\x64\x86") {
        return Err("更新文件不是有效的 x64 程序");
    }
    Ok(())
}

fn download_from(tag: &str, source: Source, progress: &mut dyn FnMut(Status)) -> Outcome<Package> {
    let base = format!("/Baisbt/SwiftPane/releases/download/v{tag}/SwiftPane.exe");
    let sums = fetch_one(source, &format!("{base}.sha256"), 4096, &mut |_| {})?;
    let mut parts = std::str::from_utf8(&sums)
        .map_err(|_| "校验文件无效")?
        .split_whitespace();
    let sha = parts.next().ok_or("缺少校验值")?;
    if sha.len() != 64
        || !sha.bytes().all(|b| b.is_ascii_hexdigit())
        || parts.next() != Some("SwiftPane.exe")
        || parts.next().is_some()
    {
        return Err("校验文件格式不正确");
    }
    let bytes = fetch_one(source, &base, 64 * 1024 * 1024, &mut |n| {
        progress(Status::Downloading(n));
    })?;
    progress(Status::Verifying);
    validate(&bytes, sha)?;
    Ok(Package {
        bytes,
        sha: sha.into(),
    })
}

fn download(tag: &str, source: Source, mut progress: impl FnMut(Status)) -> Outcome<Package> {
    version(tag).ok_or("版本号无效")?;
    let mut last = Err("连接失败，请检查网络");
    for candidate in source.attempts() {
        match download_from(tag, *candidate, &mut progress) {
            Ok(package) => return Ok(package),
            Err(error) => last = Err(error),
        }
    }
    last
}

pub fn start(host: HWND, tag: Option<String>, source: Source) -> Option<mpsc::Receiver<Event>> {
    let (tx, rx) = mpsc::channel();
    let h = host.0 as usize;
    std::thread::Builder::new()
        .name("release-update".into())
        .spawn(move || {
            let send = |event| {
                if tx.send(event).is_ok() {
                    unsafe {
                        let _ = PostMessageW(Some(HWND(h as _)), READY_MSG, WPARAM(0), LPARAM(0));
                    }
                }
            };
            let result = match tag {
                None => Event::Done(check(source)),
                Some(tag) if version(&tag) > version(VERSION) && version(VERSION).is_some() => {
                    match download(&tag, source, |p| send(Event::Progress(p))) {
                        Ok(package) => Event::Install(package),
                        Err(e) => Event::Done(Status::Failed(e)),
                    }
                }
                _ => Event::Done(Status::Failed("版本号无效")),
            };
            send(result);
        })
        .ok()?;
    Some(rx)
}

pub struct Package {
    bytes: Vec<u8>,
    sha: String,
}
pub struct Installed {
    exe: PathBuf,
    backup: PathBuf,
}

fn move_new(from: &Path, to: &Path) -> bool {
    // MoveFileW never replaces an unrelated file that already exists.
    unsafe {
        MoveFileW(
            &HSTRING::from(from.as_os_str()),
            &HSTRING::from(to.as_os_str()),
        )
        .is_ok()
    }
}
struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

impl Package {
    pub fn install(self) -> Outcome<Installed> {
        self.replace(std::env::current_exe().map_err(|_| "无法定位当前程序")?)
    }
    fn replace(self, exe: PathBuf) -> Outcome<Installed> {
        let pid = std::process::id();
        let temp = exe.with_extension(format!("{pid}.download"));
        let backup = exe.with_extension(format!("{VERSION}.{pid}.bak"));
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|_| "目录不可写或临时文件被占用")?;
        let temp = Temp(temp);
        let result = f.write_all(&self.bytes).and_then(|_| f.sync_all());
        drop(f);
        result.map_err(|_| "写入失败，请检查磁盘空间")?;
        drop(self.bytes);
        validate(
            &fs::read(&temp.0).map_err(|_| "无法读取下载文件")?,
            &self.sha,
        )?;
        if !move_new(&exe, &backup) {
            return Err("无法备份当前程序，请检查权限");
        }
        if !move_new(&temp.0, &exe) {
            return Err(if move_new(&backup, &exe) {
                "替换失败，已恢复原文件"
            } else {
                "恢复失败，请检查同目录的 .bak"
            });
        }
        Ok(Installed { exe, backup })
    }
}

impl Installed {
    fn restore(&self) -> bool {
        let failed = self.backup.with_extension("failed");
        if !move_new(&self.exe, &failed) {
            return false;
        }
        if move_new(&self.backup, &self.exe) {
            let _ = fs::remove_file(failed);
            true
        } else {
            move_new(&failed, &self.exe);
            false
        }
    }

    pub fn restart(self) {
        let mut child = Command::new(&self.exe).arg("--tray").spawn();
        if let Ok(child) = child.as_mut() {
            std::thread::sleep(Duration::from_millis(1200));
            if !matches!(child.try_wait(), Ok(Some(_))) {
                return;
            }
        }
        let msg = if self.restore() {
            let _ = Command::new(&self.exe).arg("--tray").spawn();
            "新版启动失败，已恢复原文件。".to_owned()
        } else {
            format!("新版启动失败，请从备份恢复：\n{}", self.backup.display())
        };
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::MessageBoxW(
                None,
                &HSTRING::from(msg),
                w!("SwiftPane 更新"),
                windows::Win32::UI::WindowsAndMessaging::MB_ICONERROR,
            );
        }
    }
}

#[test]
fn integrity_and_rollback() {
    assert_eq!(
        hash(b"abc").unwrap(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let dir = std::env::temp_dir().join(format!("SwiftPane-update-test-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let exe = dir.join("测试 SwiftPane.exe");
    fs::write(&exe, b"original").unwrap();
    let bytes = fs::read(std::env::current_exe().unwrap()).unwrap();
    let sha = hash(&bytes).unwrap();
    assert!(validate(&bytes, "incorrect").is_err());
    assert!(validate(b"abc", &hash(b"abc").unwrap()).is_err());
    let installed = Package {
        bytes,
        sha: sha.clone(),
    }
    .replace(exe.clone())
    .unwrap();
    assert_eq!(hash(&fs::read(&exe).unwrap()).unwrap(), sha);
    assert!(installed.restore());
    assert_eq!(fs::read(&exe).unwrap(), b"original");
    fs::remove_file(exe).unwrap();
    fs::remove_dir(dir).unwrap();
}
#[test]
#[ignore = "Download and verify public assets without installing them"]
fn live_download() {
    let tag = latest_tag(Source::GhProxy)
        .or_else(|| latest_tag(Source::GitHub))
        .unwrap();
    let version = tag.strip_prefix('v').unwrap();
    for source in [Source::GhProxy, Source::GhProxyNet, Source::GitHub] {
        let pkg = download(version, source, |_| {}).unwrap();
        println!(
            "{} v{version} {} bytes SHA-256 {}",
            source.label(),
            pkg.bytes.len(),
            pkg.sha
        );
    }
}

#[test]
fn running_image_replacement() {
    // Re-enter only from the isolated test copy. Never replace the cargo test binary.
    let exe = std::env::current_exe().unwrap();
    let root = std::env::temp_dir();
    let stage = std::env::var("SWIFTPANE_TEST_STAGE").unwrap_or_default();
    let launch = |path: &Path, phase: &str| {
        let result = Command::new(path)
            .args([
                "--exact",
                "update::running_image_replacement",
                "--nocapture",
            ])
            .env("SWIFTPANE_TEST_STAGE", phase)
            .status()
            .unwrap();
        assert!(result.success());
    };
    if !stage.is_empty() {
        assert!(
            exe.parent()
                .unwrap()
                .parent()
                .unwrap()
                .canonicalize()
                .unwrap()
                == root.canonicalize().unwrap()
        );
        assert!(
            exe.parent()
                .unwrap()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("swiftpane-running-")
        );
        assert_eq!(exe.file_name().unwrap(), "SwiftPane.exe");
        if stage == "first" {
            let mut bytes = fs::read(&exe).unwrap();
            bytes.extend_from_slice(b"test-upgrade");
            let sha = hash(&bytes).unwrap();
            let installed = Package { bytes, sha }.install().unwrap();
            launch(&installed.exe, "second");
            assert!(installed.restore());
        } else {
            assert!(fs::read(&exe).unwrap().ends_with(b"test-upgrade"));
            fs::write(exe.with_extension("ok"), b"started").unwrap();
        }
        return;
    }
    let dir = root.join(format!("swiftpane-running-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let copy = dir.join("SwiftPane.exe");
    fs::copy(&exe, &copy).unwrap();
    launch(&copy, "first");
    assert_eq!(fs::read(copy.with_extension("ok")).unwrap(), b"started");
    assert_eq!(
        fs::metadata(&copy).unwrap().len(),
        fs::metadata(&exe).unwrap().len()
    );
    fs::remove_file(copy.with_extension("ok")).unwrap();
    fs::remove_file(copy).unwrap();
    fs::remove_dir(dir).unwrap();
}

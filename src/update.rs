//! Explicit updates from pinned GitHub release assets. Only the user initiates a download.
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
};
use windows::{Win32::Networking::WinHttp::*, core::w};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const REPO: &str = "https://github.com/Baisbt/SwiftPane";
pub const RELEASES: &str = "https://github.com/Baisbt/SwiftPane/releases/latest";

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

#[test]
fn startup_check_preference_and_badge() {
    let root = std::env::temp_dir().join(format!("swiftpane-pref-{}", std::process::id()));
    let path = root.join("theme.txt");
    assert!(!auto_check(&path));
    for enabled in [true, false] {
        save_auto_check(&path, enabled).unwrap();
        assert_eq!(auto_check(&path), enabled);
    }
    fs::remove_file(root.join("check-updates.txt")).unwrap();
    fs::remove_dir(root).unwrap();
    assert!(Status::New("0.4.0".into()).available());
    for status in [
        Status::Ready,
        Status::Checking,
        Status::Current,
        Status::Failed("offline"),
    ] {
        assert!(!status.available());
    }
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
fn request(path: &str, head: bool) -> Option<(Request, u32)> {
    https_request("github.com", path, head, None)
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

fn location() -> Option<String> {
    let (response, status) = request("/Baisbt/SwiftPane/releases/latest", true)?;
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
fn compare(current: &str, url: &str) -> Option<Status> {
    let tag = url
        .trim()
        .strip_prefix("https://github.com")
        .unwrap_or(url.trim())
        .strip_prefix("/Baisbt/SwiftPane/releases/tag/")?;
    let tag = tag.strip_prefix('v')?;
    Some(match version(tag)?.cmp(&version(current)?) {
        std::cmp::Ordering::Greater => Status::New(tag.to_owned()),
        std::cmp::Ordering::Equal => Status::Current,
        std::cmp::Ordering::Less => Status::Ahead(tag.to_owned()),
    })
}
pub fn check() -> Status {
    match location() {
        Some(url) => {
            compare(VERSION, &url).unwrap_or(Status::Failed("无法识别版本号，请查看发布页"))
        }
        None => Status::Failed("无法连接 GitHub，请稍后重试"),
    }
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
}
#[test]
#[ignore = "Read the public GitHub latest release"]
fn live_release() {
    let result = check();
    println!("installed v{VERSION}, status {result:?}");
    assert!(!matches!(result, Status::Failed(_)));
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

fn fetch(path: &str, limit: usize, mut notify: impl FnMut(u32)) -> Outcome<Vec<u8>> {
    let (r, status) = request(path, false).ok_or("连接失败，请检查网络")?;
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

fn download(tag: &str, mut progress: impl FnMut(Status)) -> Outcome<Package> {
    version(tag).ok_or("版本号无效")?;
    let base = format!("/Baisbt/SwiftPane/releases/download/v{tag}/SwiftPane.exe");
    let sums = fetch(&format!("{base}.sha256"), 4096, |_| {})?;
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
    let bytes = fetch(&base, 64 * 1024 * 1024, |n| {
        progress(Status::Downloading(n))
    })?;
    progress(Status::Verifying);
    validate(&bytes, sha)?;
    Ok(Package {
        bytes,
        sha: sha.into(),
    })
}

pub fn start(host: HWND, tag: Option<String>) -> Option<mpsc::Receiver<Event>> {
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
                None => Event::Done(check()),
                Some(tag) if version(&tag) > version(VERSION) && version(VERSION).is_some() => {
                    match download(&tag, |p| send(Event::Progress(p))) {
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
    let tag = location().unwrap();
    let version = tag.rsplit_once("/v").unwrap().1;
    let pkg = download(version, |_| {}).unwrap();
    println!("v{version} {} bytes SHA-256 {}", pkg.bytes.len(), pkg.sha);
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

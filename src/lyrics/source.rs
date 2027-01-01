use super::engine::{self, LyricDocument, WordFormat};
use super::{Player, Track, krc, netease, soda};
use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
use windows::Win32::{
    Globalization::{MB_ERR_INVALID_CHARS, MultiByteToWideChar},
    UI::Shell::{FOLDERID_Documents, FOLDERID_Music, KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath},
};

pub(super) const MAX_LYRIC_BYTES: u64 = 1024 * 1024;
const MAX_DECODED_BYTES: usize = 4 * 1024 * 1024;
const TRANSLATIONS: [&str; 3] = ["trans", "tlyric", "zh"];

pub(super) fn read_bytes(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let info = path.symlink_metadata().ok()?;
    if !info.is_file() || info.len() > limit {
        return None;
    }
    let mut bytes = Vec::with_capacity(info.len() as usize);
    File::open(path)
        .ok()?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > limit {
        return None;
    }
    Some(bytes)
}

pub(super) fn read_text(path: &Path, limit: u64) -> Option<String> {
    decode(&read_bytes(path, limit)?)
}

fn decode(bytes: &[u8]) -> Option<String> {
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        let unit = if bytes[0] == 0xff {
            u16::from_le_bytes
        } else {
            u16::from_be_bytes
        };
        let units: Vec<_> = bytes[2..]
            .chunks_exact(2)
            .map(|pair| unit([pair[0], pair[1]]))
            .collect();
        return String::from_utf16(&units).ok();
    }
    if bytes.contains(&0) {
        return None;
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Some(text.trim_start_matches('\u{feff}').into());
    }
    let mut units = vec![0; bytes.len()];
    let count =
        unsafe { MultiByteToWideChar(54936, MB_ERR_INVALID_CHARS, bytes, Some(&mut units)) };
    (count > 0).then(|| String::from_utf16_lossy(&units[..count as usize]))
}

fn directories(player: Player) -> Vec<PathBuf> {
    let known = |id| unsafe {
        let raw = SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None).ok()?;
        crate::audio::task_string(raw).map(PathBuf::from)
    };
    let mut roots = Vec::new();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let root = PathBuf::from(local).join(r"SwiftPane\lyrics");
        roots.push(root.clone());
        if let Some(folders) = read_text(&root.join("folders.txt"), 16 * 1024) {
            roots.extend(
                folders
                    .lines()
                    .map(str::trim)
                    .map(PathBuf::from)
                    .filter(|path| path.is_absolute())
                    .take(8),
            );
        }
    }
    if player == Player::Qq {
        if let Some(roaming) = std::env::var_os("APPDATA") {
            let base = PathBuf::from(roaming).join(r"Tencent\QQMusic");
            roots.push(base.join("QQMusicLyricNew"));
            roots.push(base.join("QQMusicLyric"));
        }
        if let Some(documents) = known(&FOLDERID_Documents) {
            roots.push(documents.join(r"Tencent Files\QQMusic\LyricNew"));
        }
    }
    if player == Player::KuGou {
        if let Some(roaming) = std::env::var_os("APPDATA") {
            let base = PathBuf::from(roaming).join("KuGou8");
            roots.push(base.join("Lyric"));
            if let Some(ini) = read_text(&base.join("KuGou.ini"), 2 * 1024 * 1024) {
                roots.extend(lyric_paths(&ini));
            }
        }
    }
    if let Some(music) = known(&FOLDERID_Music) {
        roots.extend(music_folders(player, &music));
    }
    roots.retain(|path| !path.to_string_lossy().starts_with(['\\', '/']));
    roots
}

fn lyric_paths(ini: &str) -> Vec<PathBuf> {
    ini.lines()
        .filter_map(|line| {
            line.trim()
                .split_once('=')
                .filter(|(key, _)| key.trim().eq_ignore_ascii_case("LyricPath"))
                .map(|(_, value)| value.trim())
        })
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .take(4)
        .collect()
}

fn music_folders(player: Player, music: &Path) -> Vec<PathBuf> {
    let folders: &[&str] = match player {
        Player::NetEase => &[r"CloudMusic\Lyric", "CloudMusic"],
        Player::Qq => &[
            r"QQMusicCache\QQMusicLyricNew",
            r"QQMusicCache\QQMusicLyric",
            "QQMusic",
            "QQMusicLyric",
        ],
        Player::KuGou => &[r"KuGou\Lyric", r"KuGou\KRC", "KuGou"],
        Player::KuWo => &[
            r"KwDownload\My Lrcx",
            r"KwDownload\Lyric",
            "KwDownload",
            r"KuwoMusic\Lyric",
        ],
        _ => &[],
    };
    folders
        .iter()
        .copied()
        .chain(["Lyrics", "Lyric", ""])
        .map(|folder| music.join(folder))
        .collect()
}

pub(super) fn key(value: &str) -> String {
    value
        .to_lowercase()
        .chars()
        .filter(|letter| !letter.is_whitespace())
        .map(|letter| match letter {
            '、' | '，' | ',' | '/' | '＆' | ';' => '&',
            '–' | '—' | '－' => '-',
            _ => letter,
        })
        .collect()
}

fn qq_duration_matches(stem: &str, name: &str, duration_ms: f64) -> bool {
    stem.strip_prefix(name)
        .and_then(|suffix| suffix.strip_prefix('-'))
        .and_then(|suffix| suffix.split_once('-')?.0.parse::<u32>().ok())
        .is_some_and(|seconds| {
            duration_ms > 0. && (f64::from(seconds) * 1000. - duration_ms).abs() <= 1000.
        })
}

fn prefixed_name(stem: &str, name: &str, metadata_tail: bool) -> bool {
    let Some(rest) = stem
        .strip_prefix(name)
        .and_then(|rest| rest.strip_prefix('-'))
    else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    if !metadata_tail {
        return false;
    }
    let tail = rest.split('-').next().unwrap_or_default();
    tail.len() >= 8
        && tail
            .chars()
            .all(|letter| letter.is_ascii_hexdigit() || letter.is_ascii_digit())
}

fn load_named(roots: &[PathBuf], track: &Track, duration_ms: f64) -> Option<LyricDocument> {
    let original = key(&track.title);
    let title = match original.rsplit_once('.') {
        Some((title, "mp3" | "flac" | "wav" | "ogg" | "m4a" | "aac" | "opus" | "wma" | "ape")) => {
            title
        }
        _ => &original,
    };
    let artist = key(&track.artist);
    let exact = [format!("{artist}-{title}"), format!("{title}-{artist}")];
    let suffix = format!("-{title}");
    let mut unconfirmed = None;
    let mut ambiguous = false;
    let mut matches = Vec::new();
    for (directory, root) in roots.iter().enumerate() {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.take(8192).flatten() {
            let path = entry.path();
            let Some(extension) = path.extension().and_then(|ext| ext.to_str()) else {
                continue;
            };
            let Some(format) = ["lrc", "yrc", "qrc", "krc", "json"]
                .iter()
                .position(|ext| ext.eq_ignore_ascii_case(extension))
            else {
                continue;
            };
            let Some(stem) = path.file_stem().and_then(|name| name.to_str()) else {
                continue;
            };
            let stem = key(stem);
            if stem
                .rsplit_once('.')
                .is_some_and(|(_, tag)| TRANSLATIONS.contains(&tag))
            {
                continue;
            }
            let qrc = extension.eq_ignore_ascii_case("qrc");
            let stem = if qrc {
                stem.strip_suffix("_qm").unwrap_or(&stem)
            } else {
                &stem
            };
            let priority = if !artist.is_empty()
                && (exact.iter().any(|name| name == stem)
                    || exact.iter().any(|name| prefixed_name(stem, name, true))
                    || (qrc && qq_duration_matches(stem, &exact[0], duration_ms)))
            {
                0
            } else if stem == title
                || stem == original
                || prefixed_name(stem, title, true)
                || prefixed_name(stem, &original, true)
            {
                1
            } else if artist.is_empty() && stem.ends_with(&suffix) {
                let first = unconfirmed.get_or_insert_with(|| stem.to_owned());
                ambiguous |= first != stem;
                2
            } else {
                continue;
            };
            matches.push((priority, directory, format, path));
        }
    }
    matches.sort_unstable();
    for (priority, _, _, path) in matches {
        if priority == 2 && ambiguous {
            return None;
        }
        if let Some(document) = load_file(&path) {
            return Some(document);
        }
    }
    None
}

fn load_file(path: &Path) -> Option<LyricDocument> {
    let bytes = read_bytes(path, MAX_LYRIC_BYTES)?;
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    let mut document = match extension.as_str() {
        "json" => netease::parse(&decode(&bytes)?)?,
        "krc" => {
            let text = if bytes.starts_with(b"krc1") {
                krc::decode(&bytes, MAX_DECODED_BYTES)?
            } else {
                decode(&bytes)?
            };
            let mut document = engine::parse_timed(&text, WordFormat::Krc);
            if let Some(translation) = krc::translation_lrc(&text) {
                engine::add_translation(&mut document, &translation);
            }
            document
        }
        "yrc" => engine::parse_timed(&decode(&bytes)?, WordFormat::Yrc),
        "qrc" => {
            let text = decode(&bytes)?;
            let body = text
                .split_once("LyricContent=\"")
                .and_then(|(_, rest)| rest.split_once('"'))
                .map_or(text.as_str(), |(body, _)| body);
            engine::parse_timed(body, WordFormat::Qrc)
        }
        _ => engine::parse_lrc(&decode(&bytes)?),
    };
    if !document.lines.iter().any(|line| !line.is_empty) {
        return None;
    }
    for suffix in TRANSLATIONS {
        if let Some(translation) = read_text(
            &path.with_extension(format!("{suffix}.lrc")),
            MAX_LYRIC_BYTES,
        ) {
            engine::add_translation(&mut document, &translation);
            break;
        }
    }
    Some(document)
}

type Document = Option<Arc<LyricDocument>>;

struct Job {
    id: Arc<()>,
    player: Player,
    track: Track,
    duration: f64,
    reply: mpsc::Sender<Document>,
}

#[derive(Default)]
struct Queue(Mutex<Option<Job>>);

impl Queue {
    fn replace(&self, job: Job) {
        *self.0.lock().unwrap() = Some(job);
    }

    fn take(&self) -> Option<Job> {
        self.0.lock().unwrap().take()
    }
}

pub(super) struct Loader {
    queue: Arc<Queue>,
    wake: mpsc::SyncSender<()>,
}

pub(super) struct Pending {
    pub reply: mpsc::Receiver<Document>,
    queue: Arc<Queue>,
    id: Arc<()>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        let mut queued = self.queue.0.lock().unwrap();
        if queued
            .as_ref()
            .is_some_and(|job| Arc::ptr_eq(&job.id, &self.id))
        {
            queued.take();
        }
    }
}

impl Loader {
    pub fn new() -> Self {
        use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
        let (wake, receive) = mpsc::sync_channel(1);
        let queue = Arc::new(Queue::default());
        let worker = queue.clone();
        std::thread::spawn(move || {
            if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
                return;
            }
            let mut cache = QqCache::default();
            while receive.recv().is_ok() {
                let Some(job) = worker.take() else { continue };
                let document = load(job.player, &job.track, job.duration)
                    .map(Arc::new)
                    .or_else(|| {
                        if job.player != Player::Qq || job.track.title.is_empty() {
                            return None;
                        }
                        cache.lookup((job.track, job.duration as u64), |track| {
                            super::qq::load(track, job.duration)
                        })
                    });
                let _ = job.reply.send(document);
            }
            unsafe { RoUninitialize() };
        });
        Self { queue, wake }
    }

    pub fn request(&self, player: Player, track: &Track, duration: f64) -> Pending {
        let (reply, receive) = mpsc::channel();
        let id = Arc::new(());
        self.queue.replace(Job {
            player,
            track: track.clone(),
            duration,
            reply,
            id: id.clone(),
        });
        if let Err(mpsc::TrySendError::Disconnected(())) = self.wake.try_send(()) {
            self.queue.take();
        }
        Pending {
            reply: receive,
            queue: self.queue.clone(),
            id,
        }
    }
}

#[derive(Default)]
struct QqCache(VecDeque<((Track, u64), Instant, Document)>);

impl QqCache {
    fn lookup(
        &mut self,
        track: (Track, u64),
        fetch: impl FnOnce(&Track) -> Option<LyricDocument>,
    ) -> Document {
        let now = Instant::now();
        self.0.retain(|(_, expiry, _)| *expiry > now);
        if let Some((_, _, result)) = self.0.iter().find(|(key, _, _)| key == &track) {
            return result.clone();
        }
        let result = fetch(&track.0).map(Arc::new);
        let ttl = if result.is_some() { 900 } else { 20 };
        if self.0.len() >= 4 {
            self.0.pop_front();
        }
        self.0.push_back((
            track,
            Instant::now() + Duration::from_secs(ttl),
            result.clone(),
        ));
        result
    }
}

pub(super) fn load(player: Player, track: &Track, duration_ms: f64) -> Option<LyricDocument> {
    if track.title.trim().is_empty() {
        return None;
    }
    if player == Player::NetEase
        && let Some(document) = netease::load(track, duration_ms)
    {
        return Some(document);
    }
    let lookup = soda::local(&track.title, &track.artist, player == Player::Soda);
    if let Some(document) = lookup.document {
        return Some(document);
    }
    if let Some(document) = load_named(&directories(player), track, duration_ms) {
        return Some(document);
    }
    if player == Player::Soda {
        lookup
            .track_id
            .and_then(|track_id| soda::online(track_id, &track.title, &track.artist))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queued_track_is_replaced_before_loading() {
        let (wake, _receive) = mpsc::sync_channel(1);
        let loader = Loader {
            queue: Arc::default(),
            wake,
        };
        let old = loader.request(Player::Qq, &Track::default(), 100.);
        let latest = loader.request(Player::Qq, &Track::default(), 200.);
        assert!(matches!(
            old.reply.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
        drop(old);
        assert_eq!(loader.queue.take().unwrap().duration, 200.);
        assert!(loader.queue.take().is_none());
        assert!(latest.reply.recv().is_err());
        drop(loader.request(Player::Qq, &Track::default(), 300.));
        assert!(loader.queue.take().is_none());
    }

    #[test]
    fn cache_shares_documents_and_expires_misses() {
        let mut cache = QqCache::default();
        let track = (Track::default(), 71000);
        assert!(cache.lookup(track.clone(), |_| None).is_none());
        assert!(cache.lookup(track.clone(), |_| panic!()).is_none());
        cache.0[0].1 = Instant::now();
        let first = cache
            .lookup(track.clone(), |_| Some(LyricDocument::default()))
            .unwrap();
        let second = cache.lookup(track, |_| panic!()).unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        assert!(cache.lookup((Track::default(), 131000), |_| None).is_none());
    }

    #[test]
    fn reads_export_encodings_and_rejects_binary() {
        assert_eq!(decode(b"\xef\xbb\xbfSky").as_deref(), Some("Sky"));
        assert_eq!(decode(b"\xc4\xe3\xba\xc3").as_deref(), Some("你好"));
        for (mut bytes, encode) in [
            (vec![0xff, 0xfe], u16::to_le_bytes as fn(u16) -> [u8; 2]),
            (vec![0xfe, 0xff], u16::to_be_bytes),
        ] {
            bytes.extend("你好".encode_utf16().flat_map(encode));
            assert_eq!(decode(&bytes).as_deref(), Some("你好"));
        }
        assert!(decode(b"\0qrc\0").is_none());
    }

    #[test]
    fn each_desktop_player_only_looks_in_its_own_and_shared_directories() {
        let root = std::env::temp_dir().join(format!("swiftpane-players-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let fixtures = [
            ("CloudMusic.exe", "CloudMusic"),
            ("QQMusic.exe", "QQMusic"),
            ("KuGou.exe", "KuGou"),
            ("KwMusic.exe", "KwDownload"),
            ("Spotify.exe", "Lyrics"),
        ];
        let track = Track {
            title: "Sky.FLAC".into(),
            artist: "歌手".into(),
            netease_id: None,
        };
        for (_, folder) in fixtures {
            fs::create_dir(root.join(folder)).unwrap();
            fs::write(
                root.join(folder).join("歌手 - Sky.lrc"),
                format!("[00:03.00]{folder}\n[00:03.00]译文\n[00:08.00]Next"),
            )
            .unwrap();
        }
        for (app, folder) in fixtures {
            let player = Player::identify(app, None).unwrap();
            let doc = load_named(&music_folders(player, &root), &track, 0.).unwrap();
            let active = engine::evaluate(&doc, 4500., &engine::MotionConfig::default());
            assert_eq!(active[0].line.primary_text, folder);
            assert_eq!(active[0].line.secondary_text, "译文");
        }
        let unknown = Track {
            artist: String::new(),
            ..track
        };
        let shared = music_folders(Player::Other, &root);
        assert!(load_named(&shared, &unknown, 0.).is_some());
        let other = root.join(r"Lyrics\另一个歌手 - Sky.lrc");
        fs::write(&other, "[00:03]Other version").unwrap();
        assert!(load_named(&shared, &unknown, 0.).is_none());
        fs::remove_file(other).unwrap();
        for (_, folder) in fixtures {
            fs::remove_file(root.join(folder).join("歌手 - Sky.lrc")).unwrap();
            fs::remove_dir(root.join(folder)).unwrap();
        }
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn artist_matches_win_and_broken_files_fall_back_safely() {
        let root = std::env::temp_dir().join(format!("swiftpane-sources-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let plain = root.join("Moon.lrc");
        let qq = root.join("甲 & 乙 - Moon - 185 - 星_qm.qrc");
        let trans = qq.with_extension("trans.lrc");
        let krc = root.join("Moon - 甲&乙.KRC");
        fs::write(&plain, "[00:02]Title only").unwrap();
        fs::write(
            &qq,
            r#"<Lyric_1 LyricContent="[2000,1300]Blue (2000,500)moon(2500,800)"/>"#,
        )
        .unwrap();
        fs::write(&trans, "[00:02.05]蓝月亮").unwrap();
        let track = Track {
            title: "moon".into(),
            artist: "甲/乙".into(),
            netease_id: None,
        };
        let load = |duration| load_named(std::slice::from_ref(&root), &track, duration).unwrap();
        let doc = load(185200.);
        assert_eq!(doc.lines[0].primary_text, "Blue moon");
        assert_eq!(doc.lines[0].words[1].start_ms, 2500.);
        assert_eq!(doc.lines[0].secondary_text, "蓝月亮");
        assert_eq!(load(165000.).lines[0].primary_text, "Title only");
        fs::write(&qq, [0, 0, 0, 1]).unwrap();
        fs::write(&krc, "[2000,1300]<0,500,0>Blue <500,800,0>moon").unwrap();
        assert_eq!(load(185200.).lines[0].words[1].start_ms, 2500.);
        assert!(read_text(&krc, 8).is_none());
        for path in [plain, qq, trans, krc] {
            fs::remove_file(path).unwrap();
        }
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn reads_kugou_ini_lyric_path_and_hashed_file_stem() {
        let paths = lyric_paths(
            "[LyricConfigSection]\r\nLyricPath=D:\\KuGou\\Lyric\\\r\nLyricPath=relative\r\n",
        );
        assert_eq!(paths, vec![PathBuf::from(r"D:\KuGou\Lyric\")]);
        let root = std::env::temp_dir().join(format!("swiftpane-kugou-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let file = root.join("甲、乙 - Moon-0123456789abcdef0123456789abcdef-123456-00000000.krc");
        fs::write(&file, "[2000,1300]<0,500,0>Blue <500,800,0>moon").unwrap();
        let track = Track {
            title: "Moon".into(),
            artist: "甲、乙".into(),
            netease_id: None,
        };
        let document = load_named(std::slice::from_ref(&root), &track, 0.).unwrap();
        assert_eq!(document.lines[0].primary_text, "Blue moon");
        assert_eq!(document.lines[0].words[1].start_ms, 2500.);
        fs::remove_file(file).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    #[ignore = "Read a real encrypted KRC from the local KuGou cache"]
    fn manual_real_kugou_lyrics() {
        let track = Track {
            title: std::env::var("LYRIC_TITLE").unwrap_or_else(|_| "Tame".into()),
            artist: std::env::var("LYRIC_ARTIST").unwrap_or_else(|_| "midi sing、CARO苏艾".into()),
            netease_id: None,
        };
        let document = load_named(&directories(Player::KuGou), &track, 0.).unwrap();
        println!(
            "lines={} translated={} first={:?}",
            document.lines.len(),
            document
                .lines
                .iter()
                .filter(|line| !line.secondary_text.is_empty())
                .count(),
            document.lines[0].primary_text
        );
        assert!(document.lines.iter().any(|line| !line.words.is_empty()));
        assert!(
            document
                .lines
                .iter()
                .any(|line| !line.secondary_text.is_empty())
        );
    }
}

use super::Track;
use super::engine::{self, LyricDocument, WordFormat};
use super::source::{MAX_LYRIC_BYTES, key, read_text};
use super::{layout::Bounds, overlay::Surface};
use std::path::{Path, PathBuf};
use windows::Win32::Security::Cryptography::{BCRYPT_MD5_ALG_HANDLE, BCryptHash};
use windows::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::{GdiFlush, HDC},
    UI::WindowsAndMessaging::{
        GetClientRect, GetWindowThreadProcessId, IsHungAppWindow, IsIconic, IsWindowVisible,
    },
};
use windows::{Data::Json::JsonObject, core::HSTRING};

#[link(name = "user32")]
unsafe extern "system" {
    fn PrintWindow(hwnd: HWND, dc: HDC, flags: u32) -> i32;
}

pub(super) struct Bar {
    hwnd: HWND,
    pid: u32,
    bounds: Bounds,
    surface: Surface,
}

fn capture_size_allowed(width: i32, height: i32) -> bool {
    width >= 640 && height >= 320 && i64::from(width) * i64::from(height) <= 4_500_000
}

impl Bar {
    pub fn new(hwnd: HWND) -> Option<Self> {
        let mut rect = RECT::default();
        let mut pid = 0;
        unsafe {
            if IsIconic(hwnd).as_bool() || IsHungAppWindow(hwnd).as_bool() {
                return None;
            }
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            GetClientRect(hwnd, &mut rect).ok()?;
        }
        let bounds = Bounds {
            left: 0,
            top: 0,
            width: rect.right,
            height: rect.bottom,
        };
        if pid == 0 || !capture_size_allowed(bounds.width, bounds.height) {
            return None;
        }
        Some(Self {
            hwnd,
            pid,
            bounds,
            surface: Surface::new(bounds)?,
        })
    }

    pub fn position(&mut self) -> Option<(f64, f64)> {
        let mut rect = RECT::default();
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(self.hwnd, Some(&mut pid));
            GetClientRect(self.hwnd, &mut rect).ok()?;
            if pid != self.pid
                || !IsWindowVisible(self.hwnd).as_bool()
                || IsIconic(self.hwnd).as_bool()
                || IsHungAppWindow(self.hwnd).as_bool()
                || rect.right != self.bounds.width
                || rect.bottom != self.bounds.height
                || PrintWindow(self.hwnd, self.surface.dc, 3) == 0
            {
                return None;
            }
            GdiFlush().ok().ok()?;
        }
        let width = self.bounds.width as usize;
        let edge = playback_edge(self.surface.pixels(), width)?;
        Some((edge as f64, width as f64))
    }
}

fn playback_edge(pixels: &[u32], width: usize) -> Option<usize> {
    let difference = |left: u32, right: u32| {
        let delta = |shift: u32| ((left >> shift) & 255).abs_diff((right >> shift) & 255);
        delta(0).max(delta(8)).max(delta(16))
    };
    let mut previous = None;
    for row in pixels.rchunks_exact(width).skip(54).take(151) {
        let edge = (5..width - 2).find(|&column| {
            let before = row[column - 2];
            let after = row[column + 1];
            difference(before, after) >= 36
                && difference(row[column - 1], row[column]) >= 18
                && difference(after, row[width - 2]) < 20
                && [9, 6, 4].into_iter().any(|offset| {
                    let sample = column.saturating_sub(offset);
                    difference(row[sample], after) >= 25 && difference(row[sample], before) < 40
                })
                && difference(row[column / 2], after) >= 12
                && difference(row[column / 4], after) >= 8
                && difference(row[column.saturating_sub(18)], before) < 96
        });
        if let (Some(last), Some(current)) = (previous, edge)
            && current.abs_diff(last) <= 1
        {
            return Some(current);
        }
        previous = edge;
    }
    None
}

pub(super) fn genre_id(genre: &str) -> Option<u64> {
    let (prefix, value) = genre.trim().split_once('-')?;
    if !prefix.eq_ignore_ascii_case("NCM") {
        return None;
    }
    value.parse().ok().filter(|id| *id > 0)
}

fn webdata() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"NetEase\CloudMusic\webdata"))
}

fn string(object: &JsonObject, name: &str) -> Option<String> {
    object
        .GetNamedString(&HSTRING::from(name))
        .ok()
        .map(|value| value.to_string_lossy())
}

fn number(object: &JsonObject, name: &str) -> Option<u64> {
    object
        .GetNamedNumber(&HSTRING::from(name))
        .ok()
        .filter(|value| *value > 0. && value.fract() == 0. && *value < (1_u64 << 53) as f64)
        .map(|value| value as u64)
        .or_else(|| string(object, name)?.parse().ok().filter(|id| *id > 0))
}

fn lyrics(object: &JsonObject, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|name| {
        string(object, name)
            .or_else(|| {
                let field = object.GetNamedObject(&HSTRING::from(*name)).ok()?;
                string(&field, "lyric")
            })
            .filter(|value| !value.trim().is_empty())
    })
}

pub(super) fn parse(text: &str) -> Option<LyricDocument> {
    let object = JsonObject::Parse(&HSTRING::from(text)).ok()?;
    let mut document = lyrics(&object, &["yrc"])
        .map(|words| engine::parse_timed(&words, WordFormat::Yrc))
        .unwrap_or_default();
    let translated = if document.lines.is_empty() {
        document = engine::parse_lrc(&lyrics(&object, &["lyric", "lrc"])?);
        lyrics(&object, &["translateLyric", "tlyric"])
    } else {
        lyrics(&object, &["ytlrc", "translateLyric", "tlyric"])
    };
    if let Some(translation) = translated {
        engine::add_translation(&mut document, &translation);
    }
    document
        .lines
        .iter()
        .any(|line| !line.is_empty)
        .then_some(document)
}

fn artists(song: &JsonObject) -> Vec<String> {
    let Ok(artists) = song
        .GetNamedArray(&"artists".into())
        .or_else(|_| song.GetNamedArray(&"ar".into()))
    else {
        return Vec::new();
    };
    (0..artists.Size().unwrap_or(0).min(32))
        .filter_map(|index| string(&artists.GetObjectAt(index).ok()?, "name"))
        .collect()
}

fn find_song(queue: &str, track: &Track, duration_ms: f64) -> Option<(u64, f64)> {
    let playlist = JsonObject::Parse(&HSTRING::from(queue)).ok()?;
    let list = playlist.GetNamedArray(&"list".into()).ok()?;
    let title = key(&track.title);
    let artist = key(&track.artist);
    let mut matched = None;
    for index in 0..list.Size().ok()? {
        let Ok(entry) = list.GetObjectAt(index) else {
            continue;
        };
        let song = entry.GetNamedObject(&"track".into()).unwrap_or(entry);
        if !string(&song, "name").is_some_and(|name| key(&name) == title) {
            continue;
        }
        let Some(id) = number(&song, "id") else {
            continue;
        };
        if track.netease_id.is_some_and(|expected| expected != id) {
            continue;
        }
        let names = artists(&song);
        if !artist.is_empty()
            && key(&names.join("/")) != artist
            && !names.first().is_some_and(|first| key(first) == artist)
        {
            continue;
        }
        let duration = number(&song, "duration")
            .or_else(|| number(&song, "dt"))
            .unwrap_or(0) as f64;
        if duration_ms > 0. && duration > 0. && (duration_ms - duration).abs() > 2000. {
            continue;
        }
        if matched.is_some_and(|(other, _)| other != id) {
            return None;
        }
        matched = Some((id, duration));
    }
    matched
}

fn queued_song(root: &Path, track: &Track, duration_ms: f64) -> Option<(u64, f64)> {
    let queue = read_text(&root.join(r"file\playingList"), 4 * 1024 * 1024)?;
    find_song(&queue, track, duration_ms)
}

pub(super) fn duration(track: &Track) -> Option<f64> {
    let (_, duration) = queued_song(&webdata()?, track, 0.)?;
    (duration > 0.).then_some(duration)
}

pub(super) fn load(track: &Track, duration_ms: f64) -> Option<LyricDocument> {
    load_from(&webdata()?, track, duration_ms)
}

fn temp_name(id: u64) -> Option<String> {
    let mut digest = [0u8; 16];
    unsafe {
        BCryptHash(
            BCRYPT_MD5_ALG_HANDLE,
            None,
            id.to_string().as_bytes(),
            &mut digest,
        )
    }
    .ok()
    .ok()?;
    Some(format!("{:032x}", u128::from_be_bytes(digest)))
}

fn load_from(root: &Path, track: &Track, duration_ms: f64) -> Option<LyricDocument> {
    let cache = root.join("lyric");
    let temp = root.parent()?.join("Temp");
    if !cache.is_dir() && !temp.is_dir() {
        return None;
    }
    let id = track
        .netease_id
        .or_else(|| queued_song(root, track, duration_ms).map(|song| song.0))?;
    if let Some(name) = temp_name(id)
        && let Some(text) = read_text(&temp.join(name), MAX_LYRIC_BYTES)
        && let Some(document) = parse(&text)
    {
        return Some(document);
    }
    for name in [id.to_string(), format!("{id}.json"), format!("{id}.lrc")] {
        let Some(text) = read_text(&cache.join(name), MAX_LYRIC_BYTES) else {
            continue;
        };
        if let Some(document) = parse(&text) {
            return Some(document);
        }
        let document = engine::parse_lrc(&text);
        if document.lines.iter().any(|line| !line.is_empty) {
            return Some(document);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUEUE: &str = r#"{"list":[
        {"track":{"id":"123","name":"星光","duration":186700,"artists":[{"name":"甲"},{"name":"乙"}]}},
        {"track":{"id":124,"name":"星光","dt":215000,"ar":[{"name":"甲"},{"name":"乙"}]}},
        {"track":{"id":125,"name":"星光","duration":186700,"artists":[{"name":"丙"}]}}
    ]}"#;

    #[test]
    fn progress_tracks_the_fill_not_the_cue_marker() {
        let width = 1000;
        let mut pixels = vec![0x181818; width * 120];
        for edge in [5, 72, 500, 530, 895, 997] {
            for row in pixels.chunks_exact_mut(width).skip(37).take(3) {
                row.fill(0x181818);
                for (index, pixel) in row[..edge].iter_mut().enumerate() {
                    *pixel = 0x010101 * (40 + 52 * index / edge) as u32;
                }
                row[520..523].fill(0xffffff);
            }
            assert_eq!(playback_edge(&pixels, width), Some(edge));
        }
        pixels.fill(0x181818);
        assert_eq!(playback_edge(&pixels, width), None);
    }

    #[test]
    fn screenshot_capture_rejects_oversized_windows() {
        assert!(capture_size_allowed(640, 320));
        assert!(capture_size_allowed(2560, 1600));
        assert!(!capture_size_allowed(3840, 2160));
        assert!(!capture_size_allowed(639, 720));
        assert!(!capture_size_allowed(1280, 319));
    }

    #[test]
    fn desktop_temp_key_and_primary_artist() {
        assert_eq!(
            temp_name(2032884377).unwrap(),
            "5c9a56857859301333a0d8eebcf0f1f8"
        );
        let track = Track {
            title: "星光".into(),
            artist: "甲".into(),
            netease_id: None,
        };
        assert_eq!(find_song(QUEUE, &track, 187000.), Some((123, 186700.)));
        assert_eq!(find_song(QUEUE, &track, 0.), None);
    }

    #[test]
    fn queue_match_requires_compatible_artist_duration_and_unique_id() {
        let track = Track {
            title: "星光".into(),
            artist: "甲 / 乙".into(),
            netease_id: None,
        };
        assert_eq!(find_song(QUEUE, &track, 187000.), Some((123, 186700.)));
        assert_eq!(find_song(QUEUE, &track, 215000.), Some((124, 215000.)));
        assert_eq!(find_song(QUEUE, &track, 0.), None);
        assert_eq!(find_song(QUEUE, &track, 250000.), None);
        assert_eq!(genre_id("NCM-123"), Some(123));
        assert_eq!(genre_id("NCM-0"), None);
        assert_eq!(genre_id(r"NCM-..\123"), None);
    }

    #[test]
    fn cache_by_id_uses_word_timing_and_translation() {
        let root = std::env::temp_dir().join(format!("swiftpane-netease-{}", std::process::id()));
        let file = root.join("file");
        let cache = root.join("lyric");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&file).unwrap();
        std::fs::create_dir(&cache).unwrap();
        std::fs::write(file.join("playingList"), QUEUE).unwrap();
        std::fs::write(cache.join("123"), r#"{"lyric":"[00:01.00]Sky\n[00:03.00]Sea","translateLyric":"[00:01.06]天\n[00:03.00]海"}"#).unwrap();
        std::fs::write(cache.join("124"), r#"{"yrc":{"lyric":"[1000,1800](1000,800,0)North (1800,1000,0)star"},"ytlrc":{"lyric":"[00:01.00]北极星"},"lrc":{"lyric":"[00:01.00]fallback"}}"#).unwrap();

        let mut track = Track {
            title: "星光".into(),
            artist: "甲、乙".into(),
            netease_id: None,
        };
        let first = load_from(&root, &track, 186700.).unwrap();
        assert_eq!(first.lines.len(), 2);
        assert_eq!(first.lines[0].primary_text, "Sky");
        assert_eq!(first.lines[0].secondary_text, "天");
        std::fs::remove_file(file.join("playingList")).unwrap();
        track.netease_id = Some(124);
        let second = load_from(&root, &track, 215000.).unwrap();
        assert_eq!(second.lines[0].primary_text, "North star");
        assert_eq!(second.lines[0].secondary_text, "北极星");
        assert_eq!(second.lines[0].words[1].start_ms, 1800.);
        std::fs::remove_file(cache.join("123")).unwrap();
        std::fs::remove_file(cache.join("124")).unwrap();
        std::fs::remove_dir(cache).unwrap();
        std::fs::remove_dir(file).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn corrupt_or_empty_lyrics_do_not_block_other_sources() {
        assert!(parse("{").is_none());
        assert!(parse(r#"{"lyric":"[00:01.00]"}"#).is_none());
        let doc = parse(r#"{"yrc":{"lyric":"bad data"},"lrc":{"lyric":"[00:01]星"},"tlyric":{"lyric":"[00:01]Star"}}"#).unwrap();
        assert_eq!(doc.lines[0].primary_text, "星");
        assert_eq!(doc.lines[0].secondary_text, "Star");
    }
}

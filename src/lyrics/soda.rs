//! Local KRC cache shared across players, with Soda Music as the original source.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;

use super::engine::{self, LyricDocument};
use windows::{Data::Json::JsonObject, core::HSTRING};

const LINK_RADIUS: usize = 24 * 1024;

struct SodaEntry {
    lyrics: Option<(String, Option<String>)>,
    track_id: Option<u64>,
}

pub(super) struct Lookup {
    pub document: Option<LyricDocument>,
    pub track_id: Option<u64>,
}

#[cfg(test)]
pub fn load(title: &str, artist: &str, soda_app: bool) -> Option<LyricDocument> {
    let found = local(title, artist, soda_app);
    found.document.or_else(|| {
        found
            .track_id
            .and_then(|track_id| online(track_id, title, artist))
    })
}

pub(super) fn local(title: &str, artist: &str, soda_app: bool) -> Lookup {
    let title = title.trim();
    let artist = artist.trim();
    if title.is_empty() {
        return Lookup {
            document: None,
            track_id: None,
        };
    }
    if let Some(doc) = load_own_cache(title, artist) {
        return Lookup {
            document: Some(doc),
            track_id: None,
        };
    }
    let mut track_id = None;
    if soda_app {
        if let Some(entry) = scan_soda_entries(title, artist) {
            track_id = entry.track_id;
            if let Some((krc, trans)) = entry.lyrics
                && let Some(doc) = parse_document(&krc, trans.as_deref())
            {
                save_own_cache(title, artist, &krc, trans.as_deref());
                return Lookup {
                    document: Some(doc),
                    track_id,
                };
            }
        }
    }
    Lookup {
        document: None,
        track_id,
    }
}

fn parse_document(content: &str, translation: Option<&str>) -> Option<LyricDocument> {
    let mut document = engine::parse_krc(content, translation);
    if document.lines.is_empty() {
        document = engine::parse_lrc(content);
        if let Some(translation) = translation {
            engine::add_translation(&mut document, translation);
        }
    }
    (!document.lines.is_empty()).then_some(document)
}

fn normalize(value: &str) -> String {
    value
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

fn matches_track(track: &JsonObject, title: &str, artist: &str) -> bool {
    let Ok(name) = track.GetNamedString(&"name".into()) else {
        return false;
    };
    if normalize(&name.to_string()) != normalize(title) {
        return false;
    }
    let Ok(artists) = track.GetNamedArray(&"artists".into()) else {
        return false;
    };
    let expected = normalize(artist);
    if expected.is_empty() {
        return true;
    }
    (0..artists.Size().unwrap_or(0).min(8)).any(|index| {
        artists
            .GetObjectAt(index)
            .ok()
            .and_then(|item| item.GetNamedString(&"name".into()).ok())
            .is_some_and(|name| {
                let actual = normalize(&name.to_string());
                expected
                    .split(|ch: char| matches!(ch, ',' | '，' | '/' | '&' | '＆' | '、' | ';'))
                    .filter(|part| !part.is_empty())
                    .any(|part| part == actual)
            })
    })
}

fn translation(lyric: &JsonObject) -> Option<String> {
    let values = lyric.GetNamedObject(&"translations".into()).ok()?;
    if let Ok(text) = values.GetNamedString(&"cn".into()) {
        let text = text.to_string();
        if !text.trim().is_empty() {
            return Some(text);
        }
    }
    values.First().ok()?.into_iter().find_map(|pair| {
        let text = pair.Value().ok()?.GetString().ok()?.to_string();
        (!text.trim().is_empty()).then_some(text)
    })
}

fn parse_response(body: &str, title: &str, artist: &str) -> Option<(String, Option<String>)> {
    let root = JsonObject::Parse(&HSTRING::from(body)).ok()?;
    let track = root.GetNamedObject(&"track".into()).ok()?;
    if !matches_track(&track, title, artist) {
        return None;
    }
    let lyric = root.GetNamedObject(&"lyric".into()).ok()?;
    let content = lyric.GetNamedString(&"content".into()).ok()?.to_string();
    if content.trim().is_empty() {
        return None;
    }
    Some((content, translation(&lyric)))
}

fn fetch_online(track_id: u64, title: &str, artist: &str) -> Option<(String, Option<String>)> {
    let path = format!(
        "/luna/h5/track_v2?aid=386088&device_platform=web&channel=pc_web&track_id={track_id}&media_type=track"
    );
    let body = crate::update::get_json("api.qishui.com", &path, "https://www.douyin.com/")?;
    parse_response(&body, title, artist)
}

pub(super) fn online(track_id: u64, title: &str, artist: &str) -> Option<LyricDocument> {
    let title = title.trim();
    let artist = artist.trim();
    let (krc, trans) = fetch_online(track_id, title, artist)?;
    let doc = parse_document(&krc, trans.as_deref())?;
    save_own_cache(title, artist, &krc, trans.as_deref());
    Some(doc)
}

fn local_root() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("SwiftPane")
            .join("lyrics"),
    )
}

fn cache_key(title: &str, artist: &str) -> String {
    let norm = format!(
        "{}\u{1}{}",
        title.trim().to_lowercase(),
        artist.trim().to_lowercase()
    );
    format!("{:08x}", engine::fnv1a32(norm.as_bytes()))
}

fn load_own_cache(title: &str, artist: &str) -> Option<LyricDocument> {
    let dir = local_root()?.join("cache");
    let key = cache_key(title, artist);
    let krc = fs::read_to_string(dir.join(format!("{key}.krc"))).ok()?;
    let trans = fs::read_to_string(dir.join(format!("{key}.trans"))).ok();
    let doc = engine::parse_krc(&krc, trans.as_deref());
    if doc.lines.is_empty() {
        return None;
    }
    Some(doc)
}

fn save_own_cache(title: &str, artist: &str, krc: &str, trans: Option<&str>) {
    let Some(dir) = local_root().map(|r| r.join("cache")) else {
        return;
    };
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let key = cache_key(title, artist);
    let _ = fs::write(dir.join(format!("{key}.krc")), krc);
    if let Some(t) = trans {
        let _ = fs::write(dir.join(format!("{key}.trans")), t);
    }
}

fn find_sub(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    let first = needle[0];
    let mut i = 0;
    while i + needle.len() <= hay.len() {
        match hay[i..hay.len() - needle.len() + 1]
            .iter()
            .position(|&b| b == first)
        {
            Some(rel) => {
                let at = i + rel;
                if &hay[at..at + needle.len()] == needle {
                    return Some(at);
                }
                i = at + 1;
            }
            None => return None,
        }
    }
    None
}

fn read_window(file: &mut File, total: u64, offset: u64, len: usize) -> Option<Vec<u8>> {
    let start = offset.min(total);
    let want = (len as u64).min(total - start) as usize;
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = vec![0u8; want];
    file.read_exact(&mut buf).ok()?;
    Some(buf)
}

fn scan_soda_entries(title: &str, artist: &str) -> Option<SodaEntry> {
    let appdata = std::env::var_os("APPDATA")?;
    let path = PathBuf::from(appdata)
        .join("SodaMusic")
        .join("LunaCacheV2")
        .join("entries.db");
    let mut file = File::open(&path).ok()?;
    let total = file.metadata().ok()?.len();
    let needle = title.as_bytes();
    if needle.len() < 2 || total == 0 {
        return None;
    }
    let artist_tokens: Vec<Vec<u8>> = artist
        .split([',', '/', '&', ';', '、'])
        .map(|s| s.trim().as_bytes().to_vec())
        .filter(|t| t.len() >= 2)
        .collect();

    const CHUNK: usize = 4 << 20;
    const OVERLAP: usize = 128 << 10;
    let mut buf = vec![0u8; CHUNK + OVERLAP];
    let mut base: u64 = 0;
    while base < total {
        let want = ((total - base) as usize).min(buf.len());
        file.seek(SeekFrom::Start(base)).ok()?;
        let mut filled = 0;
        while filled < want {
            match file.read(&mut buf[filled..want]) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(_) => return None,
            }
        }
        if filled < needle.len() {
            break;
        }
        let hay = &buf[..filled];
        let mut start = 0usize;
        while start + needle.len() <= hay.len() {
            let Some(rel) = find_sub(&hay[start..], needle) else {
                break;
            };
            let at = start + rel;
            let abs = base + at as u64;
            if let Some(found) = extract_near(&mut file, total, abs, needle.len(), &artist_tokens) {
                return Some(found);
            }
            start = at + 1;
        }
        if base + filled as u64 >= total {
            break;
        }
        base += CHUNK as u64;
    }
    None
}

fn extract_near(
    file: &mut File,
    total: u64,
    title_offset: u64,
    title_len: usize,
    artist_tokens: &[Vec<u8>],
) -> Option<SodaEntry> {
    let win_start = title_offset.saturating_sub(160 * 1024);
    let win_end = (title_offset + title_len as u64 + 200 * 1024).min(total);
    let win_len = (win_end - win_start) as usize;
    if win_len < 64 {
        return None;
    }
    let win = read_window(file, total, win_start, win_len)?;
    if !artist_tokens.is_empty() && !artist_tokens.iter().any(|t| find_sub(&win, t).is_some()) {
        return None;
    }
    if find_sub(&win, b"hide_request_lyrics").is_none()
        && find_sub(&win, b"lyric_contributor").is_none()
    {
        return None;
    }

    let title_rel = (title_offset - win_start) as usize;
    let track_id = track_id_near(&win, title_rel, artist_tokens);
    let mut best: Option<(usize, String, Option<String>)> = None;
    // A cache record owns its title, artist and KRC block within a few KB; neighbouring
    // records sit ~50KB apart, so only link a KRC to metadata inside the same record.
    let mut i = 0usize;
    while i + 12 < win.len() {
        if win[i] != b'[' {
            i += 1;
            continue;
        }
        if let Some((krc_len, data_start)) = krc_header(&win, i) {
            if data_start + krc_len <= win.len() {
                if let Ok(krc) = std::str::from_utf8(&win[data_start..data_start + krc_len]) {
                    if krc.contains('<') && krc.contains('>') && krc.contains(']') {
                        let block_end = data_start + krc_len;
                        let dist = if title_rel < data_start {
                            data_start - title_rel
                        } else if title_rel > block_end {
                            title_rel - block_end
                        } else {
                            0
                        };
                        if dist <= LINK_RADIUS {
                            let lo = data_start.saturating_sub(LINK_RADIUS);
                            let hi = (block_end + LINK_RADIUS).min(win.len());
                            let artist_ok = artist_tokens.is_empty()
                                || artist_tokens
                                    .iter()
                                    .any(|t| find_sub(&win[lo..hi], t).is_some());
                            if artist_ok && best.as_ref().map_or(true, |(d, _, _)| dist < *d) {
                                let translation = extract_translation(&win, block_end);
                                best = Some((dist, krc.to_string(), translation));
                            }
                        }
                    }
                }
            }
        }
        i += 1;
    }
    let lyrics = best.map(|(_, krc, trans)| (krc, trans));
    (lyrics.is_some() || track_id.is_some()).then_some(SodaEntry { lyrics, track_id })
}

fn track_id_near(window: &[u8], title_at: usize, artist_tokens: &[Vec<u8>]) -> Option<u64> {
    let needle = b"track-";
    let mut best: Option<(usize, u64)> = None;
    let mut cursor = 0usize;
    while let Some(relative) = find_sub(&window[cursor..], needle) {
        let at = cursor + relative;
        let mut end = at + needle.len();
        while end < window.len() && window[end].is_ascii_digit() {
            end += 1;
        }
        let digits = &window[at + needle.len()..end];
        cursor = end.max(at + needle.len());
        if !(10..=20).contains(&digits.len()) {
            continue;
        }
        let Ok(text) = std::str::from_utf8(digits) else {
            continue;
        };
        let Ok(id) = text.parse::<u64>() else {
            continue;
        };
        let start = at.saturating_sub(LINK_RADIUS);
        let finish = (end + LINK_RADIUS).min(window.len());
        if !(start..finish).contains(&title_at) {
            continue;
        }
        let local = &window[start..finish];
        if !artist_tokens.is_empty()
            && !artist_tokens
                .iter()
                .any(|token| find_sub(local, token).is_some())
        {
            continue;
        }
        if find_sub(local, b"hide_request_lyrics").is_none()
            && find_sub(local, b"lyric_contributor").is_none()
        {
            continue;
        }
        let distance = at.abs_diff(title_at);
        if best.is_none_or(|(previous, _)| distance < previous) {
            best = Some((distance, id));
        }
    }
    best.map(|(_, id)| id)
}

/// Checks for a KRC line header `[start,dur]<off,dur,...>` and the msgpack string prefix before it.
/// Returns (string length, data start offset) where the UTF-8 KRC content begins.
fn krc_header(win: &[u8], bracket: usize) -> Option<(usize, usize)> {
    let mut i = bracket + 1;
    let d0 = i;
    while i < win.len() && win[i].is_ascii_digit() {
        i += 1;
    }
    if i == d0 || i >= win.len() || win[i] != b',' {
        return None;
    }
    i += 1;
    let d1 = i;
    while i < win.len() && win[i].is_ascii_digit() {
        i += 1;
    }
    if i == d1 || i + 2 >= win.len() || win[i] != b']' || win[i + 1] != b'<' {
        return None;
    }
    i += 2;
    let d2 = i;
    while i < win.len() && win[i].is_ascii_digit() {
        i += 1;
    }
    if i == d2 || i >= win.len() || win[i] != b',' {
        return None;
    }

    if bracket >= 3 && win[bracket - 3] == 0xDA {
        let len = usize::from(u16::from_be_bytes([win[bracket - 2], win[bracket - 1]]));
        if (64..=400_000).contains(&len) {
            return Some((len, bracket));
        }
    }
    if bracket >= 2 && win[bracket - 2] == 0xD9 {
        let len = usize::from(win[bracket - 1]);
        if (64..=400_000).contains(&len) {
            return Some((len, bracket));
        }
    }
    if bracket >= 5 && win[bracket - 5] == 0xDB {
        let len = u32::from_be_bytes([
            win[bracket - 4],
            win[bracket - 3],
            win[bracket - 2],
            win[bracket - 1],
        ]) as usize;
        if (64..=400_000).contains(&len) {
            return Some((len, bracket));
        }
    }
    None
}

fn extract_translation(win: &[u8], after: usize) -> Option<String> {
    let end = (after + 512).min(win.len());
    let mut i = after;
    while i + 4 < end {
        if win[i] == 0xA2 && win[i + 1] == b'c' && win[i + 2] == b'n' {
            let p = i + 3;
            let (len, start) = match win[p] {
                0xD9 if p + 2 <= win.len() => (usize::from(win[p + 1]), p + 2),
                0xDA if p + 3 <= win.len() => (
                    usize::from(u16::from_be_bytes([win[p + 1], win[p + 2]])),
                    p + 3,
                ),
                0xDB if p + 5 <= win.len() => (
                    u32::from_be_bytes([win[p + 1], win[p + 2], win[p + 3], win[p + 4]]) as usize,
                    p + 5,
                ),
                b if (0xA0..=0xBF).contains(&b) => (usize::from(b - 0xA0), p + 1),
                _ => {
                    i += 1;
                    continue;
                }
            };
            if len > 4 && start + len <= win.len() {
                if let Ok(s) = std::str::from_utf8(&win[start..start + len]) {
                    if s.contains('[') {
                        return Some(s.to_string());
                    }
                }
            }
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_subslice() {
        assert_eq!(find_sub(b"xxabcxx", b"abc"), Some(2));
        assert_eq!(find_sub(b"xxabxx", b"abc"), None);
    }

    #[test]
    fn parses_krc_header_with_msgpack_str16_prefix() {
        let mut buf = vec![0xDA, 0x00, 0x40];
        buf.extend_from_slice(b"[600,1990]<0,310,0>I ");
        buf.resize(3 + 0x40, b'x');
        let (len, start) = krc_header(&buf, 3).unwrap();
        assert_eq!(len, 0x40);
        assert_eq!(start, 3);
    }

    #[test]
    fn track_id_requires_title_artist_and_lyric_marker() {
        let mut buf = b"track-7715059486511581192".to_vec();
        buf.extend_from_slice(&[b'.'; 200]);
        let title_at = buf.len() + 80;
        buf.extend_from_slice(b"Breathless");
        buf.extend_from_slice(&[b'.'; 80]);
        buf.extend_from_slice("苏顶天".as_bytes());
        buf.extend_from_slice(&[b'.'; 200]);
        buf.extend_from_slice(b"hide_request_lyrics");
        let artists = vec!["苏顶天".as_bytes().to_vec()];
        assert_eq!(
            track_id_near(&buf, title_at, &artists),
            Some(7_715_059_486_511_581_192)
        );
        let marker = buf.len() - b"hide_request_lyrics".len();
        buf.truncate(marker);
        assert_eq!(track_id_near(&buf, title_at, &artists), None);
    }

    #[test]
    fn online_response_parses_krc_and_translation_for_the_matching_track() {
        let body = r#"{
            "track":{"name":"Glitter & Gold","artists":[{"name":"Barns Courtney"}]},
            "lyric":{
                "content":"[600,1990]<0,310,0>I <310,410,0>am <720,1270,0>flesh\n[2800,1000]<0,400,0>Rise",
                "translations":{"cn":"[00:00.60]我是血肉\n[00:02.80]站起"}
            }
        }"#;
        let (content, translation) =
            parse_response(body, "Glitter & Gold", "Barns Courtney").unwrap();
        let document = parse_document(&content, translation.as_deref()).unwrap();
        assert_eq!(document.lines.len(), 2);
        assert_eq!(document.lines[0].primary_text, "I am flesh");
        assert_eq!(document.lines[0].secondary_text, "我是血肉");
        assert!(parse_response(body, "Glitter & Gold", "Another Artist").is_none());
    }

    #[test]
    #[ignore]
    fn manual_real_soda_cache() {
        let doc = load("Glitter & Gold", "Barns Courtney", true).expect("soda lyrics");
        println!(
            "lines={} first={:?}",
            doc.lines.len(),
            doc.lines[0].primary_text
        );
        println!("second={:?}", doc.lines[0].secondary_text);
        assert!(doc.lines.len() > 10);
        assert_eq!(doc.lines[0].primary_text, "I am flesh and I am bone");
        // A neighbouring record's KRC must not be linked to a track without lyrics.
        assert!(load("Snowman", "FOLDROOM", true).is_none());
    }

    #[test]
    #[ignore]
    fn manual_dump_named() {
        let title = std::env::var("LYRIC_TITLE").unwrap_or_default();
        let artist = std::env::var("LYRIC_ARTIST").unwrap_or_default();
        let Some(doc) = load(&title, &artist, true) else {
            println!("no lyrics for {title:?} / {artist:?}");
            return;
        };
        println!(
            "title={title:?} artist={artist:?} lines={}",
            doc.lines.len()
        );
        for line in &doc.lines {
            println!(
                "{:>7.0}-{:>7.0}  {} | {}",
                line.start_ms, line.end_ms, line.primary_text, line.secondary_text
            );
        }
    }
}

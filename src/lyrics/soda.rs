//! Offline lyric sources: Soda Music's local KRC cache, a small own cache, and a local .lrc folder.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;

use super::engine::{self, LyricDocument};

pub fn load(title: &str, artist: &str, soda_app: bool) -> Option<LyricDocument> {
    let title = title.trim();
    let artist = artist.trim();
    if title.is_empty() {
        return None;
    }
    if let Some(doc) = load_own_cache(title, artist) {
        return Some(doc);
    }
    if soda_app {
        if let Some((krc, trans)) = scan_soda_entries(title, artist) {
            let doc = engine::parse_krc(&krc, trans.as_deref());
            if !doc.lines.is_empty() {
                save_own_cache(title, artist, &krc, trans.as_deref());
                return Some(doc);
            }
        }
    }
    load_local_lrc(title, artist)
}

fn local_root() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("SwiftPane").join("lyrics"))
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

fn load_local_lrc(title: &str, artist: &str) -> Option<LyricDocument> {
    let root = local_root()?;
    let wanted = [
        format!("{title}.lrc"),
        format!("{artist} - {title}.lrc"),
        format!("{artist}-{title}.lrc"),
        format!("{title} - {artist}.lrc"),
        format!("{artist} - {title}.LRC"),
    ]
    .map(|s| s.to_lowercase());
    for entry in fs::read_dir(&root).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if !name.ends_with(".lrc") || !wanted.iter().any(|w| w == &name) {
            continue;
        }
        let Ok(bytes) = fs::read(entry.path()) else { continue };
        let text = decode_text(&bytes);
        let doc = engine::parse_lrc(&text);
        if !doc.lines.is_empty() {
            return Some(doc);
        }
    }
    None
}

fn decode_text(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(&bytes[3..]).into_owned();
    }
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_owned(),
        Err(_) => String::from_utf8_lossy(bytes).into_owned(),
    }
}

fn find_sub(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    let first = needle[0];
    let mut i = 0;
    while i + needle.len() <= hay.len() {
        match hay[i..hay.len() - needle.len() + 1].iter().position(|&b| b == first) {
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

fn scan_soda_entries(title: &str, artist: &str) -> Option<(String, Option<String>)> {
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
) -> Option<(String, Option<String>)> {
    let win_start = title_offset.saturating_sub(160 * 1024);
    let win_end = (title_offset + title_len as u64 + 200 * 1024).min(total);
    let win_len = (win_end - win_start) as usize;
    if win_len < 64 {
        return None;
    }
    let win = read_window(file, total, win_start, win_len)?;
    if !artist_tokens.is_empty()
        && !artist_tokens.iter().any(|t| find_sub(&win, t).is_some())
    {
        return None;
    }
    if find_sub(&win, b"hide_request_lyrics").is_none()
        && find_sub(&win, b"lyric_contributor").is_none()
    {
        return None;
    }

    let title_rel = (title_offset - win_start) as usize;
    let mut best: Option<(usize, String, Option<String>)> = None;
    // A cache record owns its title, artist and KRC block within a few KB; neighbouring
    // records sit ~50KB apart, so only link a KRC to metadata inside the same record.
    const LINK_RADIUS: usize = 24 * 1024;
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
                            if artist_ok
                                && best.as_ref().map_or(true, |(d, _, _)| dist < *d)
                            {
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
    best.map(|(_, krc, trans)| (krc, trans))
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
                    u32::from_be_bytes([win[p + 1], win[p + 2], win[p + 3], win[p + 4]])
                        as usize,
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
    fn decodes_utf16le_bom() {
        let mut bytes = vec![0xFF, 0xFE];
        for u in "你好".encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(decode_text(&bytes), "你好");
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
    #[ignore]
    fn manual_real_soda_cache() {
        let doc = load("Glitter & Gold", "Barns Courtney", true).expect("soda lyrics");
        println!("lines={} first={:?}", doc.lines.len(), doc.lines[0].primary_text);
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
        println!("title={title:?} artist={artist:?} lines={}", doc.lines.len());
        for line in &doc.lines {
            println!(
                "{:>7.0}-{:>7.0}  {} | {}",
                line.start_ms, line.end_ms, line.primary_text, line.secondary_text
            );
        }
    }
}

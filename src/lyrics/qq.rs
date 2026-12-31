use super::{LyricDocument, Track, engine, krc, source::key};
use std::fmt::Write;
use windows::Data::Json::JsonObject;

fn encode(input: &str) -> String {
    let mut output = String::new();
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() {
            output.push(char::from(byte));
        } else {
            write!(output, "%{byte:02X}").unwrap();
        }
    }
    output
}

fn get(host: &str, path: &str) -> Option<JsonObject> {
    let body = crate::update::get_json(host, path, "https://y.qq.com/")?;
    JsonObject::Parse(&body.into()).ok()
}

fn field(item: &JsonObject, name: &str) -> Option<String> {
    Some(item.GetNamedString(&name.into()).ok()?.to_string())
}

fn music_data(body: &str) -> Option<JsonObject> {
    get(
        "u.y.qq.com",
        &format!("/cgi-bin/musicu.fcg?data={}", encode(body)),
    )?
    .GetNamedObject(&"req".into())
    .ok()?
    .GetNamedObject(&"data".into())
    .ok()
}

fn matches_recording(mid: &str, artist: &str, duration: f64) -> bool {
    let body = r#"{"comm":{"ct":11,"cv":1003006,"uin":"0"},"req":{"module":"music.pf_song_detail_svr","method":"get_song_detail_yqq","param":{"song_mid":"$mid"}}}"#.replace("$mid",mid);
    let Some(info) =
        music_data(&body).and_then(|data| data.GetNamedObject(&"track_info".into()).ok())
    else {
        return false;
    };
    let Ok(seconds) = info.GetNamedNumber(&"interval".into()) else {
        return false;
    };
    if (seconds * 1000. - duration).abs() > 1000. {
        return false;
    }
    let Ok(singers) = info.GetNamedArray(&"singer".into()) else {
        return false;
    };
    (0..singers.Size().unwrap_or(0)).any(|index| {
        singers
            .GetObjectAt(index)
            .ok()
            .and_then(|item| field(&item, "name"))
            .is_some_and(|name| key(&name) == artist)
    })
}

fn search(title: &str, artist: &str, duet: Option<(&str, f64)>) -> Option<(u64, String)> {
    let query = match duet {
        Some((base, _)) => encode(base),
        None => encode(&format!("{title} {artist}")),
    };
    let title = key(title);
    let artist = key(artist);
    let songs = get("c.y.qq.com", &format!("/splcloud/fcgi-bin/smartbox_new.fcg?format=json&key={query}&g_tk=5381&loginUin=0&hostUin=0&inCharset=utf8&outCharset=utf-8&notice=0&platform=yqq.json&needNewCode=0"))?
        .GetNamedObject(&"data".into()).ok()?.GetNamedObject(&"song".into()).ok()?
        .GetNamedArray(&"itemlist".into()).ok()?;
    (0..songs.Size().ok()?.min(if duet.is_some() { 3 } else { 16 })).find_map(|index| {
        let item = songs.GetObjectAt(index).ok()?;
        if key(&field(&item, "name")?) != title {
            return None;
        }
        let mid = field(&item, "mid")?;
        if mid.is_empty() || !mid.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
            return None;
        }
        let matches = match duet {
            Some((_, duration)) => matches_recording(&mid, &artist, duration),
            None => key(&field(&item, "singer")?)
                .split('&')
                .any(|name| name == artist),
        };
        if !matches {
            return None;
        }
        Some((field(&item, "id")?.parse().ok()?, mid))
    })
}

pub(super) fn load(track: &Track, duration: f64) -> Option<LyricDocument> {
    let title = track.title.trim();
    let artist = track
        .artist
        .split(['/', '、', '&', '＆', '，', ';'])
        .next()?
        .trim();
    let artist = artist.split_once(" (").map_or(artist, |(base, _)| base);
    if title.is_empty() || artist.is_empty() || title.len() + artist.len() > 768 {
        return None;
    }
    let (id, mid) = search(title, artist, None).or_else(|| {
        let (base, alias) = title.rsplit_once(['(', '（'])?;
        if !alias.ends_with([')', '）'])
            || base.trim().is_empty()
            || alias.to_lowercase().contains("live")
        {
            return None;
        }
        if alias.to_ascii_lowercase().starts_with("feat.") && duration > 0. {
            return search(title, artist, Some((base.trim(), duration)));
        }
        search(base.trim(), artist, None)
    })?;
    let body = r#"{"comm":{"ct":11,"cv":1003006,"uin":"0"},"req":{"module":"music.musichallSong.PlayLyricInfo","method":"GetPlayLyricInfo","param":{"songMID":"$mid","songID":$id,"trans":1,"roma":0,"crypt":0,"qrc":0}}}"#
        .replace("$mid",&mid).replace("$id",&id.to_string());
    let data = music_data(&body)?;
    let decode = |name| String::from_utf8(krc::base64(&field(&data, name)?)?).ok();
    let mut document = engine::parse_lrc(&decode("lyric")?);
    if let Some(translation) = decode("trans") {
        let cleaned = translation
            .lines()
            .filter(|line| !line.trim_end().ends_with("]//"))
            .collect::<Vec<_>>()
            .join("\n");
        engine::add_translation(&mut document, &cleaned);
    }
    (!document.lines.is_empty()).then_some(document)
}

#[test]
fn query_escapes_unicode_and_separators() {
    assert_eq!(encode("A &月"), "A%20%26%E6%9C%88");
}

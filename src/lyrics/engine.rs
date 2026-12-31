//! Pure lyric timeline + per-glyph motion core, ported from foo_limbus_lyrics.
//! No Win32, no Direct2D, no global state: everything is a function of positionMs.

use super::Entrance;

pub(super) const METEOR_HEIGHT: f32 = 150.;
pub(super) const METEOR_DRIFT: f32 = 58.;
pub const SCRAMBLE_CHARSET: [char; 9] = ['#', '%', '?', '+', '*', '=', '<', '>', '&'];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum AnimationMode {
    Classic,
    RippleWave,
    RippleShake,
    FallWave,
    FallShake,
}

#[derive(Clone, Copy, Debug)]
pub struct MotionConfig {
    pub entrance: Entrance,
    pub animation_mode: AnimationMode,
    pub enter_speed: f32,
    pub exit_speed: f32,
    pub bounce_strength: f32,
    pub shake_frequency: f32,
    pub fall_distance_px: f32,
    pub char_stagger_ms: f32,
    pub scramble_exit_enabled: bool,
    pub scramble_freq_hz: f32,
    pub post_sing_linger_ms: i32,
    pub max_concurrent_lines: i32,
}

impl Default for MotionConfig {
    fn default() -> Self {
        Self {
            entrance: Entrance::Rise,
            animation_mode: AnimationMode::FallShake,
            enter_speed: 1.0,
            exit_speed: 1.0,
            bounce_strength: 1.0,
            shake_frequency: 1.0,
            fall_distance_px: 46.0,
            char_stagger_ms: 28.0,
            scramble_exit_enabled: true,
            scramble_freq_hz: 12.0,
            post_sing_linger_ms: 1000,
            max_concurrent_lines: 3,
        }
    }
}

impl MotionConfig {
    fn enter_duration_ms(&self) -> f64 {
        let duration = match self.entrance {
            Entrance::Rise => 260.,
            Entrance::Meteor => 440.,
        };
        duration / f64::from(self.enter_speed.max(0.25))
    }
    pub(super) fn exit_duration_ms(&self) -> f64 {
        950.0 / f64::from(self.exit_speed.max(0.15))
    }
}

#[derive(Clone, Debug)]
pub struct WordTiming {
    pub start_ms: f64,
    pub end_ms: f64,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct LyricLine {
    pub start_ms: f64,
    pub sing_end_ms: f64,
    pub end_ms: f64,
    pub primary_text: String,
    pub secondary_text: String,
    pub words: Vec<WordTiming>,
    pub is_enhanced_lrc: bool,
    pub is_empty: bool,
    pub line_index: i32,
    pub deterministic_seed: u32,
}

#[derive(Clone, Debug, Default)]
pub struct LyricDocument {
    pub lines: Vec<LyricLine>,
    offset_ms: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct ActiveLine<'a> {
    pub line: &'a LyricLine,
    pub hold_end_ms: f64,
    pub visible_end_ms: f64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct GlyphState {
    pub offset_x: f32,
    pub offset_y: f32,
    pub rotation_deg: f32,
    pub scale: f32,
    pub opacity: f32,
    pub trail: (f32, f32),
    pub halo_opacity: f32,
    pub is_scrambled: bool,
    pub scramble_char: char,
}

#[derive(Clone, Copy, Default)]
pub(super) struct GlyphNoise {
    ph1: f32,
    ph2: f32,
    ph3: f32,
    ph4: f32,
    h_drift: f32,
    h_rot_sign: f32,
    h_rot_mag: f32,
    lane_salt: u64,
}

impl GlyphNoise {
    pub(super) fn new(seed: u32, glyph_index: usize, is_secondary: bool) -> Self {
        let lane_salt = if is_secondary {
            0xD6E8_FEB8_6659_FD93
        } else {
            0xA076_1D64_78BD_642F
        };
        let phase = |salt: u64| hash_unit(seed, glyph_index, salt) * 2.0 * std::f32::consts::PI;
        Self {
            ph1: phase(lane_salt ^ 1),
            ph2: phase(lane_salt ^ 2),
            ph3: phase(lane_salt ^ 3),
            ph4: phase(lane_salt ^ 4),
            h_drift: hash_signed(seed, glyph_index, lane_salt ^ 5),
            h_rot_sign: if hash_unit(seed, glyph_index, lane_salt ^ 6) >= 0.5 {
                1.0
            } else {
                -1.0
            },
            h_rot_mag: hash_unit(seed, glyph_index, lane_salt ^ 7),
            lane_salt,
        }
    }
}

pub fn fnv1a32(data: &[u8]) -> u32 {
    let mut h = 2166136261u32;
    for &b in data {
        h ^= u32::from(b);
        h = h.wrapping_mul(16777619);
    }
    h
}

fn parse_timestamp(s: &str) -> Option<f64> {
    let (min_part, rest) = s.trim().split_once(':')?;
    if min_part.is_empty() || !min_part.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let minutes: u64 = min_part.parse().ok()?;
    let (sec_part, frac_part) = match rest.split_once('.').or_else(|| rest.split_once(':')) {
        Some((sec, frac)) => (sec, Some(frac)),
        None => (rest, None),
    };
    if sec_part.is_empty() || !sec_part.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let seconds: u64 = sec_part.parse().ok()?;
    let mut frac_ms = 0.0;
    if let Some(frac) = frac_part {
        let digits: String = frac.chars().take(3).collect();
        if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let val: u64 = digits.parse().ok()?;
        frac_ms = match digits.len() {
            1 => val as f64 * 100.0,
            2 => val as f64 * 10.0,
            _ => val as f64,
        };
    }
    Some(minutes as f64 * 60000.0 + seconds as f64 * 1000.0 + frac_ms)
}

fn trim_word_edges(clean: &str, words: &mut Vec<WordTiming>) -> String {
    let trimmed = clean.trim();
    if trimmed.is_empty() || words.is_empty() {
        return trimmed.to_string();
    }
    words.retain(|w| !w.text.trim().is_empty());
    if let Some(first) = words.first_mut() {
        first.text = first.text.trim_start().to_string();
    }
    if let Some(last) = words.last_mut() {
        last.text = last.text.trim_end().to_string();
    }
    trimmed.to_string()
}

struct RawEntry {
    start_ms: f64,
    order: usize,
    text: String,
    words: Vec<WordTiming>,
    explicit_end: Option<f64>,
    has_enhanced: bool,
}

fn parse_word_tags(content: &str, line_start: f64) -> (String, Vec<WordTiming>, Option<f64>, bool) {
    let chars: Vec<char> = content.chars().collect();
    let mut words: Vec<WordTiming> = Vec::new();
    let mut clean = String::new();
    let mut pending = String::new();
    let mut cur_start = line_start;
    let mut have_start = false;
    let mut explicit_end: Option<f64> = None;
    let mut has_enhanced = false;
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '<' {
            if let Some(rel) = chars[i + 1..].iter().position(|&c| c == '>') {
                let close = i + 1 + rel;
                if close - i <= 20 {
                    let inside: String = chars[i + 1..close].iter().collect();
                    if let Some(tag_ms) = parse_timestamp(&inside) {
                        has_enhanced = true;
                        if !pending.is_empty() {
                            words.push(WordTiming {
                                start_ms: if have_start { cur_start } else { line_start },
                                end_ms: tag_ms.max(cur_start),
                                text: std::mem::take(&mut pending),
                            });
                        }
                        cur_start = tag_ms;
                        have_start = true;
                        explicit_end = Some(tag_ms);
                        i = close + 1;
                        continue;
                    }
                }
            }
        }
        clean.push(chars[i]);
        pending.push(chars[i]);
        i += 1;
    }
    if has_enhanced && !pending.is_empty() {
        words.push(WordTiming {
            start_ms: if have_start { cur_start } else { line_start },
            end_ms: -1.0,
            text: pending,
        });
    }
    if !has_enhanced {
        words.clear();
    }
    let clean = trim_word_edges(&clean, &mut words);
    if words.is_empty() {
        has_enhanced = false;
    }
    (clean, words, explicit_end, has_enhanced)
}

/// Parses plain LRC and Enhanced LRC (`<mm:ss.xx>` word tags) into a LyricDocument.
pub fn parse_lrc(text: &str) -> LyricDocument {
    parse_lrc_with_offset(text, 0.)
}

fn parse_lrc_with_offset(text: &str, mut offset_ms: f64) -> LyricDocument {
    let mut raw: Vec<RawEntry> = Vec::new();
    let mut order = 0usize;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || !trimmed.starts_with('[') {
            continue;
        }
        if let Some((tag, value)) = trimmed[1..]
            .strip_suffix(']')
            .and_then(|tag| tag.split_once(':'))
            && tag.eq_ignore_ascii_case("offset")
            && let Ok(offset) = value.trim().parse::<i32>()
        {
            offset_ms = f64::from(offset);
            continue;
        }
        let mut stamps: Vec<f64> = Vec::new();
        let mut rest = trimmed;
        while rest.starts_with('[') {
            let Some(end) = rest.find(']') else { break };
            let inside = &rest[1..end];
            let Some(ms) = parse_timestamp(inside) else {
                break;
            };
            stamps.push(ms);
            rest = rest[end + 1..].trim_start_matches([' ', '\t']);
        }
        if stamps.is_empty() {
            continue;
        }
        let content = rest;
        for ms in stamps {
            let (clean, words, explicit_end, has_enhanced) = parse_word_tags(content, ms);
            raw.push(RawEntry {
                start_ms: ms,
                order,
                text: clean,
                words,
                explicit_end,
                has_enhanced,
            });
            order += 1;
        }
    }
    if raw.is_empty() {
        return LyricDocument::default();
    }
    raw.sort_by(|a, b| {
        a.start_ms
            .partial_cmp(&b.start_ms)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.order.cmp(&b.order))
    });

    let mut lines: Vec<LyricLine> = Vec::new();
    let mut i = 0usize;
    while i < raw.len() {
        if raw[i].text.is_empty() {
            if let Some(last) = lines.last() {
                if last.is_empty && (last.start_ms - raw[i].start_ms).abs() <= 25.0 {
                    i += 1;
                    continue;
                }
            }
            let idx = lines.len() as i32;
            lines.push(LyricLine {
                start_ms: raw[i].start_ms,
                sing_end_ms: raw[i].start_ms,
                end_ms: raw[i].start_ms,
                primary_text: String::new(),
                secondary_text: String::new(),
                words: Vec::new(),
                is_enhanced_lrc: false,
                is_empty: true,
                line_index: idx,
                deterministic_seed: fnv1a32(format!("E|{idx}").as_bytes()),
            });
            i += 1;
            continue;
        }

        let idx = lines.len() as i32;
        let mut line = LyricLine {
            start_ms: raw[i].start_ms,
            sing_end_ms: -1.0,
            end_ms: 0.0,
            primary_text: raw[i].text.clone(),
            secondary_text: String::new(),
            words: raw[i].words.clone(),
            is_enhanced_lrc: raw[i].has_enhanced,
            is_empty: false,
            line_index: idx,
            deterministic_seed: 0,
        };
        line.sing_end_ms = raw[i].explicit_end.unwrap_or(-1.0);

        if i + 1 < raw.len()
            && !raw[i + 1].text.is_empty()
            && (raw[i + 1].start_ms - raw[i].start_ms).abs() <= 25.0
        {
            let a = &raw[i];
            let b = &raw[i + 1];
            if !a.has_enhanced && b.has_enhanced {
                line.primary_text = b.text.clone();
                line.secondary_text = a.text.clone();
                line.words = b.words.clone();
                line.is_enhanced_lrc = true;
                line.sing_end_ms = b.explicit_end.unwrap_or(-1.0);
            } else {
                line.primary_text = a.text.clone();
                line.secondary_text = b.text.clone();
                line.words = a.words.clone();
                line.is_enhanced_lrc = a.has_enhanced;
                line.sing_end_ms = a.explicit_end.unwrap_or(-1.0);
            }
            i += 2;
        } else {
            i += 1;
        }
        line.deterministic_seed = fnv1a32(
            format!(
                "{}|{}|{}",
                line.line_index,
                line.start_ms.round() as i64,
                line.primary_text
            )
            .as_bytes(),
        );
        lines.push(line);
    }

    resolve_lrc_timing(&mut lines);
    if offset_ms != 0. {
        for line in &mut lines {
            line.start_ms = (line.start_ms - offset_ms).max(0.);
            line.end_ms = (line.end_ms - offset_ms).max(0.);
            line.sing_end_ms = (line.sing_end_ms - offset_ms).max(0.);
            for word in &mut line.words {
                word.start_ms = (word.start_ms - offset_ms).max(0.);
                word.end_ms = (word.end_ms - offset_ms).max(0.);
            }
        }
    }
    LyricDocument { lines, offset_ms }
}

fn resolve_lrc_timing(lines: &mut [LyricLine]) {
    let n = lines.len();
    for i in 0..n {
        let next_start = if i + 1 < n {
            lines[i + 1].start_ms
        } else {
            lines[i].start_ms + 8000.0
        };
        if lines[i].is_empty {
            lines[i].end_ms = next_start.max(lines[i].start_ms);
            lines[i].sing_end_ms = lines[i].start_ms;
            continue;
        }
        lines[i].end_ms = (lines[i].start_ms + 300.0).max(next_start);
        let explicit_end = lines[i].sing_end_ms;
        if lines[i].is_enhanced_lrc && !lines[i].words.is_empty() {
            let last_word_start = lines[i]
                .words
                .last()
                .map(|w| w.start_ms)
                .unwrap_or(lines[i].start_ms);
            let mut resolved_sing_end = if explicit_end > last_word_start + 20.0 {
                explicit_end
            } else if i + 1 < n {
                (lines[i].start_ms + 8000.0)
                    .min(next_start)
                    .max(last_word_start + 250.0)
            } else {
                (last_word_start + 450.0).max(lines[i].end_ms)
            };
            resolved_sing_end = resolved_sing_end.max(lines[i].start_ms + 150.0);
            lines[i].sing_end_ms = resolved_sing_end;
            let sing_end = resolved_sing_end;
            let words = &mut lines[i].words;
            for w in 0..words.len() {
                if words[w].end_ms <= words[w].start_ms {
                    if w + 1 < words.len() {
                        words[w].end_ms = (words[w].start_ms + 25.0).max(words[w + 1].start_ms);
                    } else {
                        words[w].end_ms = (words[w].start_ms + 60.0).max(sing_end);
                    }
                }
            }
        } else {
            let sing_end = (lines[i].start_ms + 6000.0)
                .min(lines[i].end_ms)
                .max(lines[i].start_ms + 300.0);
            lines[i].sing_end_ms = sing_end;
        }
    }
}

pub(super) fn add_translation(document: &mut LyricDocument, translation: &str) {
    let translation = parse_lrc_with_offset(translation, document.offset_ms);
    for line in &mut document.lines {
        if line.is_empty || !line.secondary_text.is_empty() {
            continue;
        }
        let first = translation
            .lines
            .partition_point(|other| other.start_ms < line.start_ms - 120.);
        let closest = translation.lines[first..]
            .iter()
            .take_while(|other| other.start_ms <= line.start_ms + 120.)
            .filter(|other| !other.is_empty)
            .min_by(|left, right| {
                (left.start_ms - line.start_ms)
                    .abs()
                    .total_cmp(&(right.start_ms - line.start_ms).abs())
            });
        if let Some(other) = closest {
            line.secondary_text.clone_from(&other.primary_text);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WordFormat {
    Krc,
    Yrc,
    Qrc,
}

fn timed_words(body: &str, line_start: f64, format: WordFormat) -> Vec<WordTiming> {
    let (open, close) = if format == WordFormat::Krc {
        ('<', '>')
    } else {
        ('(', ')')
    };
    let mut words = Vec::new();
    let mut pending = None;
    let mut text_start = 0;
    for (index, _) in body.match_indices(open) {
        let rest = &body[index + 1..];
        let Some(end) = rest.find(close) else { break };
        let mut tag = rest[..end].split(',');
        let (Some(start), Some(duration)) = (tag.next(), tag.next()) else {
            continue;
        };
        let (Ok(start), Ok(duration)) =
            (start.trim().parse::<u32>(), duration.trim().parse::<u32>())
        else {
            continue;
        };
        let start_ms = f64::from(start)
            + if format == WordFormat::Krc {
                line_start
            } else {
                0.
            };
        let timing = (start_ms, start_ms + f64::from(duration.max(10)));
        let previous = if format == WordFormat::Qrc {
            Some(timing)
        } else {
            pending.replace(timing)
        };
        if let Some((start_ms, end_ms)) = previous
            && text_start < index
        {
            words.push(WordTiming {
                start_ms,
                end_ms,
                text: body[text_start..index].to_owned(),
            });
        }
        text_start = index + end + 2;
    }
    if let Some((start_ms, end_ms)) = pending
        && text_start < body.len()
    {
        words.push(WordTiming {
            start_ms,
            end_ms,
            text: body[text_start..].to_owned(),
        });
    }
    words
}

pub fn parse_krc(krc: &str, translation_lrc: Option<&str>) -> LyricDocument {
    let mut document = parse_timed(krc, WordFormat::Krc);
    if let Some(translation) = translation_lrc {
        add_translation(&mut document, translation);
    }
    document
}

pub(super) fn parse_timed(text: &str, format: WordFormat) -> LyricDocument {
    let mut lines: Vec<LyricLine> = Vec::new();
    for raw_line in text.lines() {
        let l = raw_line.trim();
        if !l.starts_with('[') {
            continue;
        }
        let Some(end) = l.find(']') else { continue };
        let header = &l[1..end];
        let mut hp = header.split(',');
        let (Some(a), Some(b)) = (hp.next(), hp.next()) else {
            continue;
        };
        let (Ok(start_ms), Ok(dur_ms)) = (a.trim().parse::<f64>(), b.trim().parse::<f64>()) else {
            continue;
        };
        if !start_ms.is_finite() || start_ms < 0. || !dur_ms.is_finite() || dur_ms <= 0. {
            continue;
        }
        let body = &l[end + 1..];
        let mut words = timed_words(body, start_ms, format);
        if words.is_empty() && format != WordFormat::Krc {
            continue;
        }

        let mut primary: String = words.iter().map(|w| w.text.as_str()).collect::<String>();
        if primary.trim().is_empty() {
            primary = body.trim().to_string();
        }
        if primary.trim().is_empty() {
            continue;
        }
        if !words.is_empty() {
            if let Some(first) = words.first_mut() {
                first.text = first.text.trim_start().to_string();
            }
            if let Some(last) = words.last_mut() {
                last.text = last.text.trim_end().to_string();
            }
            words.retain(|w| !w.text.is_empty());
            primary = words.iter().map(|w| w.text.as_str()).collect::<String>();
            if primary.is_empty() {
                continue;
            }
        }

        let idx = lines.len() as i32;
        let seed = fnv1a32(format!("{}|{}|{}", idx, start_ms.round() as i64, primary).as_bytes());
        lines.push(LyricLine {
            start_ms,
            sing_end_ms: start_ms + dur_ms,
            end_ms: start_ms + dur_ms,
            primary_text: primary,
            secondary_text: String::new(),
            is_enhanced_lrc: !words.is_empty(),
            is_empty: false,
            words,
            line_index: idx,
            deterministic_seed: seed,
        });
    }
    for i in 0..lines.len() {
        let next_start = if i + 1 < lines.len() {
            lines[i + 1].start_ms
        } else {
            lines[i].sing_end_ms.max(lines[i].start_ms + 500.0)
        };
        lines[i].end_ms = next_start.max(lines[i].start_ms + 150.0);
        if lines[i].sing_end_ms < lines[i].start_ms + 100.0 {
            lines[i].sing_end_ms = lines[i].start_ms + 100.0;
        }
    }
    LyricDocument {
        lines,
        offset_ms: 0.,
    }
}

/// Returns [glyphStartMs, glyphEndMs] for `char_index` (in Unicode scalars) of `line.primary_text`.
pub fn get_primary_glyph_timing(line: &LyricLine, char_index: usize) -> (f64, f64) {
    let total: usize = line.primary_text.chars().count();
    if total == 0 {
        return (line.start_ms, line.sing_end_ms);
    }
    let idx = char_index.min(total - 1);
    if line.is_enhanced_lrc && !line.words.is_empty() {
        let mut cursor = 0usize;
        for w in &line.words {
            let len = w.text.chars().count();
            if idx < cursor + len {
                let dur = (w.end_ms - w.start_ms).max(30.0);
                if len <= 1 {
                    return (w.start_ms, w.start_ms + dur);
                }
                let f0 = (idx - cursor) as f64 / len as f64;
                let f1 = (idx - cursor + 1) as f64 / len as f64;
                return (w.start_ms + dur * f0, w.start_ms + dur * f1);
            }
            cursor += len;
        }
        if let Some(last) = line.words.last() {
            return (last.start_ms, last.end_ms);
        }
    }
    (line.start_ms, line.sing_end_ms)
}

#[derive(Clone, Copy)]
struct GlyphTiming {
    enter_start_ms: f64,
    enter_duration_ms: f64,
    exit_start_ms: f64,
    exit_duration_ms: f64,
}

fn glyph_timing(
    item: &ActiveLine,
    cfg: &MotionConfig,
    glyph_index: usize,
    total_glyphs: usize,
    is_secondary: bool,
) -> GlyphTiming {
    let line = item.line;
    let enter_duration_ms = cfg.enter_duration_ms().max(1.0);
    let total_exit_duration_ms = (item.visible_end_ms - item.hold_end_ms).max(1.0);
    let active_span = (item.hold_end_ms - line.start_ms).max(150.0);

    let mut enter_start_ms = line.start_ms;
    if cfg.animation_mode != AnimationMode::Classic {
        let max_cascade_span = (active_span * 0.48).clamp(120.0, 1400.0);
        let step_ms = if total_glyphs > 1 {
            (f64::from(cfg.char_stagger_ms) / f64::from(cfg.enter_speed.max(0.25)))
                .min(max_cascade_span / (total_glyphs - 1) as f64)
        } else {
            0.0
        };
        let linear_start = line.start_ms + glyph_index as f64 * step_ms;
        if line.is_enhanced_lrc && !is_secondary {
            let (word_start, _) = get_primary_glyph_timing(line, glyph_index);
            let max_safe = (item.hold_end_ms - enter_duration_ms - 40.0).max(line.start_ms);
            enter_start_ms = word_start.clamp(line.start_ms, max_safe);
        } else {
            enter_start_ms = linear_start;
        }
    }

    let mut exit_start_ms = item.hold_end_ms;
    let mut exit_duration_ms = total_exit_duration_ms;
    if cfg.animation_mode != AnimationMode::Classic {
        let ratio = if total_glyphs > 1 {
            glyph_index as f64 / (total_glyphs - 1) as f64
        } else {
            0.0
        };
        exit_start_ms = item.hold_end_ms + ratio * 0.38 * total_exit_duration_ms;
        exit_duration_ms = (total_exit_duration_ms * 0.62).max(1.0);
    }

    GlyphTiming {
        enter_start_ms,
        enter_duration_ms,
        exit_start_ms,
        exit_duration_ms,
    }
}

fn lane_entry_complete_ms(
    item: &ActiveLine,
    cfg: &MotionConfig,
    is_secondary: bool,
) -> Option<f64> {
    let text = if is_secondary {
        if item.line.secondary_text.is_empty()
            || item.line.secondary_text.trim() == item.line.primary_text.trim()
        {
            return None;
        }
        &item.line.secondary_text
    } else {
        &item.line.primary_text
    };
    let mut total_glyphs = 0usize;
    let mut last_glyph = None;
    for letter in text.chars().take(512) {
        if !letter.is_whitespace() {
            last_glyph = Some(total_glyphs);
        }
        total_glyphs += 1;
    }
    let timing = glyph_timing(item, cfg, last_glyph?, total_glyphs, is_secondary);
    Some(timing.enter_start_ms + timing.enter_duration_ms)
}

pub fn evaluate<'a>(
    doc: &'a LyricDocument,
    position_ms: f64,
    cfg: &MotionConfig,
) -> Vec<ActiveLine<'a>> {
    let mut out = Vec::new();
    if doc.lines.is_empty() || position_ms < 0.0 {
        return out;
    }
    let exit_dur = cfg.exit_duration_ms();
    let linger = f64::from(cfg.post_sing_linger_ms.max(0));
    for line in &doc.lines {
        if line.start_ms > position_ms {
            break;
        }
        if line.is_empty || line.primary_text.is_empty() {
            continue;
        }
        let sing_end = if line.sing_end_ms > 0.0 {
            line.sing_end_ms
        } else {
            (line.start_ms + 6000.0)
                .min(line.end_ms)
                .max(line.start_ms + 300.0)
        };
        // Every line exits on its own: one second after singing ends, not when a
        // later line arrives or after a long fixed display cap.
        let hold_end = (sing_end + linger).max(line.start_ms + 250.0);
        let visible_end = hold_end + exit_dur;
        if position_ms < visible_end {
            out.push(ActiveLine {
                line,
                hold_end_ms: hold_end,
                visible_end_ms: visible_end,
            });
        }
    }
    out
}

/// True while every active line is fully entered and still holding (no entry or exit motion).
pub fn hold_phase(active: &[ActiveLine], position_ms: f64, cfg: &MotionConfig) -> bool {
    if active.is_empty() {
        return false;
    }
    active.iter().all(|item| {
        let entered_by = [false, true]
            .into_iter()
            .filter_map(|secondary| lane_entry_complete_ms(item, cfg, secondary))
            .fold(f64::NEG_INFINITY, f64::max);
        position_ms >= entered_by && position_ms < item.hold_end_ms
    })
}

/// True while every active line is holding with no shake motion, so redrawing the
/// same frame would be wasted work.
pub fn hold_is_static(active: &[ActiveLine], position_ms: f64, cfg: &MotionConfig) -> bool {
    cfg.shake_frequency <= 0.0 && hold_phase(active, position_ms, cfg)
}

#[inline]
pub(super) fn split_mix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

#[inline]
fn hash_unit(seed: u32, idx: usize, salt: u64) -> f32 {
    let h = split_mix64(
        ((seed as u64) << 32) ^ (idx as u64).wrapping_mul(0x517C_C1B7_2722_0A95) ^ salt,
    );
    ((h >> 40) & 0xFF_FFFF) as f32 / 16_777_215.0
}

#[inline]
fn hash_signed(seed: u32, idx: usize, salt: u64) -> f32 {
    hash_unit(seed, idx, salt) * 2.0 - 1.0
}

fn smoothstep(edge0: f64, edge1: f64, x: f64) -> f64 {
    if edge1 <= edge0 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn ease_out_cubic(t: f64) -> f32 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    (1.0 - u * u * u) as f32
}

/// Stateless per-glyph motion: same (position, line, config, glyph) always gives the same state.
#[cfg(test)]
pub fn glyph_state(
    position_ms: f64,
    item: &ActiveLine,
    cfg: &MotionConfig,
    glyph_index: usize,
    total_glyphs: usize,
    is_secondary: bool,
) -> GlyphState {
    let noise = GlyphNoise::new(item.line.deterministic_seed, glyph_index, is_secondary);
    glyph_state_with_noise(
        position_ms,
        item,
        cfg,
        glyph_index,
        total_glyphs,
        is_secondary,
        &noise,
    )
}

pub(super) fn glyph_state_with_noise(
    position_ms: f64,
    item: &ActiveLine,
    cfg: &MotionConfig,
    glyph_index: usize,
    total_glyphs: usize,
    is_secondary: bool,
    noise: &GlyphNoise,
) -> GlyphState {
    let line = item.line;
    let mut state = GlyphState {
        scale: 1.0,
        ..Default::default()
    };

    let timing = glyph_timing(item, cfg, glyph_index, total_glyphs, is_secondary);
    let enter_p =
        ((position_ms - timing.enter_start_ms) / timing.enter_duration_ms).clamp(0.0, 1.0);
    let enter_ease = ease_out_cubic(enter_p);
    let exit_p = ((position_ms - timing.exit_start_ms) / timing.exit_duration_ms).clamp(0.0, 1.0);

    if enter_p <= 0.001 || exit_p >= 0.999 {
        return GlyphState::default();
    }

    let seed = line.deterministic_seed;
    let GlyphNoise {
        ph1,
        ph2,
        ph3,
        ph4,
        h_drift,
        h_rot_sign,
        h_rot_mag,
        lane_salt,
    } = *noise;

    let sec_scale = if is_secondary { 0.65 } else { 1.0 };
    let bounce = if cfg.shake_frequency > 0.0 {
        cfg.bounce_strength * sec_scale
    } else {
        0.0
    };
    let shake_freq = cfg.shake_frequency.clamp(0.0, 3.0);
    let time_sec = (position_ms * 0.001) as f32;
    let hold_weight = (enter_p * (1.0 - exit_p)) as f32;

    match cfg.animation_mode {
        AnimationMode::Classic => {
            state.offset_y = (1.0 - enter_ease) * -10.0;
            if bounce != 0.0 {
                state.offset_y += (time_sec * 4.2 * shake_freq + glyph_index as f32 * 0.45).sin()
                    * 2.2
                    * bounce
                    * hold_weight;
            }
            state.offset_y += exit_p as f32 * 14.0;
            state.scale = 0.94 + 0.06 * enter_ease;
            state.opacity = enter_ease * (1.0 - smoothstep(0.0, 1.0, exit_p) as f32);
        }
        AnimationMode::RippleWave => {
            state.offset_y = (1.0 - enter_ease) * 16.0;
            if bounce != 0.0 {
                state.offset_y += (time_sec * 5.8 * shake_freq - glyph_index as f32 * 0.52).sin()
                    * 6.2
                    * bounce
                    * hold_weight;
            }
            state.offset_y -= exit_p as f32 * 6.0;
            state.scale = (0.78 + 0.22 * enter_ease) * (1.0 - 0.12 * exit_p as f32);
            state.opacity = enter_ease * (1.0 - smoothstep(0.05, 1.0, exit_p) as f32);
        }
        AnimationMode::RippleShake => {
            state.scale = (0.72 + 0.28 * enter_ease) * (1.0 - 0.14 * exit_p as f32);
            state.offset_y = (1.0 - enter_ease) * 8.0;
            if bounce != 0.0 {
                let jitter_x = ((time_sec * 22.0 * shake_freq + ph1).sin()
                    + 0.6 * (time_sec * 37.0 * shake_freq + ph2).cos())
                    * 1.45;
                let jitter_y = ((time_sec * 29.0 * shake_freq + ph3).cos()
                    + 0.6 * (time_sec * 43.0 * shake_freq + ph4).sin())
                    * 1.45;
                state.offset_x = jitter_x * bounce * hold_weight;
                state.offset_y += jitter_y * bounce * hold_weight;
                state.rotation_deg =
                    (time_sec * 18.0 * shake_freq + ph1).sin() * 1.5 * bounce * hold_weight;
            }
            state.opacity = enter_ease * (1.0 - smoothstep(0.05, 1.0, exit_p) as f32);
        }
        AnimationMode::FallWave => {
            state.offset_y = (1.0 - enter_ease) * 16.0;
            if bounce != 0.0 {
                state.offset_y += (time_sec * 5.8 * shake_freq - glyph_index as f32 * 0.52).sin()
                    * 6.0
                    * bounce
                    * hold_weight;
            }
            let ex = exit_p as f32;
            state.offset_y += ex * ex * cfg.fall_distance_px * sec_scale;
            state.offset_x += h_drift * 10.0 * ex * sec_scale;
            state.rotation_deg = h_rot_sign * (6.0 + 12.0 * h_rot_mag) * ex;
            state.scale = (0.78 + 0.22 * enter_ease) * (1.0 - 0.08 * ex);
            state.opacity = enter_ease * (1.0 - smoothstep(0.25, 1.0, exit_p) as f32);
        }
        AnimationMode::FallShake => {
            let punch = 0.08 * (enter_p as f32 * std::f32::consts::PI).sin();
            state.scale = 0.70 + 0.30 * enter_ease + punch;
            if cfg.entrance == Entrance::Rise {
                state.offset_y = (1.0 - enter_ease) * 10.0;
            }
            if bounce != 0.0 {
                let jitter_x = ((time_sec * 21.0 * shake_freq + ph1).sin()
                    + 0.65 * (time_sec * 35.0 * shake_freq + ph2).cos())
                    * 1.55;
                let jitter_y = ((time_sec * 27.0 * shake_freq + ph3).cos()
                    + 0.65 * (time_sec * 41.0 * shake_freq + ph4).sin())
                    * 1.55;
                state.offset_x = jitter_x * bounce * hold_weight;
                state.offset_y += jitter_y * bounce * hold_weight;
                state.rotation_deg =
                    (time_sec * 16.0 * shake_freq + ph2).sin() * 1.8 * bounce * hold_weight;
            }
            let ex = exit_p as f32;
            state.offset_y += ex * ex * cfg.fall_distance_px * sec_scale;
            state.offset_x += h_drift * 14.0 * ex * sec_scale;
            state.rotation_deg += h_rot_sign * (8.0 + 18.0 * h_rot_mag) * ex;
            state.scale *= 1.0 - 0.08 * ex;
            state.opacity = enter_ease * (1.0 - smoothstep(0.28, 1.0, exit_p) as f32);
            if cfg.entrance == Entrance::Meteor && enter_p < 1.0 {
                let remaining = 1. - enter_p as f32;
                let distance = remaining * remaining;
                let dx = METEOR_DRIFT * h_drift;
                let dy = -METEOR_HEIGHT * (0.65 + 0.35 * h_rot_mag);
                state.offset_x += dx * distance;
                state.offset_y += dy * distance;
                state.rotation_deg += h_drift * 22. * distance;
                state.trail = (dx * remaining * 0.06, dy * remaining * 0.06);
                state.opacity *= smoothstep(0., 0.16, enter_p) as f32;
            }
        }
    }

    if is_secondary {
        state.opacity *= 0.92;
        state.halo_opacity = 0.85;
    } else {
        state.halo_opacity = 1.0;
    }

    if cfg.scramble_exit_enabled && exit_p > 0.08 && exit_p < 0.92 {
        let freq = cfg.scramble_freq_hz.clamp(4.0, 30.0);
        let bucket = (position_ms.max(0.0) * f64::from(freq) / 1000.0).floor() as u64;
        let mix = split_mix64(
            bucket
                ^ ((seed as u64) << 17)
                ^ (glyph_index as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
                ^ lane_salt,
        );
        state.is_scrambled = true;
        state.scramble_char = SCRAMBLE_CHARSET[(mix % SCRAMBLE_CHARSET.len() as u64) as usize];
    }

    state.opacity = state.opacity.clamp(0.0, 1.0);
    state.scale = state.scale.clamp(0.25, 2.0);
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meteor_paths_converge_and_preserve_exit() {
        let doc = parse_lrc("[00:00.00]Stars\n[00:03.00]Sky");
        let cfg = MotionConfig {
            entrance: Entrance::Meteor,
            shake_frequency: 0.,
            ..Default::default()
        };
        let item = evaluate(&doc, 0., &cfg)[0];
        let first = glyph_state(140., &item, &cfg, 0, 5, false);
        let second = glyph_state(140., &item, &cfg, 1, 5, false);
        assert!(first.offset_y < 0. && first.trail.1 < 0.);
        assert_ne!(first.offset_x, second.offset_x);
        let landed = glyph_state(600., &item, &cfg, 4, 5, false);
        assert_eq!((landed.offset_x, landed.offset_y), (0., 0.));
        assert_eq!(landed.trail, (0., 0.));
        let exit = glyph_state(item.hold_end_ms + 250., &item, &cfg, 0, 5, false);
        assert!(exit.offset_y > 0. && exit.is_scrambled);
    }

    const KRC: &str = "[600,1990]<0,310,0>I <310,410,0>am <720,410,0>flesh <1130,170,0>and <1300,280,0>I <1580,210,0>am <1790,200,0>bone.\n[2800,2540]<0,370,0>Rise <370,360,0>up <730,360,0>ting <1090,330,0>ting <1420,360,0>like <1780,280,0>glitter <2060,210,0>and <2270,270,0>gold.";
    const TRANS: &str = "[00:00.60]我是血肉之躯\n[00:02.80]缓缓站起 铮铮作响";

    #[test]
    fn krc_parses_words_and_translation() {
        let doc = parse_krc(KRC, Some(TRANS));
        assert_eq!(doc.lines.len(), 2);
        let l0 = &doc.lines[0];
        assert_eq!(l0.primary_text, "I am flesh and I am bone.");
        assert_eq!(l0.secondary_text, "我是血肉之躯");
        assert!(l0.is_enhanced_lrc);
        assert_eq!(l0.start_ms, 600.0);
        assert_eq!(l0.sing_end_ms, 2590.0);
        assert_eq!(l0.words.len(), 7);
        assert_eq!(l0.words[0].text, "I ");
        let (s, e) = get_primary_glyph_timing(l0, 0);
        // "I " is two chars (the trailing space counts, as in Soda's own KRC parser): 310ms / 2.
        assert_eq!((s, e), (600.0, 755.0));
        assert_eq!(doc.lines[1].start_ms, 2800.0);
        assert_eq!(doc.lines[1].secondary_text, "缓缓站起 铮铮作响");
    }

    #[test]
    fn lrc_offsets_move_words_and_translations_together() {
        let mut doc = parse_lrc("[00:01.00]<00:01.00>Blue <00:02.00>sky\n[offset:+350]");
        add_translation(&mut doc, "[00:01.00]蓝天");
        assert_eq!(doc.lines[0].start_ms, 650.);
        assert_eq!(doc.lines[0].words[1].start_ms, 1650.);
        assert_eq!(doc.lines[0].secondary_text, "蓝天");
        let delayed = parse_lrc("[Offset: -200]\n[00:01.00]Moon");
        assert_eq!(delayed.lines[0].start_ms, 1200.);
        assert!(evaluate(&delayed, 1100., &MotionConfig::default()).is_empty());
    }

    #[test]
    fn lrc_pairs_bilingual_and_resolves_timing() {
        let doc = parse_lrc("[00:01.00]Hello world\n[00:01.00]你好世界\n[00:03.50]Second line\n");
        assert_eq!(doc.lines.len(), 2);
        assert_eq!(doc.lines[0].primary_text, "Hello world");
        assert_eq!(doc.lines[0].secondary_text, "你好世界");
        assert_eq!(doc.lines[0].start_ms, 1000.0);
        assert_eq!(doc.lines[0].end_ms, 3500.0);
        assert_eq!(doc.lines[1].start_ms, 3500.0);
    }

    #[test]
    fn enhanced_lrc_word_timing_is_used() {
        let doc = parse_lrc("[00:01.00]<00:01.00>Hello <00:01.50>world\n");
        let l = &doc.lines[0];
        assert!(l.is_enhanced_lrc);
        assert_eq!(l.words.len(), 2);
        let (s, _) = get_primary_glyph_timing(l, 7); // 'w' of world
        assert!(s >= 1500.0);
    }

    #[test]
    fn lines_exit_one_second_after_singing_without_waiting_for_new_lines() {
        let doc = parse_lrc("[00:00.50]a\n[00:03.00]b\n[00:05.50]c\n[00:08.00]d\n[00:10.50]e\n");
        let cfg = MotionConfig::default();
        let active = evaluate(&doc, 5000.0, &cfg);
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].line.line_index, 1);
        assert!(!active.iter().any(|a| a.line.line_index == 0));
        let active2 = evaluate(&doc, 9000.0, &cfg);
        assert!(active2.len() <= 2);
        assert!(!active2.iter().any(|a| a.line.line_index == 0));
    }

    #[test]
    fn long_non_singing_gap_does_not_keep_old_lines_on_screen() {
        let doc = parse_lrc("[00:00.00]a\n[00:20.00]b\n");
        let cfg = MotionConfig::default();
        let line = evaluate(&doc, 1000.0, &cfg);
        assert_eq!(line.len(), 1);
        assert_eq!(line[0].hold_end_ms, 7000.0);
        assert_eq!(line[0].visible_end_ms, 7950.0);
        assert!(
            evaluate(&doc, 7949.0, &cfg)
                .iter()
                .any(|a| a.line.line_index == 0)
        );
        assert!(evaluate(&doc, 7950.0, &cfg).is_empty());
    }

    #[test]
    fn static_hold_detection_only_applies_without_shake() {
        let first = KRC.lines().next().unwrap();
        let doc = parse_krc(first, None);
        let mut cfg = MotionConfig::default();
        let active = evaluate(&doc, 3200.0, &cfg);
        assert_eq!(active.len(), 1);
        assert!(hold_phase(&active, 3200.0, &cfg));
        assert!(!hold_is_static(&active, 3200.0, &cfg));
        cfg.shake_frequency = 0.0;
        assert!(hold_is_static(&active, 3200.0, &cfg));
        assert!(hold_phase(&active, 3200.0, &cfg));
        assert!(!hold_phase(&active, 3650.0, &cfg));
        assert!(!hold_is_static(&active, 3650.0, &cfg));
    }

    #[test]
    fn zero_shake_removes_jitter_without_removing_fall() {
        let doc = parse_lrc("[00:00.00]Hello world\n[00:20.00]next\n");
        let cfg = MotionConfig {
            shake_frequency: 0.0,
            ..Default::default()
        };
        let active = evaluate(&doc, 500.0, &cfg);
        let item = active[0];
        let total = item.line.primary_text.chars().count();
        let entering = glyph_state(500.0, &item, &cfg, 0, total, false);
        assert_eq!(entering.offset_x, 0.0);
        assert_eq!(entering.rotation_deg, 0.0);
        let falling = glyph_state(
            item.hold_end_ms + (item.visible_end_ms - item.hold_end_ms) * 0.6,
            &item,
            &cfg,
            0,
            total,
            false,
        );
        assert!(falling.rotation_deg.abs() > 0.0);
    }

    #[test]
    fn hold_waits_for_slow_long_primary_entry() {
        let doc = parse_lrc(
            "[00:00.00]abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ\n[00:20.00]next\n",
        );
        let cfg = MotionConfig {
            enter_speed: 0.25,
            shake_frequency: 0.0,
            ..Default::default()
        };
        let active = evaluate(&doc, 1800.0, &cfg);
        assert_eq!(active.len(), 1);
        let item = active[0];
        let total = item.line.primary_text.chars().count();
        let last = total - 1;
        assert!(glyph_state(1800.0, &item, &cfg, last, total, false).opacity < 1.0);
        assert!(!hold_phase(&active, 1800.0, &cfg));
        assert!(hold_phase(&active, 2500.0, &cfg));
    }

    #[test]
    fn hold_waits_for_slow_bilingual_secondary_entry() {
        let doc = parse_lrc(
            "[00:00.00]Hi\n\
             [00:00.00]abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ\n\
             [00:20.00]next\n",
        );
        let cfg = MotionConfig {
            enter_speed: 0.25,
            shake_frequency: 0.0,
            ..Default::default()
        };
        let active = evaluate(&doc, 1800.0, &cfg);
        assert_eq!(active.len(), 1);
        let item = active[0];
        let total = item.line.secondary_text.chars().count();
        let last = total - 1;
        assert!(glyph_state(1800.0, &item, &cfg, last, total, true).opacity < 1.0);
        assert!(!hold_phase(&active, 1800.0, &cfg));
        assert!(hold_phase(&active, 2500.0, &cfg));
    }

    #[test]
    fn hold_uses_actual_enhanced_glyph_completion() {
        let doc = parse_lrc("[00:00.00]<00:00.00>Hello <00:02.00>world\n[00:20.00]next\n");
        let cfg = MotionConfig {
            enter_speed: 0.25,
            shake_frequency: 0.0,
            ..Default::default()
        };
        let active = evaluate(&doc, 7600.0, &cfg);
        assert_eq!(active.len(), 1);
        let item = active[0];
        let total = item.line.primary_text.chars().count();
        let last = total - 1;
        assert!(glyph_state(7600.0, &item, &cfg, last, total, false).opacity < 1.0);
        assert!(!hold_phase(&active, 7600.0, &cfg));
        assert!(hold_phase(&active, 8000.0, &cfg));
    }

    #[test]
    fn motion_is_deterministic_and_staggered() {
        let doc = parse_krc(KRC, None);
        let cfg = MotionConfig::default();
        let active = evaluate(&doc, 900.0, &cfg);
        assert!(!active.is_empty());
        let item = active[0];
        let a = glyph_state(900.0, &item, &cfg, 3, 24, false);
        let _ = glyph_state(30000.0, &item, &cfg, 0, 24, false);
        let b = glyph_state(900.0, &item, &cfg, 3, 24, false);
        assert_eq!(format!("{a:?}"), format!("{b:?}"));
        let noise = GlyphNoise::new(item.line.deterministic_seed, 3, false);
        let cached = glyph_state_with_noise(900.0, &item, &cfg, 3, 24, false, &noise);
        assert_eq!(format!("{a:?}"), format!("{cached:?}"));
        let first = glyph_state(900.0, &item, &cfg, 0, 24, false);
        let last = glyph_state(900.0, &item, &cfg, 23, 24, false);
        assert!(first.opacity > 0.0);
        assert_eq!(last.opacity, 0.0);
    }

    #[test]
    fn exit_falls_and_scrambles_in_stable_buckets() {
        let doc = parse_krc(KRC, None);
        let cfg = MotionConfig::default();
        let active = evaluate(&doc, 6000.0, &cfg);
        assert!(!active.is_empty());
        let item = active[0];
        let fall_at = item.hold_end_ms + (item.visible_end_ms - item.hold_end_ms) * 0.6;
        let early = glyph_state(fall_at, &item, &cfg, 0, 24, false);
        let late = glyph_state(fall_at, &item, &cfg, 23, 24, false);
        assert!(early.offset_y > late.offset_y);
        let a = glyph_state(item.hold_end_ms + 100.0, &item, &cfg, 0, 24, false);
        let b = glyph_state(item.hold_end_ms + 140.0, &item, &cfg, 0, 24, false);
        assert!(a.is_scrambled && b.is_scrambled);
        assert_eq!(a.scramble_char, b.scramble_char);
    }
}

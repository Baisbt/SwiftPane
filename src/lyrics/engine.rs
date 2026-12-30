//! Pure lyric timeline + per-glyph motion core, ported from foo_limbus_lyrics.
//! No Win32, no Direct2D, no global state: everything is a function of positionMs.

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
        260.0 / f64::from(self.enter_speed.max(0.25))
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
    pub halo_opacity: f32,
    pub is_scrambled: bool,
    pub scramble_char: char,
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
    let mut raw: Vec<RawEntry> = Vec::new();
    let mut order = 0usize;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || !trimmed.starts_with('[') {
            continue;
        }
        let mut stamps: Vec<f64> = Vec::new();
        let mut rest = trimmed;
        while rest.starts_with('[') {
            let Some(end) = rest.find(']') else { break };
            let inside = &rest[1..end];
            let Some(ms) = parse_timestamp(inside) else { break };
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
    LyricDocument { lines }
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
            let last_word_start = lines[i].words.last().map(|w| w.start_ms).unwrap_or(lines[i].start_ms);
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

fn parse_translation_entries(text: &str) -> Vec<(f64, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let l = line.trim();
        if !l.starts_with('[') {
            continue;
        }
        let Some(end) = l.find(']') else { continue };
        let Some(ms) = parse_timestamp(&l[1..end]) else { continue };
        let txt = l[end + 1..].trim();
        if !txt.is_empty() {
            out.push((ms, txt.to_string()));
        }
    }
    out
}

/// Parses Soda Music KRC (`[start,duration]<offset,duration,0>word ...`) plus optional LRC translation.
pub fn parse_krc(krc: &str, translation_lrc: Option<&str>) -> LyricDocument {
    let translations = translation_lrc
        .map(parse_translation_entries)
        .unwrap_or_default();
    let mut lines: Vec<LyricLine> = Vec::new();
    for raw_line in krc.lines() {
        let l = raw_line.trim();
        if !l.starts_with('[') {
            continue;
        }
        let Some(end) = l.find(']') else { continue };
        let header = &l[1..end];
        let mut hp = header.split(',');
        let (Some(a), Some(b)) = (hp.next(), hp.next()) else { continue };
        let (Ok(start_ms), Ok(dur_ms)) = (a.trim().parse::<f64>(), b.trim().parse::<f64>()) else {
            continue;
        };
        if dur_ms <= 0.0 {
            continue;
        }
        let body = &l[end + 1..];
        let mut words: Vec<WordTiming> = Vec::new();
        let mut rest = body;
        while let Some(lt) = rest.find('<') {
            let Some(gt_rel) = rest[lt..].find('>') else { break };
            let gt = lt + gt_rel;
            let tag = &rest[lt + 1..gt];
            let mut tp = tag.split(',');
            let off: f64 = tp.next().and_then(|s| s.trim().parse().ok()).unwrap_or(0.0);
            let dur: f64 = tp.next().and_then(|s| s.trim().parse().ok()).unwrap_or(0.0);
            let text_start = gt + 1;
            let next_lt = rest[text_start..]
                .find('<')
                .map(|p| text_start + p)
                .unwrap_or(rest.len());
            let text = &rest[text_start..next_lt];
            if !text.is_empty() {
                words.push(WordTiming {
                    start_ms: start_ms + off,
                    end_ms: start_ms + off + dur.max(10.0),
                    text: text.to_string(),
                });
            }
            rest = &rest[next_lt..];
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

        let secondary = translations
            .iter()
            .filter(|(ts, _)| (ts - start_ms).abs() <= 120.0)
            .min_by(|x, y| {
                (x.0 - start_ms)
                    .abs()
                    .partial_cmp(&(y.0 - start_ms).abs())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(_, t)| t.clone())
            .unwrap_or_default();

        let idx = lines.len() as i32;
        let seed = fnv1a32(
            format!(
                "{}|{}|{}",
                idx,
                start_ms.round() as i64,
                primary
            )
            .as_bytes(),
        );
        lines.push(LyricLine {
            start_ms,
            sing_end_ms: start_ms + dur_ms,
            end_ms: start_ms + dur_ms,
            primary_text: primary,
            secondary_text: secondary,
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
    LyricDocument { lines }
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

/// True while every active line is fully entered and still holding with no shake
/// motion, so redrawing the same frame would be wasted work.
pub fn hold_is_static(active: &[ActiveLine], position_ms: f64, cfg: &MotionConfig) -> bool {
    if cfg.shake_frequency > 0.0 || active.is_empty() {
        return false;
    }
    let enter_dur = cfg.enter_duration_ms();
    active.iter().all(|item| {
        let line = item.line;
        let entered_by = if line.is_enhanced_lrc {
            line.sing_end_ms + enter_dur
        } else {
            line.start_ms + 1700.0
        };
        position_ms >= entered_by && position_ms < item.hold_end_ms
    })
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
pub fn glyph_state(
    position_ms: f64,
    item: &ActiveLine,
    cfg: &MotionConfig,
    glyph_index: usize,
    total_glyphs: usize,
    is_secondary: bool,
) -> GlyphState {
    let line = item.line;
    let mut state = GlyphState {
        scale: 1.0,
        ..Default::default()
    };

    let enter_dur = cfg.enter_duration_ms().max(1.0);
    let total_exit_dur = (item.visible_end_ms - item.hold_end_ms).max(1.0);
    let active_span = (item.hold_end_ms - line.start_ms).max(150.0);

    let mut char_enter_start = line.start_ms;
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
            let max_safe = (item.hold_end_ms - enter_dur - 40.0).max(line.start_ms);
            char_enter_start = word_start.clamp(line.start_ms, max_safe);
        } else {
            char_enter_start = linear_start;
        }
    }

    let enter_p = ((position_ms - char_enter_start) / enter_dur).clamp(0.0, 1.0);
    let enter_ease = ease_out_cubic(enter_p);

    let mut char_exit_start = item.hold_end_ms;
    let mut char_exit_dur = total_exit_dur;
    if cfg.animation_mode != AnimationMode::Classic {
        let ratio = if total_glyphs > 1 {
            glyph_index as f64 / (total_glyphs - 1) as f64
        } else {
            0.0
        };
        char_exit_start = item.hold_end_ms + ratio * 0.38 * total_exit_dur;
        char_exit_dur = (total_exit_dur * 0.62).max(1.0);
    }
    let exit_p = ((position_ms - char_exit_start) / char_exit_dur).clamp(0.0, 1.0);

    if enter_p <= 0.001 || exit_p >= 0.999 {
        return GlyphState::default();
    }

    let lane_salt: u64 = if is_secondary {
        0xD6E8_FEB8_6659_FD93
    } else {
        0xA076_1D64_78BD_642F
    };
    let seed = line.deterministic_seed;
    let ph1 = hash_unit(seed, glyph_index, lane_salt ^ 1) * 2.0 * std::f32::consts::PI;
    let ph2 = hash_unit(seed, glyph_index, lane_salt ^ 2) * 2.0 * std::f32::consts::PI;
    let ph3 = hash_unit(seed, glyph_index, lane_salt ^ 3) * 2.0 * std::f32::consts::PI;
    let ph4 = hash_unit(seed, glyph_index, lane_salt ^ 4) * 2.0 * std::f32::consts::PI;
    let h_drift = hash_signed(seed, glyph_index, lane_salt ^ 5);
    let h_rot_sign = if hash_unit(seed, glyph_index, lane_salt ^ 6) >= 0.5 {
        1.0
    } else {
        -1.0
    };
    let h_rot_mag = hash_unit(seed, glyph_index, lane_salt ^ 7);

    let sec_scale = if is_secondary { 0.65 } else { 1.0 };
    let bounce = if cfg.shake_frequency > 0.0 { cfg.bounce_strength * sec_scale } else { 0.0 };
    let shake_freq = cfg.shake_frequency.clamp(0.0, 3.0);
    let time_sec = (position_ms * 0.001) as f32;
    let hold_weight = (enter_p * (1.0 - exit_p)) as f32;

    match cfg.animation_mode {
        AnimationMode::Classic => {
            state.offset_y = (1.0 - enter_ease) * -10.0;
            state.offset_y +=
                (time_sec * 4.2 * shake_freq + glyph_index as f32 * 0.45).sin() * 2.2 * bounce * hold_weight;
            state.offset_y += exit_p as f32 * 14.0;
            state.scale = 0.94 + 0.06 * enter_ease;
            state.opacity = enter_ease * (1.0 - smoothstep(0.0, 1.0, exit_p) as f32);
        }
        AnimationMode::RippleWave => {
            state.offset_y = (1.0 - enter_ease) * 16.0;
            state.offset_y +=
                (time_sec * 5.8 * shake_freq - glyph_index as f32 * 0.52).sin() * 6.2 * bounce * hold_weight;
            state.offset_y -= exit_p as f32 * 6.0;
            state.scale = (0.78 + 0.22 * enter_ease) * (1.0 - 0.12 * exit_p as f32);
            state.opacity = enter_ease * (1.0 - smoothstep(0.05, 1.0, exit_p) as f32);
        }
        AnimationMode::RippleShake => {
            state.scale = (0.72 + 0.28 * enter_ease) * (1.0 - 0.14 * exit_p as f32);
            let jitter_x = ((time_sec * 22.0 * shake_freq + ph1).sin()
                + 0.6 * (time_sec * 37.0 * shake_freq + ph2).cos())
                * 1.45;
            let jitter_y = ((time_sec * 29.0 * shake_freq + ph3).cos()
                + 0.6 * (time_sec * 43.0 * shake_freq + ph4).sin())
                * 1.45;
            state.offset_x = jitter_x * bounce * hold_weight;
            state.offset_y = (1.0 - enter_ease) * 8.0 + jitter_y * bounce * hold_weight;
            state.rotation_deg =
                (time_sec * 18.0 * shake_freq + ph1).sin() * 1.5 * bounce * hold_weight;
            state.opacity = enter_ease * (1.0 - smoothstep(0.05, 1.0, exit_p) as f32);
        }
        AnimationMode::FallWave => {
            state.offset_y = (1.0 - enter_ease) * 16.0;
            state.offset_y +=
                (time_sec * 5.8 * shake_freq - glyph_index as f32 * 0.52).sin() * 6.0 * bounce * hold_weight;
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
            let jitter_x = ((time_sec * 21.0 * shake_freq + ph1).sin()
                + 0.65 * (time_sec * 35.0 * shake_freq + ph2).cos())
                * 1.55;
            let jitter_y = ((time_sec * 27.0 * shake_freq + ph3).cos()
                + 0.65 * (time_sec * 41.0 * shake_freq + ph4).sin())
                * 1.55;
            state.offset_x = jitter_x * bounce * hold_weight;
            state.offset_y = (1.0 - enter_ease) * 10.0 + jitter_y * bounce * hold_weight;
            state.rotation_deg =
                (time_sec * 16.0 * shake_freq + ph2).sin() * 1.8 * bounce * hold_weight;
            let ex = exit_p as f32;
            state.offset_y += ex * ex * cfg.fall_distance_px * sec_scale;
            state.offset_x += h_drift * 14.0 * ex * sec_scale;
            state.rotation_deg += h_rot_sign * (8.0 + 18.0 * h_rot_mag) * ex;
            state.scale *= 1.0 - 0.08 * ex;
            state.opacity = enter_ease * (1.0 - smoothstep(0.28, 1.0, exit_p) as f32);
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
        assert!(evaluate(&doc, 7949.0, &cfg).iter().any(|a| a.line.line_index == 0));
        assert!(evaluate(&doc, 7950.0, &cfg).is_empty());
    }

    #[test]
    fn static_hold_detection_only_applies_without_shake() {
        let first = KRC.lines().next().unwrap();
        let doc = parse_krc(first, None);
        let mut cfg = MotionConfig::default();
        let active = evaluate(&doc, 3200.0, &cfg);
        assert_eq!(active.len(), 1);
        assert!(!hold_is_static(&active, 3200.0, &cfg));
        cfg.shake_frequency = 0.0;
        assert!(hold_is_static(&active, 3200.0, &cfg));
        assert!(!hold_is_static(&active, 3650.0, &cfg));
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

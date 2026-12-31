use windows::Data::Json::JsonObject;
use windows::core::HSTRING;

const KEY: [u8; 16] = [
    64, 71, 97, 119, 94, 50, 116, 71, 81, 54, 49, 45, 206, 210, 110, 105,
];

pub(super) fn decode(bytes: &[u8], max_output: usize) -> Option<String> {
    if bytes.len() <= 4 || !bytes.starts_with(b"krc1") {
        return None;
    }
    let mut payload = Vec::with_capacity(bytes.len() - 4);
    payload.extend(
        bytes[4..]
            .iter()
            .enumerate()
            .map(|(index, byte)| byte ^ KEY[index % KEY.len()]),
    );
    let output = inflate_zlib(&payload, max_output)?;
    String::from_utf8(output)
        .ok()
        .map(|text| text.trim_start_matches('\u{feff}').to_string())
}

pub(super) fn translation_lrc(krc: &str) -> Option<String> {
    let encoded = krc.lines().find_map(|line| {
        line.trim()
            .strip_prefix("[language:")
            .and_then(|value| value.strip_suffix(']'))
    })?;
    let json = base64(encoded.trim())?;
    let json = String::from_utf8(json).ok()?;
    let object = JsonObject::Parse(&HSTRING::from(json)).ok()?;
    let content = object.GetNamedArray(&"content".into()).ok()?;
    let mut best: Option<(u8, Vec<String>)> = None;
    for index in 0..content.Size().ok()?.min(8) {
        let Ok(item) = content.GetObjectAt(index) else {
            continue;
        };
        let language = item
            .GetNamedNumber(&"language".into())
            .ok()
            .map(|value| value as u32)
            .unwrap_or_default();
        let kind = item
            .GetNamedNumber(&"type".into())
            .ok()
            .map(|value| value as u32)
            .unwrap_or_default();
        let Ok(rows) = item.GetNamedArray(&"lyricContent".into()) else {
            continue;
        };
        let mut lines = Vec::with_capacity(rows.Size().unwrap_or(0).min(4096) as usize);
        let mut populated = false;
        for row in 0..rows.Size().unwrap_or(0).min(4096) {
            let Ok(parts) = rows.GetArrayAt(row) else {
                lines.push(String::new());
                continue;
            };
            let mut text = String::new();
            for part in 0..parts.Size().unwrap_or(0).min(16) {
                if let Ok(value) = parts.GetStringAt(part) {
                    text.push_str(&value.to_string_lossy());
                }
            }
            populated |= !text.trim().is_empty();
            lines.push(text.replace(['\r', '\n'], " "));
        }
        if !populated {
            continue;
        }
        let rank = (if language == 0 { 0 } else { 2 }) + u8::from(kind != 1);
        if best.as_ref().is_none_or(|(other, _)| rank < *other) {
            best = Some((rank, lines));
        }
    }
    let (_, rows) = best?;
    let timings: Vec<f64> = krc
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let header = line.strip_prefix('[')?.split_once(']')?.0;
            let (start, duration) = header.split_once(',')?;
            let start = start.trim().parse::<f64>().ok()?;
            let duration = duration.trim().parse::<f64>().ok()?;
            (start.is_finite() && start >= 0. && duration.is_finite() && duration > 0.)
                .then_some(start)
        })
        .collect();
    let mut translation = String::new();
    for (start, text) in timings.into_iter().zip(rows) {
        if text.trim().is_empty() {
            continue;
        }
        let total_cs = (start / 10.).round().max(0.) as u64;
        let minutes = total_cs / 6000;
        let seconds = total_cs / 100 % 60;
        let centiseconds = total_cs % 100;
        translation.push_str(&format!(
            "[{minutes:02}:{seconds:02}.{centiseconds:02}]{}\n",
            text.trim()
        ));
    }
    (!translation.is_empty()).then_some(translation)
}

pub(super) fn base64(text: &str) -> Option<Vec<u8>> {
    let mut output = Vec::with_capacity(text.len() / 4 * 3);
    let mut bits = 0u32;
    let mut count = 0u8;
    for byte in text.bytes() {
        if byte == b'=' {
            break;
        }
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b' ' | b'\t' | b'\r' | b'\n' => continue,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            output.push((bits >> count) as u8);
            bits &= (1 << count) - 1;
        }
        if output.len() > 4 * 1024 * 1024 {
            return None;
        }
    }
    Some(output)
}

struct Bits<'a> {
    data: &'a [u8],
    next: usize,
    bits: u64,
    count: u8,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            next: 0,
            bits: 0,
            count: 0,
        }
    }

    fn take(&mut self, count: u8) -> Option<u32> {
        while self.count < count {
            let byte = *self.data.get(self.next)?;
            self.next += 1;
            self.bits |= u64::from(byte) << self.count;
            self.count += 8;
        }
        let mask = if count == 32 {
            u64::from(u32::MAX)
        } else {
            (1u64 << count) - 1
        };
        let value = (self.bits & mask) as u32;
        self.bits >>= count;
        self.count -= count;
        Some(value)
    }

    fn align(&mut self) {
        let discard = self.count % 8;
        self.bits >>= discard;
        self.count -= discard;
    }
}

struct Huffman {
    table: Vec<Vec<Option<u16>>>,
    max_bits: usize,
}

impl Huffman {
    fn new(lengths: &[u8]) -> Option<Self> {
        let max_bits = usize::from(*lengths.iter().max()?);
        if max_bits == 0 || max_bits > 15 {
            return None;
        }
        let mut counts = [0u32; 16];
        for &length in lengths {
            if usize::from(length) > max_bits {
                return None;
            }
            if length > 0 {
                counts[usize::from(length)] += 1;
            }
        }
        let mut next_code = [0u32; 16];
        let mut code = 0u32;
        for bits in 1..=max_bits {
            code = (code + counts[bits - 1]) << 1;
            if code + counts[bits] > (1u32 << bits) {
                return None;
            }
            next_code[bits] = code;
        }
        let mut table: Vec<Vec<Option<u16>>> = (0..=max_bits)
            .map(|bits| vec![None; 1usize << bits])
            .collect();
        for (symbol, &length) in lengths.iter().enumerate() {
            if length == 0 {
                continue;
            }
            let length = usize::from(length);
            let code = next_code[length] as usize;
            if code >= table[length].len() {
                return None;
            }
            table[length][code] = u16::try_from(symbol).ok();
            next_code[length] += 1;
        }
        Some(Self { table, max_bits })
    }

    fn read(&self, bits: &mut Bits<'_>) -> Option<u16> {
        let mut code = 0usize;
        for length in 1..=self.max_bits {
            code = (code << 1) | bits.take(1)? as usize;
            if let Some(Some(symbol)) = self.table[length].get(code) {
                return Some(*symbol);
            }
        }
        None
    }
}

fn fixed_trees() -> (Huffman, Huffman) {
    let mut literal = [0u8; 288];
    literal[..144].fill(8);
    literal[144..256].fill(9);
    literal[256..280].fill(7);
    literal[280..].fill(8);
    let distance = [5u8; 32];
    (
        Huffman::new(&literal).expect("fixed literal tree"),
        Huffman::new(&distance).expect("fixed distance tree"),
    )
}

fn dynamic_trees(bits: &mut Bits<'_>) -> Option<(Huffman, Huffman)> {
    let literal_count = bits.take(5)? as usize + 257;
    let distance_count = bits.take(5)? as usize + 1;
    let code_count = bits.take(4)? as usize + 4;
    if literal_count > 286 || distance_count > 32 {
        return None;
    }
    const ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    let mut code_lengths = [0u8; 19];
    for &slot in &ORDER[..code_count] {
        code_lengths[slot] = bits.take(3)? as u8;
    }
    let code_tree = Huffman::new(&code_lengths)?;
    let mut lengths = Vec::with_capacity(literal_count + distance_count);
    while lengths.len() < literal_count + distance_count {
        match code_tree.read(bits)? {
            value @ 0..=15 => lengths.push(value as u8),
            16 => {
                let previous = *lengths.last()?;
                let repeat = 3 + bits.take(2)? as usize;
                if lengths.len() + repeat > literal_count + distance_count {
                    return None;
                }
                lengths.extend(std::iter::repeat_n(previous, repeat));
            }
            17 => {
                let repeat = 3 + bits.take(3)? as usize;
                if lengths.len() + repeat > literal_count + distance_count {
                    return None;
                }
                lengths.extend(std::iter::repeat_n(0, repeat));
            }
            18 => {
                let repeat = 11 + bits.take(7)? as usize;
                if lengths.len() + repeat > literal_count + distance_count {
                    return None;
                }
                lengths.extend(std::iter::repeat_n(0, repeat));
            }
            _ => return None,
        }
    }
    if lengths.get(256).copied().unwrap_or_default() == 0 {
        return None;
    }
    let literal = Huffman::new(&lengths[..literal_count])?;
    let distance = if lengths[literal_count..].iter().any(|&length| length > 0) {
        Huffman::new(&lengths[literal_count..])?
    } else {
        Huffman {
            table: vec![vec![]; 1],
            max_bits: 0,
        }
    };
    Some((literal, distance))
}

fn inflate_zlib(data: &[u8], max_output: usize) -> Option<Vec<u8>> {
    if data.len() < 6 {
        return None;
    }
    let method = data[0];
    let flags = data[1];
    if method & 0x0f != 8
        || method >> 4 > 7
        || (u16::from(method) * 256 + u16::from(flags)) % 31 != 0
        || flags & 0x20 != 0
    {
        return None;
    }
    let mut bits = Bits::new(&data[2..]);
    let mut output = Vec::new();
    loop {
        let last = bits.take(1)? != 0;
        let kind = bits.take(2)?;
        match kind {
            0 => {
                bits.align();
                let length = bits.take(16)? as usize;
                let complement = bits.take(16)? as usize;
                if length ^ 0xffff != complement || output.len() + length > max_output {
                    return None;
                }
                for _ in 0..length {
                    output.push(bits.take(8)? as u8);
                }
            }
            1 | 2 => {
                let (literal, distance) = if kind == 1 {
                    fixed_trees()
                } else {
                    dynamic_trees(&mut bits)?
                };
                inflate_block(&mut bits, &literal, &distance, &mut output, max_output)?;
            }
            _ => return None,
        }
        if last {
            break;
        }
    }
    bits.align();
    let expected = ((bits.take(8)? as u32) << 24)
        | ((bits.take(8)? as u32) << 16)
        | ((bits.take(8)? as u32) << 8)
        | bits.take(8)?;
    (adler32(&output) == expected).then_some(output)
}

fn inflate_block(
    bits: &mut Bits<'_>,
    literal: &Huffman,
    distance: &Huffman,
    output: &mut Vec<u8>,
    max_output: usize,
) -> Option<()> {
    const LENGTH_BASE: [usize; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const LENGTH_EXTRA: [u8; 29] = [
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
    ];
    const DISTANCE_BASE: [usize; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
        2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
    ];
    const DISTANCE_EXTRA: [u8; 30] = [
        0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
        13, 13,
    ];
    loop {
        match literal.read(bits)? {
            symbol @ 0..=255 => {
                if output.len() >= max_output {
                    return None;
                }
                output.push(symbol as u8);
            }
            256 => return Some(()),
            symbol @ 257..=285 => {
                let slot = usize::from(symbol - 257);
                let length = LENGTH_BASE[slot] + bits.take(LENGTH_EXTRA[slot])? as usize;
                let code = distance.read(bits)?;
                if code > 29 {
                    return None;
                }
                let slot = usize::from(code);
                let distance = DISTANCE_BASE[slot] + bits.take(DISTANCE_EXTRA[slot])? as usize;
                if distance == 0 || distance > output.len() || output.len() + length > max_output {
                    return None;
                }
                for _ in 0..length {
                    let byte = output[output.len() - distance];
                    output.push(byte);
                }
            }
            _ => return None,
        }
    }
}

fn adler32(data: &[u8]) -> u32 {
    let mut a = 1u32;
    let mut b = 0u32;
    for &byte in data {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inflates_zlib_and_adler_checksum() {
        let zlib = [
            0x78, 0x9c, 0xcb, 0x48, 0xcd, 0xc9, 0xc9, 0x07, 0x00, 0x06, 0x2c, 0x02, 0x15,
        ];
        assert_eq!(
            inflate_zlib(&zlib, 16).as_deref(),
            Some(b"hello".as_slice())
        );
        assert!(inflate_zlib(&zlib, 4).is_none());
        let mut corrupt = zlib;
        corrupt[10] ^= 1;
        assert!(inflate_zlib(&corrupt, 16).is_none());
    }

    #[test]
    fn decrypts_krc1_container() {
        let zlib = [
            0x78, 0x9c, 0xcb, 0x48, 0xcd, 0xc9, 0xc9, 0x07, 0x00, 0x06, 0x2c, 0x02, 0x15,
        ];
        let mut file = b"krc1".to_vec();
        file.extend(
            zlib.iter()
                .enumerate()
                .map(|(index, byte)| byte ^ KEY[index % KEY.len()]),
        );
        assert_eq!(decode(&file, 16).as_deref(), Some("hello"));
    }

    #[test]
    fn embeds_kugou_language_rows_at_original_line_times() {
        let json = r#"{"content":[{"language":0,"type":1,"lyricContent":[[""],["你好"],["下一句"]]}],"version":1}"#;
        let krc = format!(
            "[ar:甲]\n[0,500]<0,500,0>\n[1000,800]<0,800,0>Hello\n[2500,900]<0,900,0>Next\n[language:{}]\n",
            encode_base64(json.as_bytes())
        );
        let lrc = translation_lrc(&krc).unwrap();
        assert!(lrc.contains("[00:01.00]你好"));
        assert!(lrc.contains("[00:02.50]下一句"));
        assert!(!lrc.contains("00:00.00"));
    }

    fn encode_base64(bytes: &[u8]) -> String {
        const ALPHABET: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut output = String::new();
        for chunk in bytes.chunks(3) {
            let value = (u32::from(chunk[0]) << 16)
                | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
                | u32::from(*chunk.get(2).unwrap_or(&0));
            output.push(ALPHABET[(value >> 18 & 63) as usize] as char);
            output.push(ALPHABET[(value >> 12 & 63) as usize] as char);
            output.push(if chunk.len() > 1 {
                ALPHABET[(value >> 6 & 63) as usize] as char
            } else {
                '='
            });
            output.push(if chunk.len() > 2 {
                ALPHABET[(value & 63) as usize] as char
            } else {
                '='
            });
        }
        output
    }
}

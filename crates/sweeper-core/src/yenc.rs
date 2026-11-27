//! yEnc decoding (http://www.yenc.org/yenc-draft.1.3.txt).

use std::collections::HashMap;

/// One decoded yEnc part.
#[derive(Debug, Clone)]
pub struct YEncPart {
    pub name: String,
    /// Size of the whole file, from `=ybegin size=`.
    pub file_size: i64,
    pub part: Option<i64>,
    /// Zero-based byte offset of this part within the file (`=ypart begin=` is one-based).
    pub offset: i64,
    pub data: Vec<u8>,
    /// The part's CRC32 from `=yend pcrc32=` (or `crc32=` for single-part posts), if the poster sent one.
    pub expected_crc: Option<u32>,
    pub actual_crc: u32,
    /// The part size from `=yend size=`.
    pub expected_size: Option<usize>,
}

impl YEncPart {
    /// The part decoded to the size the trailer announces and, when the poster sent one, the right CRC.
    /// Posts without `pcrc32` are only checked by size, which still catches truncated articles.
    pub fn is_intact(&self) -> bool {
        self.expected_size.is_none_or(|s| s == self.data.len()) && self.expected_crc.is_none_or(|c| c == self.actual_crc)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum YEncError {
    MissingHeader,
    MissingTrailer,
    /// The part claims bytes beyond the end of the file (`begin=` or its length past `size=`).
    OutOfRange,
}

impl std::fmt::Display for YEncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            YEncError::MissingHeader => "missing =ybegin header",
            YEncError::MissingTrailer => "missing =yend trailer",
            YEncError::OutOfRange => "part lies outside the file",
        })
    }
}

impl std::error::Error for YEncError {}

/// Decodes an article body that has already been dot-unstuffed by the NNTP layer.
pub fn decode(bytes: &[u8]) -> Result<YEncPart, YEncError> {
    let mut cursor = 0;
    // Skip anything before =ybegin (some posters prepend text).
    let begin_line = next_line(bytes, &mut cursor, Some("=ybegin ")).ok_or(YEncError::MissingHeader)?;
    let header = keywords(&begin_line);
    let mut offset = 0i64;
    let saved = cursor;
    match next_line(bytes, &mut cursor, None) {
        Some(line) if line.starts_with("=ypart ") => {
            let begin = keywords(&line).get("begin").and_then(|b| b.parse::<i64>().ok()).unwrap_or(1);
            offset = (begin - 1).max(0);
        }
        _ => cursor = saved,
    }

    let (out, trailer_at) = decode_body(bytes, cursor);
    let trailer = trailer_at
        .and_then(|mut c| next_line(bytes, &mut c, None))
        .map(|l| keywords(&l))
        .ok_or(YEncError::MissingTrailer)?;
    let written = out.len();
    let file_size = header.get("size").and_then(|s| s.parse::<i64>().ok());
    // A garbled or hostile `begin=` would otherwise write far past the end and leave a huge sparse file.
    if file_size.is_some_and(|size| offset.saturating_add(written as i64) > size) {
        return Err(YEncError::OutOfRange);
    }

    let actual_crc = crc32fast::hash(&out);
    let expected_crc = trailer
        .get("pcrc32")
        .or_else(|| if header.contains_key("part") { None } else { trailer.get("crc32") })
        .and_then(|c| u32::from_str_radix(c.trim(), 16).ok());
    Ok(YEncPart {
        name: header.get("name").cloned().unwrap_or_default(),
        file_size: file_size.unwrap_or(written as i64),
        part: header.get("part").and_then(|p| p.parse().ok()),
        offset,
        data: out,
        expected_crc,
        actual_crc,
        expected_size: trailer.get("size").and_then(|s| s.parse().ok()),
    })
}

/// Decodes the data lines starting at `start`. Returns the bytes and where the `=yend` line starts.
fn decode_body(bytes: &[u8], start: usize) -> (Vec<u8>, Option<usize>) {
    let mut out = vec![0u8; bytes.len() - start];
    let mut written = 0;
    let mut i = start;
    let mut at_line_start = true;
    while i < bytes.len() {
        // Plain bytes come in long runs between line breaks and escapes; decoding a whole run at once
        // lets the compiler vectorize it.
        let special = memchr::memchr3(b'=', b'\r', b'\n', &bytes[i..]).map_or(bytes.len(), |p| i + p);
        if special > i {
            let run = &bytes[i..special];
            for (o, b) in out[written..written + run.len()].iter_mut().zip(run) {
                *o = b.wrapping_sub(42);
            }
            written += run.len();
            at_line_start = false;
            i = special;
            if i == bytes.len() {
                break;
            }
        }
        match bytes[i] {
            b'\r' => {
                i += 1;
                at_line_start = false;
            }
            b'\n' => {
                i += 1;
                at_line_start = true;
            }
            _ => {
                if at_line_start && i + 4 < bytes.len() && &bytes[i + 1..i + 5] == b"yend" {
                    out.truncate(written);
                    return (out, Some(i));
                }
                if i + 1 < bytes.len() {
                    out[written] = bytes[i + 1].wrapping_sub(106); // 64 + 42
                    written += 1;
                }
                i += 2;
                at_line_start = false;
            }
        }
    }
    out.truncate(written);
    (out, None)
}

/// Parses `key=value` pairs. `name=` is always last and runs to the end of the line, spaces included.
fn keywords(line: &str) -> HashMap<String, String> {
    let mut result = HashMap::new();
    let mut rest = line;
    if let Some(pos) = rest.find(" name=") {
        result.insert("name".to_string(), rest[pos + 6..].trim().to_string());
        rest = &rest[..pos];
    }
    for token in rest.split(' ').filter(|t| !t.is_empty()) {
        if let Some((k, v)) = token.split_once('=') {
            result.insert(k.to_string(), v.to_string());
        }
    }
    result
}

fn next_line(bytes: &[u8], cursor: &mut usize, prefix: Option<&str>) -> Option<String> {
    while *cursor < bytes.len() {
        let start = *cursor;
        let end = memchr::memchr(b'\n', &bytes[start..]).map_or(bytes.len(), |p| start + p);
        let mut line_end = end;
        if line_end > start && bytes[line_end - 1] == b'\r' {
            line_end -= 1;
        }
        let line = String::from_utf8_lossy(&bytes[start..line_end]).into_owned();
        *cursor = (end + 1).min(bytes.len());
        match prefix {
            None => return Some(line),
            Some(p) if line.starts_with(p) => return Some(line),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use sweeper_testkit::{crc32, random_data, yenc_encode};

    #[test]
    fn round_trips_every_byte_value_with_crc() {
        let data: Vec<u8> = (0..4096u32).map(|i| (i.wrapping_mul(7)) as u8).collect();
        let encoded = yenc_encode(&data, "file name with spaces.bin", 10_000, Some(2), Some(3), 4096, Some(crc32(&data)));
        let part = decode(&encoded).unwrap();
        assert_eq!(part.data, data);
        assert_eq!(part.name, "file name with spaces.bin");
        assert_eq!(part.offset, 4096);
        assert_eq!(part.file_size, 10_000);
        assert_eq!(part.part, Some(2));
        assert!(part.is_intact());
    }

    /// The byte-by-byte loop `decode_body` replaced; both must agree on every input.
    fn decode_body_reference(bytes: &[u8], start: usize) -> (Vec<u8>, Option<usize>) {
        let mut out = Vec::new();
        let mut i = start;
        let mut at_line_start = true;
        while i < bytes.len() {
            let b = bytes[i];
            if at_line_start && b == b'=' && i + 4 < bytes.len() && &bytes[i + 1..i + 5] == b"yend" {
                return (out, Some(i));
            }
            match b {
                b'\r' => i += 1,
                b'\n' => {
                    at_line_start = true;
                    i += 1;
                    continue;
                }
                b'=' => {
                    if i + 1 < bytes.len() {
                        out.push(bytes[i + 1].wrapping_sub(106));
                    }
                    i += 2;
                }
                _ => {
                    out.push(b.wrapping_sub(42));
                    i += 1;
                }
            }
            at_line_start = false;
        }
        (out, None)
    }

    #[test]
    fn decode_body_matches_the_byte_by_byte_loop() {
        // Bare LF, CR without LF, escapes at the very end, "=yend" inside a line and at a line start.
        let alphabet = b"=\r\nyendab";
        for seed in 0..5000u64 {
            let len = (seed % 40) as usize;
            let data: Vec<u8> = random_data(len, seed).iter().map(|b| alphabet[(*b as usize) % alphabet.len()]).collect();
            for start in 0..=data.len().min(2) {
                assert_eq!(decode_body(&data, start), decode_body_reference(&data, start), "{:?}", String::from_utf8_lossy(&data));
            }
        }
    }

    #[test]
    fn rejects_parts_outside_the_file() {
        let data = random_data(1000, 42);
        let fits = yenc_encode(&data, "a.bin", 3000, Some(3), Some(3), 2000, None);
        assert!(decode(&fits).is_ok());
        let past_the_end = yenc_encode(&data, "a.bin", 3000, Some(3), Some(3), 2001, None);
        assert_eq!(decode(&past_the_end).unwrap_err(), YEncError::OutOfRange);
        let huge = yenc_encode(&data, "a.bin", 3000, Some(2), Some(3), 1 << 50, None);
        assert_eq!(decode(&huge).unwrap_err(), YEncError::OutOfRange);
    }

    #[test]
    fn detects_crc_mismatch() {
        let data = random_data(1000, 42);
        let encoded = yenc_encode(&data, "a.bin", 1000, None, None, 0, Some(0xDEADBEEF));
        assert!(!decode(&encoded).unwrap().is_intact());
        let encoded = yenc_encode(&data, "a.bin", 1000, None, None, 0, None);
        assert!(decode(&encoded).unwrap().is_intact());
    }

    #[test]
    fn rejects_non_yenc_bodies() {
        assert_eq!(decode(b"hello\r\nworld\r\n").unwrap_err(), YEncError::MissingHeader);
        assert_eq!(decode(b"=ybegin line=128 size=3 name=x\r\nabc\r\n").unwrap_err(), YEncError::MissingTrailer);
    }

    #[test]
    fn flags_truncated_parts_without_crc() {
        let data = random_data(1000, 42);
        let encoded = yenc_encode(&data, "a.bin", 1000, None, None, 0, None);
        // Claim 1200 bytes in the trailer: the part arrived short.
        let trailer_start = encoded.windows(5).position(|w| w == b"=yend").unwrap();
        let mut patched = encoded[..trailer_start].to_vec();
        patched.extend_from_slice(b"=yend size=1200 crc32=\r\n");
        assert!(!decode(&patched).unwrap().is_intact());
    }
}

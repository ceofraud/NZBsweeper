//! `.nzb` parsing: metadata from `<head>` plus one entry per `<file>`.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use chrono::{DateTime, Utc};
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use regex::Regex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub number: i64,
    pub bytes: i64,
    pub message_id: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NzbFile {
    pub subject: String,
    pub poster: String,
    pub date: Option<DateTime<Utc>>,
    pub groups: Vec<String>,
    pub segments: Vec<Segment>,
}

impl NzbFile {
    /// Best guess at the real filename, taken from the subject the way posters format it.
    pub fn file_name(&self) -> String {
        file_name_from_subject(&self.subject)
    }

    pub fn total_bytes(&self) -> i64 {
        self.segments.iter().map(|s| s.bytes).sum()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct NzbDocument {
    pub meta: HashMap<String, String>,
    pub files: Vec<NzbFile>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NzbError {
    Invalid(String),
    Download(String),
}

impl std::fmt::Display for NzbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NzbError::Invalid(reason) => write!(f, "Invalid NZB: {reason}"),
            NzbError::Download(reason) => write!(f, "Could not download the NZB: {reason}"),
        }
    }
}

impl std::error::Error for NzbError {}

impl NzbDocument {
    pub fn title(&self) -> Option<&str> {
        self.meta.get("title").map(String::as_str)
    }
    pub fn password(&self) -> Option<&str> {
        self.meta.get("password").map(String::as_str)
    }
    pub fn category(&self) -> Option<&str> {
        self.meta.get("category").map(String::as_str)
    }

    pub fn parse(data: &[u8]) -> Result<NzbDocument, NzbError> {
        let mut reader = Reader::from_reader(data);
        // External entities are never resolved: quick-xml does not load DTDs.
        let mut buf = Vec::new();
        let mut parser = Parser::default();
        loop {
            match reader.read_event_into(&mut buf) {
                Ok(Event::Start(e)) => parser.start(&e),
                Ok(Event::Empty(e)) => {
                    parser.start(&e);
                    parser.end(&local_name(e.name().as_ref()));
                }
                Ok(Event::End(e)) => parser.end(&local_name(e.name().as_ref())),
                Ok(Event::Text(t)) => match t.decode() {
                    Ok(text) => parser.text.push_str(&text),
                    Err(e) => return Err(NzbError::Invalid(e.to_string())),
                },
                Ok(Event::CData(t)) => parser.text.push_str(&String::from_utf8_lossy(&t)),
                Ok(Event::GeneralRef(r)) => {
                    let name = String::from_utf8_lossy(&r).to_string();
                    match resolve_entity(&name) {
                        Some(c) => parser.text.push_str(&c),
                        None => return Err(NzbError::Invalid(format!("unknown entity &{name};"))),
                    }
                }
                Ok(Event::Eof) => break,
                Ok(_) => {}
                Err(e) => return Err(NzbError::Invalid(e.to_string())),
            }
            buf.clear();
        }
        if !parser.saw_root {
            return Err(NzbError::Invalid("missing <nzb> root element".into()));
        }
        let files: Vec<NzbFile> = parser.files.into_iter().filter(|f| !f.segments.is_empty()).collect();
        if files.is_empty() {
            return Err(NzbError::Invalid("the NZB contains no files".into()));
        }
        Ok(NzbDocument { meta: parser.meta, files })
    }
}

fn local_name(name: &[u8]) -> String {
    let name = String::from_utf8_lossy(name).to_lowercase();
    match name.rsplit_once(':') {
        Some((_, local)) => local.to_string(),
        None => name,
    }
}

fn resolve_entity(name: &str) -> Option<String> {
    match name {
        "lt" => Some("<".into()),
        "gt" => Some(">".into()),
        "amp" => Some("&".into()),
        "quot" => Some("\"".into()),
        "apos" => Some("'".into()),
        _ => {
            let code = if let Some(hex) = name.strip_prefix("#x").or_else(|| name.strip_prefix("#X")) {
                u32::from_str_radix(hex, 16).ok()?
            } else {
                name.strip_prefix('#')?.parse().ok()?
            };
            char::from_u32(code).map(String::from)
        }
    }
}

fn attributes(e: &BytesStart) -> HashMap<String, String> {
    let mut result = HashMap::new();
    for attr in e.attributes().flatten() {
        let key = String::from_utf8_lossy(attr.key.local_name().as_ref()).to_string();
        let value = attr
            .unescape_value()
            .map(|v| v.into_owned())
            .unwrap_or_else(|_| String::from_utf8_lossy(&attr.value).to_string());
        result.insert(key, value);
    }
    result
}

#[derive(Default)]
struct Parser {
    meta: HashMap<String, String>,
    files: Vec<NzbFile>,
    saw_root: bool,
    current_file: Option<NzbFile>,
    current_segment: Option<(i64, i64)>,
    current_meta_type: Option<String>,
    text: String,
}

impl Parser {
    fn start(&mut self, e: &BytesStart) {
        self.text.clear();
        let attrs = attributes(e);
        match local_name(e.name().as_ref()).as_str() {
            "nzb" => self.saw_root = true,
            "meta" => self.current_meta_type = attrs.get("type").map(|t| t.to_lowercase()),
            "file" => {
                self.current_file = Some(NzbFile {
                    subject: attrs.get("subject").cloned().unwrap_or_default(),
                    poster: attrs.get("poster").cloned().unwrap_or_default(),
                    date: attrs
                        .get("date")
                        .and_then(|d| d.trim().parse::<f64>().ok())
                        .and_then(|secs| DateTime::from_timestamp(secs as i64, 0)),
                    groups: Vec::new(),
                    segments: Vec::new(),
                })
            }
            "segment" => {
                let number = attrs.get("number").and_then(|n| n.trim().parse().ok()).unwrap_or(0);
                let bytes = attrs.get("bytes").and_then(|n| n.trim().parse().ok()).unwrap_or(0);
                self.current_segment = Some((number, bytes));
            }
            _ => {}
        }
    }

    fn end(&mut self, name: &str) {
        let value = self.text.trim().to_string();
        match name {
            "meta" => {
                if let Some(kind) = self.current_meta_type.take()
                    && !value.is_empty() {
                        self.meta.insert(kind, value);
                    }
            }
            "group" => {
                if let Some(file) = self.current_file.as_mut()
                    && !value.is_empty() {
                        file.groups.push(value);
                    }
            }
            "segment" => {
                if let (Some((number, bytes)), Some(file)) = (self.current_segment.take(), self.current_file.as_mut())
                    && !value.is_empty() {
                        // Message ids hold no whitespace (RFC 5536); one wrapped over lines would also
                        // send a second command to the server and mix up the replies.
                        let id: String = value.trim_matches(['<', '>']).chars().filter(|c| !c.is_whitespace() && !c.is_control()).collect();
                        if !id.is_empty() {
                            file.segments.push(Segment { number, bytes, message_id: id });
                        }
                    }
            }
            "file" => {
                if let Some(mut file) = self.current_file.take() {
                    // Duplicate segment numbers happen in reposted NZBs; keep the first of each. Segments
                    // without a number keep their order and are only told apart by message id.
                    file.segments.sort_by_key(|s| s.number);
                    let (mut numbers, mut ids) = (HashSet::new(), HashSet::new());
                    file.segments.retain(|s| if s.number > 0 { numbers.insert(s.number) } else { ids.insert(s.message_id.clone()) });
                    self.files.push(file);
                }
            }
            _ => {}
        }
        self.text.clear();
    }
}

/// A file counter like `[3/9]` and the separator after it; everything up to the last one is the post's title.
static FILE_COUNTER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[\d+/\d+\]\s*-?\s*").unwrap());
static TRAILING_COUNTER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*\(\d+/\d+\)\s*$").unwrap());

/// Posters put the filename in quotes (`"name.r00" yEnc (1/50)`); older posts use
/// `[3/9] - name.r00 yEnc (1/50)`, `name.r00 (1/0)` or just the bare name. A name with
/// spaces stays whole (`ct Magazin - 2026-10-30.pdf (1/0)` is the file `ct Magazin - 2026-10-30.pdf`).
pub fn file_name_from_subject(subject: &str) -> String {
    if let Some(open) = subject.find('"')
        && let Some(len) = subject[open + 1..].find('"')
            && len > 0 {
                return subject[open + 1..open + 1 + len].to_string();
            }
    let mut name = subject.to_string();
    if let Some(pos) = name.to_ascii_lowercase().rfind(" yenc") {
        name.truncate(pos);
    }
    let name = TRAILING_COUNTER.replace(&name, "").into_owned();
    let name = match FILE_COUNTER.find_iter(&name).last() {
        Some(counter) => &name[counter.end()..],
        None => name.as_str(),
    };
    let name = name.trim();
    if name.is_empty() { subject.to_string() } else { name.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_files_segments_and_meta() {
        let xml = r#"<?xml version="1.0"?>
        <nzb xmlns="http://www.newzbin.com/DTD/2003/nzb">
          <head><meta type="title">Nice Title</meta><meta type="password">s3cret</meta></head>
          <file poster="p" date="1700000000" subject="Some.Post [01/10] - &quot;some.post.part01.rar&quot; yEnc (1/2)">
            <groups><group>alt.binaries.a</group><group>alt.binaries.b</group></groups>
            <segments>
              <segment bytes="200" number="2">two@x</segment>
              <segment bytes="100" number="1">&lt;one@x&gt;</segment>
              <segment bytes="100" number="1">dup@x</segment>
            </segments>
          </file>
        </nzb>"#;
        let nzb = NzbDocument::parse(xml.as_bytes()).unwrap();
        assert_eq!(nzb.title(), Some("Nice Title"));
        assert_eq!(nzb.password(), Some("s3cret"));
        assert_eq!(nzb.files.len(), 1);
        let file = &nzb.files[0];
        assert_eq!(file.file_name(), "some.post.part01.rar");
        assert_eq!(file.groups, ["alt.binaries.a", "alt.binaries.b"]);
        let ids: Vec<&str> = file.segments.iter().map(|s| s.message_id.as_str()).collect();
        assert_eq!(ids, ["one@x", "two@x"]);
        assert_eq!(file.total_bytes(), 300);
        assert_eq!(file.date.unwrap().timestamp(), 1_700_000_000);
    }

    #[test]
    fn keeps_segments_without_numbers() {
        let xml = r#"<nzb><file subject="a.bin"><segments><segment bytes="1">x@a</segment><segment bytes="1">y@a</segment><segment bytes="1">x@a</segment></segments></file></nzb>"#;
        let ids: Vec<String> = NzbDocument::parse(xml.as_bytes()).unwrap().files[0].segments.iter().map(|s| s.message_id.clone()).collect();
        assert_eq!(ids, ["x@a", "y@a"]);
    }

    #[test]
    fn message_ids_never_carry_line_breaks() {
        let xml = "<nzb><file subject=\"a.bin\"><segments><segment bytes=\"1\" number=\"1\">x@a\r\nQUIT</segment><segment bytes=\"1\" number=\"2\">&lt;y@a&gt;&#13;&#10;</segment></segments></file></nzb>";
        let ids: Vec<String> = NzbDocument::parse(xml.as_bytes()).unwrap().files[0].segments.iter().map(|s| s.message_id.clone()).collect();
        assert_eq!(ids, ["x@aQUIT", "y@a"]);
    }

    #[test]
    fn extracts_file_name_from_subject() {
        for (subject, expected) in [
            ("\"quoted.name.mkv\" yEnc (1/5)", "quoted.name.mkv"),
            ("Re: [3/9] - file.r01 yEnc (12/40)", "file.r01"),
            ("plainname.par2", "plainname.par2"),
            // A real name with spaces and a dash (an obfuscated magazine post; it stays whole).
            ("ct Magazin - 2026-10-30.pdf (1/0)", "ct Magazin - 2026-10-30.pdf"),
            ("ct.Magazin.-.2026-10-30.GERMAN.MAGAZIN.ePaper-CALiBREATED.vol0+1.par2 (1/0)", "ct.Magazin.-.2026-10-30.GERMAN.MAGAZIN.ePaper-CALiBREATED.vol0+1.par2"),
            ("Some.Post [01/10] - some.post.part01.rar yEnc (1/2)", "some.post.part01.rar"),
        ] {
            assert_eq!(file_name_from_subject(subject), expected);
        }
    }

    #[test]
    fn rejects_garbage() {
        assert!(NzbDocument::parse(b"<html></html>").is_err());
        assert!(NzbDocument::parse(b"<nzb></nzb>").is_err());
        assert!(NzbDocument::parse(b"<nzb><file").is_err());
    }
}

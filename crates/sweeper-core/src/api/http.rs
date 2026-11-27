//! A minimal HTTP/1.1 request parser: enough for the API's GET calls and multipart NZB uploads.

use std::collections::HashMap;
use std::sync::LazyLock;

use percent_encoding::percent_decode_str;
use regex::Regex;
use tokio::io::{AsyncRead, AsyncReadExt};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadedFile {
    pub file_name: String,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: String,
    pub path: String,
    pub query: HashMap<String, String>,
    /// Header names in lower case.
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
    pub form_fields: HashMap<String, String>,
    pub files: Vec<UploadedFile>,
}

pub const MAX_BODY: usize = 64 << 20;

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    memchr::memmem::find(haystack, needle)
}

impl HttpRequest {
    pub fn cookies(&self) -> HashMap<String, String> {
        let mut result = HashMap::new();
        for pair in self.headers.get("cookie").map(String::as_str).unwrap_or("").split(';') {
            if let Some((k, v)) = pair.split_once('=') {
                result.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
        result
    }

    pub async fn read<S: AsyncRead + Unpin>(stream: &mut S) -> Option<HttpRequest> {
        let mut buffer = Vec::new();
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            if let Some(header_end) = find(&buffer, b"\r\n\r\n") {
                let mut request = Self::parse_head(&buffer[..header_end])?;
                let length = content_length(&request.headers)?;
                let mut body = buffer[header_end + 4..].to_vec();
                while body.len() < length {
                    let n = stream.read(&mut chunk).await.ok()?;
                    if n == 0 {
                        return None;
                    }
                    body.extend_from_slice(&chunk[..n]);
                }
                body.truncate(length);
                request.body = body;
                request.parse_body();
                return Some(request);
            }
            if buffer.len() >= 64 * 1024 {
                return None;
            }
            let n = stream.read(&mut chunk).await.ok()?;
            if n == 0 {
                return None;
            }
            buffer.extend_from_slice(&chunk[..n]);
        }
    }

    pub fn parse_head(data: &[u8]) -> Option<HttpRequest> {
        let text = String::from_utf8_lossy(data);
        let mut lines = text.split("\r\n");
        let request_line: Vec<&str> = lines.next()?.split(' ').filter(|s| !s.is_empty()).collect();
        if request_line.len() < 2 {
            return None;
        }
        let mut headers = HashMap::new();
        for line in lines {
            if let Some((name, value)) = line.split_once(':') {
                headers.insert(name.to_lowercase(), value.trim().to_string());
            }
        }
        let target = request_line[1];
        let (path, query) = match target.split_once('?') {
            Some((p, q)) => (p, parse_query(q, false)),
            None => (target, HashMap::new()),
        };
        let path = percent_decode_str(path).decode_utf8_lossy().into_owned();
        Some(HttpRequest { method: request_line[0].to_string(), path, query, headers, ..Default::default() })
    }

    pub fn parse_body(&mut self) {
        let content_type = self.headers.get("content-type").cloned().unwrap_or_default();
        if content_type.starts_with("application/x-www-form-urlencoded") {
            self.form_fields = parse_query(&String::from_utf8_lossy(&self.body), true);
        } else if content_type.starts_with("multipart/form-data")
            && let Some(pos) = content_type.find("boundary=") {
                // `boundary=XYZ; charset=…`: the boundary ends at the next parameter.
                let value = content_type[pos + 9..].split(';').next().unwrap_or("");
                let boundary = value.trim().trim_matches('"').to_string();
                if !boundary.is_empty() {
                    self.parse_multipart(&boundary);
                }
            }
    }

    fn parse_multipart(&mut self, boundary: &str) {
        let delimiter = format!("--{boundary}").into_bytes();
        let mut parts: Vec<&[u8]> = Vec::new();
        let mut search = 0;
        let mut previous: Option<usize> = None;
        while let Some(pos) = find(&self.body[search..], &delimiter) {
            let start = search + pos;
            if let Some(p) = previous {
                parts.push(&self.body[p..start]);
            }
            previous = Some(start + delimiter.len());
            search = start + delimiter.len();
        }
        let mut fields = Vec::new();
        let mut files = Vec::new();
        for part in parts {
            let Some(split) = find(part, b"\r\n\r\n") else { continue };
            let head = String::from_utf8_lossy(&part[..split]).into_owned();
            let mut content = &part[split + 4..];
            if content.ends_with(b"\r\n") {
                content = &content[..content.len() - 2];
            }
            let Some(disposition) = head.split("\r\n").find(|l| l.to_lowercase().starts_with("content-disposition")) else {
                continue;
            };
            let name = attribute("name", disposition).unwrap_or_default();
            match attribute("filename", disposition) {
                Some(file_name) => files.push(UploadedFile {
                    file_name: if file_name.is_empty() { "upload.nzb".into() } else { file_name },
                    data: content.to_vec(),
                }),
                None => fields.push((name, String::from_utf8_lossy(content).into_owned())),
            }
        }
        self.form_fields.extend(fields);
        self.files.extend(files);
    }

    /// The query and form fields together; query values win.
    pub fn params(&self) -> HashMap<String, String> {
        let mut params = self.form_fields.clone();
        params.extend(self.query.clone());
        params
    }
}

/// The announced body size; `None` for a malformed, negative or oversized value.
pub fn content_length(headers: &HashMap<String, String>) -> Option<usize> {
    match headers.get("content-length") {
        None => Some(0),
        Some(value) => value.trim().parse::<usize>().ok().filter(|n| *n <= MAX_BODY),
    }
}

/// `a=1&b=x%20y`. Query strings keep `+` (API clients send base64 hashes in them); form bodies turn it into a space.
fn parse_query(text: &str, plus_is_space: bool) -> HashMap<String, String> {
    let mut result = HashMap::new();
    for pair in text.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let decode = |s: &str| {
            let s = if plus_is_space { s.replace('+', " ") } else { s.to_string() };
            percent_decode_str(&s).decode_utf8_lossy().into_owned()
        };
        result.entry(decode(k)).or_insert_with(|| decode(v));
    }
    result
}

fn attribute(key: &str, header: &str) -> Option<String> {
    let re = Regex::new(&format!(r#"(?i)(?:^|[;\s]){key}="([^"]*)""#)).ok()?;
    re.captures(header).map(|c| c[1].to_string())
}

static CALLBACK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z_$][A-Za-z0-9_$.]*$").unwrap());

/// A complete HTTP response with a JSON body, or JSONP when a valid `callback` is given.
pub fn json(object: &serde_json::Value, status: u16, callback: Option<&str>) -> Vec<u8> {
    let body = serde_json::to_vec(object).unwrap_or_else(|_| b"{}".to_vec());
    let (payload, content_type) = match callback.filter(|c| CALLBACK.is_match(c)) {
        Some(cb) => {
            let mut p = format!("{cb}(").into_bytes();
            p.extend_from_slice(&body);
            p.extend_from_slice(b");");
            (p, "application/javascript")
        }
        None => (body, "application/json"),
    };
    let reason = match status {
        403 => "Forbidden",
        404 => "Not Found",
        _ => "OK",
    };
    let mut response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nAccess-Control-Allow-Origin: *\r\n\r\n",
        payload.len()
    )
    .into_bytes();
    response.extend_from_slice(&payload);
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_negative_content_length() {
        let h = |v: &str| HashMap::from([("content-length".to_string(), v.to_string())]);
        assert_eq!(content_length(&h("-1")), None);
        assert_eq!(content_length(&h("abc")), None);
        assert_eq!(content_length(&h(&(MAX_BODY + 1).to_string())), None);
        assert_eq!(content_length(&HashMap::new()), Some(0));
        assert_eq!(content_length(&h("12")), Some(12));
    }

    #[test]
    fn parses_query_and_multipart() {
        let head = b"POST /api/nzb/add?sessionid=abc&hash=a+b%2Fc HTTP/1.1\r\nContent-Type: multipart/form-data; boundary=XYZ";
        let mut request = HttpRequest::parse_head(head).unwrap();
        assert_eq!(request.path, "/api/nzb/add");
        assert_eq!(request.query["hash"], "a+b/c");
        request.body = b"--XYZ\r\nContent-Disposition: form-data; name=\"name\"; filename=\"Api.Upload.nzb\"\r\n\r\n<nzb/>\r\n--XYZ\r\nContent-Disposition: form-data; name=\"priority\"\r\n\r\n1\r\n--XYZ--\r\n".to_vec();
        request.parse_body();
        assert_eq!(request.files, [UploadedFile { file_name: "Api.Upload.nzb".into(), data: b"<nzb/>".to_vec() }]);
        assert_eq!(request.form_fields["priority"], "1");
    }

    #[test]
    fn boundary_ends_at_the_next_parameter() {
        let head = b"POST /api/nzb/add HTTP/1.1\r\nContent-Type: multipart/form-data; boundary=\"XYZ\"; charset=utf-8";
        let mut request = HttpRequest::parse_head(head).unwrap();
        request.body = b"--XYZ\r\nContent-Disposition: form-data; name=\"nzbfile\"; filename=\"a.nzb\"\r\n\r\n<nzb/>\r\n--XYZ--\r\n".to_vec();
        request.parse_body();
        assert_eq!(request.files, [UploadedFile { file_name: "a.nzb".into(), data: b"<nzb/>".to_vec() }]);
    }
}

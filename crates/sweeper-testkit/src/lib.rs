//! Test support shared by the NZBsweeper crates: a yEnc encoder, an in-process NNTP server,
//! a canned HTTP server, a fake-release builder and small helpers.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;

// MARK: - yEnc

/// Test-side yEnc encoder (line length 128, escaping NUL, LF, CR, `=` and a leading `.`, TAB or space).
pub fn yenc_encode(
    data: &[u8],
    name: &str,
    file_size: usize,
    part: Option<usize>,
    total: Option<usize>,
    begin: usize,
    crc: Option<u32>,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 32 + 256);
    match (part, total) {
        (Some(part), Some(total)) => {
            out.extend_from_slice(
                format!("=ybegin part={part} total={total} line=128 size={file_size} name={name}\r\n").as_bytes(),
            );
            out.extend_from_slice(format!("=ypart begin={} end={}\r\n", begin + 1, begin + data.len()).as_bytes());
        }
        _ => out.extend_from_slice(format!("=ybegin line=128 size={file_size} name={name}\r\n").as_bytes()),
    }
    let mut col = 0;
    for &byte in data {
        let e = byte.wrapping_add(42);
        if e == 0 || e == 0x0A || e == 0x0D || e == 0x3D || (col == 0 && (e == 0x2E || e == 0x09 || e == 0x20)) {
            out.push(0x3D);
            out.push(e.wrapping_add(64));
            col += 2;
        } else {
            out.push(e);
            col += 1;
        }
        if col >= 128 {
            out.extend_from_slice(b"\r\n");
            col = 0;
        }
    }
    if col > 0 {
        out.extend_from_slice(b"\r\n");
    }
    let crc_text = crc.map(|c| format!("{c:08x}")).unwrap_or_default();
    match part {
        Some(part) => out.extend_from_slice(format!("=yend size={} part={part} pcrc32={crc_text}\r\n", data.len()).as_bytes()),
        None => out.extend_from_slice(format!("=yend size={} crc32={crc_text}\r\n", data.len()).as_bytes()),
    }
    out
}

pub fn crc32(data: &[u8]) -> u32 {
    crc32fast::hash(data)
}

/// RFC 3977 dot-stuffing, plus a final CRLF when the body lacks one.
pub fn dot_stuff(body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 64);
    let mut line_start = true;
    for &b in body {
        if line_start && b == b'.' {
            out.push(b'.');
        }
        out.push(b);
        line_start = b == b'\n';
    }
    if !body.is_empty() && body.last() != Some(&b'\n') {
        out.extend_from_slice(b"\r\n");
    }
    out
}

// MARK: - Fake NNTP server

/// In-process NNTP server for tests: serves bodies by message-id, optionally requires a login.
pub struct FakeNntpServer {
    port: u16,
    requests: Arc<Mutex<Vec<String>>>,
}

impl FakeNntpServer {
    pub fn new(articles: HashMap<String, Vec<u8>>) -> FakeNntpServer {
        Self::with_login(articles, None)
    }

    pub fn with_login(articles: HashMap<String, Vec<u8>>, login: Option<(&str, &str)>) -> FakeNntpServer {
        Self::start(articles, login, false)
    }

    /// Answers `BODY` with 412 until the client selects a newsgroup, as some servers do.
    pub fn requiring_group(articles: HashMap<String, Vec<u8>>) -> FakeNntpServer {
        Self::start(articles, None, true)
    }

    fn start(articles: HashMap<String, Vec<u8>>, login: Option<(&str, &str)>, require_group: bool) -> FakeNntpServer {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake NNTP server");
        let port = listener.local_addr().unwrap().port();
        let articles = Arc::new(articles);
        let requests = Arc::new(Mutex::new(Vec::new()));
        let login = Arc::new(login.map(|(u, p)| (u.to_string(), p.to_string())));
        let shared_requests = requests.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { break };
                let articles = articles.clone();
                let requests = shared_requests.clone();
                let login = login.clone();
                thread::spawn(move || {
                    let _ = serve_nntp(stream, &articles, &requests, login.as_ref().as_ref(), require_group);
                });
            }
        });
        FakeNntpServer { port, requests }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Message-ids of every BODY request so far, in arrival order.
    pub fn body_requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

fn serve_nntp(
    stream: TcpStream,
    articles: &HashMap<String, Vec<u8>>,
    requests: &Mutex<Vec<String>>,
    login: Option<&(String, String)>,
    require_group: bool,
) -> std::io::Result<()> {
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    writer.write_all(b"200 fake news server ready\r\n")?;
    let mut authenticated = login.is_none();
    let mut group_selected = !require_group;
    let mut pending_user: Option<String> = None;
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        let parts: Vec<&str> = trimmed.splitn(3, ' ').collect();
        let verb = parts.first().map(|s| s.to_ascii_uppercase()).unwrap_or_default();
        match verb.as_str() {
            "AUTHINFO" if parts.len() == 3 && parts[1].eq_ignore_ascii_case("USER") => {
                pending_user = Some(parts[2].to_string());
                writer.write_all(b"381 password required\r\n")?;
            }
            "AUTHINFO" if parts.len() == 3 && parts[1].eq_ignore_ascii_case("PASS") => {
                let ok = login.is_some_and(|(u, p)| pending_user.as_deref() == Some(u) && parts[2] == p);
                if ok {
                    authenticated = true;
                    writer.write_all(b"281 welcome\r\n")?;
                } else {
                    writer.write_all(b"481 bad credentials\r\n")?;
                }
            }
            "BODY" if parts.len() == 2 => {
                if !authenticated {
                    writer.write_all(b"480 login first\r\n")?;
                    continue;
                }
                if !group_selected {
                    writer.write_all(b"412 no newsgroup selected\r\n")?;
                    continue;
                }
                let id = parts[1].trim_matches(['<', '>']).to_string();
                requests.lock().unwrap().push(id.clone());
                match articles.get(&id) {
                    Some(body) => {
                        let mut response = format!("222 0 <{id}>\r\n").into_bytes();
                        response.extend_from_slice(&dot_stuff(body));
                        response.extend_from_slice(b".\r\n");
                        writer.write_all(&response)?;
                    }
                    None => writer.write_all(b"430 no such article\r\n")?,
                }
            }
            "GROUP" if parts.len() == 2 => {
                group_selected = true;
                writer.write_all(format!("211 0 0 0 {}\r\n", parts[1]).as_bytes())?;
            }
            "QUIT" => {
                writer.write_all(b"205 bye\r\n")?;
                return Ok(());
            }
            _ => writer.write_all(b"500 unknown command\r\n")?,
        }
    }
}

// MARK: - Fake HTTP server

/// Answers every request with a fixed status and body.
pub struct FakeHttpServer {
    port: u16,
}

impl FakeHttpServer {
    pub fn new(status: u16, body: &str) -> FakeHttpServer {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake HTTP server");
        let port = listener.local_addr().unwrap().port();
        let response = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let response = response.clone();
                thread::spawn(move || {
                    let mut buf = [0u8; 65536];
                    let _ = stream.read(&mut buf);
                    let _ = stream.write_all(response.as_bytes());
                });
            }
        });
        FakeHttpServer { port }
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

// MARK: - Test release

/// A fake Usenet post built from files on disk: yEnc articles keyed by message-id plus a matching NZB.
pub struct TestRelease {
    pub articles: HashMap<String, Vec<u8>>,
    pub nzb: Vec<u8>,
    /// Message-ids per file name, in part order.
    pub message_ids: HashMap<String, Vec<String>>,
}

impl TestRelease {
    pub fn new(files: &[PathBuf]) -> std::io::Result<TestRelease> {
        Self::with_options(files, 64 * 1024, "Test.Release.2026")
    }

    pub fn with_options(files: &[PathBuf], part_size: usize, subject_prefix: &str) -> std::io::Result<TestRelease> {
        let mut articles = HashMap::new();
        let mut message_ids = HashMap::new();
        let mut xml = String::from(concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
            "<!DOCTYPE nzb PUBLIC \"-//newzBin//DTD NZB 1.1//EN\" \"http://www.newzbin.com/DTD/nzb/nzb-1.1.dtd\">\n",
            "<nzb xmlns=\"http://www.newzbin.com/DTD/2003/nzb\">\n"
        ));
        for (file_index, path) in files.iter().enumerate() {
            let data = std::fs::read(path)?;
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            let total = data.len().div_ceil(part_size).max(1);
            let mut ids = Vec::new();
            let mut segments = String::new();
            for part in 0..total {
                let start = part * part_size;
                let chunk = &data[start..data.len().min(start + part_size)];
                let body = yenc_encode(chunk, &name, data.len(), Some(part + 1), Some(total), start, Some(crc32(chunk)));
                let id = format!("part{}of{}.{}.{}@nzbsweeper.test", part + 1, total, file_index, uuid::Uuid::new_v4());
                segments += &format!("      <segment bytes=\"{}\" number=\"{}\">{id}</segment>\n", body.len(), part + 1);
                articles.insert(id.clone(), body);
                ids.push(id);
            }
            message_ids.insert(name.clone(), ids);
            let subject = format!(
                "{subject_prefix} [{}/{}] - &quot;{name}&quot; yEnc (1/{total})",
                file_index + 1,
                files.len()
            );
            xml += &format!(
                "  <file poster=\"tester &lt;t@example.com&gt;\" date=\"1760000000\" subject=\"{subject}\">\n    <groups><group>alt.binaries.test</group></groups>\n    <segments>\n{segments}    </segments>\n  </file>\n"
            );
        }
        xml += "</nzb>\n";
        Ok(TestRelease { articles, nzb: xml.into_bytes(), message_ids })
    }
}

// MARK: - Helpers

/// Runs a tool to completion and returns its combined output; fails on a non-zero exit.
pub fn shell(tool: &Path, args: &[&str], dir: &Path) -> Result<String, String> {
    let output = Command::new(tool).args(args).current_dir(dir).output().map_err(|e| e.to_string())?;
    let mut text = String::from_utf8_lossy(&output.stdout).to_string();
    text += &String::from_utf8_lossy(&output.stderr);
    if output.status.success() {
        Ok(text)
    } else {
        Err(format!("{} failed: {text}", tool.display()))
    }
}

/// A fresh, empty directory under the system temp directory.
pub fn temp_dir(name: &str) -> PathBuf {
    let clean: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    let id = uuid::Uuid::new_v4().simple().to_string();
    let dir = std::env::temp_dir().join("nzbsweeper-tests").join(format!("{clean}-{}", &id[..8]));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

/// Deterministic pseudo-random bytes (same generator as the Swift tests).
pub fn random_data(count: usize, seed: u64) -> Vec<u8> {
    let mut state = seed;
    (0..count)
        .map(|_| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 33) as u8
        })
        .collect()
}

/// Polls `condition` every 20 ms until it holds or `timeout` passes; returns whether it held.
pub fn wait_for(timeout: std::time::Duration, mut condition: impl FnMut() -> bool) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if condition() {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Looks up an executable on PATH plus the usual Homebrew locations.
pub fn find_tool(names: &[&str]) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = vec!["/opt/homebrew/bin".into(), "/usr/local/bin".into(), "/usr/bin".into()];
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    for name in names {
        for dir in &dirs {
            let candidate = dir.join(if cfg!(windows) { format!("{name}.exe") } else { name.to_string() });
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

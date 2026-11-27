//! A single NNTP (RFC 3977) connection. Only the commands a downloader needs are implemented.

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NntpError {
    ConnectFailed(String),
    AuthenticationFailed(String),
    ArticleNotFound,
    UnexpectedResponse(i32, String),
    TimedOut,
    Closed,
}

impl std::fmt::Display for NntpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NntpError::ConnectFailed(why) => write!(f, "Could not connect: {why}"),
            NntpError::AuthenticationFailed(line) => write!(f, "Login failed: {line}"),
            NntpError::ArticleNotFound => f.write_str("Article not found on server"),
            NntpError::UnexpectedResponse(code, line) => write!(f, "Unexpected server response {code}: {line}"),
            NntpError::TimedOut => f.write_str("Server did not respond in time"),
            NntpError::Closed => f.write_str("Connection closed by server"),
        }
    }
}

impl std::error::Error for NntpError {}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NntpServerAddress {
    pub host: String,
    pub port: u16,
    pub use_tls: bool,
    pub username: String,
    pub password: String,
}

impl NntpServerAddress {
    pub fn new(host: &str, port: u16, use_tls: bool) -> Self {
        NntpServerAddress { host: host.into(), port, use_tls, username: String::new(), password: String::new() }
    }
}

trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

static TLS_CONFIG: LazyLock<Result<Arc<rustls::ClientConfig>, String>> = LazyLock::new(|| {
    use rustls_platform_verifier::ConfigVerifierExt;
    rustls::ClientConfig::with_platform_verifier().map(Arc::new).map_err(|e| e.to_string())
});

const TERMINATOR: &[u8] = b"\r\n.\r\n";

pub struct NntpConnection {
    pub address: NntpServerAddress,
    timeout: Duration,
    stream: Option<Box<dyn Stream>>,
    buffer: Vec<u8>,
    read_index: usize,
    bytes_received: usize,
    /// The interface every connection must go through ("only through a VPN").
    route: Option<crate::network::NetworkInterface>,
}

impl NntpConnection {
    pub fn new(address: NntpServerAddress, timeout: Duration) -> Self {
        NntpConnection { address, timeout, stream: None, buffer: Vec::new(), read_index: 0, bytes_received: 0, route: None }
    }

    /// Ties the next connections to `route`, or lets the system choose with `None`.
    pub fn set_route(&mut self, route: Option<crate::network::NetworkInterface>) {
        self.route = route;
    }

    #[cfg(test)]
    pub fn is_connected(&self) -> bool {
        self.stream.is_some()
    }

    /// Opens the socket, reads the greeting and logs in when credentials are set.
    pub async fn connect(&mut self) -> Result<(), NntpError> {
        self.close();
        let result = self.open().await;
        if result.is_err() {
            // A half-open connection must not linger (e.g. after "Test Connection").
            self.close();
        }
        result
    }

    async fn open(&mut self) -> Result<(), NntpError> {
        if self.address.port == 0 {
            return Err(NntpError::ConnectFailed(format!("invalid port {}", self.address.port)));
        }
        let connecting = crate::network::connect(&self.address.host, self.address.port, self.route.as_ref());
        let tcp = tokio::time::timeout(self.timeout, connecting)
            .await
            .map_err(|_| NntpError::ConnectFailed("timed out".into()))?
            .map_err(|e| NntpError::ConnectFailed(e.to_string()))?;
        let _ = tcp.set_nodelay(true);
        let stream: Box<dyn Stream> = if self.address.use_tls {
            let config = TLS_CONFIG.as_ref().map_err(|e| NntpError::ConnectFailed(e.clone()))?.clone();
            let name = rustls::pki_types::ServerName::try_from(self.address.host.clone())
                .map_err(|e| NntpError::ConnectFailed(e.to_string()))?;
            let tls = tokio::time::timeout(self.timeout, tokio_rustls::TlsConnector::from(config).connect(name, tcp))
                .await
                .map_err(|_| NntpError::ConnectFailed("TLS handshake timed out".into()))?
                .map_err(|e| NntpError::ConnectFailed(e.to_string()))?;
            Box::new(tls)
        } else {
            Box::new(tcp)
        };
        self.stream = Some(stream);
        // RFC 3977: 200 = posting allowed, 201 = no posting. Both are fine for reading.
        let (code, line) = self.read_status().await?;
        if code != 200 && code != 201 {
            return Err(NntpError::ConnectFailed(line));
        }
        // RFC 4643: the server asks for a password (381) only when it needs one, so a username alone
        // is enough to log in. Skipping the login would surface later as a puzzling 480 on BODY.
        if !self.address.username.is_empty() {
            self.login().await?;
        }
        Ok(())
    }

    async fn login(&mut self) -> Result<(), NntpError> {
        let (mut code, mut line) = self.command(&format!("AUTHINFO USER {}", self.address.username)).await?;
        if self.address.password.is_empty() && code != 381 && code != 281 {
            // A username without a password on a server that takes no login (e.g. 502): carry on as before.
            return Ok(());
        }
        if code == 381 {
            (code, line) = self.command(&format!("AUTHINFO PASS {}", self.address.password)).await?;
        }
        if code != 281 {
            return Err(NntpError::AuthenticationFailed(line));
        }
        Ok(())
    }

    /// Fetches an article body, dot-unstuffed, without the terminating `.` line.
    pub async fn body(&mut self, message_id: &str, groups: &[String]) -> Result<Vec<u8>, NntpError> {
        if self.stream.is_none() {
            self.connect().await?;
        }
        let (mut code, mut line) = self.command(&format!("BODY <{message_id}>")).await?;
        // 412: this server wants a group selected before serving articles by message-id.
        if code == 412
            && let Some(group) = groups.first() {
                let (group_code, group_line) = self.command(&format!("GROUP {group}")).await?;
                if group_code != 211 {
                    return Err(NntpError::UnexpectedResponse(group_code, group_line));
                }
                (code, line) = self.command(&format!("BODY <{message_id}>")).await?;
            }
        match code {
            222 => self.read_multiline().await,
            420 | 423 | 430 => Err(NntpError::ArticleNotFound),
            _ => Err(NntpError::UnexpectedResponse(code, line)),
        }
    }

    /// Sends `BODY` without waiting for the answer, so several requests can be in flight on one
    /// connection (RFC 3977 section 3.5). Read the answers in order with [`NntpConnection::read_body`].
    pub async fn send_body(&mut self, message_id: &str) -> Result<(), NntpError> {
        self.send(&format!("BODY <{message_id}>")).await
    }

    /// Reads the answer to the oldest [`NntpConnection::send_body`]. A server that wants a group
    /// selected first answers 412 (`UnexpectedResponse`); [`NntpConnection::body`] handles that.
    pub async fn read_body(&mut self) -> Result<Vec<u8>, NntpError> {
        let (code, line) = self.read_status().await?;
        match code {
            222 => self.read_multiline().await,
            420 | 423 | 430 => Err(NntpError::ArticleNotFound),
            _ => Err(NntpError::UnexpectedResponse(code, line)),
        }
    }

    pub async fn quit(&mut self) {
        if self.stream.is_some() {
            let _ = tokio::time::timeout(Duration::from_secs(2), self.command("QUIT")).await;
        }
        self.close();
    }

    pub fn close(&mut self) {
        self.stream = None;
        self.buffer.clear();
        self.read_index = 0;
    }

    /// Bytes read from the socket since the last call, for speed accounting.
    pub fn take_bytes_received(&mut self) -> usize {
        std::mem::take(&mut self.bytes_received)
    }

    // MARK: - Wire protocol

    async fn command(&mut self, text: &str) -> Result<(i32, String), NntpError> {
        self.send(text).await?;
        self.read_status().await
    }

    async fn send(&mut self, text: &str) -> Result<(), NntpError> {
        let stream = self.stream.as_mut().ok_or(NntpError::Closed)?;
        // One command is one line: a line break inside (a message id from a queue saved before ids were
        // cleaned) would send two, and every later reply would be taken for the wrong request.
        let line = format!("{}\r\n", text.replace(['\r', '\n'], ""));
        tokio::time::timeout(self.timeout, stream.write_all(line.as_bytes()))
            .await
            .map_err(|_| NntpError::TimedOut)?
            .map_err(|e| NntpError::ConnectFailed(e.to_string()))
    }

    async fn read_status(&mut self) -> Result<(i32, String), NntpError> {
        let line = self.read_line().await?;
        let code = line.get(..3).and_then(|c| c.parse::<i32>().ok());
        match code {
            Some(code) => Ok((code, line)),
            None => Err(NntpError::UnexpectedResponse(0, line)),
        }
    }

    async fn read_line(&mut self) -> Result<String, NntpError> {
        loop {
            if let Some(pos) = memchr::memchr(b'\n', &self.buffer[self.read_index..]) {
                let lf = self.read_index + pos;
                let end = if lf > self.read_index && self.buffer[lf - 1] == b'\r' { lf - 1 } else { lf };
                let line = String::from_utf8_lossy(&self.buffer[self.read_index..end]).into_owned();
                self.read_index = lf + 1;
                self.compact();
                return Ok(line);
            }
            self.fill().await?;
        }
    }

    /// Reads up to the `CRLF.CRLF` terminator and undoes dot-stuffing.
    async fn read_multiline(&mut self) -> Result<Vec<u8>, NntpError> {
        let mut search_from = self.read_index;
        loop {
            // An empty body is just ".\r\n".
            if self.buffer.len() - self.read_index >= 3 && &self.buffer[self.read_index..self.read_index + 3] == b".\r\n" {
                self.read_index += 3;
                self.compact();
                return Ok(Vec::new());
            }
            let start = self.read_index.max(search_from.saturating_sub(4));
            if let Some(pos) = memchr::memmem::find(&self.buffer[start..], TERMINATOR) {
                let end = start + pos;
                let body = unstuff(&self.buffer[self.read_index..end + 2]); // keeps the last line's CRLF
                self.read_index = end + TERMINATOR.len();
                self.compact();
                return Ok(body);
            }
            search_from = self.buffer.len();
            self.fill().await?;
        }
    }

    fn compact(&mut self) {
        if self.read_index == self.buffer.len() {
            self.buffer.clear();
            self.read_index = 0;
        } else if self.read_index > 1 << 20 {
            self.buffer.drain(..self.read_index);
            self.read_index = 0;
        }
    }

    async fn fill(&mut self) -> Result<(), NntpError> {
        let stream = self.stream.as_mut().ok_or(NntpError::Closed)?;
        self.buffer.reserve(512 * 1024);
        let result = tokio::time::timeout(self.timeout, stream.read_buf(&mut self.buffer)).await;
        let n = match result {
            Err(_) => {
                self.stream = None;
                return Err(NntpError::TimedOut);
            }
            Ok(Err(e)) => return Err(NntpError::ConnectFailed(e.to_string())),
            Ok(Ok(n)) => n,
        };
        if n == 0 {
            return Err(NntpError::Closed);
        }
        self.bytes_received += n;
        Ok(())
    }
}

/// Drops the extra leading `.` that RFC 3977 adds to lines starting with a dot.
pub fn unstuff(data: &[u8]) -> Vec<u8> {
    // Copies whole stretches between the (rare) "\n." positions instead of going byte by byte.
    let mut out = Vec::with_capacity(data.len());
    let mut from = usize::from(data.first() == Some(&b'.'));
    for p in memchr::memmem::find_iter(data, b"\n.") {
        out.extend_from_slice(&data[from..=p]);
        from = p + 2;
    }
    out.extend_from_slice(&data[from.min(data.len())..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use sweeper_testkit::{FakeNntpServer, random_data, yenc_encode};

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
    }

    #[test]
    fn downloads_body_with_login_and_dot_unstuffing() {
        // Lines starting with "." must survive the round trip through dot-stuffing.
        let body = b".leading dot\r\n..two dots\r\nplain\r\n".to_vec();
        let server = FakeNntpServer::with_login(HashMap::from([("a@b".to_string(), body.clone())]), Some(("user", "pass")));
        runtime().block_on(async {
            let mut address = NntpServerAddress::new("127.0.0.1", server.port(), false);
            address.username = "user".into();
            address.password = "pass".into();
            let mut conn = NntpConnection::new(address, Duration::from_secs(5));
            conn.connect().await.unwrap();
            assert_eq!(conn.body("a@b", &[]).await.unwrap(), body);
            assert_eq!(conn.body("missing@b", &[]).await.unwrap_err(), NntpError::ArticleNotFound);
            // Still usable after a 430.
            assert_eq!(conn.body("a@b", &[]).await.unwrap(), body);
            conn.quit().await;
        });
    }

    #[test]
    fn reports_bad_login() {
        let server = FakeNntpServer::with_login(HashMap::new(), Some(("user", "pass")));
        runtime().block_on(async {
            let mut address = NntpServerAddress::new("127.0.0.1", server.port(), false);
            address.username = "user".into();
            address.password = "wrong".into();
            let mut conn = NntpConnection::new(address, Duration::from_secs(5));
            assert!(matches!(conn.connect().await, Err(NntpError::AuthenticationFailed(_))));
        });
    }

    #[test]
    fn logs_in_with_a_username_and_no_password() {
        let body = b"data\r\n".to_vec();
        let server = FakeNntpServer::with_login(HashMap::from([("a@b".to_string(), body.clone())]), Some(("user", "")));
        runtime().block_on(async {
            let mut address = NntpServerAddress::new("127.0.0.1", server.port(), false);
            address.username = "user".into();
            let mut conn = NntpConnection::new(address, Duration::from_secs(5));
            assert_eq!(conn.body("a@b", &[]).await.unwrap(), body);
        });
    }

    #[test]
    fn answers_pipelined_requests_in_order() {
        let articles = HashMap::from([("a@x".to_string(), b"one\r\n".to_vec()), ("c@x".to_string(), b".dot\r\n".to_vec())]);
        let server = FakeNntpServer::new(articles);
        runtime().block_on(async {
            let mut conn = NntpConnection::new(NntpServerAddress::new("127.0.0.1", server.port(), false), Duration::from_secs(5));
            conn.connect().await.unwrap();
            // A line break in an id must not turn into a second request that shifts the replies.
            for id in ["a@x", "missing@x\r\nHELP", "c@x"] {
                conn.send_body(id).await.unwrap();
            }
            assert_eq!(conn.read_body().await.unwrap(), b"one\r\n");
            assert_eq!(conn.read_body().await.unwrap_err(), NntpError::ArticleNotFound);
            assert_eq!(conn.read_body().await.unwrap(), b".dot\r\n");
        });
    }

    #[test]
    fn handles_large_bodies() {
        let data = random_data(3 << 20, 42);
        let encoded = yenc_encode(&data, "big.bin", data.len(), None, None, 0, None);
        let server = FakeNntpServer::new(HashMap::from([("big@x".to_string(), encoded)]));
        runtime().block_on(async {
            let mut conn = NntpConnection::new(NntpServerAddress::new("127.0.0.1", server.port(), false), Duration::from_secs(5));
            let body = conn.body("big@x", &[]).await.unwrap();
            assert_eq!(crate::yenc::decode(&body).unwrap().data, data);
        });
    }

    #[test]
    fn failed_connect_leaves_no_connection_behind() {
        runtime().block_on(async {
            let mut conn = NntpConnection::new(NntpServerAddress::new("127.0.0.1", 9, false), Duration::from_secs(2));
            assert!(conn.connect().await.is_err());
            assert!(!conn.is_connected());
        });
    }

    /// The straightforward byte-by-byte definition `unstuff` must match.
    fn unstuff_reference(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut line_start = true;
        for &b in data {
            if line_start && b == b'.' {
                line_start = false;
                continue;
            }
            out.push(b);
            line_start = b == b'\n';
        }
        out
    }

    #[test]
    fn unstuff_matches_the_byte_by_byte_definition() {
        let alphabet = b".\r\na";
        for seed in 0..2000u64 {
            let len = (seed % 23) as usize;
            let data: Vec<u8> = random_data(len, seed).iter().map(|b| alphabet[(*b as usize) % alphabet.len()]).collect();
            assert_eq!(unstuff(&data), unstuff_reference(&data), "{:?}", String::from_utf8_lossy(&data));
        }
    }

    #[test]
    fn unstuff_only_drops_one_leading_dot_per_line() {
        assert_eq!(unstuff(b"..a\r\n...b\r\nc.d\r\n.\r\n"), b".a\r\n..b\r\nc.d\r\n\r\n");
    }
}

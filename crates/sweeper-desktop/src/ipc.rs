//! Single instance: a second launch (e.g. double-clicking an .nzb) hands its files to the running
//! window over a localhost socket and exits. `instance.port` in the support folder holds the port and
//! a secret only this user can read: other accounts on the machine reach the socket too, and must not
//! be able to add downloads (or, with "delete NZB after adding", trash files) in this user's name.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui;

use crate::app::Incoming;

pub type Waker = Arc<Mutex<Option<egui::Context>>>;

fn port_file(support: &Path) -> std::path::PathBuf {
    support.join("instance.port")
}

/// `port secret`, as `listen` writes it.
fn read_port_file(support: &Path) -> Option<(u16, String)> {
    let text = std::fs::read_to_string(port_file(support)).ok()?;
    let (port, secret) = text.trim().split_once(' ')?;
    Some((port.parse().ok()?, secret.to_string()))
}

/// Written so that only this user can read it (on Windows the support folder is private already).
fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    let _ = std::fs::remove_file(path); // a new file gets the permissions below, an old one keeps its own
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(text.as_bytes())
}

/// Sends `items` to a running instance. True when one took them.
pub fn forward(support: &Path, items: &[Incoming]) -> bool {
    let Some((port, secret)) = read_port_file(support) else {
        return false;
    };
    // A port file left behind (the app was killed, or Windows ended the session) names a port nobody
    // listens on. Windows retries a refused localhost connection instead of failing at once, so the
    // connect below would wait out its whole timeout on every launch; a port we can bind is free.
    if TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok() {
        return false;
    }
    let Ok(mut stream) = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), Duration::from_millis(500)) else {
        return false;
    };
    let mut message = format!("nzbsweeper {secret}\n");
    for item in items {
        match item {
            Incoming::Path(p) => message += &format!("path {}\n", p.display()),
            Incoming::Url(u) => message += &format!("url {u}\n"),
            Incoming::Show => {}
        }
    }
    message += "show\n";
    if stream.write_all(message.as_bytes()).is_err() || stream.shutdown(std::net::Shutdown::Write).is_err() {
        return false;
    }
    // A stale port file may point at a port some other program took over since; only a running
    // NZBsweeper answers "ok", so anything else means this launch has to open the window itself.
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut reply = Vec::new();
    let _ = stream.take(16).read_to_end(&mut reply);
    reply.starts_with(b"ok")
}

/// Accepts hand-offs from later launches for as long as the app runs.
pub fn listen(support: &Path, sender: Sender<Incoming>) -> Waker {
    let waker: Waker = Arc::new(Mutex::new(None));
    let Ok(listener) = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)) else { return waker };
    let Ok(addr) = listener.local_addr() else { return waker };
    let secret = uuid::Uuid::new_v4().simple().to_string();
    let _ = std::fs::create_dir_all(support);
    if write_private(&port_file(support), &format!("{} {secret}", addr.port())).is_err() {
        return waker; // without the file no later launch could find us anyway
    }
    let greeting = format!("nzbsweeper {secret}");
    let wake = waker.clone();
    std::thread::Builder::new()
        .name("single-instance".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                // A client that connects and never finishes must not block every later hand-off.
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut lines = BufReader::new(&stream).lines().map_while(Result::ok);
                if lines.next().as_deref() != Some(greeting.as_str()) {
                    continue;
                }
                for line in lines.by_ref() {
                    let item = if let Some(path) = line.strip_prefix("path ") {
                        Incoming::Path(path.into())
                    } else if let Some(url) = line.strip_prefix("url ") {
                        Incoming::Url(url.into())
                    } else if line == "show" {
                        Incoming::Show
                    } else {
                        continue;
                    };
                    let _ = sender.send(item);
                }
                drop(lines);
                let _ = (&stream).write_all(b"ok\n");
                if let Some(ctx) = wake.lock().unwrap().as_ref() {
                    ctx.request_repaint();
                }
            }
        })
        .ok();
    waker
}

pub fn release(support: &Path) {
    let _ = std::fs::remove_file(port_file(support));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hands_off_only_with_the_secret() {
        let support = std::env::temp_dir().join(format!("nzbsweeper-ipc-{}", uuid::Uuid::new_v4()));
        let (sender, received) = std::sync::mpsc::channel();
        let _waker = listen(&support, sender);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(port_file(&support)).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "only the owner may read the port file");
        }

        // Someone who can reach the port but not read the file.
        let (port, _) = read_port_file(&support).unwrap();
        let mut stranger = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        stranger.write_all(b"nzbsweeper\npath /tmp/evil.nzb\nshow\n").unwrap();
        stranger.shutdown(std::net::Shutdown::Write).unwrap();
        let mut reply = Vec::new();
        let _ = stranger.read_to_end(&mut reply);
        assert!(reply.is_empty());

        assert!(forward(&support, &[Incoming::Url("https://example.com/a.nzb".into())]));
        let first = received.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(first, Incoming::Url(u) if u == "https://example.com/a.nzb"));
        assert!(matches!(received.recv_timeout(Duration::from_secs(5)).unwrap(), Incoming::Show));
        assert!(received.try_recv().is_err());
        let _ = std::fs::remove_dir_all(&support);
    }

    #[test]
    fn a_left_behind_port_file_does_not_delay_the_launch() {
        let support = std::env::temp_dir().join(format!("nzbsweeper-ipc-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&support).unwrap();
        // A port that was free a moment ago, as after a killed instance.
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap().port();
        write_private(&port_file(&support), &format!("{port} secret")).unwrap();
        let started = std::time::Instant::now();
        assert!(!forward(&support, &[]));
        assert!(started.elapsed() < Duration::from_millis(200), "took {:?}", started.elapsed());
        let _ = std::fs::remove_dir_all(&support);
    }
}
